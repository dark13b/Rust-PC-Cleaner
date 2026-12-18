use crate::journal::{self, JournalRecord};
use crate::safety::{check_deletable_with_context, SafetyContext};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

/// Returns the required typed confirmation phrase for a Danger Mode batch of `count` items.
pub fn expected_danger_confirmation_phrase(count: usize) -> String {
    format!("PERMANENT DELETE {} FILES", count)
}

/// Verifies the user's typed Danger Mode confirmation phrase (case-sensitive, exact count).
pub fn verify_danger_confirmation_phrase(typed: &str, count: usize) -> bool {
    if count == 0 {
        return false;
    }
    let t = typed.trim();
    t == expected_danger_confirmation_phrase(count)
        || (count == 1 && t == "PERMANENT DELETE 1 FILE")
}

/// Executes Danger Mode permanent deletion (bypassing Recycle Bin) AFTER enforcing EVERY
/// core OS/system/profile/known-folder/AI-agent/reparse-point/Git-dirty/project-age/user-exclusion
/// safety invariant via `check_deletable_with_context`.
/// Records every attempt in `journal.jsonl` with `"action_kind": "permanent_delete"` and
/// `"irreversible": true`.
pub fn permanent_delete_paths_with_journal(
    paths: &[String],
    data_dir: &Path,
    reason: Option<&str>,
    plan_id: Option<&str>,
) -> Value {
    let session_id = journal::new_session_id();
    let mut deleted_count = 0usize;
    let mut failed_count = 0usize;
    let mut freed_bytes: u64 = 0;
    let mut results = Vec::with_capacity(paths.len());
    let safety_ctx = SafetyContext {
        data_dir: Some(data_dir.to_path_buf()),
        ..Default::default()
    };

    for raw_p in paths {
        let p = raw_p.trim();
        let target = match check_deletable_with_context(Path::new(p), &safety_ctx) {
            Ok(t) => t,
            Err(block_reason) => {
                failed_count += 1;
                let err_msg = format!("Blocked: {}", block_reason.message);
                let _ = journal::append_permanent_delete_audit(
                    data_dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "permanent_delete".to_string(),
                        original_path: p.to_string(),
                        size: 0,
                        mtime: None,
                        plan_id: plan_id.map(str::to_string),
                        result: "blocked".to_string(),
                        error: Some(err_msg.clone()),
                        restored_path: None,
                        restored_item_id: None,
                    },
                    reason,
                );
                results.push(json!({
                    "path": p,
                    "ok": false,
                    "irreversible": true,
                    "error": err_msg,
                    "block_code": block_reason.code,
                }));
                continue;
            }
        };

        let sz = target.size_bytes;
        let canon_str = target.canonical_path.to_string_lossy().to_string();

        // Re-check symlink_metadata immediately before permanent removal (TOCTOU mitigation).
        let del_res = match fs::symlink_metadata(&target.canonical_path) {
            Ok(meta) => {
                use std::os::windows::fs::MetadataExt;
                if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                    Err("Blocked: reparse point detected before permanent deletion".to_string())
                } else if meta.is_dir() {
                    fs::remove_dir_all(&target.canonical_path).map_err(|e| e.to_string())
                } else {
                    fs::remove_file(&target.canonical_path).map_err(|e| e.to_string())
                }
            }
            Err(e) => Err(format!("Target vanished or inaccessible: {}", e)),
        };

        match del_res {
            Ok(()) => {
                deleted_count += 1;
                freed_bytes = freed_bytes.saturating_add(sz);
                let mb = ((sz as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                let _ = journal::append_permanent_delete_audit(
                    data_dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "permanent_delete".to_string(),
                        original_path: canon_str,
                        size: sz,
                        mtime: target.mtime_secs,
                        plan_id: plan_id.map(str::to_string),
                        result: "ok".to_string(),
                        error: None,
                        restored_path: None,
                        restored_item_id: None,
                    },
                    reason,
                );
                results.push(json!({
                    "path": p,
                    "ok": true,
                    "irreversible": true,
                    "freed_mb": mb,
                }));
            }
            Err(e) => {
                failed_count += 1;
                let _ = journal::append_permanent_delete_audit(
                    data_dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "permanent_delete".to_string(),
                        original_path: canon_str,
                        size: sz,
                        mtime: target.mtime_secs,
                        plan_id: plan_id.map(str::to_string),
                        result: "error".to_string(),
                        error: Some(e.clone()),
                        restored_path: None,
                        restored_item_id: None,
                    },
                    reason,
                );
                results.push(json!({
                    "path": p,
                    "ok": false,
                    "irreversible": true,
                    "error": e,
                }));
            }
        }
    }

    let freed_mb = ((freed_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0;
    json!({
        "ok": failed_count == 0,
        "session_id": session_id,
        "permanent": true,
        "irreversible": true,
        "deleted_count": deleted_count,
        "failed_count": failed_count,
        "freed_bytes": freed_bytes,
        "total_freed_mb": freed_mb,
        "results": results,
    })
}
