//! Phase 4 Pro-App, Browser Cache-Only, Messaging Media-Cache, Photo RAW+JPEG, and 3D/CAD cleaners
//! (`#125, #126, #127, #128, #129, #132`). Mounted via `#[path = "phase4_pro.rs"]` in `pro_apps.rs`.

use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, now_unix_secs, system_time_to_unix_secs,
    unix_secs_to_rfc3339, CleanerItem, CleanerOptions, CleanerScanReport,
};
use crate::safety::{
    check_browser_and_messaging_protection, normalize_path_lower, PROTECTED_PRO_EXTS,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT};

const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_LOCK_VIOLATION: i32 = 33;
const MAX_WALK_ENTRIES: usize = 50_000;

const RAW_EXTS: &[&str] = &["cr2", "cr3", "nef", "arw", "dng", "raf", "orf", "rw2"];
const DAW_MASTER_EXTS: &[&str] = &["als", "flp", "rpp", "cpr", "song", "ptx", "logicx"];
const IMAGE_SIDECAR_HOST_EXTS: &[&str] = &[
    "cr2", "cr3", "nef", "arw", "dng", "raf", "orf", "rw2", "jpg", "jpeg", "png", "tif", "tiff",
    "heic", "webp", "psd", "psb",
];

pub const BROWSER_HONEST_PLEDGE: &str = "Cache only — ATLAS never reads or deletes Cookies, passwords, History, Bookmarks, Extensions, or session storage.";
pub const MESSAGING_PROTECTED_NOTE: &str = "Media caches only — Telegram tdata keys, login sessions, and chat databases (msgstore/ChatStorage) are hard-blocked.";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BrowserCacheSummaryItem {
    pub browser: String,
    pub cache_kind: String,
    pub path: String,
    pub size_bytes: u64,
    pub locked_files_skipped: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BrowserSummary {
    pub honest_pledge: String,
    pub items: Vec<BrowserCacheSummaryItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MessagingCacheSummaryItem {
    pub app: String,
    pub cache_kind: String,
    pub path: String,
    pub size_bytes: u64,
    pub risk: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MessagingSummary {
    pub protected_note: String,
    pub items: Vec<MessagingCacheSummaryItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProCacheEntry {
    pub app: String,
    pub kind: String,
    pub path: String,
    pub size_bytes: u64,
    pub risk: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LightroomCacheEntry {
    pub path: String,
    pub size_bytes: u64,
    pub age_days: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RawJpegPairEntry {
    pub raw_master_path: String,
    pub jpeg_sibling_path: String,
    pub jpeg_bytes: u64,
    pub risk: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrphanXmpEntry {
    pub path: String,
    pub size_bytes: u64,
    pub risk: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PhotoRawHelperSummary {
    pub lightroom_caches: Vec<LightroomCacheEntry>,
    pub raw_jpeg_pairs: Vec<RawJpegPairEntry>,
    pub orphan_xmp_sidecars: Vec<OrphanXmpEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CadSlicerEntry {
    pub app: String,
    pub path: String,
    pub size_bytes: u64,
    pub risk: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProCleanersSummary {
    pub browsers: BrowserSummary,
    pub messaging: MessagingSummary,
    pub daw_audio: Vec<ProCacheEntry>,
    pub video_motion: Vec<ProCacheEntry>,
    pub photo_raw_helper: PhotoRawHelperSummary,
    pub cad_3d_slicers: Vec<CadSlicerEntry>,
}

fn is_skipped_attrs(attrs: u32) -> bool {
    (attrs
        & (FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
        != 0
}

fn is_locked_io_err(err: &std::io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
    )
}

fn is_protected_master_file(path: &Path) -> bool {
    path.extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase()))
        .is_some_and(|e| PROTECTED_PRO_EXTS.contains(&e.as_str()))
}

fn is_path_blocked(path: &Path) -> bool {
    let norm = normalize_path_lower(&path.to_string_lossy());
    check_browser_and_messaging_protection(&norm).is_some()
}

/// Bounded read-only directory sizing that skips reparse points/cloud placeholders and counts locked files.
/// Returns `(bytes, newest_mtime, locked_count, incomplete)` where `incomplete` is true if any
/// read/metadata error, skipped entry, missing file mtime, or walk-cap truncation occurred (A10).
fn dir_size_with_locks_ext(dir: &Path, max_entries: usize) -> (u64, Option<u64>, usize, bool) {
    let mut stack = vec![dir.to_path_buf()];
    let mut bytes = 0u64;
    let mut newest_mtime: Option<u64> = None;
    let mut locked = 0usize;
    let mut seen = 0usize;
    let mut incomplete = false;

    while let Some(cur) = stack.pop() {
        let rd = match fs::read_dir(crate::safety::to_win32_path(&cur)) {
            Ok(rd) => rd,
            Err(e) => {
                if is_locked_io_err(&e) {
                    locked += 1;
                }
                incomplete = true;
                continue;
            }
        };
        for entry_res in rd {
            seen += 1;
            if seen > max_entries {
                return (bytes, newest_mtime, locked, true);
            }
            let entry = match entry_res {
                Ok(e) => e,
                Err(e) => {
                    if is_locked_io_err(&e) {
                        locked += 1;
                    }
                    incomplete = true;
                    continue;
                }
            };
            let p = cur.join(entry.file_name());
            let meta = match fs::symlink_metadata(crate::safety::to_win32_path(&p)) {
                Ok(m) => m,
                Err(e) => {
                    if is_locked_io_err(&e) {
                        locked += 1;
                    }
                    incomplete = true;
                    continue;
                }
            };
            if is_skipped_attrs(meta.file_attributes()) {
                incomplete = true;
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
            } else {
                if let Some(mt) = meta.modified().ok().and_then(system_time_to_unix_secs) {
                    newest_mtime = Some(newest_mtime.map_or(mt, |prev| prev.max(mt)));
                } else {
                    incomplete = true;
                }
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    let mt = newest_mtime.or_else(|| {
        fs::symlink_metadata(crate::safety::to_win32_path(dir))
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(system_time_to_unix_secs)
    });
    (bytes, mt, locked, incomplete)
}

fn dir_size_with_locks(dir: &Path, max_entries: usize) -> (u64, Option<u64>, usize) {
    let (bytes, mt, locked, _) = dir_size_with_locks_ext(dir, max_entries);
    (bytes, mt, locked)
}

/// When `min_age_days > 0` and a cache directory has mixed ages (or exceeded the walk cap),
/// collects individual files inside `dir` whose own age is `>= min_age_days` (A10).
fn collect_aged_files_in_dir(
    dir: &Path,
    min_age_days: u64,
    now_secs: u64,
    max_entries: usize,
) -> Vec<(PathBuf, u64, Option<u64>)> {
    let mut stack = vec![dir.to_path_buf()];
    let mut out = Vec::new();
    let mut seen = 0usize;
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(crate::safety::to_win32_path(&cur)) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > max_entries {
                return out;
            }
            let p = cur.join(entry.file_name());
            if is_path_blocked(&p) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(crate::safety::to_win32_path(&p)) else {
                continue;
            };
            if is_skipped_attrs(meta.file_attributes()) {
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
            } else {
                let mt = meta.modified().ok().and_then(system_time_to_unix_secs);
                let age = mt
                    .map(|m| age_days_from_unix_secs(m, now_secs))
                    .unwrap_or(0);
                if age >= min_age_days && meta.len() > 0 {
                    out.push((p, meta.len(), mt));
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn push_cleaner_item(
    out: &mut Vec<CleanerItem>,
    id_prefix: &str,
    cleaner: &str,
    subcategory: &str,
    label: String,
    path: PathBuf,
    size_bytes: u64,
    mtime_secs: Option<u64>,
    risk: &str,
    is_dir: bool,
    reason: String,
    now_secs: u64,
) {
    let idx = out.len() + 1;
    let age_days = mtime_secs.map(|m| age_days_from_unix_secs(m, now_secs));
    out.push(CleanerItem {
        id: format!("{id_prefix}-{idx}"),
        cleaner: cleaner.to_string(),
        subcategory: subcategory.to_string(),
        label,
        path: path.to_string_lossy().to_string(),
        size_bytes,
        size_mb: bytes_to_mb(size_bytes),
        age_days,
        last_used: mtime_secs.and_then(unix_secs_to_rfc3339),
        risk: risk.to_string(),
        preselected: false,
        action_kind: if is_dir {
            "recycle_dir".to_string()
        } else {
            "recycle_file".to_string()
        },
        command_preview: None,
        requires_admin: false,
        info_only: false,
        reason,
        blocked_reason: None,
        model_name: None,
        is_dir,
    });
}

// ============================================================================
// `#125` Browser Cache-Only Discovery
// ============================================================================

fn collect_chromium_cache_dirs(
    browser: &str,
    user_data_root: &Path,
    out: &mut Vec<BrowserCacheSummaryItem>,
) {
    let Ok(rd) = fs::read_dir(user_data_root) else {
        return;
    };
    for entry in rd.flatten() {
        let profile = entry.path();
        let Ok(meta) = fs::symlink_metadata(&profile) else {
            continue;
        };
        if !meta.is_dir() || is_skipped_attrs(meta.file_attributes()) {
            continue;
        }
        for (kind, rel) in [
            ("http_cache", PathBuf::from("Cache").join("Cache_Data")),
            ("code_cache", PathBuf::from("Code Cache")),
            ("gpu_cache", PathBuf::from("GPUCache")),
        ] {
            let target = profile.join(rel);
            if !target.is_dir() || is_path_blocked(&target) {
                continue;
            }
            let Ok(tmeta) = fs::symlink_metadata(&target) else {
                continue;
            };
            if is_skipped_attrs(tmeta.file_attributes()) {
                continue;
            }
            let (sz, _, locked) = dir_size_with_locks(&target, MAX_WALK_ENTRIES);
            if sz > 0 || locked > 0 {
                out.push(BrowserCacheSummaryItem {
                    browser: browser.to_string(),
                    cache_kind: kind.to_string(),
                    path: target.to_string_lossy().to_string(),
                    size_bytes: sz,
                    locked_files_skipped: locked,
                });
            }
        }
    }
}

fn collect_mozilla_cache_dirs(
    browser: &str,
    profiles_root: &Path,
    out: &mut Vec<BrowserCacheSummaryItem>,
) {
    let Ok(rd) = fs::read_dir(profiles_root) else {
        return;
    };
    for entry in rd.flatten() {
        let profile = entry.path();
        let Ok(meta) = fs::symlink_metadata(&profile) else {
            continue;
        };
        if !meta.is_dir() || is_skipped_attrs(meta.file_attributes()) {
            continue;
        }
        let target = profile.join("cache2").join("entries");
        if !target.is_dir() || is_path_blocked(&target) {
            continue;
        }
        let Ok(tmeta) = fs::symlink_metadata(&target) else {
            continue;
        };
        if is_skipped_attrs(tmeta.file_attributes()) {
            continue;
        }
        let (sz, _, locked) = dir_size_with_locks(&target, MAX_WALK_ENTRIES);
        if sz > 0 || locked > 0 {
            out.push(BrowserCacheSummaryItem {
                browser: browser.to_string(),
                cache_kind: "cache2_entries".to_string(),
                path: target.to_string_lossy().to_string(),
                size_bytes: sz,
                locked_files_skipped: locked,
            });
        }
    }
}

pub fn discover_browser_caches_under(local_appdata: &Path) -> Vec<BrowserCacheSummaryItem> {
    let mut items = Vec::new();
    for (browser, rel) in [
        ("Chrome", r"Google\Chrome\User Data"),
        ("Edge", r"Microsoft\Edge\User Data"),
        ("Brave", r"BraveSoftware\Brave-Browser\User Data"),
        ("Arc", r"Arc\User Data"),
        (
            "Arc",
            r"Packages\TheBrowserCompany.Arc_ttt1ap7aakyb4\LocalCache\Local\Arc\User Data",
        ),
    ] {
        let root = local_appdata.join(rel);
        if root.is_dir() {
            collect_chromium_cache_dirs(browser, &root, &mut items);
        }
    }
    for (browser, rel) in [
        ("Firefox", r"Mozilla\Firefox\Profiles"),
        ("Zen", r"zen\Profiles"),
    ] {
        let root = local_appdata.join(rel);
        if root.is_dir() {
            collect_mozilla_cache_dirs(browser, &root, &mut items);
        }
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
    items
}

pub fn scan_browser_caches(opts: &CleanerOptions) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let mut scanned_roots = Vec::new();
    let mut discovered = Vec::new();

    if !opts.scan_roots.is_empty() {
        for r in &opts.scan_roots {
            scanned_roots.push(r.to_string_lossy().to_string());
            discovered.extend(discover_browser_caches_under(r));
        }
    } else if let Ok(local) = env::var("LOCALAPPDATA") {
        let p = PathBuf::from(local);
        scanned_roots.push(p.to_string_lossy().to_string());
        discovered.extend(discover_browser_caches_under(&p));
    }

    let min_age_days = opts.min_age_days.unwrap_or(0);
    let mut items = Vec::new();
    for entry in discovered {
        let p = PathBuf::from(&entry.path);
        let (_, mtime, _, truncated) = dir_size_with_locks_ext(&p, MAX_WALK_ENTRIES);
        let dir_age = mtime.map(|m| age_days_from_unix_secs(m, now_secs));
        let reason = format!(
            "{} {} cache only (cookies/passwords/history/extensions never touched)",
            entry.browser, entry.cache_kind
        );
        if min_age_days == 0 || (!truncated && dir_age.is_some_and(|a| a >= min_age_days)) {
            push_cleaner_item(
                &mut items,
                "BRW",
                "browsers",
                &entry.cache_kind,
                format!("{} ({})", entry.browser, entry.cache_kind),
                p,
                entry.size_bytes,
                mtime,
                "safe",
                true,
                reason,
                now_secs,
            );
        } else {
            // Directory contains newer files or exceeded walk cap: emit only individual files
            // that satisfy `min_age_days` (A10).
            for (fp, fsz, fmt) in
                collect_aged_files_in_dir(&p, min_age_days, now_secs, MAX_WALK_ENTRIES)
            {
                let fname = fp
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "cache-file".to_string());
                push_cleaner_item(
                    &mut items,
                    "BRW",
                    "browsers",
                    &entry.cache_kind,
                    format!("{} ({}) — {}", entry.browser, entry.cache_kind, fname),
                    fp,
                    fsz,
                    fmt,
                    "safe",
                    false,
                    format!("{} (older than {} days)", reason, min_age_days),
                    now_secs,
                );
            }
        }
    }
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();
    CleanerScanReport {
        cleaner: "browsers".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![BROWSER_HONEST_PLEDGE.to_string()],
    }
}

// ============================================================================
// `#129` Messaging Media Cache Discovery
// ============================================================================

pub fn discover_messaging_caches_under(
    roaming: Option<&Path>,
    local: Option<&Path>,
) -> Vec<MessagingCacheSummaryItem> {
    let mut items = Vec::new();
    let mut push_dir = |app: &str, kind: &str, p: PathBuf| {
        if !p.is_dir() || is_path_blocked(&p) {
            return;
        }
        let Ok(meta) = fs::symlink_metadata(&p) else {
            return;
        };
        if is_skipped_attrs(meta.file_attributes()) {
            return;
        }
        let (sz, _, _) = dir_size_with_locks(&p, MAX_WALK_ENTRIES);
        if sz > 0 {
            items.push(MessagingCacheSummaryItem {
                app: app.to_string(),
                cache_kind: kind.to_string(),
                path: p.to_string_lossy().to_string(),
                size_bytes: sz,
                risk: "moderate".to_string(),
            });
        }
    };

    if let Some(r) = roaming {
        for (app, kind, rel) in [
            (
                "Telegram",
                "media_cache",
                r"Telegram Desktop\tdata\user_data\media_cache",
            ),
            (
                "Telegram",
                "cache",
                r"Telegram Desktop\tdata\user_data\cache",
            ),
            ("Discord", "http_cache", r"discord\Cache\Cache_Data"),
            ("Discord", "code_cache", r"discord\Code Cache"),
            ("Teams", "cache", r"Microsoft\Teams\Cache"),
            ("Teams", "media_stack", r"Microsoft\Teams\media-stack"),
        ] {
            push_dir(app, kind, r.join(rel));
        }
    }
    if let Some(l) = local {
        // Windows Store / UWP WhatsApp LocalCache
        let pkgs = l.join("Packages");
        if let Ok(rd) = fs::read_dir(&pkgs) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.contains("whatsappdesktop") {
                    push_dir("WhatsApp", "local_cache", entry.path().join("LocalCache"));
                } else if name.starts_with("msteams_") {
                    push_dir(
                        "Teams",
                        "cache",
                        entry
                            .path()
                            .join("LocalCache")
                            .join("Microsoft")
                            .join("MSTeams")
                            .join("EBWebView")
                            .join("Default")
                            .join("Cache"),
                    );
                }
            }
        }
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
    items
}

pub fn scan_messaging_caches(opts: &CleanerOptions) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let mut scanned_roots = Vec::new();
    let mut discovered = Vec::new();

    if !opts.scan_roots.is_empty() {
        for r in &opts.scan_roots {
            scanned_roots.push(r.to_string_lossy().to_string());
            discovered.extend(discover_messaging_caches_under(Some(r), Some(r)));
        }
    } else {
        let roaming = env::var("APPDATA").ok().map(PathBuf::from);
        let local = env::var("LOCALAPPDATA").ok().map(PathBuf::from);
        if let Some(ref r) = roaming {
            scanned_roots.push(r.to_string_lossy().to_string());
        }
        if let Some(ref l) = local {
            scanned_roots.push(l.to_string_lossy().to_string());
        }
        discovered.extend(discover_messaging_caches_under(
            roaming.as_deref(),
            local.as_deref(),
        ));
    }

    let min_age_days = opts.min_age_days.unwrap_or(0);
    let mut items = Vec::new();
    for entry in discovered {
        let p = PathBuf::from(&entry.path);
        let (_, mtime, _, truncated) = dir_size_with_locks_ext(&p, MAX_WALK_ENTRIES);
        let dir_age = mtime.map(|m| age_days_from_unix_secs(m, now_secs));
        let reason = format!(
            "{} {} (session keys and chat databases hard-blocked)",
            entry.app, entry.cache_kind
        );
        if min_age_days == 0 || (!truncated && dir_age.is_some_and(|a| a >= min_age_days)) {
            push_cleaner_item(
                &mut items,
                "MSG",
                "messaging",
                &entry.cache_kind,
                format!("{} ({})", entry.app, entry.cache_kind),
                p,
                entry.size_bytes,
                mtime,
                "moderate",
                true,
                reason,
                now_secs,
            );
        } else {
            for (fp, fsz, fmt) in
                collect_aged_files_in_dir(&p, min_age_days, now_secs, MAX_WALK_ENTRIES)
            {
                let fname = fp
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "cache-file".to_string());
                push_cleaner_item(
                    &mut items,
                    "MSG",
                    "messaging",
                    &entry.cache_kind,
                    format!("{} ({}) — {}", entry.app, entry.cache_kind, fname),
                    fp,
                    fsz,
                    fmt,
                    "moderate",
                    false,
                    format!("{} (older than {} days)", reason, min_age_days),
                    now_secs,
                );
            }
        }
    }
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();
    CleanerScanReport {
        cleaner: "messaging".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![MESSAGING_PROTECTED_NOTE.to_string()],
    }
}

// ============================================================================
// `#126` DAW Audio, `#127` Video/Motion, `#128` Photo RAW+JPEG, `#132` 3D/CAD
// ============================================================================

fn has_newer_sibling_ext(path: &Path, backup_mtime: u64, exts: &[&str]) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let Some(stem_os) = path.file_stem() else {
        return false;
    };
    let stem = stem_os.to_string_lossy().to_ascii_lowercase();
    let Ok(rd) = fs::read_dir(parent) else {
        return false;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p == path {
            continue;
        }
        let ext = p
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if !exts.contains(&ext.as_str()) {
            continue;
        }
        let cand_stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if stem == cand_stem
            || stem.starts_with(&format!("{cand_stem}_"))
            || stem.starts_with(&format!("{cand_stem}-"))
        {
            if let Ok(m) = fs::symlink_metadata(&p) {
                if !m.is_dir() && !is_skipped_attrs(m.file_attributes()) {
                    if let Some(mt) = m.modified().ok().and_then(system_time_to_unix_secs) {
                        if mt > backup_mtime {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

pub fn scan_daw_audio_in_roots(roots: &[PathBuf], min_age_days: u64) -> Vec<ProCacheEntry> {
    let now_secs = now_unix_secs();
    let mut out = Vec::new();
    let mut seen = 0usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if seen > MAX_WALK_ENTRIES {
                break;
            }
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                seen += 1;
                if seen > MAX_WALK_ENTRIES {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if is_skipped_attrs(meta.file_attributes()) {
                    continue;
                }
                let name_low = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if meta.is_dir() {
                    // Never walk into recorded audio stems / Samples folders
                    if matches!(
                        name_low.as_str(),
                        "samples"
                            | "audio"
                            | "audio files"
                            | "recordings"
                            | ".git"
                            | "node_modules"
                    ) {
                        continue;
                    }
                    if matches!(
                        name_low.as_str(),
                        "freeze" | "bounce cache" | "mixdown cache"
                    ) {
                        let (sz, mt, _) = dir_size_with_locks(&p, 5_000);
                        let age = mt
                            .map(|m| age_days_from_unix_secs(m, now_secs))
                            .unwrap_or(0);
                        if sz > 0 && age >= min_age_days {
                            out.push(ProCacheEntry {
                                app: "DAW".to_string(),
                                kind: "freeze_bounce_cache".to_string(),
                                path: p.to_string_lossy().to_string(),
                                size_bytes: sz,
                                risk: "moderate".to_string(),
                            });
                        }
                        continue;
                    }
                    stack.push(p);
                    continue;
                }
                if is_protected_master_file(&p) {
                    continue;
                }
                let mt = meta.modified().ok().and_then(system_time_to_unix_secs);
                let age = mt
                    .map(|m| age_days_from_unix_secs(m, now_secs))
                    .unwrap_or(0);
                if age < min_age_days {
                    continue;
                }
                if name_low.ends_with(".reapeaks") {
                    out.push(ProCacheEntry {
                        app: "REAPER".to_string(),
                        kind: "peak_cache".to_string(),
                        path: p.to_string_lossy().to_string(),
                        size_bytes: meta.len(),
                        risk: "safe".to_string(),
                    });
                } else if (name_low.ends_with(".bak") || name_low.contains("backup"))
                    && mt.is_some_and(|m| has_newer_sibling_ext(&p, m, DAW_MASTER_EXTS))
                {
                    out.push(ProCacheEntry {
                        app: "DAW".to_string(),
                        kind: "auto_backup".to_string(),
                        path: p.to_string_lossy().to_string(),
                        size_bytes: meta.len(),
                        risk: "moderate".to_string(),
                    });
                }
            }
        }
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    out
}

pub fn scan_video_motion_in_roots(
    local: Option<&Path>,
    roaming: Option<&Path>,
    min_age_days: u64,
) -> Vec<ProCacheEntry> {
    let now_secs = now_unix_secs();
    let mut out = Vec::new();
    let check_dir =
        |out: &mut Vec<ProCacheEntry>, app: &str, kind: &str, p: PathBuf, risk: &str| {
            if !p.is_dir() {
                return;
            }
            let Ok(meta) = fs::symlink_metadata(&p) else {
                return;
            };
            if is_skipped_attrs(meta.file_attributes()) {
                return;
            }
            let (sz, mt, _) = dir_size_with_locks(&p, MAX_WALK_ENTRIES);
            let age = mt
                .map(|m| age_days_from_unix_secs(m, now_secs))
                .unwrap_or(0);
            if sz > 0 && age >= min_age_days {
                out.push(ProCacheEntry {
                    app: app.to_string(),
                    kind: kind.to_string(),
                    path: p.to_string_lossy().to_string(),
                    size_bytes: sz,
                    risk: risk.to_string(),
                });
            }
        };

    for base in [local, roaming].into_iter().flatten() {
        check_dir(
            &mut out,
            "Premiere Pro",
            "media_cache_files",
            base.join(r"Adobe\Common\Media Cache Files"),
            "safe",
        );
        check_dir(
            &mut out,
            "Premiere Pro",
            "media_cache",
            base.join(r"Adobe\Common\Media Cache"),
            "safe",
        );
        check_dir(
            &mut out,
            "Premiere Pro",
            "peak_files",
            base.join(r"Adobe\Common\Peak Files"),
            "safe",
        );
        let ae_root = base.join(r"Adobe\After Effects");
        if let Ok(rd) = fs::read_dir(&ae_root) {
            for e in rd.flatten() {
                check_dir(
                    &mut out,
                    "After Effects",
                    "disk_cache",
                    e.path().join("Disk Cache"),
                    "safe",
                );
            }
        }
        check_dir(
            &mut out,
            "CapCut",
            "cache",
            base.join(r"CapCut\User Data\Cache"),
            "safe",
        );
        check_dir(
            &mut out,
            "Clipchamp",
            "cache",
            base.join(r"Packages\Clipchamp.Clipchamp_yxz26nhyzhsrt\LocalCache"),
            "moderate",
        );
        // Stale OBS remux temp files
        let obs_root = base.join("obs-studio");
        if let Ok(rd) = fs::read_dir(&obs_root) {
            for e in rd.flatten() {
                let p = e.path();
                let low = e.file_name().to_string_lossy().to_ascii_lowercase();
                if (low.ends_with(".remux.tmp") || low.ends_with(".flv.tmp"))
                    && !is_protected_master_file(&p)
                {
                    if let Ok(m) = fs::symlink_metadata(&p) {
                        if !m.is_dir() && !is_skipped_attrs(m.file_attributes()) {
                            let age = m
                                .modified()
                                .ok()
                                .and_then(system_time_to_unix_secs)
                                .map(|mt| age_days_from_unix_secs(mt, now_secs))
                                .unwrap_or(0);
                            if age >= min_age_days {
                                out.push(ProCacheEntry {
                                    app: "OBS".to_string(),
                                    kind: "stale_remux_temp".to_string(),
                                    path: p.to_string_lossy().to_string(),
                                    size_bytes: m.len(),
                                    risk: "moderate".to_string(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    out
}

pub fn scan_photo_raw_helper_in_roots(
    roots: &[PathBuf],
    min_age_days: u64,
) -> PhotoRawHelperSummary {
    let now_secs = now_unix_secs();
    let mut lightroom_caches = Vec::new();
    let mut raw_jpeg_pairs = Vec::new();
    let mut orphan_xmp_sidecars = Vec::new();
    let mut seen = 0usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if seen > MAX_WALK_ENTRIES {
                break;
            }
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            let mut raw_stems: std::collections::HashMap<String, PathBuf> =
                std::collections::HashMap::new();
            let mut jpg_files: Vec<(String, PathBuf, u64)> = Vec::new();
            let mut xmp_files: Vec<(String, PathBuf, u64)> = Vec::new();
            let mut host_stems: HashSet<String> = HashSet::new();

            for entry in rd.flatten() {
                seen += 1;
                if seen > MAX_WALK_ENTRIES {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if is_skipped_attrs(meta.file_attributes()) {
                    continue;
                }
                let name_low = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if meta.is_dir() {
                    if name_low.ends_with(".lrdata") {
                        let (sz, mt, _) = dir_size_with_locks(&p, MAX_WALK_ENTRIES);
                        let age = mt
                            .map(|m| age_days_from_unix_secs(m, now_secs))
                            .unwrap_or(0);
                        if sz > 0 && age >= min_age_days {
                            lightroom_caches.push(LightroomCacheEntry {
                                path: p.to_string_lossy().to_string(),
                                size_bytes: sz,
                                age_days: age,
                            });
                        }
                        continue;
                    }
                    if !matches!(name_low.as_str(), ".git" | "node_modules") {
                        stack.push(p);
                    }
                    continue;
                }
                let ext = p
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let stem = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if IMAGE_SIDECAR_HOST_EXTS.contains(&ext.as_str()) {
                    host_stems.insert(stem.clone());
                }
                if RAW_EXTS.contains(&ext.as_str()) {
                    raw_stems.insert(stem, p);
                } else if matches!(ext.as_str(), "jpg" | "jpeg") {
                    jpg_files.push((stem, p, meta.len()));
                } else if ext == "xmp" {
                    xmp_files.push((stem, p, meta.len()));
                }
            }

            for (stem, jpg_path, jpeg_bytes) in jpg_files {
                if let Some(raw_path) = raw_stems.get(&stem) {
                    raw_jpeg_pairs.push(RawJpegPairEntry {
                        raw_master_path: raw_path.to_string_lossy().to_string(),
                        jpeg_sibling_path: jpg_path.to_string_lossy().to_string(),
                        jpeg_bytes,
                        risk: "advanced".to_string(),
                    });
                }
            }
            for (stem, xmp_path, sz) in xmp_files {
                if !host_stems.contains(&stem) {
                    orphan_xmp_sidecars.push(OrphanXmpEntry {
                        path: xmp_path.to_string_lossy().to_string(),
                        size_bytes: sz,
                        risk: "advanced".to_string(),
                    });
                }
            }
        }
    }
    lightroom_caches.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    raw_jpeg_pairs.sort_by_key(|e| std::cmp::Reverse(e.jpeg_bytes));
    orphan_xmp_sidecars.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    PhotoRawHelperSummary {
        lightroom_caches,
        raw_jpeg_pairs,
        orphan_xmp_sidecars,
    }
}

pub fn scan_cad_slicer_caches_in_roots(
    roaming: Option<&Path>,
    local: Option<&Path>,
) -> Vec<CadSlicerEntry> {
    let mut out = Vec::new();
    let mut push_dir = |app: &str, p: PathBuf, risk: &str| {
        if !p.is_dir() {
            return;
        }
        let Ok(meta) = fs::symlink_metadata(&p) else {
            return;
        };
        if is_skipped_attrs(meta.file_attributes()) {
            return;
        }
        let (sz, _, _) = dir_size_with_locks(&p, MAX_WALK_ENTRIES);
        if sz > 0 {
            out.push(CadSlicerEntry {
                app: app.to_string(),
                path: p.to_string_lossy().to_string(),
                size_bytes: sz,
                risk: risk.to_string(),
            });
        }
    };

    for base in [roaming, local].into_iter().flatten() {
        for (app, rel) in [
            ("Bambu Studio", r"BambuStudio\cache"),
            ("Bambu Studio", r"BambuStudio\log"),
            ("OrcaSlicer", r"OrcaSlicer\cache"),
            ("OrcaSlicer", r"OrcaSlicer\log"),
            ("PrusaSlicer", r"PrusaSlicer\cache"),
            ("PrusaSlicer", r"PrusaSlicer\log"),
            ("Cura", r"cura\cache"),
            ("Cura", r"cura\log"),
            ("SolidWorks", r"SolidWorks\Temp"),
            ("Fusion 360", r"Autodesk\Autodesk Fusion 360\Cache"),
        ] {
            push_dir(app, base.join(rel), "safe");
        }
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.size_bytes));
    out
}

pub fn default_daw_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let Ok(home) = env::var("USERPROFILE") else {
        return roots;
    };
    let h = PathBuf::from(home);
    for (parent, sub) in [
        ("Documents", "Ableton"),
        ("Documents", "Image-Line"),
        ("Documents", "REAPER Media"),
        ("Documents", "Studio One"),
        ("Documents", "Pro Tools"),
        ("Music", "Ableton"),
        ("Music", "FL Studio"),
        ("Music", "REAPER"),
    ] {
        let p = h.join(parent).join(sub);
        if p.is_dir() && !roots.contains(&p) {
            roots.push(p);
        }
    }
    roots
}

pub fn build_pro_cleaners_summary(min_age_days: u64) -> ProCleanersSummary {
    let local = env::var("LOCALAPPDATA").ok().map(PathBuf::from);
    let roaming = env::var("APPDATA").ok().map(PathBuf::from);
    let pics = env::var("USERPROFILE")
        .ok()
        .map(|h| PathBuf::from(h).join("Pictures"));

    let browser_items = local
        .as_deref()
        .map(discover_browser_caches_under)
        .unwrap_or_default();
    let msg_items = discover_messaging_caches_under(roaming.as_deref(), local.as_deref());
    let daw_audio = scan_daw_audio_in_roots(&default_daw_roots(), min_age_days);
    let video_motion =
        scan_video_motion_in_roots(local.as_deref(), roaming.as_deref(), min_age_days);
    let cad_3d_slicers = scan_cad_slicer_caches_in_roots(roaming.as_deref(), local.as_deref());
    let photo_raw_helper = pics
        .as_deref()
        .filter(|p| p.is_dir())
        .map(|p| scan_photo_raw_helper_in_roots(&[p.to_path_buf()], min_age_days))
        .unwrap_or(PhotoRawHelperSummary {
            lightroom_caches: Vec::new(),
            raw_jpeg_pairs: Vec::new(),
            orphan_xmp_sidecars: Vec::new(),
        });

    ProCleanersSummary {
        browsers: BrowserSummary {
            honest_pledge: BROWSER_HONEST_PLEDGE.to_string(),
            items: browser_items,
        },
        messaging: MessagingSummary {
            protected_note: MESSAGING_PROTECTED_NOTE.to_string(),
            items: msg_items,
        },
        daw_audio,
        video_motion,
        photo_raw_helper,
        cad_3d_slicers,
    }
}

/// Emits Phase 4 pro-app cache/helper `CleanerItem`s for `pro_apps::scan_pro_app_junk`.
pub fn scan_phase4_pro_items(opts: &CleanerOptions) -> Vec<CleanerItem> {
    let now_secs = now_unix_secs();
    let min_age = opts.min_age_days.unwrap_or(0);
    let mut items = Vec::new();

    if !opts.scan_roots.is_empty() {
        for e in scan_daw_audio_in_roots(&opts.scan_roots, min_age) {
            push_cleaner_item(
                &mut items,
                "PRO-DAW",
                "pro_apps",
                &e.kind,
                format!("{} ({})", e.app, e.kind),
                PathBuf::from(e.path),
                e.size_bytes,
                None,
                &e.risk,
                e.kind == "freeze_bounce_cache",
                format!("DAW {} (stems & masters protected)", e.kind),
                now_secs,
            );
        }
        let photo = scan_photo_raw_helper_in_roots(&opts.scan_roots, min_age);
        for lr in photo.lightroom_caches {
            push_cleaner_item(
                &mut items,
                "PRO-LR",
                "pro_apps",
                "lightroom_cache",
                "Lightroom preview cache".to_string(),
                PathBuf::from(lr.path),
                lr.size_bytes,
                None,
                "moderate",
                true,
                "Lightroom *.lrdata cache (.lrcat catalog protected)".to_string(),
                now_secs,
            );
        }
        for pair in photo.raw_jpeg_pairs {
            push_cleaner_item(
                &mut items,
                "PRO-JPG",
                "pro_apps",
                "raw_jpeg_pair",
                "JPEG sibling with RAW master".to_string(),
                PathBuf::from(pair.jpeg_sibling_path),
                pair.jpeg_bytes,
                None,
                "advanced",
                false,
                format!("Sibling of protected RAW master '{}'", pair.raw_master_path),
                now_secs,
            );
        }
        for xmp in photo.orphan_xmp_sidecars {
            push_cleaner_item(
                &mut items,
                "PRO-XMP",
                "pro_apps",
                "orphan_xmp",
                "Orphan XMP sidecar".to_string(),
                PathBuf::from(xmp.path),
                xmp.size_bytes,
                None,
                "advanced",
                false,
                "XMP sidecar with no sibling photo/RAW file".to_string(),
                now_secs,
            );
        }
        for r in &opts.scan_roots {
            for e in scan_cad_slicer_caches_in_roots(Some(r), Some(r)) {
                push_cleaner_item(
                    &mut items,
                    "PRO-CADS",
                    "pro_apps",
                    "cad_slicer_cache",
                    format!("{} cache/log", e.app),
                    PathBuf::from(e.path),
                    e.size_bytes,
                    None,
                    &e.risk,
                    true,
                    format!("{} cache/log folder (CAD/3D masters protected)", e.app),
                    now_secs,
                );
            }
        }
    } else {
        let local = env::var("LOCALAPPDATA").ok().map(PathBuf::from);
        let roaming = env::var("APPDATA").ok().map(PathBuf::from);
        for e in scan_daw_audio_in_roots(&default_daw_roots(), min_age) {
            push_cleaner_item(
                &mut items,
                "PRO-DAW",
                "pro_apps",
                &e.kind,
                format!("{} ({})", e.app, e.kind),
                PathBuf::from(e.path),
                e.size_bytes,
                None,
                &e.risk,
                e.kind == "freeze_bounce_cache",
                format!("DAW {} (stems & masters protected)", e.kind),
                now_secs,
            );
        }
        if let Some(pics) = env::var("USERPROFILE")
            .ok()
            .map(|h| PathBuf::from(h).join("Pictures"))
            .filter(|p| p.is_dir())
        {
            let photo = scan_photo_raw_helper_in_roots(&[pics], min_age);
            for lr in photo.lightroom_caches {
                push_cleaner_item(
                    &mut items,
                    "PRO-LR",
                    "pro_apps",
                    "lightroom_cache",
                    "Lightroom preview cache".to_string(),
                    PathBuf::from(lr.path),
                    lr.size_bytes,
                    None,
                    "moderate",
                    true,
                    "Lightroom *.lrdata cache (.lrcat catalog protected)".to_string(),
                    now_secs,
                );
            }
            for pair in photo.raw_jpeg_pairs {
                push_cleaner_item(
                    &mut items,
                    "PRO-JPG",
                    "pro_apps",
                    "raw_jpeg_pair",
                    "JPEG sibling with RAW master".to_string(),
                    PathBuf::from(pair.jpeg_sibling_path),
                    pair.jpeg_bytes,
                    None,
                    "advanced",
                    false,
                    format!("Sibling of protected RAW master '{}'", pair.raw_master_path),
                    now_secs,
                );
            }
            for xmp in photo.orphan_xmp_sidecars {
                push_cleaner_item(
                    &mut items,
                    "PRO-XMP",
                    "pro_apps",
                    "orphan_xmp",
                    "Orphan XMP sidecar".to_string(),
                    PathBuf::from(xmp.path),
                    xmp.size_bytes,
                    None,
                    "advanced",
                    false,
                    "XMP sidecar with no sibling photo/RAW file".to_string(),
                    now_secs,
                );
            }
        }
        for e in scan_video_motion_in_roots(local.as_deref(), roaming.as_deref(), min_age) {
            push_cleaner_item(
                &mut items,
                "PRO-VID",
                "pro_apps",
                &e.kind,
                format!("{} ({})", e.app, e.kind),
                PathBuf::from(e.path),
                e.size_bytes,
                None,
                &e.risk,
                e.kind != "stale_remux_temp",
                format!("{} {} cache", e.app, e.kind),
                now_secs,
            );
        }
        for e in scan_cad_slicer_caches_in_roots(roaming.as_deref(), local.as_deref()) {
            push_cleaner_item(
                &mut items,
                "PRO-CADS",
                "pro_apps",
                "cad_slicer_cache",
                format!("{} cache/log", e.app),
                PathBuf::from(e.path),
                e.size_bytes,
                None,
                &e.risk,
                true,
                format!("{} cache/log folder (CAD/3D masters protected)", e.app),
                now_secs,
            );
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{check_deletable_with_context, SafetyContext};

    fn make_temp(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("atlas_p4pro_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn browser_and_messaging_scanners_match_only_caches_and_protect_credentials() {
        let root = make_temp("brw_msg");
        let chrome_def = root.join(r"Google\Chrome\User Data\Default");
        fs::create_dir_all(chrome_def.join(r"Cache\Cache_Data")).unwrap();
        fs::write(chrome_def.join(r"Cache\Cache_Data\f_0001"), vec![1u8; 64]).unwrap();
        fs::write(chrome_def.join("Cookies"), b"secret").unwrap();
        fs::write(chrome_def.join("Login Data"), b"secret").unwrap();

        let ff_prof = root.join(r"Mozilla\Firefox\Profiles\p1.default");
        fs::create_dir_all(ff_prof.join(r"cache2\entries")).unwrap();
        fs::write(ff_prof.join(r"cache2\entries\abc"), vec![2u8; 32]).unwrap();
        fs::write(ff_prof.join("places.sqlite"), b"db").unwrap();

        let brw = discover_browser_caches_under(&root);
        assert_eq!(brw.len(), 2);
        assert!(brw
            .iter()
            .all(|b| b.cache_kind == "http_cache" || b.cache_kind == "cache2_entries"));

        let tg = root.join(r"Telegram Desktop\tdata");
        fs::create_dir_all(tg.join(r"user_data\media_cache")).unwrap();
        fs::write(tg.join(r"user_data\media_cache\v1.bin"), vec![3u8; 48]).unwrap();
        fs::write(tg.join("key_datas"), b"tgkey").unwrap();

        let msg = discover_messaging_caches_under(Some(&root), None);
        assert_eq!(msg.len(), 1);
        assert_eq!(msg[0].app, "Telegram");
        assert_eq!(msg[0].cache_kind, "media_cache");

        let ctx = SafetyContext::for_data_dir(Some(&root.join("data")));
        assert!(check_deletable_with_context(&chrome_def.join("Cookies"), &ctx).is_err());
        assert!(check_deletable_with_context(&ff_prof.join("places.sqlite"), &ctx).is_err());
        assert!(check_deletable_with_context(&tg.join("key_datas"), &ctx).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn creative_daw_video_photo_and_cad_slicer_discovery() {
        let root = make_temp("creative");
        // DAW
        let daw = root.join("track");
        fs::create_dir_all(daw.join("Samples")).unwrap();
        fs::write(daw.join("Samples").join("kick.wav"), b"stem").unwrap();
        fs::write(daw.join("song.reapeaks"), b"peaks").unwrap();
        fs::write(daw.join("song.als"), b"ableton master").unwrap();
        let daw_items = scan_daw_audio_in_roots(std::slice::from_ref(&daw), 0);
        assert!(daw_items.iter().any(|e| e.kind == "peak_cache"));
        assert!(!daw_items
            .iter()
            .any(|e| e.path.ends_with("kick.wav") || e.path.ends_with("song.als")));

        // Video
        let ae = root.join(r"Adobe\After Effects\24.0\Disk Cache");
        fs::create_dir_all(&ae).unwrap();
        fs::write(ae.join("frame.bin"), vec![9u8; 20]).unwrap();
        let vid = scan_video_motion_in_roots(Some(&root), None, 0);
        assert_eq!(vid.len(), 1);
        assert_eq!(vid[0].app, "After Effects");

        // Photo RAW+JPEG + Lightroom + orphan XMP
        let photo_dir = root.join("shoot");
        fs::create_dir_all(photo_dir.join("Catalog Previews.lrdata")).unwrap();
        fs::write(
            photo_dir.join("Catalog Previews.lrdata").join("p.dat"),
            vec![7u8; 30],
        )
        .unwrap();
        fs::write(photo_dir.join("Catalog.lrcat"), b"catalog").unwrap();
        fs::write(photo_dir.join("IMG_001.CR3"), b"raw").unwrap();
        fs::write(photo_dir.join("IMG_001.JPG"), vec![4u8; 16]).unwrap();
        fs::write(photo_dir.join("ORPHAN.xmp"), b"<xmp/>").unwrap();
        let photo = scan_photo_raw_helper_in_roots(&[photo_dir], 0);
        assert_eq!(photo.lightroom_caches.len(), 1);
        assert_eq!(photo.raw_jpeg_pairs.len(), 1);
        assert_eq!(photo.raw_jpeg_pairs[0].risk, "advanced");
        assert_eq!(photo.orphan_xmp_sidecars.len(), 1);
        assert_eq!(photo.orphan_xmp_sidecars[0].risk, "advanced");

        // 3D/CAD Slicers
        fs::create_dir_all(root.join(r"BambuStudio\cache")).unwrap();
        fs::write(root.join(r"BambuStudio\cache\plate.bin"), vec![5u8; 12]).unwrap();
        let cad = scan_cad_slicer_caches_in_roots(Some(&root), None);
        assert_eq!(cad.len(), 1);
        assert_eq!(cad[0].app, "Bambu Studio");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn browser_cache_enforces_min_age_days_a10() {
        let root = std::env::temp_dir().join(format!(
            "atlas_a10_browser_age_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let cache_dir = root.join(r"Google\Chrome\User Data\Default\Cache\Cache_Data");
        fs::create_dir_all(&cache_dir).unwrap();
        fs::write(cache_dir.join("fresh.bin"), vec![1u8; 4096]).unwrap();

        let rep_all = scan_browser_caches(&CleanerOptions {
            min_age_days: Some(0),
            scan_roots: vec![root.clone()],
        });
        assert_eq!(rep_all.items.len(), 1);

        let rep_30d = scan_browser_caches(&CleanerOptions {
            min_age_days: Some(30),
            scan_roots: vec![root.clone()],
        });
        assert!(
            rep_30d.items.is_empty(),
            "fresh cache files must not be returned when min_age_days=30"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
