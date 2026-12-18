//! Hygiene scanners:
//! - Issue #51: Empty-folder & broken-shortcut (`.lnk` / `.url`) scanner
//! - Issue #63: Zero-byte & empty file detector with safe sentinel exclusions

use crate::cleaners::{
    bytes_to_mb, metadata_age_and_last_used, now_unix_secs, CleanerItem, CleanerOptions,
    CleanerScanReport,
};
use crate::safety::{
    check_deletable_with_context, extract_volume_root, normalize_path_lower, SafetyContext,
};
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
};

const DRIVE_FIXED: u32 = 3;
const MAX_HYGIENE_ENTRIES: usize = 100_000;

const EXCLUDED_DIR_NAMES: &[&str] = &[
    ".git",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "target",
    "onedrive",
    "dropbox",
    "iclouddrive",
    "google drive",
    "box",
    "$recycle.bin",
    "system volume information",
];

const ZERO_BYTE_SENTINEL_NAMES: &[&str] = &[
    ".gitkeep",
    ".keep",
    ".placeholder",
    "__init__.py",
    ".nomedia",
    ".env",
    ".env.local",
    ".env.example",
    ".ds_store",
    "package-lock.json",
    "cargo.lock",
    "yarn.lock",
    "pnpm-lock.yaml",
    "poetry.lock",
];

const ZERO_BYTE_SENTINEL_EXTS: &[&str] = &["lock", "lck", "pid", "keep"];

fn is_excluded_dir_name(name_lower: &str) -> bool {
    EXCLUDED_DIR_NAMES.contains(&name_lower) || name_lower.starts_with("onedrive - ")
}

fn is_cloud_placeholder(attrs: u32) -> bool {
    (attrs
        & (FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0))
        != 0
}

fn is_fixed_local_drive_path(target: &str) -> bool {
    let trimmed = target.trim();
    // Reject UNC network paths, URLs, and relative paths without drive letters
    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
        return false;
    }
    let norm = normalize_path_lower(trimmed);
    let Some(vol_root) = extract_volume_root(&norm) else {
        return false;
    };
    let wide: Vec<u16> = OsStr::new(&vol_root)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
    dtype == DRIVE_FIXED
}

// ============================================================================
// Pure-Rust Windows `.lnk` (MS-SHLLINK) & `.url` target extractor
// ============================================================================

fn read_u16_le(b: &[u8], off: usize) -> Option<u16> {
    let slice = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(b: &[u8], off: usize) -> Option<u32> {
    let slice = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_cstr_ansi(b: &[u8], off: usize) -> Option<String> {
    let rest = b.get(off..)?;
    let end = rest.iter().position(|&c| c == 0).unwrap_or(rest.len());
    Some(String::from_utf8_lossy(&rest[..end]).to_string())
}

fn read_cstr_utf16(b: &[u8], off: usize) -> Option<String> {
    let rest = b.get(off..)?;
    let mut u16s = Vec::new();
    let mut i = 0usize;
    while i + 1 < rest.len() {
        let code = u16::from_le_bytes([rest[i], rest[i + 1]]);
        if code == 0 {
            break;
        }
        u16s.push(code);
        i += 2;
    }
    Some(String::from_utf16_lossy(&u16s))
}

/// Extracts the local filesystem target path from a Windows `.lnk` binary (MS-SHLLINK).
/// Returns `None` for non-local/network/shell-namespace links or malformed files.
pub fn parse_lnk_target_bytes(data: &[u8], shortcut_dir: Option<&Path>) -> Option<String> {
    // Header must be 0x4C bytes with HeaderSize == 0x4C
    if data.len() < 0x4C || read_u32_le(data, 0)? != 0x0000_004C {
        return None;
    }
    let flags = read_u32_le(data, 0x14)?;
    let has_id_list = (flags & 0x01) != 0;
    let has_link_info = (flags & 0x02) != 0;
    let has_name = (flags & 0x04) != 0;
    let has_relative_path = (flags & 0x08) != 0;
    let is_unicode = (flags & 0x80) != 0;

    let mut pos = 0x4Cusize;

    // Skip LinkTargetIDList
    if has_id_list {
        let id_list_size = read_u16_le(data, pos)? as usize;
        pos = pos.checked_add(2)?.checked_add(id_list_size)?;
    }

    // Parse LinkInfo
    if has_link_info {
        let li_start = pos;
        let li_size = read_u32_le(data, li_start)? as usize;
        let li_header_size = read_u32_le(data, li_start + 4)? as usize;
        let li_flags = read_u32_le(data, li_start + 8)?;

        // Bit 0: VolumeIDAndLocalBasePath (local volume); Bit 1: CommonNetworkRelativeLink (network)
        let has_local = (li_flags & 0x01) != 0;
        let has_network = (li_flags & 0x02) != 0;
        if has_network && !has_local {
            return None;
        }

        if has_local {
            let (base, suffix) = if li_header_size >= 0x24 {
                let base_off = read_u32_le(data, li_start + 0x1C)? as usize;
                let suffix_off = read_u32_le(data, li_start + 0x20)? as usize;
                let b = read_cstr_utf16(data, li_start + base_off).unwrap_or_default();
                let s = read_cstr_utf16(data, li_start + suffix_off).unwrap_or_default();
                (b, s)
            } else {
                let base_off = read_u32_le(data, li_start + 0x10)? as usize;
                let suffix_off = read_u32_le(data, li_start + 0x18)? as usize;
                let b = read_cstr_ansi(data, li_start + base_off).unwrap_or_default();
                let s = read_cstr_ansi(data, li_start + suffix_off).unwrap_or_default();
                (b, s)
            };
            let full = if suffix.is_empty() {
                base
            } else {
                format!("{}{}", base, suffix)
            };
            if !full.is_empty() {
                return Some(full);
            }
        }
        pos = li_start.checked_add(li_size)?;
    }

    // Fallback: StringData RELATIVE_PATH
    if has_relative_path {
        let read_counted = |p: &mut usize| -> Option<String> {
            let count = read_u16_le(data, *p)? as usize;
            *p = p.checked_add(2)?;
            if is_unicode {
                let byte_len = count.checked_mul(2)?;
                let slice = data.get(*p..*p + byte_len)?;
                *p += byte_len;
                let u16s: Vec<u16> = slice
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect();
                Some(String::from_utf16_lossy(&u16s))
            } else {
                let slice = data.get(*p..*p + count)?;
                *p += count;
                Some(String::from_utf8_lossy(slice).to_string())
            }
        };

        if has_name {
            let _ = read_counted(&mut pos)?;
        }
        if let Some(rel) = read_counted(&mut pos) {
            if let Some(dir) = shortcut_dir {
                return Some(dir.join(rel).to_string_lossy().to_string());
            }
        }
    }

    None
}

/// Extracts a local filesystem target from an Internet Shortcut `.url` file (`URL=file:///...`).
/// Returns `None` for web URLs (`http://`, `https://`, etc.).
pub fn parse_url_local_target(content: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case("url") {
                let val = v.trim();
                let lower = val.to_lowercase();
                if let Some(rest) = lower
                    .strip_prefix("file:///")
                    .map(|_| &val[8..])
                    .or_else(|| lower.strip_prefix("file://").map(|_| &val[7..]))
                {
                    let decoded = rest.replace("%20", " ").replace('/', "\\");
                    return Some(decoded);
                }
                // Direct drive path (e.g. URL=C:\foo\bar.exe)
                let bytes = val.as_bytes();
                if bytes.len() >= 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && (bytes[2] == b'\\' || bytes[2] == b'/')
                {
                    return Some(val.replace('/', "\\"));
                }
            }
        }
    }
    None
}

// ============================================================================
// Issue #51: Empty-Folder & Broken-Shortcut Hygiene Scanner
// ============================================================================

fn collect_empty_dirs_recursive(
    dir: &Path,
    is_root: bool,
    seen: &mut usize,
    out: &mut Vec<PathBuf>,
) -> bool {
    if *seen > MAX_HYGIENE_ENTRIES {
        return false;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };

    let mut all_children_empty = true;
    for entry in rd.flatten() {
        *seen += 1;
        if *seen > MAX_HYGIENE_ENTRIES {
            return false;
        }
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            all_children_empty = false;
            continue;
        };
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            all_children_empty = false;
            continue;
        }
        if meta.is_dir() {
            let name_lower = entry.file_name().to_string_lossy().to_lowercase();
            if is_excluded_dir_name(&name_lower) {
                all_children_empty = false;
                continue;
            }
            let child_empty = collect_empty_dirs_recursive(&p, false, seen, out);
            if !child_empty {
                all_children_empty = false;
            }
        } else {
            all_children_empty = false;
        }
    }

    if all_children_empty && !is_root {
        out.push(dir.to_path_buf());
    }
    all_children_empty
}

/// Scans `roots` for empty folders and broken local `.lnk`/`.url` shortcuts (Issue #51).
pub fn scan_hygiene_with_roots(roots: &[PathBuf], min_age_days: u64) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let safety_ctx = SafetyContext::default();
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        scanned_roots.push(root.to_string_lossy().to_string());

        // 1. Empty folders (bottom-up; keep top-most empty ancestor only to avoid redundant nested items)
        let mut seen = 0usize;
        let mut empty_dirs = Vec::new();
        let _ = collect_empty_dirs_recursive(root, true, &mut seen, &mut empty_dirs);

        // Filter out children whose parent is also in `empty_dirs`
        let empty_set: std::collections::HashSet<PathBuf> = empty_dirs.iter().cloned().collect();
        for dir in empty_dirs {
            if let Some(parent) = dir.parent() {
                if empty_set.contains(parent) {
                    continue;
                }
            }
            let Ok(meta) = fs::symlink_metadata(&dir) else {
                continue;
            };
            let (_mt, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
            if age_days.unwrap_or(0) < min_age_days {
                continue;
            }
            let blocked = check_deletable_with_context(&dir, &safety_ctx)
                .err()
                .map(|r| r.message);
            if blocked.is_some() {
                continue;
            }
            let label = dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| dir.to_string_lossy().to_string());
            items.push(CleanerItem {
                id: format!("HYG-DIR-{}", next_id),
                cleaner: "hygiene".to_string(),
                subcategory: "empty_folder".to_string(),
                label,
                path: dir.to_string_lossy().to_string(),
                size_bytes: 0,
                size_mb: 0.0,
                age_days,
                last_used,
                risk: "safe".to_string(),
                preselected: true,
                action_kind: "recycle_dir".to_string(),
                command_preview: None,
                requires_admin: false,
                info_only: false,
                reason:
                    "Empty directory tree (excludes .git, node_modules, cloud-sync & system roots)"
                        .to_string(),
                blocked_reason: None,
                model_name: None,
                is_dir: true,
            });
            next_id += 1;
        }

        // 2. Broken .lnk and .url shortcuts (fixed local drives ONLY)
        let mut stack = vec![root.clone()];
        let mut walk_seen = 0usize;
        while let Some(cur) = stack.pop() {
            let Ok(rd) = fs::read_dir(&cur) else {
                continue;
            };
            for entry in rd.flatten() {
                walk_seen += 1;
                if walk_seen > MAX_HYGIENE_ENTRIES {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    continue;
                }
                if meta.is_dir() {
                    let name_lower = entry.file_name().to_string_lossy().to_lowercase();
                    if !is_excluded_dir_name(&name_lower) {
                        stack.push(p);
                    }
                    continue;
                }

                let ext_lower = p
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let target_opt = if ext_lower == "lnk" {
                    fs::read(&p)
                        .ok()
                        .and_then(|bytes| parse_lnk_target_bytes(&bytes, p.parent()))
                } else if ext_lower == "url" {
                    fs::read_to_string(&p)
                        .ok()
                        .and_then(|txt| parse_url_local_target(&txt))
                } else {
                    None
                };

                let Some(target) = target_opt else {
                    continue;
                };
                // Fixed local drives ONLY (skip UNC network shares, removable USB, offline media)
                if !is_fixed_local_drive_path(&target) {
                    continue;
                }
                if Path::new(&target).exists() {
                    continue;
                }
                let (_mt, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                let blocked = check_deletable_with_context(&p, &safety_ctx)
                    .err()
                    .map(|r| r.message);
                if blocked.is_some() {
                    continue;
                }

                let sz = meta.len();
                let fname = entry.file_name().to_string_lossy().to_string();
                items.push(CleanerItem {
                    id: format!("HYG-LNK-{}", next_id),
                    cleaner: "hygiene".to_string(),
                    subcategory: "broken_shortcut".to_string(),
                    label: fname,
                    path: p.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used,
                    risk: "safe".to_string(),
                    preselected: true,
                    action_kind: "recycle_file".to_string(),
                    command_preview: None,
                    requires_admin: false,
                    info_only: false,
                    reason: format!("Broken shortcut targeting missing local path '{}'", target),
                    blocked_reason: None,
                    model_name: None,
                    is_dir: false,
                });
                next_id += 1;
            }
        }
    }

    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();
    CleanerScanReport {
        cleaner: "hygiene".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "Excludes .git, node_modules, cloud-sync roots (OneDrive/Dropbox/iCloud), and protected system dirs."
                .to_string(),
            "Shortcut validation checks fixed local drives only (network shares & removable USB skipped)."
                .to_string(),
        ],
    }
}

pub fn scan_hygiene(opts: &CleanerOptions) -> CleanerScanReport {
    scan_hygiene_with_roots(&opts.scan_roots, opts.min_age_days.unwrap_or(0))
}

// ============================================================================
// Issue #63: Zero-Byte & Empty File Detector with Safe Batch Cleanup
// ============================================================================

/// Returns true if a 0-byte filename is an intentional marker/sentinel file.
pub fn is_zero_byte_sentinel(file_name_lower: &str) -> bool {
    if ZERO_BYTE_SENTINEL_NAMES.contains(&file_name_lower) {
        return true;
    }
    if let Some((_, ext)) = file_name_lower.rsplit_once('.') {
        if ZERO_BYTE_SENTINEL_EXTS.contains(&ext) {
            return true;
        }
    }
    false
}

/// Scans `roots` for orphaned/corrupted 0-byte files while excluding sentinel files,
/// cloud placeholders, `.git/`, `node_modules/`, and protected paths (Issue #63).
pub fn scan_zero_byte_files_with_roots(roots: &[PathBuf], min_age_days: u64) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let safety_ctx = SafetyContext::default();
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        scanned_roots.push(root.to_string_lossy().to_string());
        let mut stack = vec![root.clone()];
        let mut seen = 0usize;

        while let Some(cur) = stack.pop() {
            let Ok(rd) = fs::read_dir(&cur) else {
                continue;
            };
            for entry in rd.flatten() {
                seen += 1;
                if seen > MAX_HYGIENE_ENTRIES {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                let attrs = meta.file_attributes();
                if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 || is_cloud_placeholder(attrs) {
                    continue;
                }
                let fname = entry.file_name().to_string_lossy().to_string();
                let fname_lower = fname.to_lowercase();
                if meta.is_dir() {
                    if !is_excluded_dir_name(&fname_lower) {
                        stack.push(p);
                    }
                    continue;
                }

                if meta.len() != 0 {
                    continue;
                }
                if is_zero_byte_sentinel(&fname_lower) {
                    continue;
                }
                let (_mt, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                let blocked = check_deletable_with_context(&p, &safety_ctx)
                    .err()
                    .map(|r| r.message);
                if blocked.is_some() {
                    continue;
                }

                let parent_str = p
                    .parent()
                    .map(|d| d.to_string_lossy().to_string())
                    .unwrap_or_default();
                items.push(CleanerItem {
                    id: format!("ZBYTE-{}", next_id),
                    cleaner: "zero_byte".to_string(),
                    subcategory: "zero_byte_file".to_string(),
                    label: fname,
                    path: p.to_string_lossy().to_string(),
                    size_bytes: 0,
                    size_mb: 0.0,
                    age_days,
                    last_used,
                    risk: "safe".to_string(),
                    preselected: false,
                    action_kind: "recycle_file".to_string(),
                    command_preview: None,
                    requires_admin: false,
                    info_only: false,
                    reason: format!("0-byte empty file in '{}'", parent_str),
                    blocked_reason: None,
                    model_name: None,
                    is_dir: false,
                });
                next_id += 1;
            }
        }
    }

    CleanerScanReport {
        cleaner: "zero_byte".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes: 0,
        total_cleanable_mb: 0.0,
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "Excludes .gitkeep, .keep, __init__.py, .nomedia, .env, lockfiles, cloud placeholders, .git/, and node_modules/."
                .to_string(),
        ],
    }
}

pub fn scan_zero_byte_files(opts: &CleanerOptions) -> CleanerScanReport {
    scan_zero_byte_files_with_roots(&opts.scan_roots, opts.min_age_days.unwrap_or(0))
}
