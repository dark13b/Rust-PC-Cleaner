use super::duplicate_proof::{RecycleLock, RecycleScope, DUPLICATE_ACTION};
use super::git_safety::{list_safe_merged_branches, validate_safe_branch_delete};
use super::plan_types::{load_json, PlannedItem};
use super::receipts::{
    self, with_receipt_classified_outcome, EffectError, OperationRecord, OperationState,
};
use super::recycle::{
    is_allowlisted_cache_dir, query_volume_free_bytes, recycle_canonical_target,
    target_still_intact,
};
use crate::journal::{self, JournalRecord};
use crate::safety::{
    check_deletable_with_context, check_path_syntactic, extract_volume_root, normalize_path_lower,
    to_win32_path, SafetyContext,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Instant;

#[cfg(test)]
pub(crate) fn execute_plan_items(items: Vec<PlannedItem>) -> Value {
    execute_plan_items_with_journal(items, None, None, None)
}

type ApprovalCheck<'a> = &'a dyn Fn(&PlannedItem) -> Option<String>;

pub(super) fn execute_plan_items_with_journal(
    items: Vec<PlannedItem>,
    data_dir: Option<&Path>,
    plan_id: Option<&str>,
    check_approval: Option<ApprovalCheck<'_>>,
) -> Value {
    let t0 = Instant::now();
    let session_id = journal::new_session_id();
    let mut operation_record: Option<OperationRecord> = None;
    if let (Some(dir), Some(id)) = (data_dir, plan_id) {
        match journal::reserve_plan_execution(dir, id) {
            Ok(()) => match receipts::record_operation_in_flight(dir, id, "cleanup_plan") {
                Ok(rec) => operation_record = Some(rec),
                Err(err) => {
                    return json!({
                        "session_id": session_id,
                        "operation_id": receipts::operation_id_for_plan(id),
                        "operation_state": "aborted_clean",
                        "replayed": false,
                        "succeeded": 0,
                        "failed": items.len(),
                        "logs": [],
                        "recycled_paths": [],
                        "error": format!("Operation state storage unavailable: {}", err),
                    });
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Some(recorded) = receipts::lookup_recorded_operation_result(dir, id) {
                    return recorded;
                }
                return json!({
                    "session_id": session_id,
                    "operation_id": receipts::operation_id_for_plan(id),
                    "operation_state": "uncertain",
                    "replayed": true,
                    "succeeded": 0,
                    "failed": items.len(),
                    "logs": [],
                    "recycled_paths": [],
                    "error": format!("Plan execution reservation failed: {}", error),
                });
            }
            Err(error) => {
                return json!({
                    "session_id": session_id,
                    "operation_id": receipts::operation_id_for_plan(id),
                    "operation_state": "aborted_clean",
                    "replayed": false,
                    "succeeded": 0,
                    "failed": items.len(),
                    "logs": [],
                    "recycled_paths": [],
                    "error": format!("Plan execution reservation failed: {}", error),
                });
            }
        }
    }
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut has_uncertain = false;
    let mut freed_mb = 0.0f64;
    let mut estimated_freed_bytes = 0u64;
    let mut logs: Vec<Value> = Vec::new();
    let mut recycled_paths: Vec<String> = Vec::new();
    let safety_ctx = SafetyContext::for_data_dir(data_dir);

    let recycle_lock = items
        .iter()
        .any(|item| {
            matches!(
                item.kind.as_str(),
                "recycle_file"
                    | "recycle_dir"
                    | DUPLICATE_ACTION
                    | "git_worktree_remove"
                    | "run_cache_clean"
            )
        })
        .then(RecycleLock::acquire)
        .transpose();
    let has_duplicate_actions = items.iter().any(|item| item.kind == DUPLICATE_ACTION);
    let duplicate_report = has_duplicate_actions.then(|| {
        data_dir
            .map(|dir| load_json(dir, "duplicates.json"))
            .unwrap_or_default()
    });
    let duplicate_scope = has_duplicate_actions.then(|| RecycleScope::new(&items));

    let log_journal = |action_kind: &str,
                       original_path: String,
                       size: u64,
                       mtime: Option<u64>,
                       result: &str,
                       error: Option<String>| {
        if let Some(dir) = data_dir {
            let _ = journal::append_record(
                dir,
                &JournalRecord {
                    item_id: journal::new_item_id(),
                    session_id: session_id.clone(),
                    timestamp: journal::now_rfc3339(),
                    action_kind: action_kind.to_string(),
                    original_path,
                    size,
                    mtime,
                    plan_id: plan_id.map(str::to_string),
                    result: result.to_string(),
                    error,
                    restored_path: None,
                    restored_item_id: None,
                },
            );
        }
    };

    let record_recycle_success =
        |kind: &str, path: &str, size: u64, mtime: Option<u64>, ts: String| -> Result<(), String> {
            let dir = data_dir.ok_or("A data directory is required for the journal")?;
            journal::append_record(
                dir,
                &JournalRecord {
                    item_id: journal::new_item_id(),
                    session_id: session_id.clone(),
                    timestamp: ts,
                    action_kind: kind.to_string(),
                    original_path: path.to_string(),
                    size,
                    mtime,
                    plan_id: plan_id.map(str::to_string),
                    result: "ok".to_string(),
                    error: None,
                    restored_path: None,
                    restored_item_id: None,
                },
            )
            .map_err(|e| format!("Recycle completed but journal could not be persisted: {e}"))
        };

    // Snapshot disk free space per volume before execution
    let mut volume_free_before: HashMap<String, u64> = HashMap::new();
    for it in &items {
        let path_part = it.target.split("||").next().unwrap_or(&it.target);
        let norm = normalize_path_lower(path_part);
        if let Some(vol) = extract_volume_root(&norm) {
            if let Some(bytes) = query_volume_free_bytes(&vol) {
                volume_free_before.entry(vol).or_insert(bytes);
            }
        }
    }

    // B14: Initialize COM once for the entire batch so per-item recycle calls reuse the
    // apartment instead of tearing down and reinitializing COM on every file.
    let _batch_com = items
        .iter()
        .any(|it| {
            matches!(
                it.kind.as_str(),
                "recycle_file" | "recycle_dir" | DUPLICATE_ACTION
            )
        })
        .then(super::recycle::ComGuard::init)
        .and_then(Result::ok);

    // WS12 item 2: Each item runs isolated; a failure on one item NEVER aborts the remaining items.
    for it in items {
        if it.kind == "info" {
            continue;
        }

        if let Some(msg) = it
            .blocked_reason
            .clone()
            .or_else(|| check_approval.and_then(|check| check(&it)))
            .or_else(|| {
                (it.excluded_by_rule || !it.exists_live)
                    .then(|| "Item was excluded or missing in the reviewed preview".to_string())
            })
        {
            failed += 1;
            log_journal(
                &it.kind,
                it.target.clone(),
                0,
                None,
                "blocked",
                Some(msg.clone()),
            );
            logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": msg}));
            continue;
        }

        if let Err(message) = &recycle_lock {
            failed += 1;
            logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": message}));
            continue;
        }

        match it.kind.as_str() {
            "recycle_file" | "recycle_dir" | DUPLICATE_ACTION => {
                if let Some(message) = it.blocked_reason.as_ref() {
                    failed += 1;
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "blocked",
                        Some(message.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": message}),
                    );
                    continue;
                }
                let target_trimmed = it.target.trim();
                if target_trimmed.is_empty() {
                    failed += 1;
                    let msg = "Blocked: Empty Path".to_string();
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "blocked",
                        Some(msg.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                    );
                    continue;
                }
                if let Some(reason) = check_path_syntactic(target_trimmed) {
                    failed += 1;
                    let msg = format!("Blocked: {}", reason.message);
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "blocked",
                        Some(msg.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                    );
                    continue;
                }
                let path_obj = Path::new(target_trimmed);
                if fs::symlink_metadata(to_win32_path(path_obj)).is_err() {
                    failed += 1;
                    let msg = "Already deleted / not found".to_string();
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "error",
                        Some(msg.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                    );
                    continue;
                }

                // Re-validate safety via safety::check_deletable_with_context (enforces user exclusions too)
                let canonical = match check_deletable_with_context(path_obj, &safety_ctx) {
                    Ok(c) => c,
                    Err(reason) => {
                        failed += 1;
                        let msg = format!("Blocked: {}", reason.message);
                        log_journal(
                            &it.kind,
                            it.target.clone(),
                            0,
                            None,
                            "blocked",
                            Some(msg.clone()),
                        );
                        logs.push(
                            json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                        );
                        continue;
                    }
                };

                let canon_str = canonical.canonical_path.to_string_lossy().to_string();

                // TOCTOU re-validation: verify size & mtime haven't changed since planning
                if let Some(expected_sz) = it.snapshot_size_bytes {
                    if !canonical.is_dir && canonical.size_bytes != expected_sz {
                        failed += 1;
                        let msg =
                            "Blocked: file size changed since plan was created (please re-plan)"
                                .to_string();
                        log_journal(
                            &it.kind,
                            canon_str,
                            canonical.size_bytes,
                            canonical.mtime_secs,
                            "blocked",
                            Some(msg.clone()),
                        );
                        logs.push(json!({
                            "id": it.id,
                            "target": it.target,
                            "ok": false,
                            "message": msg
                        }));
                        continue;
                    }
                }
                if let Some(expected_mtime) = it.snapshot_mtime_secs {
                    if canonical.mtime_secs != Some(expected_mtime) {
                        failed += 1;
                        let msg =
                            "Blocked: item was modified since plan was created (please re-plan)"
                                .to_string();
                        log_journal(
                            &it.kind,
                            canon_str,
                            canonical.size_bytes,
                            canonical.mtime_secs,
                            "blocked",
                            Some(msg.clone()),
                        );
                        logs.push(json!({
                            "id": it.id,
                            "target": it.target,
                            "ok": false,
                            "message": msg
                        }));
                        continue;
                    }
                }

                let duplicate_guard = if it.kind == DUPLICATE_ACTION || it.category == "Duplicates"
                {
                    let verified = it
                        .duplicate_proof
                        .as_ref()
                        .zip(duplicate_report.as_ref())
                        .zip(duplicate_scope.as_ref())
                        .ok_or_else(|| {
                            it.blocked_reason.clone().unwrap_or_else(|| {
                                "Missing live duplicate evidence. Create a new preview.".to_string()
                            })
                        })
                        .and_then(|((proof, report), scope)| {
                            proof.verify_live(
                                target_trimmed,
                                &canonical.canonical_path,
                                report,
                                scope,
                            )
                        });
                    match verified {
                        Ok(handles) => Some(handles),
                        Err(message) => {
                            failed += 1;
                            log_journal(
                                &it.kind,
                                canon_str,
                                canonical.size_bytes,
                                canonical.mtime_secs,
                                "blocked",
                                Some(message.clone()),
                            );
                            logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": message}));
                            continue;
                        }
                    }
                } else {
                    None
                };
                let before_ts = journal::now_rfc3339();
                let recycled =
                    with_receipt_classified_outcome(data_dir, "recycle", &canon_str, || {
                        if data_dir.is_none() {
                            return Err(EffectError::CleanAbort(
                                "A data directory is required for the journal".to_string(),
                            ));
                        }
                        if let Err(err) = recycle_canonical_target(&canonical) {
                            return Err(if target_still_intact(&canonical) {
                                EffectError::CleanAbort(err)
                            } else {
                                EffectError::Uncertain(err)
                            });
                        }
                        record_recycle_success(
                            &it.kind,
                            &canon_str,
                            canonical.size_bytes,
                            canonical.mtime_secs,
                            before_ts.clone(),
                        )
                        .map_err(EffectError::Uncertain)
                    });
                // The survivor cannot be opened for a write or delete during the recycle effect.
                drop(duplicate_guard);
                match recycled {
                    Ok(()) => {
                        recycled_paths.push(canon_str.clone());
                        succeeded += 1;
                        estimated_freed_bytes =
                            estimated_freed_bytes.saturating_add(canonical.size_bytes);
                        freed_mb += it.size_mb;
                        logs.push(json!({"id": it.id, "target": it.target, "ok": true, "message": format!("Moved to Recycle Bin ({:.2} MB)", it.size_mb)}));
                    }
                    Err(err) => {
                        if matches!(err, EffectError::Uncertain(_)) {
                            has_uncertain = true;
                        }
                        let mut e = err.into_message();
                        let locks = crate::platform::file_locks::inspect_locking_processes(
                            &canonical.canonical_path,
                        );
                        let locked_by: Vec<String> = locks
                            .iter()
                            .map(|l| format!("{} (PID {})", l.app_name, l.pid))
                            .collect();
                        if !locked_by.is_empty() {
                            e = format!("{e} (Locked by: {})", locked_by.join(", "));
                        }
                        failed += 1;
                        log_journal(
                            &it.kind,
                            canon_str,
                            canonical.size_bytes,
                            canonical.mtime_secs,
                            "error",
                            Some(e.clone()),
                        );
                        let mut log_entry =
                            json!({"id": it.id, "target": it.target, "ok": false, "message": e});
                        if !locked_by.is_empty() {
                            log_entry["locked_by"] = json!(locked_by);
                        }
                        logs.push(log_entry);
                    }
                }
            }
            "git_worktree_remove" => {
                let parts: Vec<&str> = it.target.splitn(2, "||").collect();
                if parts.len() != 2 {
                    failed += 1;
                    let msg = "Invalid git_worktree_remove target format".to_string();
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "error",
                        Some(msg.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                    );
                    continue;
                }
                let (repo, wt_path) = (parts[0].trim(), parts[1].trim());
                match crate::project_guard::remove_worktree_safely_with_data_dir(
                    repo, wt_path, data_dir,
                ) {
                    Ok(()) => {
                        succeeded += 1;
                        freed_mb += it.size_mb;
                        log_journal(&it.kind, wt_path.to_string(), 0, None, "ok", None);
                        logs.push(json!({"id": it.id, "target": wt_path, "ok": true, "message": "Removed clean Git worktree safely"}));
                    }
                    Err(reason) => {
                        failed += 1;
                        let br = reason.to_block_reason();
                        let msg = format!("Blocked: {}", br.message);
                        log_journal(
                            &it.kind,
                            wt_path.to_string(),
                            0,
                            None,
                            "blocked",
                            Some(msg.clone()),
                        );
                        logs.push(
                            json!({"id": it.id, "target": wt_path, "ok": false, "message": msg}),
                        );
                    }
                }
            }
            "git_branch_delete" => {
                let parts: Vec<&str> = it.target.splitn(2, "||").collect();
                if parts.len() != 2 {
                    failed += 1;
                    let msg = "Invalid git_branch_delete target format (expected repo||branch)"
                        .to_string();
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "error",
                        Some(msg.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                    );
                    continue;
                }
                let (repo, branch) = (parts[0].trim(), parts[1].trim());
                if let Err(reason) = validate_safe_branch_delete(repo, branch) {
                    failed += 1;
                    let msg = format!("Blocked: {}", reason);
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "blocked",
                        Some(msg.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                    );
                    continue;
                }
                let repo_path = Path::new(repo);
                if !repo_path.exists() {
                    failed += 1;
                    let msg = "Repository path not found".to_string();
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "error",
                        Some(msg.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                    );
                    continue;
                }
                let safe_merged = list_safe_merged_branches(repo_path);
                if !safe_merged.iter().any(|b| b == branch) {
                    failed += 1;
                    let msg =
                        "Blocked: working tree is dirty or branch is not safely merged into HEAD"
                            .to_string();
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "blocked",
                        Some(msg.clone()),
                    );
                    logs.push(
                        json!({"id": it.id, "target": it.target, "ok": false, "message": msg}),
                    );
                    continue;
                }
                // Strictly execute `git branch -d -- <branch>` (NEVER `-D`) with bounded timeout & non-interactive env.
                let out = crate::project_guard::run_git_output(
                    repo_path,
                    &["branch", "-d", "--", branch],
                );
                match out {
                    Some(o) if o.status.success() => {
                        succeeded += 1;
                        log_journal(
                            &it.kind,
                            format!("{} ({})", repo, branch),
                            0,
                            None,
                            "ok",
                            None,
                        );
                        logs.push(json!({"id": it.id, "target": format!("{} ({})", repo, branch), "ok": true, "message": format!("Safely deleted merged local branch '{}' via `git branch -d`", branch)}));
                    }
                    Some(o) => {
                        failed += 1;
                        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                        log_journal(
                            &it.kind,
                            format!("{} ({})", repo, branch),
                            0,
                            None,
                            "error",
                            Some(err.clone()),
                        );
                        logs.push(json!({"id": it.id, "target": format!("{} ({})", repo, branch), "ok": false, "message": err}));
                    }
                    None => {
                        failed += 1;
                        let err = "Failed or timed out executing `git branch -d`".to_string();
                        log_journal(
                            &it.kind,
                            format!("{} ({})", repo, branch),
                            0,
                            None,
                            "error",
                            Some(err.clone()),
                        );
                        logs.push(json!({"id": it.id, "target": format!("{} ({})", repo, branch), "ok": false, "message": err}));
                    }
                }
            }
            "run_cache_clean" => {
                let target_path = Path::new(it.target.trim());
                if !is_allowlisted_cache_dir(target_path) {
                    failed += 1;
                    let msg =
                        "Blocked: run_cache_clean target is not in the server cache allowlist"
                            .to_string();
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "blocked",
                        Some(msg.clone()),
                    );
                    logs.push(json!({
                        "id": it.id,
                        "target": it.target,
                        "ok": false,
                        "message": msg
                    }));
                    continue;
                }
                let mut cleared = 0usize;
                let mut child_failed = 0usize;
                let mut cleared_bytes = 0u64;
                match fs::read_dir(target_path) {
                    Ok(rd) => {
                        for entry in rd.take(300) {
                            let entry = match entry {
                                Ok(entry) => entry,
                                Err(_) => {
                                    child_failed += 1;
                                    continue;
                                }
                            };
                            let p = entry.path();
                            if let Ok(target) = check_deletable_with_context(&p, &safety_ctx) {
                                if !target.is_dir {
                                    let canon_str =
                                        target.canonical_path.to_string_lossy().to_string();
                                    let before_ts = journal::now_rfc3339();
                                    match with_receipt_classified_outcome(
                                        data_dir,
                                        "recycle",
                                        &canon_str,
                                        || {
                                            if data_dir.is_none() {
                                                return Err(EffectError::CleanAbort(
                                                    "A data directory is required for the journal"
                                                        .to_string(),
                                                ));
                                            }
                                            if let Err(err) = recycle_canonical_target(&target) {
                                                return Err(if target_still_intact(&target) {
                                                    EffectError::CleanAbort(err)
                                                } else {
                                                    EffectError::Uncertain(err)
                                                });
                                            }
                                            record_recycle_success(
                                                "run_cache_clean_item",
                                                &canon_str,
                                                target.size_bytes,
                                                target.mtime_secs,
                                                before_ts.clone(),
                                            )
                                            .map_err(EffectError::Uncertain)
                                        },
                                    ) {
                                        Ok(()) => {
                                            recycled_paths.push(canon_str.clone());
                                            cleared += 1;
                                            cleared_bytes =
                                                cleared_bytes.saturating_add(target.size_bytes);
                                        }
                                        Err(err) => {
                                            if matches!(err, EffectError::Uncertain(_)) {
                                                has_uncertain = true;
                                            }
                                            let e = err.into_message();
                                            child_failed += 1;
                                            log_journal(
                                                "run_cache_clean_item",
                                                canon_str,
                                                target.size_bytes,
                                                target.mtime_secs,
                                                "error",
                                                Some(e),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(_) => child_failed += 1,
                }
                let ok = child_failed == 0;
                if ok {
                    succeeded += 1;
                } else {
                    failed += 1;
                }
                estimated_freed_bytes = estimated_freed_bytes.saturating_add(cleared_bytes);
                let cleared_mb = ((cleared_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                freed_mb += cleared_mb;
                logs.push(json!({
                    "id": it.id,
                    "target": it.target,
                    "ok": ok,
                    "message": format!("Safely moved {} unlocked temp file(s) to Recycle Bin ({} failed)", cleared, child_failed)
                }));
            }
            "package_cache_cmd" => {
                match crate::cleaners::packages::execute_allowlisted_package_cmd(&it.target) {
                    Ok(msg) => {
                        succeeded += 1;
                        let est_bytes = (it.size_mb * 1_048_576.0).max(0.0) as u64;
                        estimated_freed_bytes = estimated_freed_bytes.saturating_add(est_bytes);
                        freed_mb += it.size_mb;
                        log_journal(&it.kind, it.target.clone(), est_bytes, None, "ok", None);
                        logs.push(json!({
                            "id": it.id,
                            "target": it.target,
                            "ok": true,
                            "message": msg
                        }));
                    }
                    Err(e) => {
                        failed += 1;
                        log_journal(
                            &it.kind,
                            it.target.clone(),
                            0,
                            None,
                            "error",
                            Some(e.clone()),
                        );
                        logs.push(json!({
                            "id": it.id,
                            "target": it.target,
                            "ok": false,
                            "message": e
                        }));
                    }
                }
            }
            "dism_cleanup" => match crate::cleaners::windows::execute_dism_cleanup() {
                Ok(msg) => {
                    succeeded += 1;
                    log_journal(&it.kind, it.target.clone(), 0, None, "ok", None);
                    logs.push(json!({
                        "id": it.id,
                        "target": it.target,
                        "ok": true,
                        "message": msg
                    }));
                }
                Err(e) => {
                    failed += 1;
                    log_journal(
                        &it.kind,
                        it.target.clone(),
                        0,
                        None,
                        "error",
                        Some(e.clone()),
                    );
                    logs.push(json!({
                        "id": it.id,
                        "target": it.target,
                        "ok": false,
                        "message": e
                    }));
                }
            },
            "pnputil_delete_driver" => {
                match crate::cleaners::windows::execute_pnputil_delete_driver(&it.target) {
                    Ok(msg) => {
                        succeeded += 1;
                        log_journal(&it.kind, it.target.clone(), 0, None, "ok", None);
                        logs.push(json!({
                            "id": it.id,
                            "target": it.target,
                            "ok": true,
                            "message": msg
                        }));
                    }
                    Err(e) => {
                        failed += 1;
                        log_journal(
                            &it.kind,
                            it.target.clone(),
                            0,
                            None,
                            "error",
                            Some(e.clone()),
                        );
                        logs.push(json!({
                            "id": it.id,
                            "target": it.target,
                            "ok": false,
                            "message": e
                        }));
                    }
                }
            }
            "compress_folder" => {
                let algo = it
                    .category
                    .strip_prefix("compress:ntfs_")
                    .and_then(|s| crate::cleaners::compress::CompactAlgo::parse(s).ok())
                    .unwrap_or(crate::cleaners::compress::CompactAlgo::Lzx);
                match crate::cleaners::compress::execute_compress_with_algo(
                    Path::new(it.target.trim()),
                    data_dir,
                    plan_id,
                    algo,
                ) {
                    Ok(res) if res.ok => {
                        succeeded += 1;
                        estimated_freed_bytes =
                            estimated_freed_bytes.saturating_add(res.measured_saved_bytes);
                        freed_mb += res.measured_saved_mb;
                        logs.push(json!({
                            "id": it.id,
                            "target": res.path,
                            "ok": true,
                            "algorithm": algo.as_cli_flag(),
                            "measured_saved_bytes": res.measured_saved_bytes,
                            "measured_saved_mb": res.measured_saved_mb,
                            "message": res.message
                        }));
                    }
                    Ok(res) => {
                        failed += 1;
                        logs.push(json!({
                            "id": it.id,
                            "target": res.path,
                            "ok": false,
                            "algorithm": algo.as_cli_flag(),
                            "unchanged": res.unchanged,
                            "message": res.message
                        }));
                    }
                    Err(reason) => {
                        failed += 1;
                        let msg = format!("Blocked: {}", reason.message);
                        log_journal(
                            &it.kind,
                            it.target.clone(),
                            0,
                            None,
                            "blocked",
                            Some(msg.clone()),
                        );
                        logs.push(json!({
                            "id": it.id,
                            "target": it.target,
                            "ok": false,
                            "message": msg
                        }));
                    }
                }
            }
            _ => {
                failed += 1;
                let msg = format!("Blocked: unsupported action kind '{}'", it.kind);
                log_journal(
                    &it.kind,
                    it.target.clone(),
                    0,
                    None,
                    "blocked",
                    Some(msg.clone()),
                );
                logs.push(json!({
                    "id": it.id,
                    "target": it.target,
                    "ok": false,
                    "message": msg
                }));
            }
        }
    }

    if succeeded > 0 {
        crate::cleaners::invalidate_cleaner_scan_cache();
    }

    let mut measured_freed_bytes: u64 = 0;
    for (vol, before) in &volume_free_before {
        if let Some(after) = query_volume_free_bytes(vol) {
            measured_freed_bytes =
                measured_freed_bytes.saturating_add(after.saturating_sub(*before));
        }
    }

    let measured_freed_mb = ((measured_freed_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0;
    let measured_freed_gb =
        ((measured_freed_bytes as f64) / 1_073_741_824.0 * 100.0).round() / 100.0;

    let mut response = json!({
        "session_id": session_id,
        "engine": "ATLAS Rust Native Executor (COM IFileOperation Recycle Bin)",
        "elapsed_ms": t0.elapsed().as_millis(),
        "succeeded": succeeded,
        "failed": failed,
        "freed_mb": (freed_mb * 100.0).round() / 100.0,
        "freed_gb": (freed_mb / 1024.0 * 100.0).round() / 100.0,
        "estimated_freed_bytes": estimated_freed_bytes,
        "measured_freed_bytes": measured_freed_bytes,
        "measured_freed_mb": measured_freed_mb,
        "measured_freed_gb": measured_freed_gb,
        "logs": logs,
        "recycled_paths": recycled_paths,
    });

    if let (Some(dir), Some(started)) = (data_dir, operation_record.as_ref()) {
        let final_state = if has_uncertain {
            OperationState::Uncertain
        } else {
            OperationState::Completed
        };
        let state_str = if has_uncertain {
            "uncertain"
        } else {
            "completed"
        };
        if let Some(obj) = response.as_object_mut() {
            obj.insert("operation_id".to_string(), json!(started.operation_id));
            obj.insert("replayed".to_string(), json!(false));
            obj.insert("operation_state".to_string(), json!(state_str));
        }
        let err_note = has_uncertain.then(|| {
            "One or more items ended in an uncertain state; inspect active receipts".to_string()
        });
        if let Err(persist_err) = receipts::record_operation_outcome(
            dir,
            started,
            final_state,
            Some(response.clone()),
            err_note,
        ) {
            if let Some(obj) = response.as_object_mut() {
                obj.insert("operation_state".to_string(), json!("uncertain"));
                obj.insert(
                    "error".to_string(),
                    json!(format!(
                        "Execution finished but durable operation result could not be saved: {persist_err}"
                    )),
                );
            }
        }
    }

    response
}
