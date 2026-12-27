use super::config::probe_backend_health;
use super::models::{
    AgeBucketItem, ApplicationsDataset, AtlasSnapshot, AuditHistoryEntry, CategoryItem,
    ClassificationItem, CleanupPlanActionItem, CleanupPlanDataset, ClutterCategorySummary,
    DriveItem, DuplicateFileEntry, DuplicateFolderItem, DuplicateGroupItem, FolderItem,
    ForgottenFileItem, ForgottenFilesDataset, InstalledAppItem, LargeFileItem,
    OverlappingSoftwareItem, SearchIndexFallbackInputs, SpecialBucketItem, StorageTreeNode,
    SummarySnapshot, UnnecessaryFilesSummary,
};
use super::settings::{is_process_elevated, load_ui_prefs};
use atlas_scanner::ai_advisor::load_ai_config;
use atlas_scanner::cleaners::{
    scan_cleaners_with_data_dir, AllCleanersReport, CleanerItem, CleanerOptions,
};
use atlas_scanner::collectors::{
    collect_classify_and_plan, collect_git_and_dev_cancelable, collect_software_and_security,
    collect_system_bootstrap, collect_system_full,
};
use atlas_scanner::journal::read_history;
use atlas_scanner::paths::safe_read_json;
use atlas_scanner::scanner::run_storage_scan_with_cancel;
use atlas_scanner::settings::load_settings;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Maximum cleaner rows rendered per category before the user clicks "Show all" (UI-06).
pub const CLEANER_INITIAL_LIMIT: usize = 15;

/// Shared contract matching `dashboard/src/types.ts` (`isExecutableCleanerItem`):
/// ONLY non-info, unblocked `recycle_file` / `recycle_dir` items are checkable and counted in reclaimable totals.
pub fn is_executable_cleaner_item(item: &CleanerItem) -> bool {
    !item.info_only
        && item.blocked_reason.is_none()
        && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir")
}

/// Items that are info-only with a `command_preview` render as Guided CLI Action rows.
#[allow(dead_code)]
pub fn is_guided_cli_cleaner_item(item: &CleanerItem) -> bool {
    item.info_only
        && item
            .command_preview
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
}

/// Computes total executable safe reclaimable bytes from an `AllCleanersReport`
/// (strictly aligned between Quick Clean Hero and Safe Cleaners).
#[allow(dead_code)]
pub fn executable_safe_cleaners_bytes(report: &AllCleanersReport) -> u64 {
    report
        .reports
        .iter()
        .flat_map(|cat| cat.items.iter())
        .filter(|it| is_executable_cleaner_item(it) && it.risk == "safe" && !it.requires_admin)
        .map(|it| it.size_bytes)
        .sum()
}

fn parse_tree_node(val: &Value) -> Option<StorageTreeNode> {
    let path = val["path"].as_str()?.to_string();
    let name = val["name"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| path.clone());
    let bytes = val["bytes"].as_u64().unwrap_or(0);
    let gb = val["gb"]
        .as_f64()
        .unwrap_or_else(|| (bytes as f64) / 1_073_741_824.0);
    let files = val["files"].as_u64().unwrap_or(0);
    let children = val["children"]
        .as_array()
        .map(|arr| arr.iter().filter_map(parse_tree_node).collect())
        .unwrap_or_default();
    Some(StorageTreeNode {
        name,
        path,
        bytes,
        gb,
        files,
        children,
    })
}

/// Loads all ATLAS datasets from `data_dir`, bootstrapping if `summary.json` is missing.
pub fn load_snapshot(
    data_dir: &Path,
    server_url: Option<&str>,
    ipc_pipe: Option<&str>,
) -> AtlasSnapshot {
    if !data_dir.join("summary.json").exists() {
        let _ = collect_system_bootstrap(data_dir, &|_| {});
    }

    let settings = load_settings(data_dir);
    let ui_prefs = load_ui_prefs(data_dir);
    let ai_config = load_ai_config(data_dir);
    let history = read_history(data_dir, Some(40));
    let server_connected = probe_backend_health(server_url, ipc_pipe);

    let summary_json = safe_read_json(&data_dir.join("summary.json")).unwrap_or(Value::Null);
    let storage_json = safe_read_json(&data_dir.join("storage.json")).unwrap_or(Value::Null);
    let dups_json = safe_read_json(&data_dir.join("duplicates.json")).unwrap_or(Value::Null);
    let unnec_json =
        safe_read_json(&data_dir.join("unnecessary_files.json")).unwrap_or(Value::Null);
    let forgotten_json =
        safe_read_json(&data_dir.join("forgotten_files.json")).unwrap_or(Value::Null);
    let apps_json = safe_read_json(&data_dir.join("applications.json")).unwrap_or(Value::Null);
    let plan_json = safe_read_json(&data_dir.join("cleanup_plan.json")).unwrap_or(Value::Null);
    let audit_hist_json =
        safe_read_json(&data_dir.join("audit_history.json")).unwrap_or(Value::Null);
    let class_json = safe_read_json(&data_dir.join("classification.json")).unwrap_or(Value::Null);
    let cleaners_cached = safe_read_json(&data_dir.join("cleaners.json"))
        .and_then(|v| serde_json::from_value::<AllCleanersReport>(v).ok());

    let kpis = &summary_json["kpis"];
    let scores = &summary_json["health_scores"];
    let coverage = &summary_json["audit_coverage"];
    let summary = SummarySnapshot {
        generated_at: summary_json["generated_at"]
            .as_str()
            .unwrap_or("Not scanned yet")
            .to_string(),
        machine_name: summary_json["machine_name"]
            .as_str()
            .unwrap_or("Local Workstation")
            .to_string(),
        machine_model: summary_json["machine_model"]
            .as_str()
            .unwrap_or("")
            .to_string(),
        os_caption: summary_json["os_caption"]
            .as_str()
            .unwrap_or("Microsoft Windows")
            .to_string(),
        overall_score: scores["overall"]
            .as_f64()
            .or_else(|| scores["overall_score"].as_f64())
            .unwrap_or(0.0),
        storage_score: scores["storage"].as_f64().unwrap_or(0.0),
        hardware_score: scores["hardware"].as_f64().unwrap_or(0.0),
        os_score: scores["os_software"].as_f64().unwrap_or(0.0),
        security_score: scores["security"].as_f64().unwrap_or(0.0),
        performance_score: scores["performance"].as_f64().unwrap_or(0.0),
        dev_score: scores["dev_environment"].as_f64().unwrap_or(0.0),
        drives_scanned: kpis["drives_scanned"]
            .as_u64()
            .or_else(|| storage_json["summary"]["drives_scanned"].as_u64())
            .unwrap_or(0),
        files_inspected: kpis["files_inspected"]
            .as_u64()
            .or_else(|| storage_json["summary"]["total_files_inspected"].as_u64())
            .unwrap_or(0),
        total_capacity_gb: kpis["total_capacity_gb"]
            .as_f64()
            .or_else(|| storage_json["summary"]["total_capacity_gb"].as_f64())
            .unwrap_or(0.0),
        total_used_gb: kpis["total_used_gb"]
            .as_f64()
            .or_else(|| storage_json["summary"]["total_used_gb"].as_f64())
            .unwrap_or(0.0),
        total_free_gb: kpis["total_free_gb"]
            .as_f64()
            .or_else(|| storage_json["summary"]["total_free_gb"].as_f64())
            .unwrap_or(0.0),
        estimated_recoverable_gb: kpis["estimated_recoverable_gb"].as_f64().unwrap_or(0.0),
        low_risk_recoverable_gb: kpis["low_risk_recoverable_gb"].as_f64().unwrap_or(0.0),
        moderate_risk_recoverable_gb: kpis["moderate_risk_recoverable_gb"].as_f64().unwrap_or(0.0),
        archive_recoverable_gb: kpis["archive_recoverable_gb"].as_f64().unwrap_or(0.0),
        verified_duplicate_groups: kpis["verified_duplicate_groups"]
            .as_u64()
            .or_else(|| dups_json["summary"]["verified_groups_count"].as_u64())
            .unwrap_or(0),
        verified_duplicate_files: kpis["verified_duplicate_files"]
            .as_u64()
            .or_else(|| dups_json["summary"]["verified_redundant_files"].as_u64())
            .unwrap_or(0),
        critical_issues_total: kpis["critical_issues_total"].as_u64().unwrap_or(0),
        installed_apps_count: kpis["installed_apps"]
            .as_u64()
            .or_else(|| apps_json["summary"]["total_installed_apps"].as_u64())
            .unwrap_or(0),
        protected_pro_files: kpis["protected_pro_files"].as_u64().unwrap_or(0),
        inaccessible_dirs: coverage["inaccessible_dirs"]
            .as_u64()
            .or_else(|| storage_json["summary"]["inaccessible_dirs_count"].as_u64())
            .unwrap_or(0),
        admin_elevated: is_process_elevated()
            || coverage["admin_elevated"].as_bool().unwrap_or(false),
    };

    let drives = storage_json["drives"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|d| {
                    let total_gb = d["total_gb"].as_f64().unwrap_or(0.0);
                    let used_gb = d["used_gb"].as_f64().unwrap_or(0.0);
                    let free_gb = d["free_gb"].as_f64().unwrap_or(0.0);
                    let used_pct = d["used_pct"].as_f64().unwrap_or_else(|| {
                        if total_gb > 0.0 {
                            (used_gb / total_gb) * 100.0
                        } else {
                            0.0
                        }
                    });
                    DriveItem {
                        root: d["drive"]
                            .as_str()
                            .or_else(|| d["root"].as_str())
                            .unwrap_or("Drive")
                            .to_string(),
                        total_gb,
                        used_gb,
                        free_gb,
                        used_pct,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let categories = storage_json["by_category"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(16)
                .map(|c| CategoryItem {
                    category: c["category"].as_str().unwrap_or("Other").to_string(),
                    bytes: c["bytes"].as_u64().unwrap_or(0),
                    gb: c["gb"].as_f64().unwrap_or(0.0),
                    count: c["count"].as_u64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();

    let hierarchy = storage_json["hierarchy"]
        .as_array()
        .map(|arr| arr.iter().filter_map(parse_tree_node).collect())
        .unwrap_or_default();

    let special_buckets = storage_json["special_buckets"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|b| SpecialBucketItem {
                    bucket: b["bucket"].as_str().unwrap_or("Other").to_string(),
                    count: b["count"].as_u64().unwrap_or(0),
                    bytes: b["bytes"].as_u64().unwrap_or(0),
                    gb: b["gb"].as_f64().unwrap_or(0.0),
                })
                .collect()
        })
        .unwrap_or_default();

    let largest_dirs = storage_json["largest_dirs"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(100)
                .map(|d| FolderItem {
                    path: d["path"].as_str().unwrap_or("").to_string(),
                    bytes: d["bytes"].as_u64().unwrap_or(0),
                    gb: d["gb"].as_f64().unwrap_or(0.0),
                    files: d["files"].as_u64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();

    let largest_files = storage_json["largest_files"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(200)
                .map(|f| {
                    let bytes = f["bytes"].as_u64().unwrap_or(0);
                    let mb = f["mb"]
                        .as_f64()
                        .unwrap_or_else(|| (bytes as f64) / 1_048_576.0);
                    let gb = f["gb"]
                        .as_f64()
                        .unwrap_or_else(|| (bytes as f64) / 1_073_741_824.0);
                    LargeFileItem {
                        name: f["name"].as_str().unwrap_or("").to_string(),
                        path: f["path"].as_str().unwrap_or("").to_string(),
                        bytes,
                        mb,
                        gb,
                        ext: f["ext"].as_str().unwrap_or("").to_string(),
                        mtime: f["mtime"].as_str().unwrap_or("").to_string(),
                        category: f["category"].as_str().unwrap_or("Other").to_string(),
                        exists_verified: f["exists_verified"].as_bool().unwrap_or(true),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let ignored_set: HashSet<String> = settings
        .ignored_duplicate_groups
        .iter()
        .map(|h| h.to_lowercase())
        .collect();

    let duplicate_groups = dups_json["verified_groups"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|g| {
                    let hash = g["hash_sha256"].as_str()?.to_string();
                    if ignored_set.contains(&hash.to_lowercase()) {
                        return None;
                    }
                    let files = g["files"]
                        .as_array()
                        .map(|farr| {
                            farr.iter()
                                .filter_map(|f| {
                                    let path = f["path"].as_str()?.to_string();
                                    let name = f["name"]
                                        .as_str()
                                        .map(|s| s.to_string())
                                        .unwrap_or_else(|| path.clone());
                                    let is_recommended_keep =
                                        f["is_recommended_keep"].as_bool().unwrap_or(false);
                                    Some(DuplicateFileEntry {
                                        name,
                                        path,
                                        is_recommended_keep,
                                        mtime: f["mtime"]
                                            .as_str()
                                            .or_else(|| f["modified"].as_str())
                                            .unwrap_or("")
                                            .to_string(),
                                        age_days: f["age_days"].as_u64(),
                                        width: f["width"].as_u64().map(|v| v as usize),
                                        height: f["height"].as_u64().map(|v| v as usize),
                                    })
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    if files.len() < 2 {
                        return None;
                    }
                    Some(DuplicateGroupItem {
                        hash,
                        file_size_bytes: g["file_size_bytes"].as_u64().unwrap_or(0),
                        recoverable_bytes: g["recoverable_bytes"].as_u64().unwrap_or(0),
                        copies: files.len(),
                        category: g["category"].as_str().unwrap_or("Other").to_string(),
                        files,
                    })
                })
                .take(250)
                .collect()
        })
        .unwrap_or_default();

    let duplicate_folders = dups_json["duplicate_folders"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|g| {
                    let folders: Vec<String> = g["folders"]
                        .as_array()?
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect();
                    if folders.len() < 2 {
                        return None;
                    }
                    let total_bytes = g["total_bytes"].as_u64().unwrap_or(0);
                    let recoverable_bytes = g["recoverable_bytes"].as_u64().unwrap_or(0);
                    Some(DuplicateFolderItem {
                        merkle_hash: g["merkle_hash"].as_str().unwrap_or("").to_string(),
                        file_count: g["file_count"].as_u64().unwrap_or(0) as usize,
                        total_bytes,
                        total_mb: g["total_mb"]
                            .as_f64()
                            .unwrap_or_else(|| (total_bytes as f64) / 1_048_576.0),
                        recoverable_bytes,
                        recoverable_mb: g["recoverable_mb"]
                            .as_f64()
                            .unwrap_or_else(|| (recoverable_bytes as f64) / 1_048_576.0),
                        folders,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let unnecessary = parse_unnecessary_files(&unnec_json);
    let forgotten = parse_forgotten_files(&forgotten_json);
    let applications = parse_applications(&apps_json);
    let cleanup_plan = parse_cleanup_plan(&plan_json);
    let audit_history = parse_audit_history(&audit_hist_json);
    let classification_items = parse_classification(&class_json);

    let mut snap = AtlasSnapshot {
        summary,
        drives,
        categories,
        hierarchy,
        special_buckets,
        largest_dirs,
        largest_files,
        duplicate_groups,
        duplicate_folders,
        unnecessary,
        forgotten,
        applications,
        cleanup_plan,
        audit_history,
        classification_items,
        cleaners_cached,
        history,
        settings,
        ui_prefs,
        ai_config,
        server_connected,
        search_fallback_inputs: Arc::new(SearchIndexFallbackInputs::default()),
    };
    snap.search_fallback_inputs = Arc::new(SearchIndexFallbackInputs::from_snapshot(&snap));
    snap
}

fn parse_unnecessary_files(val: &Value) -> UnnecessaryFilesSummary {
    let cats_obj = &val["categories"];
    let specs: &[(&str, &str)] = &[
        ("temp_files", "Temp Files"),
        ("obsolete_installers", "Obsolete Installers"),
        ("incomplete_downloads", "Incomplete Downloads"),
        ("crash_dumps", "Crash Dumps"),
        ("large_logs", "Large Logs"),
        ("old_archives_downloads", "Old Download Archives"),
    ];
    let categories = specs
        .iter()
        .map(|(k, label)| {
            let entry = &cats_obj[*k];
            ClutterCategorySummary {
                key: (*k).to_string(),
                label: (*label).to_string(),
                count: entry["count"].as_u64().unwrap_or(0),
                bytes: entry["bytes"].as_u64().unwrap_or(0),
                gb: entry["gb"].as_f64().unwrap_or(0.0),
            }
        })
        .collect();
    let empty_dirs_count = cats_obj["empty_dirs"]["count"].as_u64().unwrap_or(0);
    UnnecessaryFilesSummary {
        categories,
        empty_dirs_count,
    }
}

fn parse_forgotten_files(val: &Value) -> ForgottenFilesDataset {
    let bucket_specs: &[(&str, &str)] = &[
        ("active_under_30d", "< 30d"),
        ("30d_to_90d", "30-90d"),
        ("90d_to_180d", "90-180d"),
        ("180d_to_1y", "180d-1y"),
        ("1y_to_2y", "1-2y"),
        ("2y_to_5y", "2-5y"),
        ("over_5y", "5y+"),
    ];
    let ab = &val["age_buckets"];
    let age_buckets = bucket_specs
        .iter()
        .map(|(k, label)| {
            let entry = &ab[*k];
            AgeBucketItem {
                key: (*k).to_string(),
                label: (*label).to_string(),
                count: entry["count"].as_u64().unwrap_or(0),
                bytes: entry["bytes"].as_u64().unwrap_or(0),
                gb: entry["gb"].as_f64().unwrap_or(0.0),
            }
        })
        .collect();
    let large_forgotten_files = val["large_forgotten_files"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|f| {
                    let classification = f["classification"]
                        .as_str()
                        .unwrap_or("Review Required")
                        .to_string();
                    let is_protected = classification.to_ascii_lowercase().contains("protected");
                    let bytes = f["bytes"].as_u64().unwrap_or(0);
                    ForgottenFileItem {
                        name: f["name"].as_str().unwrap_or("").to_string(),
                        path: f["path"].as_str().unwrap_or("").to_string(),
                        bytes,
                        mb: f["mb"]
                            .as_f64()
                            .unwrap_or_else(|| (bytes as f64) / 1_048_576.0),
                        age_days: f["age_days"].as_u64().unwrap_or(0),
                        ext: f["ext"].as_str().unwrap_or("").to_string(),
                        mtime: f["mtime"].as_str().unwrap_or("").to_string(),
                        classification,
                        is_protected,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    ForgottenFilesDataset {
        age_buckets,
        large_forgotten_files,
    }
}

fn parse_applications(val: &Value) -> ApplicationsDataset {
    let applications = val["applications"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|a| InstalledAppItem {
                    name: a["name"].as_str().unwrap_or("").to_string(),
                    version: a["version"].as_str().unwrap_or("unknown").to_string(),
                    publisher: a["publisher"].as_str().unwrap_or("Unknown").to_string(),
                    install_date: a["install_date"].as_str().map(str::to_string),
                    install_location: a["install_location"].as_str().map(str::to_string),
                    estimated_size_mb: a["estimated_size_mb"].as_f64(),
                    registry_hive: a["registry_hive"].as_str().unwrap_or("").to_string(),
                    registry_subkey: a["registry_subkey"].as_str().unwrap_or("").to_string(),
                    has_uninstall_string: a["has_uninstall_string"].as_bool().unwrap_or(false),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let overlapping_software = val["overlapping_software"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|o| OverlappingSoftwareItem {
                    category: o["category"].as_str().unwrap_or("").to_string(),
                    count: o["count"].as_u64().unwrap_or(0) as usize,
                    apps: o["apps"]
                        .as_array()
                        .map(|xs| {
                            xs.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let summary = &val["summary"];
    ApplicationsDataset {
        total_installed_apps: summary["total_installed_apps"]
            .as_u64()
            .map(|n| n as usize)
            .unwrap_or(applications.len()),
        startup_entries_count: summary["startup_entries_count"].as_u64().unwrap_or(0) as usize,
        overlapping_categories_count: summary["overlapping_categories_count"]
            .as_u64()
            .map(|n| n as usize)
            .unwrap_or(overlapping_software.len()),
        updates_available_count: summary["updates_available_count"].as_u64().unwrap_or(0) as usize,
        applications,
        overlapping_software,
    }
}

fn parse_cleanup_plan(val: &Value) -> CleanupPlanDataset {
    let totals = &val["totals"];
    let actions = val["actions"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|a| CleanupPlanActionItem {
                    id: a["id"].as_str().unwrap_or("").to_string(),
                    title: a["title"].as_str().unwrap_or("").to_string(),
                    category: a["category"].as_str().unwrap_or("").to_string(),
                    risk: a["risk"].as_str().unwrap_or("moderate").to_string(),
                    risk_tier: a["risk_tier"]
                        .as_str()
                        .unwrap_or("Moderate-Risk")
                        .to_string(),
                    timeline: a["timeline"].as_str().unwrap_or("").to_string(),
                    recoverable_gb: a["recoverable_gb"].as_f64().unwrap_or(0.0),
                    confidence: a["confidence"].as_str().unwrap_or("Medium").to_string(),
                    what_changes: a["what_changes"].as_str().unwrap_or("").to_string(),
                    why_recommended: a["why_recommended"].as_str().unwrap_or("").to_string(),
                    performance_benefit: a["performance_benefit"]
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                    risks: a["risks"].as_str().unwrap_or("").to_string(),
                    reversibility: a["reversibility"].as_str().unwrap_or("").to_string(),
                    evidence: a["evidence"].as_str().unwrap_or("").to_string(),
                    item_count: a["item_count"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();

    CleanupPlanDataset {
        total_recoverable_gb: totals["total_recoverable_gb"].as_f64().unwrap_or(0.0),
        safe_gb: totals["safe_gb"]
            .as_f64()
            .or_else(|| totals["low_risk_gb"].as_f64())
            .unwrap_or(0.0),
        moderate_gb: totals["moderate_gb"]
            .as_f64()
            .or_else(|| totals["moderate_risk_gb"].as_f64())
            .unwrap_or(0.0),
        advanced_gb: totals["advanced_gb"]
            .as_f64()
            .or_else(|| totals["archive_gb"].as_f64())
            .unwrap_or(0.0),
        actions,
    }
}

fn parse_audit_history(val: &Value) -> Vec<AuditHistoryEntry> {
    val["snapshots"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|s| {
                    let k = &s["kpis"];
                    let hs = &s["health_scores"];
                    AuditHistoryEntry {
                        snapshot_id: s["snapshot_id"].as_str().unwrap_or("").to_string(),
                        timestamp: s["timestamp"].as_str().unwrap_or("").to_string(),
                        overall_score: hs["overall"].as_f64().unwrap_or(0.0),
                        total_used_gb: k["total_used_gb"].as_f64().unwrap_or(0.0),
                        total_free_gb: k["total_free_gb"].as_f64().unwrap_or(0.0),
                        estimated_recoverable_gb: k["estimated_recoverable_gb"]
                            .as_f64()
                            .unwrap_or(0.0),
                        files_inspected: k["files_inspected"].as_u64().unwrap_or(0),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_classification(val: &Value) -> Vec<ClassificationItem> {
    val["items"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(100)
                .map(|it| ClassificationItem {
                    classification: it["classification"].as_str().unwrap_or("").to_string(),
                    title: it["title"].as_str().unwrap_or("").to_string(),
                    category: it["category"].as_str().unwrap_or("").to_string(),
                    severity: it["severity"].as_str().unwrap_or("Low").to_string(),
                    recoverable_gb: it["recoverable_gb"].as_f64().unwrap_or(0.0),
                    recommendation: it["recommendation"].as_str().unwrap_or("").to_string(),
                    evidence: it["evidence"].as_str().unwrap_or("").to_string(),
                    timeline: it["timeline"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Removes already-recycled paths from an in-memory `AllCleanersReport` and updates totals.
pub fn prune_cleaners_report(report: &mut AllCleanersReport, recycled_paths: &[String]) {
    if recycled_paths.is_empty() {
        return;
    }
    let recycled_lower: HashSet<String> = recycled_paths
        .iter()
        .map(|p| p.trim().to_ascii_lowercase())
        .collect();

    let mut grand_items = 0usize;
    let mut grand_bytes = 0u64;
    let mut grand_mb = 0.0_f64;
    for cat in &mut report.reports {
        cat.items
            .retain(|it| !recycled_lower.contains(&it.path.trim().to_ascii_lowercase()));
        cat.item_count = cat.items.len();
        cat.total_cleanable_bytes = cat.items.iter().map(|it| it.size_bytes).sum();
        cat.total_cleanable_mb = cat.items.iter().map(|it| it.size_mb).sum();
        grand_items += cat.item_count;
        grand_bytes = grand_bytes.saturating_add(cat.total_cleanable_bytes);
        grand_mb += cat.total_cleanable_mb;
    }
    report.total_items = grand_items;
    report.total_cleanable_bytes = grand_bytes;
    report.total_cleanable_mb = grand_mb;
}

/// Computes selectable cleaner paths strictly from currently rendered rows (respecting
/// `CLEANER_INITIAL_LIMIT` for unexpanded categories) and excluding blocked/admin/info items (UI-06).
pub fn select_visible_cleaner_paths(
    report: &AllCleanersReport,
    expanded_cats: &HashSet<String>,
    require_preselected: bool,
) -> HashSet<String> {
    let mut selected = HashSet::new();
    for cat in &report.reports {
        let limit = if expanded_cats.contains(&cat.cleaner) {
            cat.items.len()
        } else {
            CLEANER_INITIAL_LIMIT
        };
        for item in cat.items.iter().take(limit) {
            let tier_ok = if require_preselected {
                item.preselected
            } else {
                item.risk == "safe"
            };
            if tier_ok && !item.requires_admin && is_executable_cleaner_item(item) {
                selected.insert(item.path.clone());
            }
        }
    }
    selected
}

#[allow(dead_code)]
pub fn run_cleaners_scan(data_dir: &Path) -> Result<AllCleanersReport, String> {
    run_cleaners_scan_with_age(data_dir, None)
}

pub fn run_cleaners_scan_with_age(
    data_dir: &Path,
    min_age_days: Option<u64>,
) -> Result<AllCleanersReport, String> {
    let opts = CleanerOptions {
        min_age_days,
        scan_roots: Vec::new(),
    };
    scan_cleaners_with_data_dir(None, &opts, Some(data_dir))
}

#[allow(dead_code)]
pub fn run_full_storage_scan(data_dir: &Path) -> Result<String, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    run_full_storage_scan_cancellable(data_dir, &cancel, |_| {})
}

pub fn run_full_storage_scan_cancellable(
    data_dir: &Path,
    cancel_flag: &Arc<AtomicBool>,
    on_log: impl Fn(String),
) -> Result<String, String> {
    if cancel_flag.load(Ordering::Acquire) {
        return Err("Scan cancelled before start.".to_string());
    }
    on_log("Scanning local drives and indexing files...".to_string());
    run_storage_scan_with_cancel(data_dir, Some(Arc::clone(cancel_flag)), &on_log)?;
    if cancel_flag.load(Ordering::Acquire) {
        return Err("Scan cancelled after storage phase.".to_string());
    }
    on_log("Classifying findings and updating cleanup plan...".to_string());
    collect_classify_and_plan(data_dir, &|line| on_log(line)).map_err(|e| {
        format!("Storage scan finished, but classification/plan update failed: {e}")
    })?;
    Ok("Storage scan completed and datasets refreshed.".to_string())
}

/// Structured outcome for `run_category_rescan` so required-phase failures fail hard
/// while optional collector errors in `"all"` still allow a valid snapshot refresh with warnings (A15).
#[derive(Clone, Debug)]
pub struct CategoryScanOutcome {
    pub message: String,
    pub warnings: Vec<String>,
}

/// Runs Phase 2 (`storage || git`) while keeping `cancel_flag` strictly read-only (`B01`).
/// Returns `Ok(git_res)` when storage succeeds, or `Err(storage_or_cancel_err)` when cancelled or
/// storage fails/panics (aborting the `git` sibling immediately via a local `git_cancel` flag).
fn run_phase2_storage_and_git<L, FSt, FGit>(
    cancel_flag: &Arc<AtomicBool>,
    on_log: &L,
    storage_fn: FSt,
    git_fn: FGit,
) -> Result<Result<(), String>, String>
where
    L: Fn(String),
    FSt: FnOnce(Arc<AtomicBool>, Box<dyn Fn(String) + Send>) -> Result<(), String> + Send,
    FGit: FnOnce(&AtomicBool, &dyn Fn(String)) -> Result<(), String> + Send,
{
    struct AbortPeerOnStorageFailure<'a> {
        flag: &'a AtomicBool,
        armed: bool,
    }
    impl Drop for AbortPeerOnStorageFailure<'_> {
        fn drop(&mut self) {
            if self.armed {
                self.flag.store(true, Ordering::Release);
            }
        }
    }

    let git_cancel = AtomicBool::new(cancel_flag.load(Ordering::Acquire));
    let git_cancel_ref = &git_cancel;
    let user_cancel_ref = cancel_flag.as_ref();

    let (tx2, rx2) = std::sync::mpsc::channel::<String>();
    let (st_res, git_res) = std::thread::scope(|s| {
        let tx_st = tx2.clone();
        let c_st = Arc::clone(cancel_flag);
        let h_st = s.spawn(move || {
            let mut guard = AbortPeerOnStorageFailure {
                flag: git_cancel_ref,
                armed: true,
            };
            let r = storage_fn(
                c_st,
                Box::new(move |line| {
                    let _ = tx_st.send(line);
                }),
            );
            if r.is_ok() {
                guard.armed = false;
            }
            r
        });
        let tx_git = tx2;
        let h_git = s.spawn(move || {
            git_fn(git_cancel_ref, &|line| {
                if user_cancel_ref.load(Ordering::Acquire) {
                    git_cancel_ref.store(true, Ordering::Release);
                }
                let _ = tx_git.send(line);
            })
        });
        loop {
            if user_cancel_ref.load(Ordering::Acquire) {
                git_cancel_ref.store(true, Ordering::Release);
            }
            match rx2.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(line) => on_log(line),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        (
            h_st.join()
                .unwrap_or_else(|_| Err("storage thread panicked".to_string())),
            h_git
                .join()
                .unwrap_or_else(|_| Err("git thread panicked".to_string())),
        )
    });
    if cancel_flag.load(Ordering::Acquire) {
        return Err("Audit cancelled during storage/git phase.".to_string());
    }
    st_res?;
    Ok(git_res)
}

/// Runs a targeted category rescan (`"all"`, `"system"`, `"storage"`, `"git"`, `"software"`).
/// Fails hard on required storage/classification errors and returns structured partial-success
/// warnings for optional collectors (A15).
pub fn run_category_rescan(
    data_dir: &Path,
    category: &str,
    cancel_flag: &Arc<AtomicBool>,
    on_log: impl Fn(String),
) -> Result<CategoryScanOutcome, String> {
    let cat = category.trim().to_ascii_lowercase();
    if cancel_flag.load(Ordering::Acquire) {
        return Err("Scan cancelled before start.".to_string());
    }
    let mut partial_errors: Vec<String> = Vec::new();
    match cat.as_str() {
        "system" => {
            on_log("Collecting system hardware & OS telemetry...".to_string());
            collect_system_full(data_dir, &|line| on_log(line))?;
        }
        "storage" => {
            on_log("Scanning local storage volumes...".to_string());
            run_storage_scan_with_cancel(data_dir, Some(Arc::clone(cancel_flag)), &on_log)?;
        }
        "git" => {
            on_log("Auditing Git repositories & dev caches...".to_string());
            collect_git_and_dev_cancelable(data_dir, Some(cancel_flag.as_ref()), &|line| {
                on_log(line)
            })?;
        }
        "software" => {
            on_log("Auditing installed apps, startup entries & security...".to_string());
            collect_software_and_security(data_dir, &|line| on_log(line))?;
        }
        _ => {
            on_log("Phase 1/3: Collecting system telemetry & installed software...".to_string());
            let (tx1, rx1) = std::sync::mpsc::channel::<String>();
            let (sys_res, sw_res) = std::thread::scope(|s| {
                let tx_sys = tx1.clone();
                let h_sys = s.spawn(move || {
                    collect_system_full(data_dir, &|line| {
                        let _ = tx_sys.send(line);
                    })
                });
                let tx_sw = tx1;
                let h_sw = s.spawn(move || {
                    collect_software_and_security(data_dir, &|line| {
                        let _ = tx_sw.send(line);
                    })
                });
                while let Ok(line) = rx1.recv() {
                    on_log(line);
                }
                (
                    h_sys
                        .join()
                        .unwrap_or_else(|_| Err("system thread panicked".to_string())),
                    h_sw.join()
                        .unwrap_or_else(|_| Err("software thread panicked".to_string())),
                )
            });
            if let Err(e) = sys_res {
                partial_errors.push(format!("system: {e}"));
            }
            if let Err(e) = sw_res {
                partial_errors.push(format!("software: {e}"));
            }
            if cancel_flag.load(Ordering::Acquire) {
                return Err("Audit cancelled during system/software phase.".to_string());
            }

            on_log(
                "Phase 2/3: Scanning local storage, duplicates & Git/developer caches..."
                    .to_string(),
            );
            let git_res = run_phase2_storage_and_git(
                cancel_flag,
                &on_log,
                |c_st, log_fn| run_storage_scan_with_cancel(data_dir, Some(c_st), log_fn),
                |c_git, log_fn| collect_git_and_dev_cancelable(data_dir, Some(c_git), &log_fn),
            )?;
            if let Err(e) = git_res {
                partial_errors.push(format!("git: {e}"));
            }
        }
    }
    if cancel_flag.load(Ordering::Acquire) {
        return Err("Audit cancelled before final classification.".to_string());
    }
    collect_classify_and_plan(data_dir, &|line| on_log(line))
        .map_err(|e| format!("Audit ({cat}) failed during classification/plan update: {e}"))?;
    let message = if partial_errors.is_empty() {
        format!("Audit ({cat}) completed and datasets refreshed.")
    } else {
        format!(
            "Audit ({cat}) refreshed with {} optional collector warning(s): {}",
            partial_errors.len(),
            partial_errors.join("; ")
        )
    };
    Ok(CategoryScanOutcome {
        message,
        warnings: partial_errors,
    })
}

impl SearchIndexFallbackInputs {
    pub fn from_snapshot(snapshot: &AtlasSnapshot) -> Self {
        use atlas_scanner::search::SearchRow;
        let cap = snapshot.largest_dirs.len()
            + snapshot.largest_files.len()
            + snapshot.forgotten.large_forgotten_files.len()
            + snapshot
                .duplicate_groups
                .iter()
                .map(|g| g.files.len())
                .sum::<usize>();
        let mut rows = Vec::with_capacity(cap);
        for (i, d) in snapshot.largest_dirs.iter().enumerate() {
            let name = Path::new(&d.path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| d.path.clone());
            rows.push(SearchRow {
                id: format!("dir-{i}"),
                name,
                path: d.path.clone(),
                is_dir: true,
                size_bytes: d.bytes,
                mtime: 0,
            });
        }
        for (i, f) in snapshot.largest_files.iter().enumerate() {
            rows.push(SearchRow {
                id: format!("file-{i}"),
                name: f.name.clone(),
                path: f.path.clone(),
                is_dir: false,
                size_bytes: f.bytes,
                mtime: 0,
            });
        }
        for (i, f) in snapshot.forgotten.large_forgotten_files.iter().enumerate() {
            rows.push(SearchRow {
                id: format!("fgt-{i}"),
                name: f.name.clone(),
                path: f.path.clone(),
                is_dir: false,
                size_bytes: f.bytes,
                mtime: 0,
            });
        }
        for (gi, g) in snapshot.duplicate_groups.iter().enumerate() {
            for (fi, f) in g.files.iter().enumerate() {
                rows.push(SearchRow {
                    id: format!("dup-{gi}-{fi}"),
                    name: f.name.clone(),
                    path: f.path.clone(),
                    is_dir: false,
                    size_bytes: g.file_size_bytes,
                    mtime: 0,
                });
            }
        }
        Self { rows }
    }
}

pub fn build_local_search_index_from_inputs(
    data_dir: &Path,
    inputs: &SearchIndexFallbackInputs,
) -> atlas_scanner::search::SearchIndex {
    use atlas_scanner::index::VolumeIndex;
    use atlas_scanner::search::{SearchIndex, SearchRow};
    use std::collections::HashSet;

    let mut rows: Vec<SearchRow> = Vec::new();
    let mut indexed_drives: HashSet<String> = HashSet::new();

    for idx_path in VolumeIndex::list_index_files(data_dir) {
        if let Ok(vol) = VolumeIndex::load_from_file(&idx_path) {
            let Some(d) = vol
                .drive_root
                .chars()
                .next()
                .map(|c| c.to_ascii_uppercase().to_string())
            else {
                continue;
            };
            if !indexed_drives.insert(d) {
                continue;
            }
            for (_, entry) in vol.entries.iter() {
                if entry.in_recycle_bin {
                    continue;
                }
                rows.push(SearchRow {
                    id: format!("{}:{}", vol.drive_root, entry.frn),
                    name: entry.name.clone(),
                    path: entry.path.clone(),
                    is_dir: entry.is_dir,
                    size_bytes: entry.allocated_size,
                    mtime: entry.mtime,
                });
            }
        }
    }

    let is_covered = |path: &str| -> bool {
        let b = path.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            let d = (b[0] as char).to_ascii_uppercase().to_string();
            indexed_drives.contains(&d)
        } else {
            false
        }
    };

    let mut seen_paths: HashSet<String> = HashSet::new();
    for row in &inputs.rows {
        if is_covered(&row.path) {
            continue;
        }
        let key = row.path.to_ascii_lowercase();
        if seen_paths.insert(key) {
            rows.push(row.clone());
        }
    }

    SearchIndex::new(rows)
}

#[allow(dead_code)]
pub fn build_local_search_index(
    data_dir: &Path,
    snapshot: &AtlasSnapshot,
) -> atlas_scanner::search::SearchIndex {
    build_local_search_index_from_inputs(
        data_dir,
        &SearchIndexFallbackInputs::from_snapshot(snapshot),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_index_fallback_inputs_captures_snapshot_rows_without_cloning_tree() {
        let mut snap = AtlasSnapshot::empty();
        snap.largest_dirs.push(FolderItem {
            path: r"Z:\BigDir".to_string(),
            bytes: 4096,
            gb: 0.0,
            files: 2,
        });
        snap.largest_files.push(LargeFileItem {
            name: "video.mkv".to_string(),
            path: r"Z:\BigDir\video.mkv".to_string(),
            bytes: 2048,
            mb: 0.0,
            gb: 0.0,
            ext: "mkv".to_string(),
            category: "Video".to_string(),
            mtime: String::new(),
            exists_verified: true,
        });
        snap.duplicate_groups.push(DuplicateGroupItem {
            hash: "abc".to_string(),
            copies: 2,
            file_size_bytes: 1024,
            recoverable_bytes: 1024,
            category: "Binary".to_string(),
            files: vec![DuplicateFileEntry {
                path: r"Z:\dup1.bin".to_string(),
                name: "dup1.bin".to_string(),
                mtime: String::new(),
                age_days: None,
                width: None,
                height: None,
                is_recommended_keep: true,
            }],
        });
        let inputs = SearchIndexFallbackInputs::from_snapshot(&snap);
        assert_eq!(inputs.rows.len(), 3);
        assert!(inputs
            .rows
            .iter()
            .any(|r| r.path == r"Z:\BigDir" && r.is_dir));
        assert!(inputs.rows.iter().any(|r| r.path == r"Z:\BigDir\video.mkv"));
        assert!(inputs.rows.iter().any(|r| r.path == r"Z:\dup1.bin"));
    }

    #[test]
    fn prune_cleaners_report_removes_recycled_paths_and_recalculates_totals() {
        use atlas_scanner::cleaners::{CleanerItem, CleanerScanReport};

        let make_item = |id: &str, path: &str, bytes: u64, mb: f64| CleanerItem {
            id: id.to_string(),
            cleaner: "Temp".to_string(),
            subcategory: "User".to_string(),
            label: id.to_string(),
            path: path.to_string(),
            size_bytes: bytes,
            size_mb: mb,
            age_days: Some(30),
            last_used: None,
            risk: "safe".to_string(),
            preselected: true,
            action_kind: "recycle_file".to_string(),
            command_preview: None,
            requires_admin: false,
            info_only: false,
            reason: "Temp file".to_string(),
            blocked_reason: None,
            model_name: None,
            is_dir: false,
        };

        let mut report = AllCleanersReport {
            generated_at: "2026-01-01T00:00:00Z".to_string(),
            total_cleanable_bytes: 3_000_000,
            total_cleanable_mb: 3.0,
            total_items: 2,
            reports: vec![CleanerScanReport {
                cleaner: "Temp".to_string(),
                min_age_days: 7,
                scanned_roots: vec![],
                total_cleanable_bytes: 3_000_000,
                total_cleanable_mb: 3.0,
                item_count: 2,
                info_items: vec![],
                items: vec![
                    make_item("1", r"C:\Temp\OldA.tmp", 1_000_000, 1.0),
                    make_item("2", r"C:\Temp\OldB.tmp", 2_000_000, 2.0),
                ],
                notes: vec![],
            }],
        };

        prune_cleaners_report(&mut report, &[r"c:\temp\olda.tmp".to_string()]);
        assert_eq!(report.total_items, 1);
        assert_eq!(report.total_cleanable_bytes, 2_000_000);
        assert!((report.total_cleanable_mb - 2.0).abs() < 1e-6);
        assert_eq!(report.reports[0].item_count, 1);
        assert_eq!(report.reports[0].items[0].path, r"C:\Temp\OldB.tmp");
    }

    #[test]
    fn select_visible_cleaner_paths_skips_unrendered_and_blocked_items() {
        use atlas_scanner::cleaners::{CleanerItem, CleanerScanReport};

        let mut items = Vec::new();
        for i in 0..20 {
            items.push(CleanerItem {
                id: format!("C-{i}"),
                cleaner: "Temp".to_string(),
                subcategory: "User".to_string(),
                label: format!("item-{i}"),
                path: format!(r"C:\Temp\f{i}.tmp"),
                size_bytes: 1024,
                size_mb: 0.001,
                age_days: Some(30),
                last_used: None,
                risk: "safe".to_string(),
                preselected: true,
                action_kind: "recycle_file".to_string(),
                command_preview: None,
                requires_admin: false,
                info_only: false,
                reason: "Temp".to_string(),
                blocked_reason: if i == 0 {
                    Some("Excluded by policy".to_string())
                } else {
                    None
                },
                model_name: None,
                is_dir: false,
            });
        }
        let report = AllCleanersReport {
            generated_at: "2026-01-01T00:00:00Z".to_string(),
            total_cleanable_bytes: 20_480,
            total_cleanable_mb: 0.02,
            total_items: 20,
            reports: vec![CleanerScanReport {
                cleaner: "Temp".to_string(),
                min_age_days: 7,
                scanned_roots: vec![],
                total_cleanable_bytes: 20_480,
                total_cleanable_mb: 0.02,
                item_count: 20,
                info_items: vec![],
                items,
                notes: vec![],
            }],
        };

        let collapsed = select_visible_cleaner_paths(&report, &HashSet::new(), true);
        assert_eq!(collapsed.len(), 14);
        assert!(!collapsed.contains(r"C:\Temp\f0.tmp"));
        assert!(!collapsed.contains(r"C:\Temp\f15.tmp"));

        let expanded =
            select_visible_cleaner_paths(&report, &HashSet::from(["Temp".to_string()]), false);
        assert_eq!(expanded.len(), 19);
        assert!(expanded.contains(r"C:\Temp\f19.tmp"));
    }

    #[test]
    fn local_search_index_handles_10k_rows_under_20ms() {
        use atlas_scanner::search::{SearchIndex, SearchQuery, SearchRow};
        use std::time::Instant;

        let mut rows = Vec::with_capacity(10_000);
        for i in 0..10_000 {
            rows.push(SearchRow {
                id: format!("r-{i}"),
                name: if i == 4321 {
                    "target_blueprint_report.pdf".to_string()
                } else {
                    format!("document_{i}.txt")
                },
                path: format!(r"C:\Work\Folder{}\item_{i}.txt", i % 50),
                is_dir: false,
                size_bytes: 1024 + (i as u64),
                mtime: 0,
            });
        }
        let idx = SearchIndex::new(rows);
        let query = SearchQuery::parse("blueprint_report", "").expect("valid query");
        let t0 = Instant::now();
        let page = idx.search(&query, 0, 12);
        let elapsed = t0.elapsed();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].name, "target_blueprint_report.pdf");
        assert!(
            elapsed.as_millis() < 20,
            "10k-row SearchIndex query exceeded 20ms: {elapsed:?}"
        );
    }

    #[test]
    fn build_local_search_index_skips_older_checkpoint_for_same_drive() {
        use atlas_scanner::index::{IndexedEntry, VolumeEntries, VolumeIndex};
        use atlas_scanner::search::SearchQuery;
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let data_dir = std::env::temp_dir().join(format!("atlas_idx_dedupe_{nanos}"));
        std::fs::create_dir_all(&data_dir).unwrap();

        let make_vol = |frn: u64, name: &str, serial: u32, ts: u64| {
            let entries: VolumeEntries = [(
                frn,
                IndexedEntry {
                    frn,
                    parent_frn: 5,
                    name: name.to_string(),
                    path: format!(r"C:\Work\{name}"),
                    is_dir: false,
                    attributes: 0x20,
                    allocated_size: 4096,
                    mtime: ts,
                    ctime: ts,
                    in_recycle_bin: false,
                },
            )]
            .into_iter()
            .collect();
            VolumeIndex {
                version: 2,
                volume_serial: serial,
                journal_id: 1,
                last_usn: frn as i64,
                drive_root: r"C:\".to_string(),
                updated_at_unix: ts,
                entries,
            }
        };

        let older_path = make_vol(1, "stale_entry.txt", 100, 1000)
            .save(&data_dir)
            .unwrap();
        // Ensure strictly older filesystem mtime for older checkpoint.
        let older_time = SystemTime::now() - Duration::from_secs(120);
        let f = std::fs::File::options()
            .write(true)
            .open(&older_path)
            .unwrap();
        f.set_modified(older_time).unwrap();
        drop(f);
        let _newer_path = make_vol(2, "fresh_entry.txt", 101, 2000)
            .save(&data_dir)
            .unwrap();

        let idx = build_local_search_index(&data_dir, &AtlasSnapshot::empty());
        let stale = idx.search(&SearchQuery::parse("stale_entry", "").unwrap(), 0, 10);
        let fresh = idx.search(&SearchQuery::parse("fresh_entry", "").unwrap(), 0, 10);
        assert_eq!(stale.items.len(), 0);
        assert_eq!(fresh.items.len(), 1);

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn phase2_storage_failure_aborts_git_peer_without_mutating_caller_cancel_flag() {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let git_saw_abort = Arc::new(AtomicBool::new(false));
        let git_saw_abort_cl = Arc::clone(&git_saw_abort);

        let res = run_phase2_storage_and_git(
            &cancel_flag,
            &|_| {},
            |_c_st, _log| Err("synthetic storage I/O failure".to_string()),
            |c_git, _log| {
                for _ in 0..100 {
                    if c_git.load(Ordering::Acquire) {
                        git_saw_abort_cl.store(true, Ordering::Release);
                        return Err("git aborted by peer".to_string());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Ok(())
            },
        );

        assert_eq!(res, Err("synthetic storage I/O failure".to_string()));
        assert!(
            git_saw_abort.load(Ordering::Acquire),
            "git peer must receive local cancellation signal when storage fails"
        );
        assert!(
            !cancel_flag.load(Ordering::Acquire),
            "caller cancel_flag must remain false on internal storage failure"
        );
    }
}
