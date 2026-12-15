use crate::cleaners::{
    bytes_to_mb, metadata_age_and_last_used, now_unix_secs, system_time_to_unix_secs, CleanerItem,
    CleanerOptions, CleanerScanReport,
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
                    stack.push(path);
                    continue;
                }

                let fname = entry.file_name().to_string_lossy().to_string();
                let fname_lower = fname.to_lowercase();

                // 1. Revit backups: *.NNNN.rvt / *.NNNN.rfa
                if let Some((model_stem, backup_num, ext)) =
                    parse_revit_backup_filename(&fname_lower)
                {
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
                                    if let (Some(dm), Some(bm)) = (dwg_mtime, bak_mtime) {
                                        if dm > bm && age_days.unwrap_or(0) >= min_age_days {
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
                }
            }
        }
    }

    // Apply keep-newest-N rule per Revit model
    for ((_parent, model_stem, ext), mut entries) in revit_groups {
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
            "Master files (.rvt, .rfa, .dwg, .blend, .psd, .prproj, .aep) remain strictly protected."
                .to_string(),
            format!(
                "Revit backups keep newest {} per model; AutoCAD backups require a newer sibling .dwg.",
                DEFAULT_REVIT_KEEP_NEWEST
            ),
        ],
    }
}
