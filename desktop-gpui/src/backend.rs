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
use std::collections::HashSet;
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
        .take(8)
        .map(|i| i.target.clone())
        .collect();
    let _ = plan_json;
    let blocked_reasons = stored_plan
        .items
        .iter()
        .filter(|i| !is_allowed(i))
        .take(5)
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

/// Executes an approved dry-run plan into the Windows Recycle Bin with full journal recording
/// and live dataset synchronization.
pub fn execute_recycle_preview(
    data_dir: &Path,
    preview: &RecyclePreview,
) -> Result<String, String> {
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
    let recycled_paths: Vec<String> = allowed_items.iter().map(|i| i.target.clone()).collect();
    let result = execute_plan_items_with_journal(
        allowed_items,
        Some(data_dir),
        Some(&preview.stored_plan.plan_id),
    );
    let succeeded = result["succeeded"].as_u64().unwrap_or(0);
    let failed = result["failed"].as_u64().unwrap_or(0);
    let freed_mb = result["freed_mb"].as_f64().unwrap_or(0.0);

    if succeeded > 0 {
        let _ = sync_after_recycle(&recycled_paths, data_dir);
    }

    Ok(format!(
        "Moved {} item(s) to Recycle Bin ({:.1} MB reclaimed, {} failed). Undo is available in History.",
        succeeded, freed_mb, failed
    ))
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
}
