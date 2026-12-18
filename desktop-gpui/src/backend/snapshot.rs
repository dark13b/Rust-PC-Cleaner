use super::config::probe_loopback_health;
use super::models::{
    AtlasSnapshot, CategoryItem, DriveItem, DuplicateFileEntry, DuplicateGroupItem, FolderItem,
    LargeFileItem, SummarySnapshot,
};
use atlas_scanner::ai_advisor::load_ai_config;
use atlas_scanner::cleaners::{scan_cleaners, AllCleanersReport, CleanerOptions};
use atlas_scanner::collectors::collect_system_bootstrap;
use atlas_scanner::journal::read_history;
use atlas_scanner::paths::safe_read_json;
use atlas_scanner::scanner::run_storage_scan;
use atlas_scanner::settings::load_settings;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

/// Loads all ATLAS datasets from `data_dir`, bootstrapping if `summary.json` is missing.
pub fn load_snapshot(data_dir: &Path, server_url: Option<&str>) -> AtlasSnapshot {
    if !data_dir.join("summary.json").exists() {
        let _ = collect_system_bootstrap(data_dir, &|_| {});
    }

    let settings = load_settings(data_dir);
    let ai_config = load_ai_config(data_dir);
    let history = read_history(data_dir, Some(25));
    let server_connected = probe_loopback_health(server_url);

    let summary_json = safe_read_json(&data_dir.join("summary.json")).unwrap_or(Value::Null);
    let storage_json = safe_read_json(&data_dir.join("storage.json")).unwrap_or(Value::Null);
    let dups_json = safe_read_json(&data_dir.join("duplicates.json")).unwrap_or(Value::Null);

    let kpis = &summary_json["kpis"];
    let scores = &summary_json["health_scores"];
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
        verified_duplicate_groups: kpis["verified_duplicate_groups"]
            .as_u64()
            .or_else(|| dups_json["summary"]["verified_groups_count"].as_u64())
            .unwrap_or(0),
        verified_duplicate_files: kpis["verified_duplicate_files"]
            .as_u64()
            .or_else(|| dups_json["summary"]["verified_redundant_files"].as_u64())
            .unwrap_or(0),
        critical_issues_total: kpis["critical_issues_total"].as_u64().unwrap_or(0),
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
                .take(10)
                .map(|c| CategoryItem {
                    category: c["category"].as_str().unwrap_or("Other").to_string(),
                    bytes: c["bytes"].as_u64().unwrap_or(0),
                    gb: c["gb"].as_f64().unwrap_or(0.0),
                    count: c["count"].as_u64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();

    let largest_dirs = storage_json["largest_dirs"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(20)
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
                .take(25)
                .map(|f| LargeFileItem {
                    name: f["name"].as_str().unwrap_or("").to_string(),
                    path: f["path"].as_str().unwrap_or("").to_string(),
                    bytes: f["bytes"].as_u64().unwrap_or(0),
                    mb: f["mb"].as_f64().unwrap_or(0.0),
                    category: f["category"].as_str().unwrap_or("Other").to_string(),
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
                .take(30)
                .collect()
        })
        .unwrap_or_default();

    AtlasSnapshot {
        summary,
        drives,
        categories,
        largest_dirs,
        largest_files,
        duplicate_groups,
        history,
        settings,
        ai_config,
        server_connected,
    }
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

/// Maximum cleaner rows rendered per category before the user clicks "Show all" (UI-06).
pub const CLEANER_INITIAL_LIMIT: usize = 15;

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
            if tier_ok
                && item.blocked_reason.is_none()
                && !item.info_only
                && !item.requires_admin
                && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir")
            {
                selected.insert(item.path.clone());
            }
        }
    }
    selected
}

pub fn run_cleaners_scan() -> Result<AllCleanersReport, String> {
    scan_cleaners(None, &CleanerOptions::default())
}

pub fn run_full_storage_scan(data_dir: &Path) -> Result<String, String> {
    run_storage_scan(data_dir, |_| {})?;
    let _ = atlas_scanner::collectors::collect_classify_and_plan(data_dir, &|_| {});
    Ok("Storage scan completed and datasets refreshed.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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

        // Unexpanded: only first 15 rows considered, and blocked item #0 is excluded -> 14 selected
        let collapsed = select_visible_cleaner_paths(&report, &HashSet::new(), true);
        assert_eq!(collapsed.len(), 14);
        assert!(!collapsed.contains(r"C:\Temp\f0.tmp"));
        assert!(!collapsed.contains(r"C:\Temp\f15.tmp"));

        // Expanded: all 20 rows considered minus blocked item #0 -> 19 selected
        let expanded = select_visible_cleaner_paths(
            &report,
            &HashSet::from(["Temp".to_string()]),
            false,
        );
        assert_eq!(expanded.len(), 19);
        assert!(expanded.contains(r"C:\Temp\f19.tmp"));
    }
}
