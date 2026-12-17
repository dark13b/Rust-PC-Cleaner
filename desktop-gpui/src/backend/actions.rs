use super::models::{RecycleExecutionOutcome, RecyclePreview};
use atlas_scanner::action::{
    build_recycle_plan_for_paths_with_data_dir, execute_plan_items_with_journal,
    validate_duplicate_group_recycle,
};
use atlas_scanner::journal::{restore_items, RestoreSummary};
use atlas_scanner::sync::sync_after_recycle;
use std::collections::{HashMap, HashSet};
use std::path::Path;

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

#[cfg(test)]
mod tests {
    use super::*;
    use atlas_scanner::journal::read_history;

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
}
