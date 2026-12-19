#[path = "phase4_pro.rs"]
pub mod phase4_pro;

use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, dir_stats_bounded, metadata_age_and_last_used,
    now_unix_secs, system_time_to_unix_secs, unix_secs_to_rfc3339, CleanerItem, CleanerOptions,
    CleanerScanReport,
};
use crate::safety::{
    is_autocad_backup_filename, is_blender_backup_filename, normalize_path_lower,
    parse_revit_backup_filename, PROTECTED_PRO_EXTS,
};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const DEFAULT_REVIT_KEEP_NEWEST: usize = 3;
pub const DEFAULT_REVIT_JOURNAL_MIN_AGE_DAYS: u64 = 30;
pub const DEFAULT_PRO_BACKUP_MIN_AGE_DAYS: u64 = 0;
pub const DEFAULT_ADOBE_CACHE_MIN_AGE_DAYS: u64 = 14;
const MAX_WALK_ENTRIES: usize = 100_000;

#[derive(Clone, Debug)]
struct RevitBackupEntry {
    path: PathBuf,
    size_bytes: u64,
    mtime_secs: u64,
    age_days: Option<u64>,
    last_used: Option<String>,
    backup_num: u32,
    file_name: String,
}

/// Returns default Autodesk Revit journal directories:
/// `%LOCALAPPDATA%\Autodesk\Revit\*\Journals`.
pub fn default_revit_journal_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let Ok(local) = env::var("LOCALAPPDATA") else {
        return dirs;
    };
    let revit_root = PathBuf::from(local).join("Autodesk").join("Revit");
    let Ok(rd) = fs::read_dir(&revit_root) else {
        return dirs;
    };
    for entry in rd.flatten() {
        let journals = entry.path().join("Journals");
        if journals.is_dir() {
            dirs.push(journals);
        }
    }
    dirs
}

/// Returns default Autodesk Revit `CollaborationCache` and `PacCache` directories (Issue #42):
/// `%LOCALAPPDATA%\Autodesk\Revit\*\CollaborationCache` and `PacCache`.
pub fn default_revit_collab_cache_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let Ok(local) = env::var("LOCALAPPDATA") else {
        return dirs;
    };
    let revit_root = PathBuf::from(local).join("Autodesk").join("Revit");
    let Ok(rd) = fs::read_dir(&revit_root) else {
        return dirs;
    };
    for entry in rd.flatten() {
        for sub in ["CollaborationCache", "PacCache"] {
            let p = entry.path().join(sub);
            if p.is_dir() {
                dirs.push(p);
            }
        }
    }
    dirs
}

/// Checks whether a regular, non-reparse sibling master Revit file (`<model_stem>.<ext>`)
/// exists in the same folder alongside `backup_path` (matching `safety.rs`).
/// Prevents yearly-named master models (e.g. `Tower.2025.rvt`) without a sibling `Tower.rvt`
/// from ever being flagged as Revit backups.
fn has_sibling_revit_master(backup_path: &std::path::Path, model_stem: &str, ext: &str) -> bool {
    let Some(parent) = backup_path.parent() else {
        return false;
    };
    let master = parent.join(format!("{}.{}", model_stem, ext));
    let Ok(meta) = fs::symlink_metadata(&master) else {
        return false;
    };
    !meta.is_dir() && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) == 0
}

/// Checks whether a sibling primary model file with any extension in `primary_exts`
/// exists in the same folder and has a strictly newer mtime than `backup_mtime`.
fn find_newer_sibling_primary(
    backup_path: &std::path::Path,
    backup_mtime: u64,
    primary_exts: &[&str],
) -> Option<String> {
    let stem = backup_path.file_stem()?.to_string_lossy();
    let parent = backup_path.parent()?;
    for ext in primary_exts {
        let candidate = parent.join(format!("{}.{}", stem, ext));
        let Ok(meta) = fs::symlink_metadata(&candidate) else {
            continue;
        };
        if meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            continue;
        }
        if let Some(pm) = meta.modified().ok().and_then(system_time_to_unix_secs) {
            if pm > backup_mtime {
                return candidate
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string());
            }
        }
    }
    None
}

/// Returns ONLY default Adobe Photoshop / Premiere / After Effects media cache directories.
/// Never returns user project folders.
pub fn default_adobe_media_cache_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    for var in ["APPDATA", "LOCALAPPDATA"] {
        let Ok(base_str) = env::var(var) else {
            continue;
        };
        let base = PathBuf::from(base_str);
        for rel in [
            r"Adobe\Common\Media Cache Files",
            r"Adobe\Common\Media Cache",
            r"Adobe\Common\Peak Files",
        ] {
            let p = base.join(rel);
            if p.is_dir() && !dirs.contains(&p) {
                dirs.push(p);
            }
        }

        // After Effects Disk Cache: Adobe\After Effects\*\Disk Cache
        let ae_root = base.join("Adobe").join("After Effects");
        if let Ok(rd) = fs::read_dir(&ae_root) {
            for entry in rd.flatten() {
                let dc = entry.path().join("Disk Cache");
                if dc.is_dir() && !dirs.contains(&dc) {
                    dirs.push(dc);
                }
            }
        }

        // Photoshop Cache: Adobe\Adobe Photoshop *\Cache
        let adobe_root = base.join("Adobe");
        if let Ok(rd) = fs::read_dir(&adobe_root) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if name.starts_with("adobe photoshop") {
                    let cache = entry.path().join("Cache");
                    if cache.is_dir() && !dirs.contains(&cache) {
                        dirs.push(cache);
                    }
                }
            }
        }
    }

    dirs
}

/// Scans `project_roots` for Revit backups (`*.NNNN.rvt` / `*.NNNN.rfa`),
/// AutoCAD backups/locks (`.bak`, `.sv$`, `.dwl`, `.dwl2` when sibling `.dwg` is newer),
/// and Blender backups (`.blend1`..`.blend32`).
/// Masters (`.rvt`, `.rfa`, `.dwg`, `.blend`, `.psd`, etc.) are NEVER listed.
pub fn scan_pro_app_project_roots(
    project_roots: &[PathBuf],
    min_age_days: u64,
    keep_newest_revit: usize,
) -> Vec<CleanerItem> {
    let now_secs = now_unix_secs();
    let mut revit_groups: HashMap<(String, String, String), Vec<RevitBackupEntry>> = HashMap::new();
    let mut items: Vec<CleanerItem> = Vec::new();
    let mut next_id: usize = 1;
    let mut seen_entries: usize = 0;

    for root in project_roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if seen_entries > MAX_WALK_ENTRIES {
                break;
            }
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                seen_entries += 1;
                if seen_entries > MAX_WALK_ENTRIES {
                    break;
                }
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    continue;
                }
                if meta.is_dir() {
                    let dir_lower = entry.file_name().to_string_lossy().to_lowercase();
                    if !matches!(dir_lower.as_str(), ".git" | "node_modules" | "target") {
                        stack.push(path);
                    }
                    continue;
                }

                let fname = entry.file_name().to_string_lossy().to_string();
                let fname_lower = fname.to_lowercase();

                // 1. Revit backups: *.NNNN.rvt / *.NNNN.rfa (ONLY when sibling master <model>.(rvt|rfa) exists)
                if let Some((model_stem, backup_num, ext)) =
                    parse_revit_backup_filename(&fname_lower)
                {
                    if !has_sibling_revit_master(&path, model_stem, ext) {
                        continue;
                    }
                    let parent_norm = path
                        .parent()
                        .map(|p| normalize_path_lower(&p.to_string_lossy()))
                        .unwrap_or_default();
                    let (mtime_opt, age_days, last_used) =
                        metadata_age_and_last_used(&meta, now_secs);
                    let key = (parent_norm, model_stem.to_string(), ext.to_string());
                    revit_groups.entry(key).or_default().push(RevitBackupEntry {
                        path,
                        size_bytes: meta.len(),
                        mtime_secs: mtime_opt.unwrap_or(0),
                        age_days,
                        last_used,
                        backup_num,
                        file_name: fname,
                    });
                    continue;
                }

                // 2. AutoCAD backups/locks: .bak, .sv$, .dwl, .dwl2 ONLY when sibling .dwg exists and is newer
                if is_autocad_backup_filename(&fname_lower) {
                    if let Some(stem) = path.file_stem() {
                        if let Some(parent) = path.parent() {
                            let sibling_dwg =
                                parent.join(format!("{}.dwg", stem.to_string_lossy()));
                            if let Ok(dwg_meta) = fs::symlink_metadata(&sibling_dwg) {
                                if !dwg_meta.is_dir()
                                    && (dwg_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0)
                                        == 0
                                {
                                    let dwg_mtime =
                                        dwg_meta.modified().ok().and_then(system_time_to_unix_secs);
                                    let (bak_mtime, age_days, last_used) =
                                        metadata_age_and_last_used(&meta, now_secs);
                                    // AutoCAD `.dwl` / `.dwl2` lock files become older than `.dwg`
                                    // whenever an open drawing is saved — require >= 1 day age so
                                    // active session locks are never flagged (SYS-12).
                                    let is_lock_file = fname_lower.ends_with(".dwl")
                                        || fname_lower.ends_with(".dwl2");
                                    let effective_min_age = if is_lock_file {
                                        min_age_days.max(1)
                                    } else {
                                        min_age_days
                                    };
                                    if let (Some(dm), Some(bm)) = (dwg_mtime, bak_mtime) {
                                        if dm > bm && age_days.unwrap_or(0) >= effective_min_age {
                                            let sz = meta.len();
                                            items.push(CleanerItem {
                                                id: format!("PRO-CAD-{}", next_id),
                                                cleaner: "pro_apps".to_string(),
                                                subcategory: "autocad_backup".to_string(),
                                                label: fname,
                                                path: path.to_string_lossy().to_string(),
                                                size_bytes: sz,
                                                size_mb: bytes_to_mb(sz),
                                                age_days,
                                                last_used,
                                                risk: "moderate".to_string(),
                                                preselected: false,
                                                action_kind: "recycle_file".to_string(),
                                                command_preview: None,
                                                requires_admin: false,
                                                info_only: false,
                                                reason: format!(
                                                    "AutoCAD backup/lock older than sibling master '{}'",
                                                    sibling_dwg
                                                        .file_name()
                                                        .map(|n| n.to_string_lossy().to_string())
                                                        .unwrap_or_default()
                                                ),
                                                blocked_reason: None,
                                                model_name: None,
                                                is_dir: false,
                                            });
                                            next_id += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }

                // 3. Blender backups: .blend1 .. .blend32 (never .blend master)
                if is_blender_backup_filename(&fname_lower) {
                    let (_mtime, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                    if age_days.unwrap_or(0) >= min_age_days {
                        let sz = meta.len();
                        items.push(CleanerItem {
                            id: format!("PRO-BLD-{}", next_id),
                            cleaner: "pro_apps".to_string(),
                            subcategory: "blender_backup".to_string(),
                            label: fname,
                            path: path.to_string_lossy().to_string(),
                            size_bytes: sz,
                            size_mb: bytes_to_mb(sz),
                            age_days,
                            last_used,
                            risk: "moderate".to_string(),
                            preselected: false,
                            action_kind: "recycle_file".to_string(),
                            command_preview: None,
                            requires_admin: false,
                            info_only: false,
                            reason:
                                "Blender rolling backup (.blend1..blend32); master .blend protected"
                                    .to_string(),
                            blocked_reason: None,
                            model_name: None,
                            is_dir: false,
                        });
                        next_id += 1;
                    }
                    continue;
                }

                // 4. Expanded BIM/CAD backups & caches (Issue #42):
                //    Rhino (.3dmbak -> .3dm), SketchUp (.skb -> .skp),
                //    ArchiCAD (.bpn -> .pln), Navisworks (.nwc -> .nwd/.rvt/.dwg/.ifc).
                //    ONLY flagged when a strictly newer sibling primary model exists.
                let bim_rule: Option<(&str, &str, &[&str], &str)> =
                    if fname_lower.ends_with(".3dmbak") {
                        Some(("PRO-RHN", "rhino_backup", &["3dm"], "Rhino backup"))
                    } else if fname_lower.ends_with(".skb") {
                        Some(("PRO-SKP", "sketchup_backup", &["skp"], "SketchUp backup"))
                    } else if fname_lower.ends_with(".bpn") {
                        Some(("PRO-ARC", "archicad_backup", &["pln"], "ArchiCAD backup"))
                    } else if fname_lower.ends_with(".nwc") {
                        Some((
                            "PRO-NWC",
                            "navisworks_cache",
                            &["nwd", "rvt", "dwg", "ifc"],
                            "Navisworks cache",
                        ))
                    } else {
                        None
                    };

                if let Some((prefix, subcat, primary_exts, desc)) = bim_rule {
                    let (bak_mtime, age_days, last_used) =
                        metadata_age_and_last_used(&meta, now_secs);
                    if let Some(bm) = bak_mtime {
                        if age_days.unwrap_or(0) >= min_age_days {
                            if let Some(primary_name) =
                                find_newer_sibling_primary(&path, bm, primary_exts)
                            {
                                let sz = meta.len();
                                items.push(CleanerItem {
                                    id: format!("{}-{}", prefix, next_id),
                                    cleaner: "pro_apps".to_string(),
                                    subcategory: subcat.to_string(),
                                    label: fname,
                                    path: path.to_string_lossy().to_string(),
                                    size_bytes: sz,
                                    size_mb: bytes_to_mb(sz),
                                    age_days,
                                    last_used,
                                    risk: "moderate".to_string(),
                                    preselected: false,
                                    action_kind: "recycle_file".to_string(),
                                    command_preview: None,
                                    requires_admin: false,
                                    info_only: false,
                                    reason: format!(
                                        "{} older than sibling primary '{}' (primary protected)",
                                        desc, primary_name
                                    ),
                                    blocked_reason: None,
                                    model_name: Some(primary_name),
                                    is_dir: false,
                                });
                                next_id += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    // Apply keep-newest-N rule per Revit model (re-verifying sibling master presence)
    for ((_parent, model_stem, ext), mut entries) in revit_groups {
        if entries
            .first()
            .is_none_or(|e| !has_sibling_revit_master(&e.path, &model_stem, &ext))
        {
            continue;
        }
        // Sort newest first: highest mtime, then highest backup number, then filename
        entries.sort_by(|a, b| {
            b.mtime_secs
                .cmp(&a.mtime_secs)
                .then_with(|| b.backup_num.cmp(&a.backup_num))
                .then_with(|| b.file_name.cmp(&a.file_name))
        });

        for entry in entries.into_iter().skip(keep_newest_revit) {
            if entry.age_days.unwrap_or(0) < min_age_days {
                continue;
            }
            items.push(CleanerItem {
                id: format!("PRO-RVT-{}", next_id),
                cleaner: "pro_apps".to_string(),
                subcategory: "revit_backup".to_string(),
                label: entry.file_name,
                path: entry.path.to_string_lossy().to_string(),
                size_bytes: entry.size_bytes,
                size_mb: bytes_to_mb(entry.size_bytes),
                age_days: entry.age_days,
                last_used: entry.last_used,
                risk: "moderate".to_string(),
                preselected: false,
                action_kind: "recycle_file".to_string(),
                command_preview: None,
                requires_admin: false,
                info_only: false,
                reason: format!(
                    "Older Revit backup for '{}.{}' (newest {} backups kept; master protected)",
                    model_stem, ext, keep_newest_revit
                ),
                blocked_reason: None,
                model_name: Some(format!("{}.{}", model_stem, ext)),
                is_dir: false,
            });
            next_id += 1;
        }
    }

    items
}

/// Scans Revit journal directories for journal files older than `min_age_days` (default 30).
pub fn scan_revit_journals(journal_dirs: &[PathBuf], min_age_days: u64) -> Vec<CleanerItem> {
    let now_secs = now_unix_secs();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for dir in journal_dirs {
        let Ok(rd) = fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            let (_mtime, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
            if age_days.unwrap_or(0) < min_age_days {
                continue;
            }
            let sz = meta.len();
            let fname = entry.file_name().to_string_lossy().to_string();
            items.push(CleanerItem {
                id: format!("PRO-JRN-{}", next_id),
                cleaner: "pro_apps".to_string(),
                subcategory: "revit_journal".to_string(),
                label: fname,
                path: path.to_string_lossy().to_string(),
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
                reason: format!("Revit diagnostic journal older than {} days", min_age_days),
                blocked_reason: None,
                model_name: None,
                is_dir: false,
            });
            next_id += 1;
        }
    }

    items
}

/// Scans default Adobe Photoshop / Premiere / After Effects media cache directories ONLY.
/// Strictly skips any protected pro master extension even if present inside a cache dir.
pub fn scan_adobe_media_caches(cache_dirs: &[PathBuf], min_age_days: u64) -> Vec<CleanerItem> {
    let now_secs = now_unix_secs();
    let mut items = Vec::new();
    let mut next_id = 1usize;
    let mut seen = 0usize;

    for root in cache_dirs {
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
                if seen > MAX_WALK_ENTRIES {
                    break;
                }
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(path);
                    continue;
                }
                // Never list protected creative/engineering master files
                if let Some(ext) = path.extension() {
                    let e = format!(".{}", ext.to_string_lossy().to_lowercase());
                    if PROTECTED_PRO_EXTS.contains(&e.as_str()) {
                        continue;
                    }
                }
                let (_mtime, age_days, last_used) = metadata_age_and_last_used(&meta, now_secs);
                if age_days.unwrap_or(0) < min_age_days {
                    continue;
                }
                let sz = meta.len();
                let fname = entry.file_name().to_string_lossy().to_string();
                items.push(CleanerItem {
                    id: format!("PRO-ADB-{}", next_id),
                    cleaner: "pro_apps".to_string(),
                    subcategory: "adobe_media_cache".to_string(),
                    label: fname,
                    path: path.to_string_lossy().to_string(),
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
                    reason: format!(
                        "Adobe default media cache file older than {} days (project folders untouched)",
                        min_age_days
                    ),
                    blocked_reason: None,
                    model_name: None,
                    is_dir: false,
                });
                next_id += 1;
            }
        }
    }

    items
}

/// Scans Revit `CollaborationCache` / `PacCache` directories (Issue #42),
/// strictly including ONLY items older than `min_age_days` (default/floor 30 days).
pub fn scan_revit_collaboration_caches(
    cache_dirs: &[PathBuf],
    min_age_days: u64,
) -> Vec<CleanerItem> {
    let effective_min_age = min_age_days.max(DEFAULT_REVIT_JOURNAL_MIN_AGE_DAYS);
    let now_secs = now_unix_secs();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for dir in cache_dirs {
        let Ok(rd) = fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            let fname = entry.file_name().to_string_lossy().to_string();
            let (sz, age_days, last_used, is_dir) = if meta.is_dir() {
                let (s, newest_mt, fc) = dir_stats_bounded(&path, MAX_WALK_ENTRIES);
                if s == 0 && fc == 0 {
                    continue;
                }
                let age = newest_mt.map(|m| age_days_from_unix_secs(m, now_secs));
                (s, age, newest_mt.and_then(unix_secs_to_rfc3339), true)
            } else {
                let (_mt, age, lu) = metadata_age_and_last_used(&meta, now_secs);
                (meta.len(), age, lu, false)
            };
            if age_days.unwrap_or(0) < effective_min_age {
                continue;
            }
            items.push(CleanerItem {
                id: format!("PRO-RVTC-{}", next_id),
                cleaner: "pro_apps".to_string(),
                subcategory: "revit_collaboration_cache".to_string(),
                label: fname,
                path: path.to_string_lossy().to_string(),
                size_bytes: sz,
                size_mb: bytes_to_mb(sz),
                age_days,
                last_used,
                risk: "moderate".to_string(),
                preselected: false,
                action_kind: if is_dir {
                    "recycle_dir".to_string()
                } else {
                    "recycle_file".to_string()
                },
                command_preview: None,
                requires_admin: false,
                info_only: false,
                reason: format!(
                    "Revit CollaborationCache/PacCache entry older than {} days",
                    effective_min_age
                ),
                blocked_reason: None,
                model_name: None,
                is_dir,
            });
            next_id += 1;
        }
    }

    items
}

/// Top-level Pro-app junk scan.
pub fn scan_pro_app_junk(opts: &CleanerOptions) -> CleanerScanReport {
    let backup_min_age = opts.min_age_days.unwrap_or(DEFAULT_PRO_BACKUP_MIN_AGE_DAYS);
    let journal_min_age = opts
        .min_age_days
        .unwrap_or(DEFAULT_REVIT_JOURNAL_MIN_AGE_DAYS);
    let adobe_min_age = opts
        .min_age_days
        .unwrap_or(DEFAULT_ADOBE_CACHE_MIN_AGE_DAYS);

    let mut scanned_roots: Vec<String> = Vec::new();
    let mut items: Vec<CleanerItem> = Vec::new();

    if !opts.scan_roots.is_empty() {
        for r in &opts.scan_roots {
            scanned_roots.push(r.to_string_lossy().to_string());
        }
        items.extend(scan_pro_app_project_roots(
            &opts.scan_roots,
            backup_min_age,
            DEFAULT_REVIT_KEEP_NEWEST,
        ));
    } else {
        // Default: scan Revit journals & default Adobe media caches (project roots are opt-in via scan_roots)
        let jdirs = default_revit_journal_dirs();
        for d in &jdirs {
            scanned_roots.push(d.to_string_lossy().to_string());
        }
        items.extend(scan_revit_journals(&jdirs, journal_min_age));

        let adirs = default_adobe_media_cache_dirs();
        for d in &adirs {
            scanned_roots.push(d.to_string_lossy().to_string());
        }
        items.extend(scan_adobe_media_caches(&adirs, adobe_min_age));

        let cdirs = default_revit_collab_cache_dirs();
        for d in &cdirs {
            scanned_roots.push(d.to_string_lossy().to_string());
        }
        items.extend(scan_revit_collaboration_caches(&cdirs, journal_min_age));
    }
    let mut seen_paths: std::collections::HashSet<String> = items
        .iter()
        .map(|i| normalize_path_lower(&i.path))
        .collect();
    for item in phase4_pro::scan_phase4_pro_items(opts) {
        if seen_paths.insert(normalize_path_lower(&item.path)) {
            items.push(item);
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();

    CleanerScanReport {
        cleaner: "pro_apps".to_string(),
        min_age_days: opts.min_age_days.unwrap_or(DEFAULT_REVIT_JOURNAL_MIN_AGE_DAYS),
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "Master files (.rvt, .rfa, .dwg, .3dm, .skp, .pln, .nwd, .blend, .psd, .prproj, .aep, .drp, .c4d, .hip*) remain strictly protected."
                .to_string(),
            format!(
                "Revit backups keep newest {} per model; AutoCAD/Rhino/SketchUp/ArchiCAD/Navisworks backups require a newer sibling primary model.",
                DEFAULT_REVIT_KEEP_NEWEST
            ),
        ],
    }
}
