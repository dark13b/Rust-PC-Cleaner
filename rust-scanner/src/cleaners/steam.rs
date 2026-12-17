//! Steam orphaned shadercache, Workshop leftovers & `_CommonRedist` cleaner — Issue #48.
//!
//! Parses `libraryfolders.vdf` and `appmanifest_*.acf` across all configured Steam libraries
//! to build the authoritative set of currently installed AppIDs. Only flags `shadercache/<appid>`
//! and `workshop/content/<appid>` folders whose AppID is NOT installed, plus `_CommonRedist`
//! installer remnants. Unconditionally protects installed games and `userdata/`.

use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, dir_stats_bounded, now_unix_secs, unix_secs_to_rfc3339,
    CleanerItem, CleanerOptions, CleanerScanReport,
};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const MAX_STEAM_WALK_ENTRIES: usize = 50_000;

fn unescape_vdf(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Extracts quoted key-value pairs on a single VDF/ACF line: `"key"   "value"`.
fn parse_vdf_kv_line(line: &str) -> Option<(String, String)> {
    let mut parts = Vec::with_capacity(2);
    let mut in_quotes = false;
    let mut escaped = false;
    let mut cur = String::new();

    for ch in line.chars() {
        if escaped {
            cur.push('\\');
            cur.push(ch);
            escaped = false;
            continue;
        }
        if in_quotes && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            if in_quotes {
                parts.push(unescape_vdf(&cur));
                cur.clear();
                in_quotes = false;
                if parts.len() == 2 {
                    break;
                }
            } else {
                in_quotes = true;
            }
        } else if in_quotes {
            cur.push(ch);
        } else if ch == '/' && parts.is_empty() {
            // Comment line `// ...`
            break;
        }
    }

    if parts.len() == 2 {
        Some((parts.remove(0), parts.remove(0)))
    } else {
        None
    }
}

/// Parses Steam `libraryfolders.vdf` (both modern `"path"` nested format and legacy `"1" "D:\\Steam"`).
pub fn parse_library_folders_vdf(content: &str) -> Vec<PathBuf> {
    let mut libs = Vec::new();
    let mut seen_lower = HashSet::new();

    for line in content.lines() {
        let Some((k, v)) = parse_vdf_kv_line(line) else {
            continue;
        };
        let is_modern_path = k.eq_ignore_ascii_case("path");
        let is_legacy_entry = !k.is_empty()
            && k.bytes().all(|b| b.is_ascii_digit())
            && (v.contains('\\') || v.contains('/'));
        if is_modern_path || is_legacy_entry {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                let norm = trimmed.to_lowercase();
                if seen_lower.insert(norm) {
                    libs.push(PathBuf::from(trimmed));
                }
            }
        }
    }

    libs
}

/// Parses a Steam `appmanifest_<appid>.acf` file and returns its installed AppID.
pub fn parse_app_manifest_acf(content: &str) -> Option<String> {
    for line in content.lines() {
        if let Some((k, v)) = parse_vdf_kv_line(line) {
            if k.eq_ignore_ascii_case("appid")
                && !v.is_empty()
                && v.bytes().all(|b| b.is_ascii_digit())
            {
                return Some(v);
            }
        }
    }
    None
}

/// Collects all installed AppIDs across all given Steam library roots by reading `steamapps/appmanifest_*.acf`.
pub fn collect_installed_steam_appids(library_roots: &[PathBuf]) -> HashSet<String> {
    let mut installed = HashSet::new();
    for lib in library_roots {
        let steamapps = if lib
            .file_name()
            .map(|n| n.to_string_lossy().eq_ignore_ascii_case("steamapps"))
            .unwrap_or(false)
        {
            lib.clone()
        } else {
            lib.join("steamapps")
        };
        let Ok(rd) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_lowercase();
            if fname.starts_with("appmanifest_") && fname.ends_with(".acf") {
                if let Ok(content) = fs::read_to_string(entry.path()) {
                    if let Some(id) = parse_app_manifest_acf(&content) {
                        installed.insert(id);
                        continue;
                    }
                }
                // Fallback: extract AppID from filename `appmanifest_<digits>.acf`
                if let Some(stem) = fname
                    .strip_prefix("appmanifest_")
                    .and_then(|s| s.strip_suffix(".acf"))
                {
                    if !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_digit()) {
                        installed.insert(stem.to_string());
                    }
                }
            }
        }
    }
    installed
}

/// Resolves Steam library roots starting from a primary Steam installation directory.
pub fn discover_steam_libraries(steam_root: &Path) -> Vec<PathBuf> {
    let mut libs = Vec::new();
    let mut seen = HashSet::new();

    let mut push_unique = |p: PathBuf| {
        let norm = p.to_string_lossy().to_lowercase();
        if seen.insert(norm) && p.is_dir() {
            libs.push(p);
        }
    };

    push_unique(steam_root.to_path_buf());

    for rel in [
        r"steamapps\libraryfolders.vdf",
        r"config\libraryfolders.vdf",
    ] {
        let vdf = steam_root.join(rel);
        if let Ok(content) = fs::read_to_string(&vdf) {
            for lib in parse_library_folders_vdf(&content) {
                push_unique(lib);
            }
        }
    }

    libs
}

pub fn default_steam_root() -> Option<PathBuf> {
    let candidates = [
        env::var("ProgramFiles(x86)")
            .ok()
            .map(|p| PathBuf::from(p).join("Steam")),
        env::var("ProgramFiles")
            .ok()
            .map(|p| PathBuf::from(p).join("Steam")),
        Some(PathBuf::from(r"C:\Program Files (x86)\Steam")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|p| p.join("steamapps").is_dir())
}

/// Scans Steam libraries for orphaned `shadercache/<appid>`, orphaned `workshop/content/<appid>`,
/// and `_CommonRedist` installer remnants. Unconditionally protects installed games & `userdata/`.
pub fn scan_steam_libraries(library_roots: &[PathBuf], min_age_days: u64) -> CleanerScanReport {
    let now_secs = now_unix_secs();
    let installed_appids = collect_installed_steam_appids(library_roots);
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for lib in library_roots {
        let steamapps = if lib
            .file_name()
            .map(|n| n.to_string_lossy().eq_ignore_ascii_case("steamapps"))
            .unwrap_or(false)
        {
            lib.clone()
        } else {
            lib.join("steamapps")
        };
        if !steamapps.is_dir() {
            continue;
        }
        scanned_roots.push(steamapps.to_string_lossy().to_string());

        // 1 & 2. Orphaned shadercache/<appid> and workshop/content/<appid>
        for (rel_sub, subcat, prefix, desc) in [
            (
                "shadercache",
                "steam_orphaned_shadercache",
                "STM-SHD",
                "Orphaned Steam shader cache for uninstalled AppID",
            ),
            (
                r"workshop\content",
                "steam_orphaned_workshop",
                "STM-WKS",
                "Orphaned Steam Workshop content for uninstalled AppID",
            ),
        ] {
            let base = steamapps.join(rel_sub);
            let Ok(rd) = fs::read_dir(&base) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
                {
                    continue;
                }
                let appid = entry.file_name().to_string_lossy().to_string();
                if appid.is_empty() || !appid.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                // Strictly skip installed AppIDs!
                if installed_appids.contains(&appid) {
                    continue;
                }
                let (sz, newest_mt, fc) = dir_stats_bounded(&p, MAX_STEAM_WALK_ENTRIES);
                if sz == 0 && fc == 0 {
                    continue;
                }
                let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                items.push(CleanerItem {
                    id: format!("{}-{}", prefix, next_id),
                    cleaner: "steam".to_string(),
                    subcategory: subcat.to_string(),
                    label: format!("AppID {} ({})", appid, rel_sub),
                    path: p.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                    risk: "safe".to_string(),
                    preselected: true,
                    action_kind: "recycle_dir".to_string(),
                    command_preview: None,
                    requires_admin: false,
                    info_only: false,
                    reason: format!("{} {} (not in appmanifest_*.acf)", desc, appid),
                    blocked_reason: None,
                    model_name: None,
                    is_dir: true,
                });
                next_id += 1;
            }
        }

        // 3. _CommonRedist installer leftovers inside steamapps/common/<game>/_CommonRedist
        let common = steamapps.join("common");
        if let Ok(rd) = fs::read_dir(&common) {
            for entry in rd.flatten() {
                let game_dir = entry.path();
                if !game_dir.is_dir() {
                    continue;
                }
                let redist = game_dir.join("_CommonRedist");
                if !redist.is_dir() {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(&redist) else {
                    continue;
                };
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    continue;
                }
                let (sz, newest_mt, fc) = dir_stats_bounded(&redist, MAX_STEAM_WALK_ENTRIES);
                if sz == 0 && fc == 0 {
                    continue;
                }
                let age_days = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                let game_name = entry.file_name().to_string_lossy().to_string();
                items.push(CleanerItem {
                    id: format!("STM-RED-{}", next_id),
                    cleaner: "steam".to_string(),
                    subcategory: "steam_common_redist".to_string(),
                    label: format!("{} / _CommonRedist", game_name),
                    path: redist.to_string_lossy().to_string(),
                    size_bytes: sz,
                    size_mb: bytes_to_mb(sz),
                    age_days,
                    last_used: newest_mt.and_then(unix_secs_to_rfc3339),
                    risk: "safe".to_string(),
                    preselected: true,
                    action_kind: "recycle_dir".to_string(),
                    command_preview: None,
                    requires_admin: false,
                    info_only: false,
                    reason: "One-time DirectX/VC++ redistributable installer leftover (game binaries untouched)"
                        .to_string(),
                    blocked_reason: None,
                    model_name: None,
                    is_dir: true,
                });
                next_id += 1;
            }
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();

    CleanerScanReport {
        cleaner: "steam".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            format!(
                "Detected {} installed Steam AppID(s); installed games and userdata/ (saves & screenshots) are unconditionally protected.",
                installed_appids.len()
            ),
        ],
    }
}

pub fn scan_steam_cleaners(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age = opts.min_age_days.unwrap_or(0);
    let libs = if !opts.scan_roots.is_empty() {
        let mut all = Vec::new();
        for r in &opts.scan_roots {
            all.extend(discover_steam_libraries(r));
        }
        all
    } else if let Some(root) = default_steam_root() {
        discover_steam_libraries(&root)
    } else {
        Vec::new()
    };
    scan_steam_libraries(&libs, min_age)
}
