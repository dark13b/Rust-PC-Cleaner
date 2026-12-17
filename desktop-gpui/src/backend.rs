use atlas_scanner::action::{
    build_recycle_plan_for_paths_with_data_dir, execute_plan_items_with_journal,
    validate_duplicate_group_recycle, StoredPlan,
};
use atlas_scanner::ai_advisor::{
    build_metadata_preview, load_ai_config, save_ai_config, AiConfig, AiConfigUpdate, LlmProvider,
    MetadataPreview,
};
use atlas_scanner::cleaners::{scan_cleaners, AllCleanersReport, CleanerOptions};
use atlas_scanner::collectors::collect_system_bootstrap;
use atlas_scanner::journal::{read_history, restore_items, HistoryResponse, RestoreSummary};
use atlas_scanner::paths::{
    ensure_writable_data_dir, is_portable_mode, resolve_data_dir_path, safe_read_json,
    set_portable_mode,
};
use atlas_scanner::platform::desktop::validate_loopback_url;
use atlas_scanner::scanner::run_storage_scan;
use atlas_scanner::settings::{
    ignore_duplicate_group, load_settings, save_settings, AtlasSettings,
};
use atlas_scanner::sync::sync_after_recycle;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// CLI configuration parsed when launching `atlas-desktop`.
#[derive(Clone, Debug)]
pub struct LaunchConfig {
    pub data_dir: PathBuf,
    pub server_url: Option<String>,
    pub focus_path: Option<String>,
}

impl LaunchConfig {
    pub fn from_args(args: &[String]) -> Self {
        let portable = args.iter().any(|a| a == "--portable") || is_portable_mode();
        if portable {
            set_portable_mode(true);
        }

        let explicit_dir = args
            .windows(2)
            .find(|w| w[0] == "--data-dir")
            .map(|w| PathBuf::from(&w[1]));

        let data_dir = explicit_dir.unwrap_or_else(|| resolve_data_dir_path(portable));
        let _ = ensure_writable_data_dir(&data_dir);

        let server_url = args
            .windows(2)
            .find(|w| w[0] == "--url")
            .map(|w| w[1].clone())
            .filter(|u| validate_loopback_url(u).is_ok());

        let focus_path = args
            .windows(2)
            .find(|w| w[0] == "--focus-path")
            .map(|w| w[1].clone());

        Self {
            data_dir,
            server_url,
            focus_path,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SummarySnapshot {
    pub generated_at: String,
    pub machine_name: String,
    pub machine_model: String,
    pub os_caption: String,
    pub overall_score: f64,
    pub drives_scanned: u64,
    pub files_inspected: u64,
    pub total_capacity_gb: f64,
    pub total_used_gb: f64,
    pub total_free_gb: f64,
    pub estimated_recoverable_gb: f64,
    pub low_risk_recoverable_gb: f64,
    pub verified_duplicate_groups: u64,
    pub verified_duplicate_files: u64,
    pub critical_issues_total: u64,
}

#[derive(Clone, Debug)]
pub struct DriveItem {
    pub root: String,
    pub total_gb: f64,
    pub used_gb: f64,
    pub free_gb: f64,
    pub used_pct: f64,
}

#[derive(Clone, Debug)]
pub struct FolderItem {
    pub path: String,
    pub bytes: u64,
    pub gb: f64,
    pub files: u64,
}

#[derive(Clone, Debug)]
pub struct CategoryItem {
    pub category: String,
    pub bytes: u64,
    pub gb: f64,
    pub count: u64,
}

#[derive(Clone, Debug)]
pub struct LargeFileItem {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub mb: f64,
    pub category: String,
}

#[derive(Clone, Debug)]
pub struct DuplicateFileEntry {
    pub name: String,
    pub path: String,
    pub is_recommended_keep: bool,
}

#[derive(Clone, Debug)]
pub struct DuplicateGroupItem {
    pub hash: String,
    pub file_size_bytes: u64,
    pub recoverable_bytes: u64,
    pub copies: usize,
    pub category: String,
    pub files: Vec<DuplicateFileEntry>,
}

#[derive(Clone, Debug)]
pub struct RecyclePreview {
    pub source_label: String,
    pub stored_plan: StoredPlan,
    pub allowed_count: usize,
    pub blocked_count: usize,
    pub total_bytes: u64,
    pub preview_paths: Vec<String>,
    pub blocked_reasons: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct RecycleExecutionOutcome {
    pub succeeded_paths: Vec<String>,
    pub summary_message: String,
}

#[derive(Clone, Debug)]
pub struct AtlasSnapshot {
    pub summary: SummarySnapshot,
    pub drives: Vec<DriveItem>,
    pub categories: Vec<CategoryItem>,
    pub largest_dirs: Vec<FolderItem>,
    pub largest_files: Vec<LargeFileItem>,
    pub duplicate_groups: Vec<DuplicateGroupItem>,
    pub history: HistoryResponse,
    pub settings: AtlasSettings,
    pub ai_config: AiConfig,
    pub server_connected: bool,
}

/// Probes `http://127.0.0.1:<port>/api/health` with a short timeout (strictly loopback).
pub fn probe_loopback_health(server_url: Option<&str>) -> bool {
    let Some(url) = server_url else {
        return false;
    };
    if validate_loopback_url(url).is_err() {
        return false;
    }
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| lower.strip_prefix("http://localhost:"));
    let Some(rest) = rest else {
        return false;
    };
    let port_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Ok(port) = rest[..port_end].parse::<u16>() else {
        return false;
    };
    let Ok(addr) = format!("127.0.0.1:{}", port).parse::<SocketAddr>() else {
        return false;
    };
    let timeout = Duration::from_millis(250);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!(
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        port
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 512];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let text = String::from_utf8_lossy(&buf[..n]);
    text.contains("200 OK") && text.contains("ok")
}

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

/// Builds a strictly dry-run recycle preview using ATLAS's safety engine.
pub fn preview_recycle_paths(
    data_dir: &Path,
    paths: &[String],
    source_label: &str,
) -> Result<RecyclePreview, String> {
    if paths.is_empty() {
        return Err("Select at least one item to preview.".to_string());
    }
    let (stored_plan, plan_json) =
        build_recycle_plan_for_paths_with_data_dir(paths, Some(data_dir));
    let is_allowed = |i: &atlas_scanner::action::PlannedItem| {
        i.blocked_reason.is_none() && i.exists_live && !i.excluded_by_rule
    };
    let allowed_count = stored_plan.items.iter().filter(|i| is_allowed(i)).count();
    let blocked_count = stored_plan.items.iter().filter(|i| !is_allowed(i)).count();
    let total_bytes: u64 = stored_plan
        .items
        .iter()
        .filter(|i| is_allowed(i))
        .map(|i| {
            i.snapshot_size_bytes
                .unwrap_or_else(|| (i.size_mb.max(0.0) * 1_048_576.0) as u64)
        })
        .sum();
    let preview_paths = stored_plan
        .items
        .iter()
        .filter(|i| is_allowed(i))
        .take(50)
        .map(|i| i.target.clone())
        .collect();
    let _ = plan_json;
    let blocked_reasons = stored_plan
        .items
        .iter()
        .filter(|i| !is_allowed(i))
        .take(20)
        .map(|i| {
            let reason = i.blocked_reason.as_deref().unwrap_or(if !i.exists_live {
                "File no longer exists"
            } else {
                "Excluded by user rules"
            });
            format!("{}: {}", i.target, reason)
        })
        .collect();

    Ok(RecyclePreview {
        source_label: source_label.to_string(),
        stored_plan,
        allowed_count,
        blocked_count,
        total_bytes,
        preview_paths,
        blocked_reasons,
    })
}

/// Validates the keep-at-least-one duplicate guard before creating a dry-run recycle preview.
pub fn preview_duplicate_group_recycle(
    data_dir: &Path,
    group_hash: &str,
    selected_paths: &[String],
) -> Result<RecyclePreview, String> {
    let validated = validate_duplicate_group_recycle(data_dir, group_hash, selected_paths)?;
    preview_recycle_paths(
        data_dir,
        &validated,
        &format!(
            "Duplicate Group {}",
            &group_hash[..group_hash.len().min(10)]
        ),
    )
}

/// Validates the keep-at-least-one duplicate guard across all selected duplicate groups
/// before creating a combined dry-run recycle preview.
pub fn preview_duplicate_groups_recycle(
    data_dir: &Path,
    selections: &HashMap<String, HashSet<String>>,
) -> Result<RecyclePreview, String> {
    let mut all_validated: Vec<String> = Vec::new();
    let mut seen_lower: HashSet<String> = HashSet::new();
    let mut group_count = 0usize;

    let mut sorted_groups: Vec<(&String, &HashSet<String>)> = selections
        .iter()
        .filter(|(_, paths)| !paths.is_empty())
        .collect();
    sorted_groups.sort_by_key(|(a, _)| *a);

    for (group_hash, paths) in sorted_groups {
        let mut selected_vec: Vec<String> = paths.iter().cloned().collect();
        selected_vec.sort();
        let validated = validate_duplicate_group_recycle(data_dir, group_hash, &selected_vec)?;
        group_count += 1;
        for p in validated {
            if seen_lower.insert(p.to_ascii_lowercase()) {
                all_validated.push(p);
            }
        }
    }

    if all_validated.is_empty() {
        return Err("Select at least one duplicate copy to recycle.".to_string());
    }

    let source_label = if group_count == 1 {
        "Duplicate Selection (1 group)".to_string()
    } else {
        format!("Duplicate Selection ({} groups)", group_count)
    };
    preview_recycle_paths(data_dir, &all_validated, &source_label)
}

/// Executes an approved dry-run plan into the Windows Recycle Bin with full journal recording
/// and live dataset synchronization.
pub fn execute_recycle_preview(
    data_dir: &Path,
    preview: &RecyclePreview,
) -> Result<RecycleExecutionOutcome, String> {
    let allowed_items: Vec<_> = preview
        .stored_plan
        .items
        .iter()
        .filter(|i| i.blocked_reason.is_none() && i.exists_live && !i.excluded_by_rule)
        .cloned()
        .collect();
    if allowed_items.is_empty() {
        return Err(
            "No eligible items in this plan (all paths blocked by safety rules).".to_string(),
        );
    }
    let result = execute_plan_items_with_journal(
        allowed_items,
        Some(data_dir),
        Some(&preview.stored_plan.plan_id),
    );
    let succeeded = result["succeeded"].as_u64().unwrap_or(0);
    let failed = result["failed"].as_u64().unwrap_or(0);
    let freed_mb = result["freed_mb"].as_f64().unwrap_or(0.0);

    let mut succeeded_paths: Vec<String> = Vec::new();
    let mut failure_reasons: Vec<String> = Vec::new();
    if let Some(logs) = result["logs"].as_array() {
        for entry in logs {
            let target = entry["target"].as_str().unwrap_or("").to_string();
            let ok = entry["ok"].as_bool().unwrap_or(false);
            if ok {
                if !target.is_empty() {
                    succeeded_paths.push(target);
                }
            } else {
                let msg = entry["message"]
                    .as_str()
                    .unwrap_or("Failed to move item to Recycle Bin");
                if target.is_empty() {
                    failure_reasons.push(msg.to_string());
                } else {
                    failure_reasons.push(format!("{}: {}", target, msg));
                }
            }
        }
    }

    if !succeeded_paths.is_empty() {
        let _ = sync_after_recycle(&succeeded_paths, data_dir);
    }

    if succeeded == 0 {
        let detail = failure_reasons
            .first()
            .cloned()
            .unwrap_or_else(|| "Windows Recycle Bin rejected the operation.".to_string());
        return Err(format!(
            "Could not move items to Recycle Bin ({} failed): {}",
            failed.max(1),
            detail
        ));
    }

    let summary_message = if failed > 0 {
        let detail = failure_reasons
            .first()
            .map(|r| format!(" First error: {}", r))
            .unwrap_or_default();
        format!(
            "Moved {} item(s) to Recycle Bin ({:.1} MB reclaimed, {} failed).{} Undo is available in History.",
            succeeded, freed_mb, failed, detail
        )
    } else {
        format!(
            "Moved {} item(s) to Recycle Bin ({:.1} MB reclaimed). Undo is available in History.",
            succeeded, freed_mb
        )
    };

    Ok(RecycleExecutionOutcome {
        succeeded_paths,
        summary_message,
    })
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

pub fn run_cleaners_scan() -> AllCleanersReport {
    scan_cleaners(None, &CleanerOptions::default())
}

pub fn run_full_storage_scan(data_dir: &Path) -> Result<String, String> {
    run_storage_scan(data_dir, |_| {})?;
    let _ = atlas_scanner::collectors::collect_classify_and_plan(data_dir, &|_| {});
    Ok("Storage scan completed and datasets refreshed.".to_string())
}

pub fn undo_session(data_dir: &Path, session_id: &str) -> Result<RestoreSummary, String> {
    restore_items(data_dir, Some(session_id), None)
}

pub fn undo_single_item(data_dir: &Path, item_id: &str) -> Result<RestoreSummary, String> {
    let ids = vec![item_id.to_string()];
    restore_items(data_dir, None, Some(&ids))
}

pub fn persist_settings(data_dir: &Path, settings: AtlasSettings) -> Result<AtlasSettings, String> {
    save_settings(data_dir, &settings)
}

pub fn ignore_dup_group(data_dir: &Path, hash: &str) -> Result<AtlasSettings, String> {
    ignore_duplicate_group(data_dir, hash)
}

pub fn toggle_ai_advisor(
    data_dir: &Path,
    enabled: bool,
    provider: LlmProvider,
) -> Result<AiConfig, String> {
    let update = AiConfigUpdate {
        enabled,
        provider,
        endpoint: None,
        model: None,
        api_key: None,
    };
    save_ai_config(data_dir, &update)
}

pub fn generate_ai_metadata_preview(paths: &[String]) -> MetadataPreview {
    build_metadata_preview(
        paths,
        Some("Explain these largest folders and recommend safe dry-run cleanup steps."),
    )
}

/// Checks if selecting `candidate_path` in a duplicate group would violate the keep-at-least-one guard.
pub fn can_select_duplicate_copy(
    total_copies: usize,
    currently_selected_in_group: usize,
    is_currently_selected: bool,
) -> bool {
    if is_currently_selected {
        true
    } else {
        currently_selected_in_group + 1 < total_copies
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_keep_at_least_one_guard_blocks_selecting_all_copies() {
        // 2 copies: can select 1, cannot select 2nd
        assert!(can_select_duplicate_copy(2, 0, false));
        assert!(!can_select_duplicate_copy(2, 1, false));
        // Can always deselect an already selected copy
        assert!(can_select_duplicate_copy(2, 1, true));
        // 3 copies: can select up to 2
        assert!(can_select_duplicate_copy(3, 1, false));
        assert!(!can_select_duplicate_copy(3, 2, false));
    }

    #[test]
    fn launch_config_rejects_non_loopback_server_url() {
        let args = vec![
            "atlas-desktop".to_string(),
            "--url".to_string(),
            "https://evil.example.com".to_string(),
        ];
        let cfg = LaunchConfig::from_args(&args);
        assert!(cfg.server_url.is_none());
    }

    #[test]
    fn launch_config_accepts_loopback_server_url() {
        let args = vec![
            "atlas-desktop".to_string(),
            "--url".to_string(),
            "http://127.0.0.1:8742".to_string(),
        ];
        let cfg = LaunchConfig::from_args(&args);
        assert_eq!(cfg.server_url.as_deref(), Some("http://127.0.0.1:8742"));
    }

    #[test]
    fn preview_recycle_paths_blocks_protected_system_paths() {
        let temp_dir = std::env::temp_dir().join("atlas_gpui_test_safety");
        let _ = std::fs::create_dir_all(&temp_dir);
        let preview = preview_recycle_paths(
            &temp_dir,
            &[r"C:\Windows\System32".to_string()],
            "Safety Test",
        )
        .expect("preview should return plan with blocked item");
        assert_eq!(preview.allowed_count, 0);
        assert_eq!(preview.blocked_count, 1);
    }

    #[test]
    fn selection_to_dry_run_to_recycle_execution_moves_temp_file_and_journals() {
        let unique = format!(
            "atlas_gpui_recycle_e2e_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let base = std::env::temp_dir().join(unique);
        let data_dir = base.join("data");
        let target_dir = base.join("files");
        std::fs::create_dir_all(&data_dir).expect("create temp data_dir");
        std::fs::create_dir_all(&target_dir).expect("create temp files dir");

        let sample_file = target_dir.join("deletable_sample.txt");
        std::fs::write(&sample_file, b"atlas gpui recycle verification payload")
            .expect("write sample file");
        let sample_path = sample_file.to_string_lossy().to_string();

        // 1. Selection -> Dry-Run Preview
        let preview = preview_recycle_paths(
            &data_dir,
            std::slice::from_ref(&sample_path),
            "Storage Selection",
        )
        .expect("dry-run preview should succeed for safe temp file");
        assert_eq!(preview.allowed_count, 1);
        assert_eq!(preview.blocked_count, 0);
        assert_eq!(preview.preview_paths, vec![sample_path.clone()]);

        // 2. Confirm -> Recycle Bin execution with journal
        let outcome = execute_recycle_preview(&data_dir, &preview)
            .expect("recycle execution should succeed for temp file");
        assert_eq!(outcome.succeeded_paths.len(), 1);
        assert!(
            outcome.summary_message.contains("Moved 1 item(s)"),
            "unexpected summary: {}",
            outcome.summary_message
        );
        assert!(
            !sample_file.exists(),
            "recycled file should no longer exist at original path"
        );

        let history = read_history(&data_dir, Some(10));
        assert!(
            history.total_sessions >= 1,
            "recycle execution must record a session in journal.jsonl"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn preview_duplicate_groups_recycle_enforces_keep_at_least_one() {
        let unique = format!(
            "atlas_gpui_dup_guard_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let base = std::env::temp_dir().join(unique);
        let data_dir = base.join("data");
        let files_dir = base.join("dups");
        std::fs::create_dir_all(&data_dir).expect("create data_dir");
        std::fs::create_dir_all(&files_dir).expect("create dups dir");

        let copy_a = files_dir.join("copy_a.bin");
        let copy_b = files_dir.join("copy_b.bin");
        std::fs::write(&copy_a, b"duplicate bytes").expect("write copy_a");
        std::fs::write(&copy_b, b"duplicate bytes").expect("write copy_b");
        let path_a = copy_a.to_string_lossy().to_string();
        let path_b = copy_b.to_string_lossy().to_string();

        let dups_json = serde_json::json!({
            "verified_groups": [{
                "hash_sha256": "abc123deadbeef",
                "file_size_bytes": 15,
                "recoverable_bytes": 15,
                "category": "Other",
                "files": [
                    {"name": "copy_a.bin", "path": path_a, "is_recommended_keep": true},
                    {"name": "copy_b.bin", "path": path_b, "is_recommended_keep": false}
                ]
            }]
        });
        std::fs::write(
            data_dir.join("duplicates.json"),
            serde_json::to_string_pretty(&dups_json).unwrap(),
        )
        .expect("write duplicates.json");

        // Selecting 1 of 2 copies is allowed
        let mut one_selected = HashMap::new();
        one_selected.insert(
            "abc123deadbeef".to_string(),
            HashSet::from([path_b.clone()]),
        );
        let ok_preview = preview_duplicate_groups_recycle(&data_dir, &one_selected)
            .expect("1 of 2 duplicate copies must be allowed");
        assert_eq!(ok_preview.allowed_count, 1);

        // Selecting all copies must be blocked by keep-at-least-one guard
        let mut both_selected = HashMap::new();
        both_selected.insert(
            "abc123deadbeef".to_string(),
            HashSet::from([path_a.clone(), path_b.clone()]),
        );
        let err = preview_duplicate_groups_recycle(&data_dir, &both_selected)
            .expect_err("selecting all copies in a duplicate group must be rejected");
        assert!(
            err.to_ascii_lowercase().contains("last remaining copy")
                || err.to_ascii_lowercase().contains("at least one"),
            "unexpected error: {}",
            err
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn execute_recycle_preview_returns_error_when_nothing_eligible() {
        let temp_dir = std::env::temp_dir().join("atlas_gpui_test_blocked_exec");
        let _ = std::fs::create_dir_all(&temp_dir);
        let preview = preview_recycle_paths(
            &temp_dir,
            &[r"C:\Windows\System32".to_string()],
            "Blocked Test",
        )
        .expect("preview builds");
        let err = execute_recycle_preview(&temp_dir, &preview)
            .expect_err("executing a fully blocked plan must return Err");
        assert!(err.contains("No eligible items"));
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
}
