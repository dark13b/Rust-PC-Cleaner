pub mod ai_models;
pub mod compress;
pub mod packages;
pub mod pro_apps;
pub mod windows;

use crate::action::{generate_plan_id, PlannedItem, StoredPlan, PLAN_TTL};
use crate::safety::{check_deletable_with_context, SafetyContext};
use ::windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Shared scan options for all WS8 cleaners (WS12 #7: age filter everywhere).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CleanerOptions {
    /// Only include items untouched/unmodified for at least `min_age_days` days.
    /// When `None`, each cleaner applies its own sensible default.
    pub min_age_days: Option<u64>,
    /// Optional explicit scan roots (used for targeted scans and temp-dir tests).
    #[serde(default)]
    pub scan_roots: Vec<PathBuf>,
}

/// Unified cleanable or info-only item produced by every WS8 cleaner.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CleanerItem {
    pub id: String,
    pub cleaner: String,
    pub subcategory: String,
    pub label: String,
    pub path: String,
    pub size_bytes: u64,
    pub size_mb: f64,
    pub age_days: Option<u64>,
    pub last_used: Option<String>,
    /// `"safe" | "moderate" | "advanced"` (WS5 risk tiers).
    pub risk: String,
    /// Only `"safe"` non-admin, non-info items may be preselected.
    pub preselected: bool,
    /// `"recycle_file" | "recycle_dir" | "package_cache_cmd" | "dism_cleanup" | "compress_folder" | "info"`
    pub action_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_preview: Option<String>,
    pub requires_admin: bool,
    pub info_only: bool,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    pub is_dir: bool,
}

/// Structured scan report returned by each cleaner category.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CleanerScanReport {
    pub cleaner: String,
    pub min_age_days: u64,
    pub scanned_roots: Vec<String>,
    pub total_cleanable_bytes: u64,
    pub total_cleanable_mb: f64,
    pub item_count: usize,
    pub info_items: Vec<CleanerItem>,
    pub items: Vec<CleanerItem>,
    pub notes: Vec<String>,
}

/// Aggregated scan across all (or a selected) cleaner categories.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AllCleanersReport {
    pub generated_at: String,
    pub total_cleanable_bytes: u64,
    pub total_cleanable_mb: f64,
    pub total_items: usize,
    pub reports: Vec<CleanerScanReport>,
}

pub(crate) fn bytes_to_mb(bytes: u64) -> f64 {
    ((bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0
}

pub(crate) fn system_time_to_unix_secs(st: SystemTime) -> Option<u64> {
    st.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

pub(crate) fn unix_secs_to_rfc3339(secs: u64) -> Option<String> {
    DateTime::<Utc>::from_timestamp(secs as i64, 0).map(|dt| dt.to_rfc3339())
}

pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn age_days_from_unix_secs(mtime_secs: u64, now_secs: u64) -> u64 {
    now_secs.saturating_sub(mtime_secs) / 86_400
}

pub(crate) fn metadata_age_and_last_used(
    meta: &fs::Metadata,
    now_secs: u64,
) -> (Option<u64>, Option<u64>, Option<String>) {
    let mtime = meta.modified().ok().and_then(system_time_to_unix_secs);
    let atime = meta.accessed().ok().and_then(system_time_to_unix_secs);
    let last_secs = match (mtime, atime) {
        (Some(m), Some(a)) => Some(m.max(a)),
        (Some(m), None) => Some(m),
        (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    let age_days = mtime.map(|m| age_days_from_unix_secs(m, now_secs));
    let last_used = last_secs.and_then(unix_secs_to_rfc3339);
    (mtime, age_days, last_used)
}

/// Safely computes total logical bytes and newest file mtime inside a directory without
/// following reparse points, capped at `max_entries`. Falls back to the directory's own
/// mtime only when the directory contains no files.
pub(crate) fn dir_stats_bounded(dir: &Path, max_entries: usize) -> (u64, Option<u64>, usize) {
    let mut stack = vec![dir.to_path_buf()];
    let mut total_bytes: u64 = 0;
    let mut newest_file_mtime: Option<u64> = None;
    let mut file_count: usize = 0;
    let mut seen: usize = 0;

    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > max_entries {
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
                stack.push(p);
            } else {
                if let Some(mt) = meta.modified().ok().and_then(system_time_to_unix_secs) {
                    newest_file_mtime = Some(newest_file_mtime.map_or(mt, |prev| prev.max(mt)));
                }
                file_count += 1;
                total_bytes = total_bytes.saturating_add(meta.len());
            }
        }
        if seen > max_entries {
            break;
        }
    }

    let newest_mtime = newest_file_mtime.or_else(|| {
        fs::symlink_metadata(dir)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(system_time_to_unix_secs)
    });

    (total_bytes, newest_mtime, file_count)
}

/// Runs one or all cleaners depending on `category` (`None` or `"all"` runs all).
pub fn scan_cleaners(category: Option<&str>, opts: &CleanerOptions) -> AllCleanersReport {
    let cat = category.unwrap_or("all").trim().to_lowercase();
    let mut reports = Vec::new();

    match cat.as_str() {
        "pro_apps" | "pro-apps" => {
            reports.push(pro_apps::scan_pro_app_junk(opts));
        }
        "ai_models" | "ai-models" => {
            reports.push(ai_models::scan_ai_models(opts));
        }
        "packages" => {
            reports.push(packages::scan_package_caches(opts));
        }
        "windows" => {
            reports.push(windows::scan_windows_cleaners(opts));
        }
        "compress" => {
            reports.push(compress::scan_cold_folders(opts));
        }
        _ => {
            reports.push(pro_apps::scan_pro_app_junk(opts));
            reports.push(ai_models::scan_ai_models(opts));
            reports.push(packages::scan_package_caches(opts));
            reports.push(windows::scan_windows_cleaners(opts));
            reports.push(compress::scan_cold_folders(opts));
        }
    }

    let total_cleanable_bytes: u64 = reports.iter().map(|r| r.total_cleanable_bytes).sum();
    let total_items: usize = reports.iter().map(|r| r.item_count).sum();

    AllCleanersReport {
        generated_at: Utc::now().to_rfc3339(),
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        total_items,
        reports,
    }
}

/// Converts cleaner scan results into a server-side `StoredPlan` so every destructive
/// or mutating cleaner action goes through the WS2 two-step confirmation flow.
pub fn build_cleaner_plan(
    category: Option<&str>,
    opts: &CleanerOptions,
    data_dir: Option<&Path>,
) -> (StoredPlan, Value) {
    let report = scan_cleaners(category, opts);
    let plan_id = generate_plan_id();
    let safety_ctx = SafetyContext {
        settings_dir: data_dir.map(|d| d.to_path_buf()),
        ..Default::default()
    };

    let mut planned_items: Vec<PlannedItem> = Vec::new();
    let mut excluded_by_rules_count = 0usize;

    for rep in &report.reports {
        for item in &rep.items {
            let (snap_sz, snap_mtime, blocked, excluded_by_rule) = match item.action_kind.as_str() {
                "recycle_file" | "recycle_dir" => {
                    let p = Path::new(&item.path);
                    let meta = fs::symlink_metadata(p).ok();
                    let sz = meta
                        .as_ref()
                        .and_then(|m| if m.is_dir() { None } else { Some(m.len()) });
                    let mtime = meta
                        .as_ref()
                        .and_then(|m| m.modified().ok())
                        .and_then(system_time_to_unix_secs);
                    match check_deletable_with_context(p, &safety_ctx) {
                        Ok(_) => (sz, mtime, item.blocked_reason.clone(), false),
                        Err(reason) => {
                            let is_ex = reason.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (sz, mtime, Some(reason.message), is_ex)
                        }
                    }
                }
                _ => (None, None, item.blocked_reason.clone(), false),
            };

            let target = match item.action_kind.as_str() {
                "package_cache_cmd" => item.subcategory.clone(),
                "dism_cleanup" => "dism_start_component_cleanup".to_string(),
                _ => item.path.clone(),
            };

            planned_items.push(PlannedItem {
                id: item.id.clone(),
                kind: item.action_kind.clone(),
                label: item.label.clone(),
                target,
                size_mb: item.size_mb,
                reason: item.reason.clone(),
                risk: item.risk.clone(),
                category: format!("{}:{}", item.cleaner, item.subcategory),
                excluded_by_rule,
                exists_live: item.action_kind == "dism_cleanup"
                    || item.action_kind == "package_cache_cmd"
                    || Path::new(&item.path).exists(),
                blocked_reason: blocked,
                snapshot_size_bytes: snap_sz,
                snapshot_mtime_secs: snap_mtime,
            });
        }
    }

    let executable_count = planned_items
        .iter()
        .filter(|i| i.kind != "info" && i.blocked_reason.is_none())
        .count();
    let blocked_count = planned_items
        .iter()
        .filter(|i| i.blocked_reason.is_some())
        .count();

    let section_name = format!("cleaners:{}", category.unwrap_or("all"));
    let stored = StoredPlan {
        plan_id: plan_id.clone(),
        section: section_name.clone(),
        prompt: format!(
            "category={} min_age_days={:?}",
            category.unwrap_or("all"),
            opts.min_age_days
        ),
        created_at: Instant::now(),
        items: planned_items.clone(),
    };

    let body = json!({
        "plan_id": plan_id,
        "section": section_name,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "executable_count": executable_count,
        "blocked_protected_count": blocked_count,
        "excluded_by_rules_count": excluded_by_rules_count,
        "total_cleanable_bytes": report.total_cleanable_bytes,
        "total_cleanable_mb": report.total_cleanable_mb,
        "items": planned_items,
        "reports": report.reports,
    });

    (stored, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaners::ai_models::{scan_ai_models_with_roots, AiModelRoots};
    use crate::cleaners::compress::{
        preview_compress, validate_compress_target, verify_ntfs_filesystem_name,
    };
    use crate::cleaners::packages::{
        execute_allowlisted_package_cmd, scan_package_caches_with_specs, PackageCacheSpec,
    };
    use crate::cleaners::pro_apps::{
        scan_adobe_media_caches, scan_pro_app_project_roots, scan_revit_journals,
    };
    use crate::cleaners::windows::{
        scan_windows_cleaners_with_roots, WindowsCleanerRoots, DISM_COMMAND_PREVIEW,
    };
    use crate::safety::check_deletable;
    use std::env;
    use std::fs::{File, FileTimes};
    use std::time::Duration;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "atlas_cleaners_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_with_age_days(path: &Path, data: &[u8], age_days: u64) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let file = File::create(path).unwrap();
        use std::io::Write as _;
        let mut f = file;
        f.write_all(data).unwrap();
        f.flush().unwrap();
        let target_time = SystemTime::now()
            .checked_sub(Duration::from_secs(age_days * 86_400 + 3600))
            .unwrap_or(UNIX_EPOCH);
        let times = FileTimes::new().set_modified(target_time);
        f.set_times(times).unwrap();
    }

    #[test]
    fn revit_backups_keep_newest_3_and_masters_stay_protected() {
        let root = make_temp_dir("revit");
        let master_rvt = root.join("tower.rvt");
        let master_rfa = root.join("door.rfa");
        let bad_3digit = root.join("tower.001.rvt");
        let bad_5digit = root.join("tower.00001.rvt");
        fs::write(&master_rvt, b"master rvt").unwrap();
        fs::write(&master_rfa, b"master rfa").unwrap();
        fs::write(&bad_3digit, b"not backup").unwrap();
        fs::write(&bad_5digit, b"not backup").unwrap();

        // 5 Revit model backups with staggered ages (0005 newest, 0001 oldest)
        for i in 1..=5u64 {
            let p = root.join(format!("tower.{:04}.rvt", i));
            write_with_age_days(&p, b"backup data", 10 - i);
        }
        // 4 Revit family backups (0004 newest, 0001 oldest)
        for i in 1..=4u64 {
            let p = root.join(format!("door.{:04}.rfa", i));
            write_with_age_days(&p, b"family backup", 10 - i);
        }

        // Safety gate: masters and non-4-digit patterns MUST remain strictly blocked
        assert_eq!(
            check_deletable(&master_rvt)
                .expect_err("master .rvt blocked")
                .code,
            "protected_pro_asset"
        );
        assert_eq!(
            check_deletable(&master_rfa)
                .expect_err("master .rfa blocked")
                .code,
            "protected_pro_asset"
        );
        assert_eq!(
            check_deletable(&bad_3digit)
                .expect_err("3-digit .rvt blocked")
                .code,
            "protected_pro_asset"
        );
        assert_eq!(
            check_deletable(&bad_5digit)
                .expect_err("5-digit .rvt blocked")
                .code,
            "protected_pro_asset"
        );

        // Exact *.NNNN.rvt / *.NNNN.rfa backup patterns are exempted in safety.rs
        assert!(
            check_deletable(&root.join("tower.0001.rvt")).is_ok(),
            "Revit backup *.NNNN.rvt must be exempted"
        );
        assert!(
            check_deletable(&root.join("door.0001.rfa")).is_ok(),
            "Revit family backup *.NNNN.rfa must be exempted"
        );

        // Scanner keeps newest 3 per model (so only 0001, 0002 for tower.rvt and 0001 for door.rfa)
        let items = scan_pro_app_project_roots(std::slice::from_ref(&root), 0, 3);
        let names: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
        assert_eq!(names.len(), 3, "Expected 3 older backups, got: {:?}", names);
        assert!(names.contains(&"tower.0001.rvt".to_string()));
        assert!(names.contains(&"tower.0002.rvt".to_string()));
        assert!(names.contains(&"door.0001.rfa".to_string()));
        assert!(!names.contains(&"tower.0003.rvt".to_string()));
        assert!(!names.contains(&"tower.0005.rvt".to_string()));
        assert!(!names.contains(&"tower.rvt".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn autocad_backups_require_newer_sibling_dwg() {
        let root = make_temp_dir("autocad");

        // Case 1: sibling .dwg is NEWER -> .bak, .sv$, .dwl, .dwl2 are cleanable; .dwg is protected
        let dwg_a = root.join("floorplan.dwg");
        write_with_age_days(&dwg_a, b"dwg master", 1);
        for ext in ["bak", "sv$", "dwl", "dwl2"] {
            write_with_age_days(&root.join(format!("floorplan.{}", ext)), b"cad junk", 5);
        }

        // Case 2: sibling .dwg is OLDER than .bak -> NOT cleanable
        write_with_age_days(&root.join("stale.dwg"), b"older dwg", 10);
        write_with_age_days(&root.join("stale.bak"), b"newer bak", 1);

        // Case 3: orphan .bak with no sibling .dwg -> NOT cleanable
        write_with_age_days(&root.join("orphan.bak"), b"orphan", 20);

        assert_eq!(
            check_deletable(&dwg_a)
                .expect_err("master .dwg blocked")
                .code,
            "protected_pro_asset"
        );
        assert!(check_deletable(&root.join("floorplan.bak")).is_ok());

        let items = scan_pro_app_project_roots(std::slice::from_ref(&root), 0, 3);
        let names: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
        assert_eq!(
            names.len(),
            4,
            "Expected 4 AutoCAD backups, got: {:?}",
            names
        );
        for ext in ["bak", "sv$", "dwl", "dwl2"] {
            assert!(names.contains(&format!("floorplan.{}", ext)));
        }
        assert!(!names.contains(&"stale.bak".to_string()));
        assert!(!names.contains(&"orphan.bak".to_string()));
        assert!(!names.contains(&"floorplan.dwg".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn blender_backups_exempt_blend1_to_blend32_and_protect_master() {
        let root = make_temp_dir("blender");
        let master = root.join("scene.blend");
        let b1 = root.join("scene.blend1");
        let b32 = root.join("scene.blend32");
        let b0 = root.join("scene.blend0");
        let b33 = root.join("scene.blend33");
        for p in [&master, &b1, &b32, &b0, &b33] {
            write_with_age_days(p, b"blender data", 5);
        }

        assert_eq!(
            check_deletable(&master)
                .expect_err("master .blend blocked")
                .code,
            "protected_pro_asset"
        );
        assert!(check_deletable(&b1).is_ok());
        assert!(check_deletable(&b32).is_ok());

        let items = scan_pro_app_project_roots(std::slice::from_ref(&root), 0, 3);
        let names: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
        assert_eq!(
            names.len(),
            2,
            "Expected .blend1 and .blend32, got: {:?}",
            names
        );
        assert!(names.contains(&"scene.blend1".to_string()));
        assert!(names.contains(&"scene.blend32".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn age_filter_applies_to_revit_journals_and_adobe_caches() {
        let root = make_temp_dir("age_filter");
        let jdir = root.join("Journals");
        let adir = root.join("MediaCache");
        write_with_age_days(&jdir.join("journal.0001.txt"), b"old journal", 45);
        write_with_age_days(&jdir.join("journal.0002.txt"), b"fresh journal", 5);

        write_with_age_days(&adir.join("old.cfa"), b"old media cache", 30);
        write_with_age_days(&adir.join("fresh.cfa"), b"fresh media cache", 2);
        // Even if a master .psd were inside a cache folder, it must never be listed
        write_with_age_days(&adir.join("master.psd"), b"psd master", 60);

        let j_items = scan_revit_journals(&[jdir], 30);
        assert_eq!(j_items.len(), 1);
        assert_eq!(j_items[0].label, "journal.0001.txt");

        let a_items = scan_adobe_media_caches(&[adir], 14);
        assert_eq!(a_items.len(), 1);
        assert_eq!(a_items[0].label, "old.cfa");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ai_models_are_always_advanced_never_preselected_and_respect_age_filter() {
        let root = make_temp_dir("ai_models");
        let ollama = root.join("ollama_models");
        let hf = root.join("hf_hub");
        let whisper = root.join("whisper");

        write_with_age_days(
            &ollama.join("blobs").join("sha256-oldmodel"),
            b"weights",
            40,
        );
        write_with_age_days(&ollama.join("blobs").join("sha256-newmodel"), b"weights", 2);
        write_with_age_days(
            &hf.join("models--meta-llama--Llama-3-8B")
                .join("model.safetensors"),
            b"weights",
            45,
        );
        write_with_age_days(&whisper.join("large-v3.pt"), b"weights", 60);

        let roots = AiModelRoots {
            ollama_models: Some(ollama),
            huggingface_hub: Some(hf),
            whisper_cache: Some(whisper),
            ..Default::default()
        };

        let report = scan_ai_models_with_roots(&roots, 30);
        assert_eq!(
            report.items.len(),
            3,
            "Fresh 2-day blob must be filtered out by min_age_days=30"
        );
        for item in &report.items {
            assert_eq!(item.risk, "advanced");
            assert!(!item.preselected, "AI models must NEVER be preselected");
            assert!(item.model_name.is_some());
            assert!(item.last_used.is_some());
        }
        assert!(report
            .items
            .iter()
            .any(|i| i.model_name.as_deref() == Some("meta-llama/Llama-3-8B")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn package_caches_fallback_and_command_allowlist() {
        let root = make_temp_dir("pkg_cache");
        let fake_gradle = root.join("gradle_caches");
        write_with_age_days(&fake_gradle.join("artifact.jar"), b"jar bytes", 20);

        let specs = vec![PackageCacheSpec {
            key: "gradle",
            display_name: "Gradle caches",
            candidate_dirs: vec![fake_gradle],
            detect_bin: None,
            command_preview: None,
            risk: "moderate",
        }];

        let rep = scan_package_caches_with_specs(&specs, 14);
        assert_eq!(rep.items.len(), 1);
        assert_eq!(rep.items[0].action_kind, "recycle_dir");
        assert!(!rep.items[0].preselected);

        // Non-allowlisted package command must be rejected
        let err = execute_allowlisted_package_cmd("malicious; del *")
            .expect_err("Non-allowlisted package command must be blocked");
        assert!(err.contains("Blocked"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_cleaners_report_hiberfil_pagefile_info_only_and_dism_preview() {
        let root = make_temp_dir("win_clean");
        let dumps = root.join("CrashDumps");
        write_with_age_days(&dumps.join("old.dmp"), b"crash dump", 15);
        write_with_age_days(&dumps.join("recent.dmp"), b"crash dump", 1);

        let hiber = root.join("hiberfil.sys");
        let page = root.join("pagefile.sys");
        fs::write(&hiber, vec![0u8; 4096]).unwrap();
        fs::write(&page, vec![0u8; 8192]).unwrap();

        let roots = WindowsCleanerRoots {
            crash_dump_dirs: vec![(dumps, false)],
            hiberfil_path: Some(hiber),
            pagefile_path: Some(page),
            include_dism: true,
            ..Default::default()
        };

        let rep = scan_windows_cleaners_with_roots(&roots, 7);
        assert_eq!(rep.info_items.len(), 2);
        for info in &rep.info_items {
            assert!(info.info_only);
            assert_eq!(info.action_kind, "info");
            assert!(!info.preselected);
        }

        let dism = rep
            .items
            .iter()
            .find(|i| i.subcategory == "dism_component_cleanup")
            .expect("DISM item present");
        assert_eq!(dism.command_preview.as_deref(), Some(DISM_COMMAND_PREVIEW));
        assert!(dism.requires_admin);
        assert!(!dism.preselected);

        let dump_items: Vec<_> = rep
            .items
            .iter()
            .filter(|i| i.subcategory == "crash_dumps")
            .collect();
        assert_eq!(dump_items.len(), 1);
        assert_eq!(dump_items[0].label, "old.dmp");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ntfs_compress_refuses_protected_roots_non_ntfs_and_previews_command() {
        // 1. Protected roots must be refused
        for protected in [r"C:\", r"C:\Windows", r"C:\Program Files"] {
            let err = validate_compress_target(Path::new(protected), None).expect_err(&format!(
                "Expected '{}' to be blocked for compression",
                protected
            ));
            assert!(
                matches!(
                    err.code,
                    "protected_drive_root" | "protected_system_path" | "protected_profile_root"
                ),
                "Unexpected code for '{}': {:?}",
                protected,
                err
            );
        }

        // 2. Non-NTFS volumes must be refused
        for bad_fs in [Some("FAT32"), Some("exFAT"), Some("ReFS"), None] {
            let err = verify_ntfs_filesystem_name(bad_fs, r"E:\")
                .expect_err("Non-NTFS volume must be refused");
            assert_eq!(err.code, "non_ntfs_volume");
        }
        assert_eq!(
            verify_ntfs_filesystem_name(Some("NTFS"), r"C:\").unwrap(),
            "NTFS"
        );

        // 3. Valid temp dir on NTFS produces command preview and estimated savings
        let root = make_temp_dir("compress_preview");
        let cold_dir = root.join("node_modules");
        // Write a 32 KiB repetitive JS file (compressible) aged 120 days
        let payload = "export const hello = 'world';\n".repeat(1200);
        write_with_age_days(&cold_dir.join("index.js"), payload.as_bytes(), 120);

        let prev =
            preview_compress(&cold_dir, 90, None).expect("Preview on temp NTFS dir should succeed");
        assert_eq!(prev.filesystem, "NTFS");
        assert!(prev.eligible_by_age);
        assert!(prev.estimated_saved_bytes > 0);
        assert!(prev.command_preview.contains("compact.exe /C /S:"));
        assert!(prev.command_preview.contains("/EXE:LZX"));
        assert!(prev.undo_command_preview.contains("compact.exe /U /S:"));

        let _ = fs::remove_dir_all(&root);
    }
}
