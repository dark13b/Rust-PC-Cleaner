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
const MAX_HYGIENE_DEPTH: usize = 32;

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
    Some(crate::platform::decode_ansi_cp_acp(&rest[..end]))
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
            let mut base = String::new();
            let mut suffix = String::new();
            // Per MS-SHLLINK, Unicode offsets at 0x1C / 0x20 are valid only when
            // li_header_size >= 0x24 AND the offset itself is non-zero (>= li_header_size) (SYS-09).
            if li_header_size >= 0x24 {
                let base_off = read_u32_le(data, li_start + 0x1C)? as usize;
                let suffix_off = read_u32_le(data, li_start + 0x20)? as usize;
                if base_off >= li_header_size {
                    base =
                        read_cstr_utf16(data, li_start.checked_add(base_off)?).unwrap_or_default();
                }
                if suffix_off >= li_header_size {
                    suffix = read_cstr_utf16(data, li_start.checked_add(suffix_off)?)
                        .unwrap_or_default();
                }
            }
            if base.is_empty() {
                let base_off = read_u32_le(data, li_start + 0x10)? as usize;
                let suffix_off = read_u32_le(data, li_start + 0x18)? as usize;
                if base_off >= 0x1C {
                    base =
                        read_cstr_ansi(data, li_start.checked_add(base_off)?).unwrap_or_default();
                }
                if suffix_off >= 0x1C {
                    suffix =
                        read_cstr_ansi(data, li_start.checked_add(suffix_off)?).unwrap_or_default();
                }
            }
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
                Some(crate::platform::decode_ansi_cp_acp(slice))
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

fn percent_decode_url_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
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
                    let decoded = percent_decode_url_path(rest).replace('/', "\\");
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

/// Iterative bottom-up empty-directory collector with bounded depth & entry budget (SYS-09).
fn collect_empty_dirs_iterative(root: &Path) -> Vec<PathBuf> {
    struct Node {
        path: PathBuf,
        parent_idx: Option<usize>,
        all_children_empty: bool,
    }

    let mut nodes: Vec<Node> = vec![Node {
        path: root.to_path_buf(),
        parent_idx: None,
        all_children_empty: true,
    }];
    let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
    let mut seen = 0usize;

    while let Some((node_idx, depth)) = stack.pop() {
        if depth >= MAX_HYGIENE_DEPTH || seen > MAX_HYGIENE_ENTRIES {
            nodes[node_idx].all_children_empty = false;
            continue;
        }
        let dir_path = nodes[node_idx].path.clone();
        let Ok(rd) = fs::read_dir(&dir_path) else {
            nodes[node_idx].all_children_empty = false;
            continue;
        };

        for entry in rd.flatten() {
            seen += 1;
            if seen > MAX_HYGIENE_ENTRIES {
                nodes[node_idx].all_children_empty = false;
                break;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                nodes[node_idx].all_children_empty = false;
                continue;
            };
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                nodes[node_idx].all_children_empty = false;
                continue;
            }
            if meta.is_dir() {
                let name_lower = entry.file_name().to_string_lossy().to_lowercase();
                if is_excluded_dir_name(&name_lower) {
                    nodes[node_idx].all_children_empty = false;
                    continue;
                }
                let child_idx = nodes.len();
                nodes.push(Node {
                    path: p,
                    parent_idx: Some(node_idx),
                    all_children_empty: true,
                });
                stack.push((child_idx, depth + 1));
            } else {
                nodes[node_idx].all_children_empty = false;
            }
        }
    }

    // Propagate non-empty status bottom-up (children always have higher indices than parents)
    for idx in (1..nodes.len()).rev() {
        if !nodes[idx].all_children_empty {
            if let Some(p_idx) = nodes[idx].parent_idx {
                nodes[p_idx].all_children_empty = false;
            }
        }
    }

    nodes
        .into_iter()
        .skip(1)
        .filter(|n| n.all_children_empty)
        .map(|n| n.path)
        .collect()
}

/// Scans `roots` for empty folders and broken local `.lnk`/`.url` shortcuts (Issue #51).
pub fn scan_hygiene_with_roots(roots: &[PathBuf], min_age_days: u64) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let safety_ctx = SafetyContext::for_data_dir(None);
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        scanned_roots.push(root.to_string_lossy().to_string());

        // 1. Empty folders (bottom-up; keep top-most empty ancestor only to avoid redundant nested items)
        let empty_dirs = collect_empty_dirs_iterative(root);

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
                preselected: false,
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
                    preselected: false,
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
    let safety_ctx = SafetyContext::for_data_dir(None);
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

// ============================================================================
// #131: Superseded versioned installer grouper (Downloads)
// ============================================================================

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SupersededInstallerItem {
    pub path: String,
    pub version: String,
    pub size_bytes: u64,
    pub modified: String,
    pub recommended_keep: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SupersededInstallerGroup {
    pub stem: String,
    pub installed_version: Option<String>,
    pub items: Vec<SupersededInstallerItem>,
}

/// Splits an installer filename into `(normalized_stem, version_str)` if it contains a numeric version.
pub fn split_installer_version(filename: &str) -> Option<(String, String)> {
    let lower = filename.to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".msi"))
        .or_else(|| lower.strip_suffix(".msix"))?;
    let bytes = stem.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            && (i == 0 || matches!(bytes[i - 1], b'-' | b'_' | b' ' | b'.' | b'v'))
        {
            let mut end = i;
            let mut dots = 0usize;
            while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
                if bytes[end] == b'.' {
                    dots += 1;
                }
                end += 1;
            }
            if dots >= 1 {
                let ver = stem[i..end].trim_end_matches('.');
                let mut raw_stem = stem[..i].trim_end_matches(['-', '_', ' ', '.', 'v']);
                if raw_stem.is_empty() {
                    raw_stem = stem;
                }
                return Some((raw_stem.to_string(), ver.to_string()));
            }
            i = end;
        } else {
            i += 1;
        }
    }
    None
}

fn parse_ver_tuple(v: &str) -> Vec<u64> {
    v.split('.').filter_map(|p| p.parse::<u64>().ok()).collect()
}

pub fn group_superseded_installers_in_dirs(dirs: &[PathBuf]) -> Vec<SupersededInstallerGroup> {
    let mut groups: std::collections::HashMap<String, Vec<SupersededInstallerItem>> =
        std::collections::HashMap::new();
    let now_secs = now_unix_secs();

    for dir in dirs {
        let Ok(rd) = fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if !meta.is_file() || is_cloud_placeholder(meta.file_attributes()) {
                continue;
            }
            let fname = entry.file_name().to_string_lossy().to_string();
            let Some((stem, version)) = split_installer_version(&fname) else {
                continue;
            };
            let (_mt, _age, modified) = metadata_age_and_last_used(&meta, now_secs);
            groups
                .entry(stem)
                .or_default()
                .push(SupersededInstallerItem {
                    path: p.to_string_lossy().to_string(),
                    version,
                    size_bytes: meta.len(),
                    modified: modified.unwrap_or_default(),
                    recommended_keep: false,
                });
        }
    }

    let mut out: Vec<SupersededInstallerGroup> = groups
        .into_iter()
        .filter(|(_, items)| items.len() >= 2)
        .map(|(stem, mut items)| {
            items.sort_by_key(|a| std::cmp::Reverse(parse_ver_tuple(&a.version)));
            items[0].recommended_keep = true;
            SupersededInstallerGroup {
                stem,
                installed_version: None,
                items,
            }
        })
        .collect();
    out.sort_by(|a, b| a.stem.cmp(&b.stem));
    out
}

pub fn scan_superseded_installers() -> Vec<SupersededInstallerGroup> {
    let mut dirs = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("Downloads"));
    }
    group_superseded_installers_in_dirs(&dirs)
}

#[cfg(test)]
mod installer_group_tests {
    use super::*;

    #[test]
    fn groups_versioned_installers_and_keeps_newest() {
        let dir = std::env::temp_dir().join(format!("atlas_superseded_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SetupApp-1.2.0.exe"), b"old").unwrap();
        fs::write(dir.join("SetupApp-1.10.0.exe"), b"new").unwrap();
        fs::write(dir.join("SingleTool-2.0.msi"), b"only").unwrap();

        let groups = group_superseded_installers_in_dirs(std::slice::from_ref(&dir));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].stem, "setupapp");
        assert!(groups[0].items[0].path.contains("1.10.0"));
        assert!(groups[0].items[0].recommended_keep);
        assert!(!groups[0].items[1].recommended_keep);
        let _ = fs::remove_dir_all(&dir);
    }
}

// ============================================================================
// Phase 5: Broken/Corrupt Files & Bad Extension Magic-Byte Checker
// ============================================================================

/// Contract-aligned item for broken/corrupt files and bad extensions.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CorruptFileItem {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    /// `"corrupt_header"` | `"extension_mismatch"` | `"truncated"`
    pub issue_kind: String,
    pub claimed_ext: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_ext: Option<String>,
    pub reason: String,
    pub deletable: bool,
}

/// Contract-aligned report returned by `scan_corrupt_and_bad_extensions`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CorruptFilesReport {
    pub scanned_files: usize,
    pub total_bytes: u64,
    pub items: Vec<CorruptFileItem>,
}

const KNOWN_MAGIC_EXTS: &[&str] = &[
    "pdf", "png", "jpg", "jpeg", "gif", "webp", "zip", "mp4", "mp3", "flac", "wav",
];

fn sniff_magic_format(header: &[u8]) -> Option<&'static str> {
    if header.starts_with(b"%PDF-") {
        return Some("pdf");
    }
    if header.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if header.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpeg");
    }
    if header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
        return Some("webp");
    }
    if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WAVE" {
        return Some("wav");
    }
    if header.starts_with(&[b'P', b'K', 0x03, 0x04])
        || header.starts_with(&[b'P', b'K', 0x05, 0x06])
        || header.starts_with(&[b'P', b'K', 0x07, 0x08])
    {
        return Some("zip");
    }
    if header.len() >= 8 && &header[4..8] == b"ftyp" {
        return Some("mp4");
    }
    if header.starts_with(b"fLaC") {
        return Some("flac");
    }
    if header.starts_with(b"ID3")
        || (header.len() >= 2 && header[0] == 0xFF && (header[1] & 0xE0) == 0xE0)
    {
        return Some("mp3");
    }
    None
}

fn canonical_ext_family(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "jpeg",
        "pdf" => "pdf",
        "png" => "png",
        "gif" => "gif",
        "webp" => "webp",
        "zip" => "zip",
        "mp4" => "mp4",
        "mp3" => "mp3",
        "flac" => "flac",
        "wav" => "wav",
        _ => "",
    }
}

fn min_valid_header_bytes(ext_family: &str) -> usize {
    match ext_family {
        "pdf" => 5,
        "png" => 8,
        "jpeg" => 3,
        "gif" => 6,
        "webp" | "wav" => 12,
        "zip" => 4,
        "mp4" => 8,
        "flac" => 4,
        "mp3" => 2,
        _ => 0,
    }
}

/// Checks a single file's magic bytes (<=4 KiB header + <=64 B tail check for PDF/JPEG)
/// against its claimed extension. Skips 0-byte files, reparse points, and cloud placeholders.
pub fn inspect_file_magic_header(path: &Path, safety_ctx: &SafetyContext) -> Option<CorruptFileItem> {
    use std::io::{Read, Seek, SeekFrom};
    let claimed_ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !KNOWN_MAGIC_EXTS.contains(&claimed_ext.as_str()) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    let attrs = meta.file_attributes();
    if !meta.is_file()
        || (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
        || is_cloud_placeholder(attrs)
    {
        return None;
    }
    let size = meta.len();
    if size == 0 {
        return None;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let expected = canonical_ext_family(&claimed_ext);
    let min_len = min_valid_header_bytes(expected);
    let mut f = fs::File::open(path).ok()?;
    let mut buf = [0u8; 4096];
    let n = f.read(&mut buf).ok()?;
    let header = &buf[..n];
    let deletable = check_deletable_with_context(path, safety_ctx).is_ok();

    if (size as usize) < min_len || n < min_len {
        return Some(CorruptFileItem {
            path: path.to_string_lossy().to_string(),
            name,
            size_bytes: size,
            issue_kind: "truncated".to_string(),
            claimed_ext,
            detected_format: None,
            suggested_ext: None,
            reason: format!(
                "File is too short ({size} bytes) to contain a valid {expected} header (min {min_len} bytes)"
            ),
            deletable,
        });
    }

    match sniff_magic_format(header) {
        Some(detected) if detected == expected => {
            // Lightweight trailer sanity check for PDF (%%EOF) and JPEG (0xFF 0xD9) on larger files.
            if size >= 64 && matches!(detected, "pdf" | "jpeg") {
                let tail_len = (size.min(64)) as usize;
                if f.seek(SeekFrom::End(-(tail_len as i64))).is_ok() {
                    let mut tail = vec![0u8; tail_len];
                    if f.read_exact(&mut tail).is_ok() {
                        let missing_eof = match detected {
                            "pdf" => !tail.windows(5).any(|w| w == b"%%EOF"),
                            "jpeg" => !tail.windows(2).any(|w| w == [0xFF, 0xD9]),
                            _ => false,
                        };
                        if missing_eof {
                            return Some(CorruptFileItem {
                                path: path.to_string_lossy().to_string(),
                                name,
                                size_bytes: size,
                                issue_kind: "truncated".to_string(),
                                claimed_ext,
                                detected_format: Some(detected.to_string()),
                                suggested_ext: None,
                                reason: format!(
                                    "Valid {detected} header, but expected end-of-file marker is missing (likely truncated)"
                                ),
                                deletable,
                            });
                        }
                    }
                }
            }
            None
        }
        Some(detected) => Some(CorruptFileItem {
            path: path.to_string_lossy().to_string(),
            name,
            size_bytes: size,
            issue_kind: "extension_mismatch".to_string(),
            claimed_ext: claimed_ext.clone(),
            detected_format: Some(detected.to_string()),
            suggested_ext: Some(detected.to_string()),
            reason: format!(
                "Extension '.{claimed_ext}' does not match detected magic header '{detected}'"
            ),
            deletable,
        }),
        None => Some(CorruptFileItem {
            path: path.to_string_lossy().to_string(),
            name,
            size_bytes: size,
            issue_kind: "corrupt_header".to_string(),
            claimed_ext: claimed_ext.clone(),
            detected_format: None,
            suggested_ext: None,
            reason: format!("Unrecognized or corrupt magic header for '.{claimed_ext}' file"),
            deletable,
        }),
    }
}

/// Contract-aligned scanner for broken/corrupt headers and extension mismatches.
pub fn scan_corrupt_and_bad_extensions(roots: &[PathBuf], min_age_days: u64) -> CorruptFilesReport {
    let now_secs = now_unix_secs();
    let safety_ctx = SafetyContext::for_data_dir(None);
    let mut items = Vec::new();
    let mut scanned_files = 0usize;
    let mut seen = 0usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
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
                if meta.is_dir() {
                    let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if !is_excluded_dir_name(&name_lower) {
                        stack.push(p);
                    }
                    continue;
                }
                scanned_files += 1;
                let (_mt, age_days, _last) = metadata_age_and_last_used(&meta, now_secs);
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                if let Some(finding) = inspect_file_magic_header(&p, &safety_ctx) {
                    items.push(finding);
                }
            }
        }
    }
    let total_bytes = items.iter().map(|i| i.size_bytes).sum();
    CorruptFilesReport {
        scanned_files,
        total_bytes,
        items,
    }
}

#[cfg(test)]
mod magic_header_tests {
    use super::*;

    #[test]
    fn detects_valid_corrupt_truncated_and_mismatched_magic_headers() {
        let dir = std::env::temp_dir().join(format!(
            "atlas_magic_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(dir.join("ok.pdf"), b"%PDF-1.7\nhello\n%%EOF").unwrap();
        fs::write(dir.join("ok.png"), &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0]).unwrap();
        fs::write(dir.join("ok.jpg"), &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16, 0xFF, 0xD9]).unwrap();
        fs::write(dir.join("ok.gif"), b"GIF89a\x01\x00").unwrap();
        fs::write(dir.join("ok.webp"), b"RIFF\x10\x00\x00\x00WEBPxxxx").unwrap();
        fs::write(dir.join("ok.zip"), &[b'P', b'K', 0x03, 0x04, 0, 0]).unwrap();
        fs::write(dir.join("ok.mp4"), b"\x00\x00\x00\x18ftypisom").unwrap();
        fs::write(dir.join("ok.mp3"), b"ID3\x03\x00\x00\x00\x00\x00\x00").unwrap();
        fs::write(dir.join("ok.flac"), b"fLaC\x00\x00\x00\x22").unwrap();
        fs::write(dir.join("ok.wav"), b"RIFF\x24\x00\x00\x00WAVEfmt ").unwrap();

        // Zero-byte files are skipped (handled by zero-byte scanner)
        fs::write(dir.join("empty.png"), b"").unwrap();
        // Bad files
        fs::write(dir.join("trunc.png"), &[0x89, b'P']).unwrap();
        fs::write(dir.join("corrupt.pdf"), b"NOT_A_PDF_AT_ALL").unwrap();
        fs::write(dir.join("disguised.jpg"), &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0]).unwrap();

        let report = scan_corrupt_and_bad_extensions(std::slice::from_ref(&dir), 0);
        assert_eq!(report.scanned_files, 14);
        assert_eq!(report.items.len(), 3, "unexpected findings: {:?}", report.items);
        assert!(report.items.iter().any(|f| f.issue_kind == "truncated" && f.name == "trunc.png"));
        assert!(report.items.iter().any(|f| f.issue_kind == "corrupt_header" && f.name == "corrupt.pdf"));
        assert!(report.items.iter().any(|f| {
            f.issue_kind == "extension_mismatch"
                && f.detected_format.as_deref() == Some("png")
                && f.suggested_ext.as_deref() == Some("png")
                && f.name == "disguised.jpg"
        }));

        let _ = fs::remove_dir_all(&dir);
    }
}
