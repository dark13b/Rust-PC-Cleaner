use super::models::{
    AtlasSnapshot, LargeFileItem, LivePathChild, LivePathInspection, RecycleExecutionOutcome,
    RecycleLogEntry, RecyclePreview,
};
use atlas_scanner::action::{
    build_duplicate_recycle_plan, build_recycle_plan_for_paths_with_data_dir,
    execute_approved_selection, PlanRoute, StoredPlan,
};
use atlas_scanner::cleaners::perceptual::{
    find_perceptual_groups, PerceptualConfig, PerceptualGroup,
};
use atlas_scanner::cleaners::{build_cleaner_plan, scan_cleaners_with_data_dir, CleanerOptions};
use atlas_scanner::journal::{restore_items, RestoreSummary};
use atlas_scanner::snapshots::{compute_snapshot_diff, DiffBaseline, SnapshotDiffResponse};
use atlas_scanner::startup::{
    export_uninstall_key_reg_backup, get_startup_overview, launch_app_uninstall,
    remove_uninstall_key_with_backup, scan_app_leftovers, scan_orphaned_uninstall_keys,
    toggle_startup_entry, undo_startup_toggle, LeftoverRegistryKey, LeftoverScanResult,
    RegBackupResult, RegRemoveResult, StartupOverview, StartupToggleResult, UninstallLaunchResult,
};
use atlas_scanner::sync::sync_after_recycle;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Builds a strictly dry-run recycle preview using ATLAS's safety engine.
pub fn preview_recycle_paths(
    data_dir: &Path,
    paths: &[String],
    source_label: &str,
) -> Result<RecyclePreview, String> {
    if paths.is_empty() {
        return Err("Select at least one item to preview.".to_string());
    }
    let (stored_plan, _) = build_recycle_plan_for_paths_with_data_dir(paths, Some(data_dir));
    Ok(summarize_recycle_preview(stored_plan, source_label))
}

/// Strict actionability predicate shared between preview and approval/execution (A06).
/// Filters out `info`-only and non-recycle items so one informational package-cache row
/// (e.g., pnpm/uv/conda) cannot trigger `WRONG_ACTION_KIND` and abort an entire batch.
pub fn is_planned_item_actionable(i: &atlas_scanner::action::PlannedItem) -> bool {
    i.blocked_reason.is_none()
        && i.exists_live
        && !i.excluded_by_rule
        && matches!(
            i.kind.as_str(),
            "recycle_file" | "recycle_dir" | "recycle_duplicate"
        )
}

/// Builds a dry-run preview directly from `atlas_scanner::cleaners::build_cleaner_plan`,
/// optionally scoped to an exact set of scanned candidate IDs / paths (A01).
pub fn preview_cleaners_plan(
    data_dir: &Path,
    category: Option<&str>,
    min_age_days: Option<u64>,
) -> Result<RecyclePreview, String> {
    let opts = CleanerOptions {
        min_age_days,
        scan_roots: Vec::new(),
    };
    let (plan, _) = build_cleaner_plan(category, &opts, Some(data_dir))?;
    let label = category
        .map(|c| format!("Cleaners ({c})"))
        .unwrap_or_else(|| "Safe Cleaners Plan".to_string());
    Ok(summarize_recycle_preview(plan, &label))
}

/// Builds a scoped dry-run preview strictly from the requested cleaner categories and/or
/// explicit file paths (e.g. from checked Cleanup Planner actions).
/// Reports per-category scan errors instead of swallowing them (A07, A34).
pub fn preview_planner_selection(
    data_dir: &Path,
    cleaner_categories: &[String],
    extra_paths: &[String],
    min_age_days: Option<u64>,
    source_label: &str,
) -> Result<RecyclePreview, String> {
    if cleaner_categories.is_empty() && extra_paths.is_empty() {
        return Err("Select at least one actionable item to preview.".to_string());
    }
    if cleaner_categories.len() == 1 && extra_paths.is_empty() {
        return preview_cleaners_plan(data_dir, Some(&cleaner_categories[0]), min_age_days);
    }

    let opts = CleanerOptions {
        min_age_days,
        scan_roots: Vec::new(),
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut paths: Vec<String> = Vec::new();
    let mut cat_errors: Vec<String> = Vec::new();
    for cat in cleaner_categories {
        match scan_cleaners_with_data_dir(Some(cat.as_str()), &opts, Some(data_dir)) {
            Ok(report) => {
                for group in &report.reports {
                    for item in &group.items {
                        if !item.info_only
                            && item.blocked_reason.is_none()
                            && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir")
                        {
                            let key = item.path.trim().to_ascii_lowercase();
                            if seen.insert(key) {
                                paths.push(item.path.clone());
                            }
                        }
                    }
                }
            }
            Err(err) => {
                cat_errors.push(format!("{cat}: {err}"));
            }
        }
    }
    for p in extra_paths {
        let key = p.trim().to_ascii_lowercase();
        if !key.is_empty() && seen.insert(key) {
            paths.push(p.clone());
        }
    }
    if paths.is_empty() {
        if !cat_errors.is_empty() {
            return Err(format!(
                "Selected cleaner categories failed to scan: {}",
                cat_errors.join("; ")
            ));
        }
        return Err(
            "No eligible executable files matched the selected planner actions.".to_string(),
        );
    }
    let mut preview = preview_recycle_paths(data_dir, &paths, source_label)?;
    for err in cat_errors {
        preview
            .blocked_reasons
            .push(format!("Category scan error ({err})"));
    }
    Ok(preview)
}

fn summarize_recycle_preview(stored_plan: StoredPlan, source_label: &str) -> RecyclePreview {
    let is_allowed = is_planned_item_actionable;
    let allowed_count = stored_plan.items.iter().filter(|i| is_allowed(i)).count();
    let blocked_count = stored_plan
        .items
        .iter()
        .filter(|i| !is_allowed(i) && i.kind != "info")
        .count();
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
        .map(|i| i.target.clone())
        .collect();
    let blocked_reasons = stored_plan
        .items
        .iter()
        .filter(|i| !is_allowed(i) && i.kind != "info")
        .map(|i| {
            let reason = i.blocked_reason.as_deref().unwrap_or(if !i.exists_live {
                "File no longer exists"
            } else if i.excluded_by_rule {
                "Excluded by user rules"
            } else {
                "Advisory / non-recycle action"
            });
            format!("{}: {}", i.target, reason)
        })
        .collect();

    RecyclePreview {
        source_label: source_label.to_string(),
        stored_plan,
        allowed_count,
        blocked_count,
        total_bytes,
        preview_paths,
        blocked_reasons,
    }
}

pub fn preview_duplicate_group_recycle(
    data_dir: &Path,
    group_hash: &str,
    selected_paths: &[String],
) -> Result<RecyclePreview, String> {
    let (plan, _) = build_duplicate_recycle_plan(data_dir, selected_paths, Some(group_hash));
    let short_hash: String = group_hash.chars().take(10).collect();
    summarize_duplicate_preview(plan, &format!("Duplicate Group {short_hash}"))
}

pub fn preview_duplicate_groups_recycle(
    data_dir: &Path,
    selections: &HashMap<String, HashSet<String>>,
) -> Result<RecyclePreview, String> {
    let group_count = selections
        .values()
        .filter(|paths| !paths.is_empty())
        .count();
    let mut paths: Vec<_> = selections.values().flatten().cloned().collect();
    paths.sort();
    paths.dedup();
    let (plan, _) = build_duplicate_recycle_plan(data_dir, &paths, None);
    summarize_duplicate_preview(plan, &format!("Duplicate Selection ({group_count} groups)"))
}

/// Previews exact duplicate selections (enforcing keep-at-least-1 via `build_duplicate_recycle_plan`)
/// combined with any selected perceptual duplicate paths.
pub fn preview_combined_duplicates_recycle(
    data_dir: &Path,
    exact_selections: &HashMap<String, HashSet<String>>,
    perceptual_selections: &HashMap<String, HashSet<String>>,
) -> Result<RecyclePreview, String> {
    let exact_count: usize = exact_selections.values().map(HashSet::len).sum();
    let perc_paths: Vec<String> = perceptual_selections.values().flatten().cloned().collect();

    if exact_count > 0 && perc_paths.is_empty() {
        return preview_duplicate_groups_recycle(data_dir, exact_selections);
    }
    if exact_count == 0 && !perc_paths.is_empty() {
        return preview_recycle_paths(data_dir, &perc_paths, "Perceptual Duplicates");
    }
    if exact_count == 0 && perc_paths.is_empty() {
        return Err("Select at least one duplicate copy to recycle.".to_string());
    }

    // Validate exact duplicates through the keep-at-least-1 duplicate plan first, then combine allowed paths.
    let exact_preview = preview_duplicate_groups_recycle(data_dir, exact_selections)?;
    let mut combined: Vec<String> = exact_preview.preview_paths;
    let mut seen: HashSet<String> = combined
        .iter()
        .map(|p| p.trim().to_ascii_lowercase())
        .collect();
    for p in perc_paths {
        if seen.insert(p.trim().to_ascii_lowercase()) {
            combined.push(p);
        }
    }
    preview_recycle_paths(data_dir, &combined, "Exact & Perceptual Duplicates")
}

fn summarize_duplicate_preview(plan: StoredPlan, label: &str) -> Result<RecyclePreview, String> {
    let preview = summarize_recycle_preview(plan, label);
    if preview.allowed_count == 0 {
        return Err(preview
            .blocked_reasons
            .first()
            .cloned()
            .unwrap_or_else(|| "Select at least one duplicate copy to recycle.".to_string()));
    }
    Ok(preview)
}

/// Executes an approved dry-run plan into the Windows Recycle Bin with full journal recording,
/// structured per-item failure logs, estimated vs measured MB, and live dataset synchronization.
#[allow(dead_code)]
pub fn execute_recycle_preview(
    data_dir: &Path,
    preview: &RecyclePreview,
) -> Result<RecycleExecutionOutcome, String> {
    let outcome = execute_recycle_preview_with_report(data_dir, preview)?;
    if outcome.succeeded_count == 0 {
        let detail = outcome
            .logs
            .iter()
            .find(|l| !l.ok)
            .map(|l| {
                if l.target.is_empty() {
                    l.message.clone()
                } else {
                    format!("{}: {}", l.target, l.message)
                }
            })
            .unwrap_or_else(|| "Windows Recycle Bin rejected the operation.".to_string());
        return Err(format!(
            "Could not move items to Recycle Bin ({} failed): {}",
            outcome.failed_count.max(1),
            detail
        ));
    }
    Ok(outcome)
}

/// Same as `execute_recycle_preview` except returns `Ok(RecycleExecutionOutcome)` even when
/// all items failed after execution, so modals can stay open and display expandable failure logs.
pub fn execute_recycle_preview_with_report(
    data_dir: &Path,
    preview: &RecyclePreview,
) -> Result<RecycleExecutionOutcome, String> {
    let item_ids: Vec<_> = preview
        .stored_plan
        .items
        .iter()
        .filter(|i| is_planned_item_actionable(i))
        .map(|item| item.id.clone())
        .collect();
    if item_ids.is_empty() {
        return Err(
            "No eligible items in this plan (all paths blocked by safety rules).".to_string(),
        );
    }
    let estimated_mb = (preview.total_bytes as f64) / 1_048_576.0;
    let approval = preview
        .stored_plan
        .approve(
            preview.stored_plan.plan_id(),
            &item_ids,
            PlanRoute::Recycle,
            data_dir,
        )
        .map_err(|err| err.message)?;
    let result = execute_approved_selection(approval);
    if let Some(message) = result["error"].as_str() {
        return Err(message.to_string());
    }
    let succeeded = result["succeeded"].as_u64().unwrap_or(0);
    let failed = result["failed"].as_u64().unwrap_or(0);
    let freed_mb = result["measured_freed_mb"]
        .as_f64()
        .or_else(|| result["freed_mb"].as_f64())
        .unwrap_or(0.0);

    let mut succeeded_paths: Vec<String> = Vec::new();
    let mut failure_reasons: Vec<String> = Vec::new();
    let mut log_entries: Vec<RecycleLogEntry> = Vec::new();
    if let Some(logs) = result["logs"].as_array() {
        for entry in logs {
            let target = entry["target"].as_str().unwrap_or("").to_string();
            let ok = entry["ok"].as_bool().unwrap_or(false);
            let msg = entry["message"]
                .as_str()
                .unwrap_or(if ok {
                    "Moved to Recycle Bin"
                } else {
                    "Failed to move item to Recycle Bin"
                })
                .to_string();
            let item_freed_mb = entry["freed_mb"].as_f64();
            if ok {
                if !target.is_empty() {
                    succeeded_paths.push(target.clone());
                }
            } else if target.is_empty() {
                failure_reasons.push(msg.clone());
            } else {
                failure_reasons.push(format!("{}: {}", target, msg));
            }
            log_entries.push(RecycleLogEntry {
                target,
                ok,
                message: msg,
                freed_mb: item_freed_mb,
            });
        }
    }

    let sync_warning = if !succeeded_paths.is_empty() {
        let sync_res = sync_after_recycle(&succeeded_paths, data_dir);
        detect_sync_warning(&sync_res)
    } else {
        None
    };

    let sync_note = sync_warning
        .as_deref()
        .map(|w| {
            format!(
                " Warning: dataset sync failed ({}) — press Reload (Ctrl+R) to refresh.",
                w
            )
        })
        .unwrap_or_default();

    let summary_message = if succeeded == 0 {
        let detail = failure_reasons
            .first()
            .cloned()
            .unwrap_or_else(|| "Windows Recycle Bin rejected the operation.".to_string());
        format!(
            "Could not move items to Recycle Bin ({} failed): {}",
            failed.max(1),
            detail
        )
    } else if failed > 0 {
        let detail = failure_reasons
            .first()
            .map(|r| format!(" First error: {}", r))
            .unwrap_or_default();
        format!(
            "Moved {} item(s) to Recycle Bin ({:.1} MB reclaimed, {} failed).{} Undo is available in History.{}",
            succeeded, freed_mb, failed, detail, sync_note
        )
    } else {
        format!(
            "Moved {} item(s) to Recycle Bin ({:.1} MB reclaimed). Undo is available in History.{}",
            succeeded, freed_mb, sync_note
        )
    };

    Ok(RecycleExecutionOutcome {
        succeeded_paths,
        succeeded_count: succeeded,
        failed_count: failed,
        estimated_mb,
        measured_freed_mb: freed_mb,
        logs: log_entries,
        summary_message,
        sync_warning,
    })
}

pub fn undo_session(data_dir: &Path, session_id: &str) -> Result<RestoreSummary, String> {
    restore_items(data_dir, Some(session_id), None)
}

pub fn undo_single_item(data_dir: &Path, item_id: &str) -> Result<RestoreSummary, String> {
    let ids = vec![item_id.to_string()];
    restore_items(data_dir, None, Some(&ids))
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

// --- Perceptual Media wrapper ---

pub fn scan_perceptual_media(roots: &[PathBuf], cfg: &PerceptualConfig) -> Vec<PerceptualGroup> {
    let resolved_roots: Vec<PathBuf> = if !roots.is_empty() {
        roots.to_vec()
    } else {
        let mut defaults = Vec::new();
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let base = PathBuf::from(profile);
            for sub in ["Pictures", "Downloads", "Desktop", "Videos"] {
                let p = base.join(sub);
                if p.is_dir() {
                    defaults.push(p);
                }
            }
        }
        defaults
    };
    if resolved_roots.is_empty() {
        return Vec::new();
    }
    find_perceptual_groups(&resolved_roots, cfg)
}

// --- Snapshot Diff ("What Grew") wrapper ---

pub fn load_snapshot_diff(data_dir: &Path, baseline: DiffBaseline) -> SnapshotDiffResponse {
    compute_snapshot_diff(data_dir, baseline)
}

// --- Startup & Uninstaller wrappers ---

pub fn load_startup_overview() -> StartupOverview {
    get_startup_overview()
}

pub fn toggle_startup_item(
    data_dir: &Path,
    scope: &str,
    name: &str,
    enable: bool,
) -> Result<StartupToggleResult, String> {
    toggle_startup_entry(data_dir, scope, name, enable)
}

pub fn undo_startup_item(data_dir: &Path, item_id: &str) -> Result<StartupToggleResult, String> {
    undo_startup_toggle(data_dir, item_id)
}

pub fn launch_uninstaller(
    data_dir: &Path,
    hive: &str,
    subkey: &str,
) -> Result<UninstallLaunchResult, String> {
    launch_app_uninstall(data_dir, hive, subkey)
}

pub fn scan_leftovers_for_app(
    data_dir: &Path,
    app_name: &str,
    publisher: Option<&str>,
) -> LeftoverScanResult {
    scan_app_leftovers(data_dir, app_name, publisher)
}

pub fn scan_orphaned_registry_keys(filter: Option<&str>) -> Vec<LeftoverRegistryKey> {
    scan_orphaned_uninstall_keys(filter)
}

pub fn export_reg_key_backup(
    data_dir: &Path,
    hive: &str,
    subkey: &str,
) -> Result<RegBackupResult, String> {
    export_uninstall_key_reg_backup(data_dir, hive, subkey)
}

pub fn remove_reg_key_with_backup(
    data_dir: &Path,
    hive: &str,
    subkey: &str,
) -> Result<RegRemoveResult, String> {
    remove_uninstall_key_with_backup(data_dir, hive, subkey)
}

// --- Live Disk Inspector & Directory Children ---

fn format_system_time(st: SystemTime) -> Option<String> {
    let secs = st.duration_since(UNIX_EPOCH).ok()?.as_secs();
    // Simple UTC YYYY-MM-DD HH:MM UTC formatter without extra crates
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    // Civil date from Unix days (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    Some(format!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02} UTC"))
}

pub fn inspect_live_path(path: &str) -> LivePathInspection {
    inspect_live_path_capped(path, 500)
}

/// Complete directory listing for Smart Organizer without the 120-entry pre-sort truncation (A37).
pub fn inspect_live_path_complete(path: &str) -> LivePathInspection {
    inspect_live_path_capped(path, 10_000)
}

fn inspect_live_path_capped(path: &str, max_children: usize) -> LivePathInspection {
    let trimmed = path.trim();
    let p = Path::new(trimmed);
    let parent_path = p.parent().map(|par| par.to_string_lossy().to_string());
    let meta = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) => {
            return LivePathInspection {
                path: trimmed.to_string(),
                parent_path,
                exists: false,
                is_dir: false,
                size_bytes: 0,
                direct_item_count: 0,
                modified: None,
                created: None,
                children: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let is_dir = meta.is_dir();
    let modified = meta.modified().ok().and_then(format_system_time);
    let created = meta.created().ok().and_then(format_system_time);
    let mut direct_item_count = 0usize;
    let mut children = Vec::new();
    let mut size_bytes = if is_dir { 0 } else { meta.len() };
    let mut read_err = None;

    if is_dir {
        match fs::read_dir(p) {
            Ok(rd) => {
                // Collect entries before sorting so large directories don't drop largest files
                // via pre-sort truncation (A37), while keeping memory bounded.
                const HARD_COLLECT_CAP: usize = 20_000;
                for entry in rd.flatten() {
                    direct_item_count += 1;
                    let child_path = entry.path();
                    let child_meta = entry.metadata().ok();
                    let child_is_dir = child_meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                    let child_size = child_meta
                        .as_ref()
                        .map(|m| if child_is_dir { 0 } else { m.len() })
                        .unwrap_or(0);
                    if !child_is_dir {
                        size_bytes = size_bytes.saturating_add(child_size);
                    }
                    if children.len() < HARD_COLLECT_CAP {
                        children.push(LivePathChild {
                            name: entry.file_name().to_string_lossy().to_string(),
                            path: child_path.to_string_lossy().to_string(),
                            is_dir: child_is_dir,
                            size_bytes: child_size,
                            modified: child_meta
                                .and_then(|m| m.modified().ok())
                                .and_then(format_system_time),
                        });
                    }
                }
                children.sort_by(|a, b| {
                    b.is_dir
                        .cmp(&a.is_dir)
                        .then_with(|| b.size_bytes.cmp(&a.size_bytes))
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                if children.len() > max_children {
                    children.truncate(max_children);
                }
            }
            Err(e) => {
                read_err = Some(e.to_string());
            }
        }
    }

    LivePathInspection {
        path: trimmed.to_string(),
        parent_path,
        exists: true,
        is_dir,
        size_bytes,
        direct_item_count,
        modified,
        created,
        children,
        error: read_err,
    }
}

/// Opens a local file or folder in Windows Explorer (`/select,` for files).
pub fn open_in_explorer(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return Err("Invalid path for Explorer.".to_string());
    }
    let p = Path::new(trimmed);
    if !p.exists() {
        return Err("Path no longer exists on disk.".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("explorer.exe");
        if p.is_file() {
            cmd.arg(format!("/select,{}", trimmed));
        } else {
            cmd.arg(trimmed);
        }
        cmd.spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to launch Windows Explorer: {e}"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Explorer integration is only supported on Windows.".to_string())
    }
}

// --- Exports (CSV / JSON / Standalone HTML / PowerShell Organizer) ---

/// Neutralizes spreadsheet formula injection (DDE / `=`, `+`, `-`, `@`, `\t`, `\r`).
pub fn sanitize_csv_formula(raw: &str) -> String {
    let trimmed_start = raw.trim_start();
    if trimmed_start.starts_with(['=', '+', '-', '@'])
        || raw.starts_with('\t')
        || raw.starts_with('\r')
    {
        format!("'{raw}")
    } else {
        raw.to_string()
    }
}

fn csv_escape(raw: &str) -> String {
    let safe = sanitize_csv_formula(raw);
    format!("\"{}\"", safe.replace('"', "\"\""))
}

fn exports_dir(data_dir: &Path) -> Result<PathBuf, String> {
    let dir = data_dir.join("exports");
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create exports dir: {e}"))?;
    Ok(dir)
}

pub fn export_snapshot_json(data_dir: &Path, snap: &AtlasSnapshot) -> Result<PathBuf, String> {
    let out = exports_dir(data_dir)?.join("atlas_report_export.json");
    let payload = serde_json::json!({
        "generated_at": snap.summary.generated_at,
        "machine_name": snap.summary.machine_name,
        "os_caption": snap.summary.os_caption,
        "overall_score": snap.summary.overall_score,
        "total_capacity_gb": snap.summary.total_capacity_gb,
        "total_used_gb": snap.summary.total_used_gb,
        "total_free_gb": snap.summary.total_free_gb,
        "estimated_recoverable_gb": snap.summary.estimated_recoverable_gb,
        "drives": snap.drives.iter().map(|d| serde_json::json!({
            "root": d.root, "total_gb": d.total_gb, "used_gb": d.used_gb, "free_gb": d.free_gb, "used_pct": d.used_pct
        })).collect::<Vec<_>>(),
        "cleanup_actions_count": snap.cleanup_plan.actions.len(),
        "duplicate_groups_count": snap.duplicate_groups.len(),
    });
    let text = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
    fs::write(&out, text).map_err(|e| format!("Failed to write JSON export: {e}"))?;
    Ok(out)
}

pub fn export_cleanup_plan_csv(data_dir: &Path, snap: &AtlasSnapshot) -> Result<PathBuf, String> {
    let out = exports_dir(data_dir)?.join("atlas_cleanup_plan.csv");
    let mut lines =
        vec!["id,title,category,risk,confidence,recoverable_gb,timeline,evidence".to_string()];
    for a in &snap.cleanup_plan.actions {
        lines.push(
            [
                csv_escape(&a.id),
                csv_escape(&a.title),
                csv_escape(&a.category),
                csv_escape(&a.risk),
                csv_escape(&a.confidence),
                csv_escape(&format!("{:.3}", a.recoverable_gb)),
                csv_escape(&a.timeline),
                csv_escape(&a.evidence),
            ]
            .join(","),
        );
    }
    fs::write(&out, lines.join("\n")).map_err(|e| format!("Failed to write CSV export: {e}"))?;
    Ok(out)
}

pub fn export_files_csv(data_dir: &Path, files: &[LargeFileItem]) -> Result<PathBuf, String> {
    let out = exports_dir(data_dir)?.join("atlas_largest_files.csv");
    let mut lines = vec!["name,path,category,ext,mb,modified".to_string()];
    for f in files {
        lines.push(
            [
                csv_escape(&f.name),
                csv_escape(&f.path),
                csv_escape(&f.category),
                csv_escape(&f.ext),
                csv_escape(&format!("{:.2}", f.mb)),
                csv_escape(&f.mtime),
            ]
            .join(","),
        );
    }
    fs::write(&out, lines.join("\n")).map_err(|e| format!("Failed to write CSV export: {e}"))?;
    Ok(out)
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn export_standalone_html(data_dir: &Path, snap: &AtlasSnapshot) -> Result<PathBuf, String> {
    let out = exports_dir(data_dir)?.join("atlas_report.html");
    let mut rows = String::new();
    for d in &snap.drives {
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{:.1} GB</td><td>{:.1} GB</td><td>{:.1}%</td></tr>",
            html_escape(&d.root),
            d.used_gb,
            d.free_gb,
            d.used_pct
        ));
    }
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>ATLAS Audit Report</title>\
         <style>body{{font-family:Segoe UI,sans-serif;background:#FAF9F6;color:#0F172A;padding:24px;}}\
         .card{{background:#fff;border:1px solid #ECEAE4;border-radius:16px;padding:20px;margin-bottom:16px;}}\
         table{{width:100%;border-collapse:collapse;}}th,td{{text-align:left;padding:8px;border-bottom:1px solid #ECEAE4;}}</style>\
         </head><body><div class=\"card\"><h1>ATLAS System Intelligence Report</h1>\
         <p>{} · {} · Health Score: {:.0}/100 · Recoverable: {:.2} GB</p></div>\
         <div class=\"card\"><h2>Drives</h2><table><thead><tr><th>Drive</th><th>Used</th><th>Free</th><th>Used %</th></tr></thead>\
         <tbody>{}</tbody></table></div></body></html>",
        html_escape(&snap.summary.machine_name),
        html_escape(&snap.summary.generated_at),
        snap.summary.overall_score,
        snap.summary.estimated_recoverable_gb,
        rows
    );
    fs::write(&out, html).map_err(|e| format!("Failed to write HTML export: {e}"))?;
    Ok(out)
}

pub fn export_organizer_powershell_script(
    data_dir: &Path,
    script_body: &str,
) -> Result<PathBuf, String> {
    let out = exports_dir(data_dir)?.join("atlas_organizer_plan.ps1");
    fs::write(&out, script_body).map_err(|e| format!("Failed to write organizer script: {e}"))?;
    Ok(out)
}

fn detect_sync_warning(sync_res: &serde_json::Value) -> Option<String> {
    if let Some(err) = sync_res
        .get("error")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(err.to_string());
    }
    let removed = sync_res
        .get("removed_paths_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let updated_empty = sync_res
        .get("updated_files")
        .and_then(|v| v.as_array())
        .map(|arr| arr.is_empty())
        .unwrap_or(true);
    if removed > 0 && updated_empty {
        return Some("cached datasets could not be persisted to disk".to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use atlas_scanner::journal::read_history;

    #[test]
    fn duplicate_keep_at_least_one_guard_blocks_selecting_all_copies() {
        assert!(can_select_duplicate_copy(2, 0, false));
        assert!(!can_select_duplicate_copy(2, 1, false));
        assert!(can_select_duplicate_copy(2, 1, true));
        assert!(can_select_duplicate_copy(3, 1, false));
        assert!(!can_select_duplicate_copy(3, 2, false));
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

        let preview = preview_recycle_paths(
            &data_dir,
            std::slice::from_ref(&sample_path),
            "Storage Selection",
        )
        .expect("dry-run preview should succeed for safe temp file");
        if preview.allowed_count == 0
            && preview
                .blocked_reasons
                .iter()
                .any(|r| r.contains("Recycle Bin unavailable"))
        {
            let err = execute_recycle_preview(&data_dir, &preview)
                .expect_err("recycle execution must refuse when Recycle Bin is unavailable");
            assert!(err.contains("No eligible items"), "unexpected err: {err}");
            assert!(sample_file.exists(), "file must remain untouched");
            let _ = std::fs::remove_dir_all(&base);
            return;
        }
        assert_eq!(preview.allowed_count, 1);
        assert_eq!(preview.blocked_count, 0);
        assert_eq!(preview.preview_paths, vec![sample_path.clone()]);

        let outcome = execute_recycle_preview(&data_dir, &preview)
            .expect("recycle execution should succeed for temp file");
        assert_eq!(outcome.succeeded_paths.len(), 1);
        assert!(outcome.summary_message.contains("Moved 1 item(s)"));
        assert!(!sample_file.exists());

        let history = read_history(&data_dir, Some(10));
        assert!(history.total_sessions >= 1);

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
        std::fs::write(&copy_a, b"abc").expect("write copy_a");
        std::fs::write(&copy_b, b"abc").expect("write copy_b");
        let path_a = copy_a.to_string_lossy().to_string();
        let path_b = copy_b.to_string_lossy().to_string();

        let dups_json = serde_json::json!({
            "verified_groups": [{
                "hash_sha256": "6437b3ac38465133",
                "file_size_bytes": 3,
                "recoverable_bytes": 3,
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

        let mut one_selected = HashMap::new();
        one_selected.insert(
            "6437b3ac38465133".to_string(),
            HashSet::from([path_b.clone()]),
        );
        match preview_duplicate_groups_recycle(&data_dir, &one_selected) {
            Ok(preview) => assert_eq!(preview.allowed_count, 1),
            Err(reason) => assert!(reason.contains("Recycle Bin unavailable"), "{reason}"),
        }

        let mut both_selected = HashMap::new();
        both_selected.insert(
            "6437b3ac38465133".to_string(),
            HashSet::from([path_a.clone(), path_b.clone()]),
        );
        let err = preview_duplicate_groups_recycle(&data_dir, &both_selected)
            .expect_err("selecting all copies in a duplicate group must be rejected");
        assert!(
            err.to_ascii_lowercase().contains("last remaining copy")
                || err.to_ascii_lowercase().contains("at least one")
                || err.contains("Recycle Bin unavailable"),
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
    fn planned_item_actionable_rejects_info_and_accepts_recycle_kinds() {
        let base = std::env::temp_dir().join(format!(
            "atlas_gpui_actionable_test_{}_{}",
            std::process::id(),
            line!()
        ));
        let data_dir = base.join("data");
        let work_dir = base.join("work");
        let _ = std::fs::create_dir_all(&data_dir);
        let _ = std::fs::create_dir_all(&work_dir);
        let file = work_dir.join("sample.tmp");
        let _ = std::fs::write(&file, b"demo");
        let (mut plan, _) = build_recycle_plan_for_paths_with_data_dir(
            &[file.to_string_lossy().to_string()],
            Some(&data_dir),
        );
        let item = plan.items.first_mut().expect("planned item");
        assert!(is_planned_item_actionable(item));
        item.kind = "info".to_string();
        assert!(!is_planned_item_actionable(item));
        for kind in ["recycle_file", "recycle_dir", "recycle_duplicate"] {
            item.kind = kind.to_string();
            assert!(
                is_planned_item_actionable(item),
                "expected {kind} actionable"
            );
        }
        item.blocked_reason = Some("protected".to_string());
        assert!(!is_planned_item_actionable(item));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sanitize_csv_formula_guards_dde_prefixes() {
        assert_eq!(
            sanitize_csv_formula("=CMD|'/C calc'!A0"),
            "'=CMD|'/C calc'!A0"
        );
        assert_eq!(sanitize_csv_formula("+1+2"), "'+1+2");
        assert_eq!(sanitize_csv_formula("normal.txt"), "normal.txt");
    }

    #[test]
    fn detect_sync_warning_flags_unpersisted_or_error_sync_results() {
        assert_eq!(
            detect_sync_warning(&serde_json::json!({
                "updated_files": ["storage.json"],
                "removed_paths_count": 1
            })),
            None
        );
        assert_eq!(
            detect_sync_warning(&serde_json::json!({
                "updated_files": [],
                "removed_paths_count": 0
            })),
            None
        );
        assert!(detect_sync_warning(&serde_json::json!({
            "updated_files": [],
            "removed_paths_count": 2
        }))
        .is_some());
        assert_eq!(
            detect_sync_warning(&serde_json::json!({
                "error": "disk full"
            })),
            Some("disk full".to_string())
        );
    }
}
