use super::approval::ApprovedSelection;
use super::duplicate_proof::{attach_proofs, RecycleLock, RecycleScope};
use super::plan_types::{load_json, PlannedItem};
use super::receipts::{with_receipt_classified, EffectError};
use crate::journal::{self, JournalRecord};
use crate::safety::{
    check_deletable_with_context, normalize_path_lower, CanonicalTarget, SafetyContext,
    MAX_DIR_WALK_ENTRIES,
};
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Instant;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FileDispositionInfo, GetFileInformationByHandle, GetFinalPathNameByHandleW,
    SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, VOLUME_NAME_DOS,
};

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

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn final_path_from_handle(handle: HANDLE) -> Result<String, EffectError> {
    let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_DOS;
    let needed = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, flags) };
    if needed == 0 {
        return Err(EffectError::CleanAbort(format!(
            "GetFinalPathNameByHandleW failed to measure canonical path: {}",
            io::Error::last_os_error()
        )));
    }
    let mut buf = vec![0u16; (needed as usize) + 1];
    let written = unsafe {
        GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, flags)
    };
    if written == 0 || (written as usize) >= buf.len() {
        return Err(EffectError::CleanAbort(format!(
            "GetFinalPathNameByHandleW failed to resolve canonical path: {}",
            io::Error::last_os_error()
        )));
    }
    let raw = String::from_utf16_lossy(&buf[..written as usize]);
    let cleaned = if let Some(rest) = raw.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{}", rest)
    } else if let Some(rest) = raw.strip_prefix("\\\\?\\") {
        rest.to_string()
    } else {
        raw
    };
    Ok(cleaned)
}

/// Opens a file or empty directory with `FILE_FLAG_OPEN_REPARSE_POINT | DELETE`, verifies
/// non-reparse, exact `expect_dir`, optional `(volume_serial, file_index)` identity, AND that
/// the opened handle's canonical path stays within `allowed_root` (defeating intermediate
/// directory junction TOCTOU swaps), then marks it for deletion via
/// `SetFileInformationByHandle(FileDispositionInfo)`.
fn delete_handle_verified(
    path: &Path,
    expect_dir: bool,
    expected_identity: Option<(u32, u64)>,
    allowed_root: &Path,
) -> Result<(), EffectError> {
    let wide = to_wide_null(path.as_os_str());
    let flags = if expect_dir {
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
    } else {
        FILE_FLAG_OPEN_REPARSE_POINT
    };
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            DELETE | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return Err(EffectError::CleanAbort(format!(
            "Target vanished or inaccessible before deletion: {}",
            io::Error::last_os_error()
        )));
    }
    let handle = OwnedHandle(handle);

    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle.0, &mut info) } == 0 {
        return Err(EffectError::CleanAbort(format!(
            "Cannot verify handle metadata before deletion: {}",
            io::Error::last_os_error()
        )));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(EffectError::CleanAbort(
            "Blocked: reparse point detected on handle before permanent deletion".to_string(),
        ));
    }
    let actual_is_dir = (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
    if actual_is_dir != expect_dir {
        return Err(EffectError::CleanAbort(
            "Blocked: target changed type (file/directory swap) before permanent deletion"
                .to_string(),
        ));
    }
    if let Some((exp_vol, exp_idx)) = expected_identity {
        let actual_idx = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
        if info.dwVolumeSerialNumber != exp_vol || actual_idx != exp_idx {
            return Err(EffectError::CleanAbort(
                "Blocked: target file identity changed before permanent deletion".to_string(),
            ));
        }
    }

    // Verify the opened handle's canonical path resolves inside `allowed_root` (blocks
    // intermediate directory junction swaps between read_dir and CreateFileW).
    let final_path = final_path_from_handle(handle.0)?;
    let final_norm = normalize_path_lower(&final_path);
    let root_norm = normalize_path_lower(&allowed_root.to_string_lossy());
    let root_prefix = format!("{}\\", root_norm);
    if final_norm != root_norm && !final_norm.starts_with(&root_prefix) {
        return Err(EffectError::CleanAbort(format!(
            "Blocked: opened handle resolved to '{}' outside approved root '{}'",
            final_path,
            allowed_root.display()
        )));
    }

    let disp = FILE_DISPOSITION_INFO { DeleteFile: true };
    let ok = unsafe {
        SetFileInformationByHandle(
            handle.0,
            FileDispositionInfo,
            (&disp as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(EffectError::CleanAbort(format!(
            "SetFileInformationByHandle(FileDispositionInfo) failed: {}",
            io::Error::last_os_error()
        )));
    }
    Ok(())
}

/// Safely and permanently removes a directory tree bottom-up using handle-verified
/// `FileDispositionInfo` on every file and subdirectory (never `fs::remove_dir_all`),
/// rejecting reparse points, VCS metadata, and identity/type swaps.
fn remove_dir_tree_handle_verified(target: &CanonicalTarget) -> Result<(), EffectError> {
    // 1. Verify root handle identity and non-reparse before traversing.
    let wide = to_wide_null(target.canonical_path.as_os_str());
    let root_handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if root_handle == INVALID_HANDLE_VALUE || root_handle.is_null() {
        return Err(EffectError::CleanAbort(format!(
            "Target directory vanished or inaccessible: {}",
            io::Error::last_os_error()
        )));
    }
    let root_handle = OwnedHandle(root_handle);
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(root_handle.0, &mut info) } == 0 {
        return Err(EffectError::CleanAbort(format!(
            "Cannot verify target directory identity: {}",
            io::Error::last_os_error()
        )));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(EffectError::CleanAbort(
            "Blocked: reparse point detected before permanent deletion".to_string(),
        ));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0 {
        return Err(EffectError::CleanAbort(
            "Blocked: target changed from directory to file before permanent deletion".to_string(),
        ));
    }
    let actual_idx = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
    if info.dwVolumeSerialNumber != target.volume_serial || actual_idx != target.file_index {
        return Err(EffectError::CleanAbort(
            "Blocked: directory identity changed before permanent deletion".to_string(),
        ));
    }
    drop(root_handle);

    // 2. Collect files and post-order directories iteratively, failing closed on any reparse point,
    // `.git`/`.hg`/`.svn`, or tree exceeding `MAX_DIR_WALK_ENTRIES`.
    let mut visit_stack: Vec<PathBuf> = vec![target.canonical_path.clone()];
    let mut dirs_post_order: Vec<PathBuf> = Vec::new();
    let mut files_to_delete: Vec<PathBuf> = Vec::new();
    let mut walked_entries: usize = 0;

    while let Some(dir) = visit_stack.pop() {
        walked_entries = walked_entries.saturating_add(1);
        if walked_entries > MAX_DIR_WALK_ENTRIES {
            return Err(EffectError::CleanAbort(format!(
                "Blocked: directory tree exceeds maximum walk limit ({} entries)",
                MAX_DIR_WALK_ENTRIES
            )));
        }
        let rd = fs::read_dir(&dir).map_err(|e| {
            EffectError::CleanAbort(format!("Cannot read directory '{}': {}", dir.display(), e))
        })?;
        dirs_post_order.push(dir);
        for entry_res in rd {
            walked_entries = walked_entries.saturating_add(1);
            if walked_entries > MAX_DIR_WALK_ENTRIES {
                return Err(EffectError::CleanAbort(format!(
                    "Blocked: directory tree exceeds maximum walk limit ({} entries)",
                    MAX_DIR_WALK_ENTRIES
                )));
            }
            let entry = entry_res
                .map_err(|e| EffectError::CleanAbort(format!("Cannot read entry: {}", e)))?;
            let child = entry.path();
            let fname_l = entry.file_name().to_string_lossy().to_lowercase();
            if matches!(fname_l.as_str(), ".git" | ".hg" | ".svn") {
                return Err(EffectError::CleanAbort(format!(
                    "Blocked: VCS metadata '{}' appeared before deletion",
                    child.display()
                )));
            }
            let meta = fs::symlink_metadata(&child).map_err(|e| {
                EffectError::CleanAbort(format!("Cannot stat '{}': {}", child.display(), e))
            })?;
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                return Err(EffectError::CleanAbort(format!(
                    "Blocked: embedded reparse point '{}' detected before permanent deletion",
                    child.display()
                )));
            }
            if meta.is_dir() {
                visit_stack.push(child);
            } else {
                files_to_delete.push(child);
            }
        }
    }

    // 3. Unlink files via handle (first mutation starts here -> subsequent errors are Uncertain).
    let mut any_mutated = false;
    for file_path in files_to_delete {
        if let Err(err) =
            delete_handle_verified(&file_path, false, None, &target.canonical_path)
        {
            let msg = match err {
                EffectError::CleanAbort(m) | EffectError::Uncertain(m) => m,
            };
            return Err(if any_mutated {
                EffectError::Uncertain(msg)
            } else {
                EffectError::CleanAbort(msg)
            });
        }
        any_mutated = true;
    }

    // 4. Unlink empty directories bottom-up via handle (re-verifying root identity on the final pop).
    while let Some(dir_path) = dirs_post_order.pop() {
        let expected_id = if dir_path == target.canonical_path {
            Some((target.volume_serial, target.file_index))
        } else {
            None
        };
        if let Err(err) =
            delete_handle_verified(&dir_path, true, expected_id, &target.canonical_path)
        {
            let msg = match err {
                EffectError::CleanAbort(m) | EffectError::Uncertain(m) => m,
            };
            return Err(if any_mutated {
                EffectError::Uncertain(msg)
            } else {
                EffectError::CleanAbort(msg)
            });
        }
        any_mutated = true;
    }

    Ok(())
}

fn delete_canonical_target_permanently(target: &CanonicalTarget) -> Result<(), EffectError> {
    if target.is_dir {
        remove_dir_tree_handle_verified(target)
    } else {
        delete_handle_verified(
            &target.canonical_path,
            false,
            Some((target.volume_serial, target.file_index)),
            &target.canonical_path,
        )
    }
}

/// Executes an approved `PlanRoute::DangerDelete` selection (built via `build_danger_delete_plan`
/// and approved via `StoredPlan::approve_danger`), enforcing:
/// - `danger_mode_enabled == true`
/// - single-use `journal::reserve_plan_execution`
/// - cross-process `RecycleLock`
/// - live `PathEvidence` + `check_deletable_with_context` + `DuplicateProof`
/// - durable `with_receipt_classified` + handle-verified permanent deletion + audit journal.
pub fn execute_approved_danger_delete(selection: ApprovedSelection, reason: Option<&str>) -> Value {
    let session_id = journal::new_session_id();
    let data_dir = selection.data_dir().to_path_buf();
    let plan_id = selection.plan_id().to_string();

    if !selection.is_danger_delete() {
        return json!({
            "ok": false,
            "session_id": session_id,
            "permanent": true,
            "irreversible": true,
            "deleted_count": 0,
            "failed_count": 1,
            "freed_bytes": 0,
            "total_freed_mb": 0.0,
            "results": [],
            "error": "Selection is not an approved Danger Mode plan",
            "code": "WRONG_ACTION_KIND",
        });
    }

    let policy = match crate::settings::SafetyPolicy::load(&data_dir) {
        Ok(p) => p,
        Err(msg) => {
            return json!({
                "ok": false,
                "session_id": session_id,
                "permanent": true,
                "irreversible": true,
                "deleted_count": 0,
                "failed_count": 1,
                "freed_bytes": 0,
                "total_freed_mb": 0.0,
                "results": [],
                "error": msg,
                "code": "INVALID_SAFETY_POLICY",
            });
        }
    };
    if !policy.settings.danger_mode_enabled {
        return json!({
            "ok": false,
            "session_id": session_id,
            "permanent": true,
            "irreversible": true,
            "deleted_count": 0,
            "failed_count": 1,
            "freed_bytes": 0,
            "total_freed_mb": 0.0,
            "results": [],
            "error": "Danger Mode is disabled. Enable it explicitly in Settings before using permanent delete.",
            "code": "DANGER_MODE_DISABLED",
        });
    }

    if let Err(err) = journal::reserve_plan_execution(&data_dir, &plan_id) {
        return json!({
            "ok": false,
            "session_id": session_id,
            "permanent": true,
            "irreversible": true,
            "deleted_count": 0,
            "failed_count": 1,
            "freed_bytes": 0,
            "total_freed_mb": 0.0,
            "results": [],
            "error": format!("Plan execution reservation failed: {}", err),
            "code": "PLAN_ALREADY_EXECUTED",
        });
    }

    let safety_ctx = SafetyContext::for_data_dir(Some(&data_dir));
    let items = match selection.revalidate(&safety_ctx) {
        Ok(items) => items,
        Err(err) => {
            return json!({
                "ok": false,
                "session_id": session_id,
                "permanent": true,
                "irreversible": true,
                "deleted_count": 0,
                "failed_count": 1,
                "freed_bytes": 0,
                "total_freed_mb": 0.0,
                "results": [],
                "error": err.message,
                "code": err.code,
            });
        }
    };

    let _lock = match RecycleLock::acquire() {
        Ok(l) => l,
        Err(msg) => {
            return json!({
                "ok": false,
                "session_id": session_id,
                "permanent": true,
                "irreversible": true,
                "deleted_count": 0,
                "failed_count": items.len(),
                "freed_bytes": 0,
                "total_freed_mb": 0.0,
                "results": [],
                "error": msg,
            });
        }
    };

    let duplicate_report = load_json(&data_dir, "duplicates.json");
    let duplicate_scope = RecycleScope::new(&items);

    let mut deleted_count = 0usize;
    let mut failed_count = 0usize;
    let mut freed_bytes: u64 = 0;
    let mut results = Vec::with_capacity(items.len());

    for item in items {
        let p = item.target.trim().to_string();
        if let Some(msg) = item.blocked_reason.clone().or_else(|| {
            if Instant::now() >= selection.deadline() {
                return Some("Plan expired; build a new preview".to_string());
            }
            selection
                .evidence_and_is_dir(&item.id)
                .filter(|(proof, is_dir)| !proof.matches_live_path(&item, *is_dir))
                .map(|_| {
                    "Target identity, type, size, or modification time changed; build a new preview"
                        .to_string()
                })
        }) {
            failed_count += 1;
            let _ = journal::append_permanent_delete_audit(
                &data_dir,
                &JournalRecord {
                    item_id: journal::new_item_id(),
                    session_id: session_id.clone(),
                    timestamp: journal::now_rfc3339(),
                    action_kind: "permanent_delete".to_string(),
                    original_path: p.clone(),
                    size: 0,
                    mtime: None,
                    plan_id: Some(plan_id.clone()),
                    result: "blocked".to_string(),
                    error: Some(msg.clone()),
                    restored_path: None,
                    restored_item_id: None,
                },
                reason,
            );
            results.push(json!({
                "id": item.id,
                "path": p,
                "ok": false,
                "irreversible": true,
                "error": msg,
            }));
            continue;
        }

        let target = match check_deletable_with_context(Path::new(&p), &safety_ctx) {
            Ok(t) => t,
            Err(block_reason) => {
                failed_count += 1;
                let err_msg = format!("Blocked: {}", block_reason.message);
                let _ = journal::append_permanent_delete_audit(
                    &data_dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "permanent_delete".to_string(),
                        original_path: p.clone(),
                        size: 0,
                        mtime: None,
                        plan_id: Some(plan_id.clone()),
                        result: "blocked".to_string(),
                        error: Some(err_msg.clone()),
                        restored_path: None,
                        restored_item_id: None,
                    },
                    reason,
                );
                results.push(json!({
                    "id": item.id,
                    "path": p,
                    "ok": false,
                    "irreversible": true,
                    "error": err_msg,
                    "block_code": block_reason.code,
                }));
                continue;
            }
        };

        let duplicate_guard = if let Some(ref proof) = item.duplicate_proof {
            match proof.verify_live(&p, &target.canonical_path, &duplicate_report, &duplicate_scope)
            {
                Ok(handles) => Some(handles),
                Err(msg) => {
                    failed_count += 1;
                    let _ = journal::append_permanent_delete_audit(
                        &data_dir,
                        &JournalRecord {
                            item_id: journal::new_item_id(),
                            session_id: session_id.clone(),
                            timestamp: journal::now_rfc3339(),
                            action_kind: "permanent_delete".to_string(),
                            original_path: target.canonical_path.to_string_lossy().to_string(),
                            size: target.size_bytes,
                            mtime: target.mtime_secs,
                            plan_id: Some(plan_id.clone()),
                            result: "blocked".to_string(),
                            error: Some(msg.clone()),
                            restored_path: None,
                            restored_item_id: None,
                        },
                        reason,
                    );
                    results.push(json!({
                        "id": item.id,
                        "path": p,
                        "ok": false,
                        "irreversible": true,
                        "error": msg,
                    }));
                    continue;
                }
            }
        } else {
            None
        };

        let sz = target.size_bytes;
        let canon_str = target.canonical_path.to_string_lossy().to_string();
        let del_res = with_receipt_classified(
            Some(&data_dir),
            "permanent_delete",
            &canon_str,
            || {
                delete_canonical_target_permanently(&target)?;
                journal::append_permanent_delete_audit(
                    &data_dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "permanent_delete".to_string(),
                        original_path: canon_str.clone(),
                        size: sz,
                        mtime: target.mtime_secs,
                        plan_id: Some(plan_id.clone()),
                        result: "ok".to_string(),
                        error: None,
                        restored_path: None,
                        restored_item_id: None,
                    },
                    reason,
                )
                .map_err(|e| {
                    EffectError::Uncertain(format!(
                        "Permanent delete completed but audit journal could not be persisted: {e}"
                    ))
                })
            },
        );
        drop(duplicate_guard);

        match del_res {
            Ok(()) => {
                deleted_count += 1;
                freed_bytes = freed_bytes.saturating_add(sz);
                let mb = ((sz as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                results.push(json!({
                    "id": item.id,
                    "path": p,
                    "ok": true,
                    "irreversible": true,
                    "freed_mb": mb,
                }));
            }
            Err(e) => {
                failed_count += 1;
                let _ = journal::append_permanent_delete_audit(
                    &data_dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "permanent_delete".to_string(),
                        original_path: canon_str,
                        size: sz,
                        mtime: target.mtime_secs,
                        plan_id: Some(plan_id.clone()),
                        result: "error".to_string(),
                        error: Some(e.clone()),
                        restored_path: None,
                        restored_item_id: None,
                    },
                    reason,
                );
                results.push(json!({
                    "id": item.id,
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
        "plan_id": plan_id,
        "permanent": true,
        "irreversible": true,
        "deleted_count": deleted_count,
        "failed_count": failed_count,
        "freed_bytes": freed_bytes,
        "total_freed_mb": freed_mb,
        "results": results,
    })
}

/// Executes Danger Mode permanent deletion (bypassing Recycle Bin) AFTER enforcing:
/// - `settings.danger_mode_enabled == true`
/// - cross-process `RecycleLock`
/// - `DuplicateProof` against `duplicates.json` (never wipes last copy of a duplicate)
/// - EVERY core OS/system/profile/known-folder/AI-agent/reparse-point/Git-dirty/project-age/user-exclusion
///   safety invariant via `check_deletable_with_context`
/// - durable `with_receipt_classified` + handle-verified deletion (`FileDispositionInfo`)
/// - audit logging to `journal.jsonl` with `"action_kind": "permanent_delete"` and `"irreversible": true`.
pub fn permanent_delete_paths_with_journal(
    paths: &[String],
    data_dir: &Path,
    reason: Option<&str>,
    plan_id: Option<&str>,
) -> Value {
    let session_id = journal::new_session_id();
    let policy = match crate::settings::SafetyPolicy::load(data_dir) {
        Ok(p) => p,
        Err(msg) => {
            return json!({
                "ok": false,
                "session_id": session_id,
                "permanent": true,
                "irreversible": true,
                "deleted_count": 0,
                "failed_count": paths.len(),
                "freed_bytes": 0,
                "total_freed_mb": 0.0,
                "results": [],
                "error": msg,
                "code": "INVALID_SAFETY_POLICY",
            });
        }
    };
    if !policy.settings.danger_mode_enabled {
        return json!({
            "ok": false,
            "session_id": session_id,
            "permanent": true,
            "irreversible": true,
            "deleted_count": 0,
            "failed_count": paths.len(),
            "freed_bytes": 0,
            "total_freed_mb": 0.0,
            "results": [],
            "error": "Danger Mode is disabled. Enable it explicitly in Settings before using permanent delete.",
            "code": "DANGER_MODE_DISABLED",
        });
    }

    let _lock = match RecycleLock::acquire() {
        Ok(l) => l,
        Err(msg) => {
            return json!({
                "ok": false,
                "session_id": session_id,
                "permanent": true,
                "irreversible": true,
                "deleted_count": 0,
                "failed_count": paths.len(),
                "freed_bytes": 0,
                "total_freed_mb": 0.0,
                "results": [],
                "error": msg,
            });
        }
    };

    let safety_ctx = SafetyContext::for_data_dir(Some(data_dir));
    let duplicate_report = load_json(data_dir, "duplicates.json");

    // Pre-attach duplicate proofs across the batch so Danger Mode cannot wipe the last copy of a duplicate.
    let mut batch_items: Vec<PlannedItem> = paths
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            let p = raw.trim().to_string();
            let exists = Path::new(&p).exists();
            let is_dir = Path::new(&p).is_dir();
            PlannedItem {
                id: format!("DNG-{}", i + 1),
                kind: if is_dir {
                    "danger_delete_dir".to_string()
                } else {
                    "danger_delete_file".to_string()
                },
                label: p.clone(),
                target: p,
                size_mb: 0.0,
                reason: "Danger Mode permanent deletion".to_string(),
                risk: "advanced".to_string(),
                category: "Danger Mode".to_string(),
                excluded_by_rule: false,
                exists_live: exists,
                blocked_reason: None,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
                duplicate_proof: None,
            }
        })
        .collect();
    attach_proofs(&mut batch_items, &duplicate_report, None, false);
    let duplicate_scope = RecycleScope::new(&batch_items);

    let mut deleted_count = 0usize;
    let mut failed_count = 0usize;
    let mut freed_bytes: u64 = 0;
    let mut results = Vec::with_capacity(batch_items.len());

    for item in batch_items {
        let p = item.target.trim().to_string();
        if let Some(msg) = item.blocked_reason {
            failed_count += 1;
            let _ = journal::append_permanent_delete_audit(
                data_dir,
                &JournalRecord {
                    item_id: journal::new_item_id(),
                    session_id: session_id.clone(),
                    timestamp: journal::now_rfc3339(),
                    action_kind: "permanent_delete".to_string(),
                    original_path: p.clone(),
                    size: 0,
                    mtime: None,
                    plan_id: plan_id.map(str::to_string),
                    result: "blocked".to_string(),
                    error: Some(msg.clone()),
                    restored_path: None,
                    restored_item_id: None,
                },
                reason,
            );
            results.push(json!({
                "path": p,
                "ok": false,
                "irreversible": true,
                "error": msg,
            }));
            continue;
        }

        let target = match check_deletable_with_context(Path::new(&p), &safety_ctx) {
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
                        original_path: p.clone(),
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

        let duplicate_guard = if let Some(ref proof) = item.duplicate_proof {
            match proof.verify_live(&p, &target.canonical_path, &duplicate_report, &duplicate_scope)
            {
                Ok(handles) => Some(handles),
                Err(msg) => {
                    failed_count += 1;
                    let _ = journal::append_permanent_delete_audit(
                        data_dir,
                        &JournalRecord {
                            item_id: journal::new_item_id(),
                            session_id: session_id.clone(),
                            timestamp: journal::now_rfc3339(),
                            action_kind: "permanent_delete".to_string(),
                            original_path: target.canonical_path.to_string_lossy().to_string(),
                            size: target.size_bytes,
                            mtime: target.mtime_secs,
                            plan_id: plan_id.map(str::to_string),
                            result: "blocked".to_string(),
                            error: Some(msg.clone()),
                            restored_path: None,
                            restored_item_id: None,
                        },
                        reason,
                    );
                    results.push(json!({
                        "path": p,
                        "ok": false,
                        "irreversible": true,
                        "error": msg,
                    }));
                    continue;
                }
            }
        } else {
            None
        };

        let sz = target.size_bytes;
        let canon_str = target.canonical_path.to_string_lossy().to_string();
        let del_res = with_receipt_classified(
            Some(data_dir),
            "permanent_delete",
            &canon_str,
            || {
                delete_canonical_target_permanently(&target)?;
                journal::append_permanent_delete_audit(
                    data_dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "permanent_delete".to_string(),
                        original_path: canon_str.clone(),
                        size: sz,
                        mtime: target.mtime_secs,
                        plan_id: plan_id.map(str::to_string),
                        result: "ok".to_string(),
                        error: None,
                        restored_path: None,
                        restored_item_id: None,
                    },
                    reason,
                )
                .map_err(|e| {
                    EffectError::Uncertain(format!(
                        "Permanent delete completed but audit journal could not be persisted: {e}"
                    ))
                })
            },
        );
        drop(duplicate_guard);

        match del_res {
            Ok(()) => {
                deleted_count += 1;
                freed_bytes = freed_bytes.saturating_add(sz);
                let mb = ((sz as f64) / 1_048_576.0 * 100.0).round() / 100.0;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::canonicalize_with_winapi;
    use std::process::Command;

    #[test]
    fn delete_handle_verified_blocks_intermediate_junction_escape_and_allows_in_root_file() {
        let root = std::env::temp_dir().join(format!(
            "atlas_danger_hr04_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        let approved = root.join("approved");
        let outside = root.join("outside");
        fs::create_dir_all(&approved).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let victim = outside.join("victim.txt");
        let legit = approved.join("ephemeral.tmp");
        fs::write(&victim, b"must survive").unwrap();
        fs::write(&legit, b"safe to delete").unwrap();

        let approved_canon = canonicalize_with_winapi(&approved).expect("canon approved");

        // Direct path outside approved root is blocked before FileDispositionInfo.
        let outside_err = delete_handle_verified(&victim, false, None, &approved_canon);
        assert!(
            matches!(outside_err, Err(EffectError::CleanAbort(ref m)) if m.contains("outside approved root")),
            "expected CleanAbort outside approved root"
        );
        assert!(victim.exists(), "outside file must never be deleted");

        // Simulate an intermediate directory swapped to an NTFS junction pointing outside root.
        let junction = approved.join("sub_junc");
        let status = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &outside.to_string_lossy(),
            ])
            .status()
            .expect("spawn mklink /J");
        assert!(status.success(), "mklink /J should succeed on NTFS");

        let traversed_victim = junction.join("victim.txt");
        let junc_err = delete_handle_verified(&traversed_victim, false, None, &approved_canon);
        assert!(
            matches!(junc_err, Err(EffectError::CleanAbort(ref m)) if m.contains("outside approved root")),
            "intermediate junction escape must be blocked by GetFinalPathNameByHandleW check"
        );
        assert!(
            victim.exists(),
            "victim file behind intermediate junction must survive untouched"
        );

        // Legitimate file strictly inside approved root succeeds.
        assert!(delete_handle_verified(&legit, false, None, &approved_canon).is_ok());
        assert!(!legit.exists());

        // Remove junction itself before removing temp tree.
        let _ = fs::remove_dir(&junction);
        let _ = fs::remove_dir_all(&root);
    }
}
