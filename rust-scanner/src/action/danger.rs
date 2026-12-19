use super::approval::ApprovedSelection;
use super::duplicate_proof::{attach_proofs, RecycleLock, RecycleScope};
use super::plan_types::{load_json, PlannedItem};
use super::receipts::{self, with_receipt_classified_outcome, EffectError, OperationState};
use crate::journal::{self, JournalRecord};
use crate::safety::{
    check_deletable_for_permanent_delete, normalize_path_lower, to_win32_path, to_win32_wide_null,
    CanonicalTarget, SafetyContext, MAX_DIR_WALK_ENTRIES,
};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Instant;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FileBasicInfo, FileDispositionInfo, FileDispositionInfoEx,
    GetFileInformationByHandle, GetFinalPathNameByHandleW, SetFileInformationByHandle,
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, OPEN_EXISTING, VOLUME_NAME_DOS,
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
    let written =
        unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, flags) };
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
/// `SetFileInformationByHandle(FileDispositionInfoEx / FileDispositionInfo)`, cleanly handling
/// `FILE_ATTRIBUTE_READONLY` on the verified handle.
fn delete_handle_verified(
    path: &Path,
    expect_dir: bool,
    expected_identity: Option<(u32, u64)>,
    allowed_root: &Path,
) -> Result<(), EffectError> {
    let wide = to_win32_wide_null(path);
    let flags = if expect_dir {
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
    } else {
        FILE_FLAG_OPEN_REPARSE_POINT
    };
    // Request FILE_WRITE_ATTRIBUTES as well so we can clear FILE_ATTRIBUTE_READONLY on the same
    // verified handle if FileDispositionInfoEx is unavailable; fall back to DELETE | FILE_READ_ATTRIBUTES
    // if an ACL denies FILE_WRITE_ATTRIBUTES.
    let mut handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    let mut has_write_attrs = true;
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        has_write_attrs = false;
        handle = unsafe {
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
    }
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

    let is_readonly = (info.dwFileAttributes & FILE_ATTRIBUTE_READONLY) != 0;
    if is_readonly {
        // First try FileDispositionInfoEx with FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE
        // (Windows 10 1809+ NTFS), which deletes read-only items directly on the verified handle.
        let disp_ex = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        let ok_ex = unsafe {
            SetFileInformationByHandle(
                handle.0,
                FileDispositionInfoEx,
                (&disp_ex as *const FILE_DISPOSITION_INFO_EX).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        };
        if ok_ex != 0 {
            return Ok(());
        }

        // Fallback: clear FILE_ATTRIBUTE_READONLY on the same verified handle via FileBasicInfo
        // (zero timestamps tell NTFS to leave existing timestamps unchanged), then delete.
        if has_write_attrs {
            let mut new_attrs = info.dwFileAttributes & !FILE_ATTRIBUTE_READONLY;
            if new_attrs == 0 {
                new_attrs = FILE_ATTRIBUTE_NORMAL;
            }
            let basic = FILE_BASIC_INFO {
                CreationTime: 0,
                LastAccessTime: 0,
                LastWriteTime: 0,
                ChangeTime: 0,
                FileAttributes: new_attrs,
            };
            let cleared = unsafe {
                SetFileInformationByHandle(
                    handle.0,
                    FileBasicInfo,
                    (&basic as *const FILE_BASIC_INFO).cast(),
                    std::mem::size_of::<FILE_BASIC_INFO>() as u32,
                )
            };
            if cleared == 0 {
                return Err(EffectError::CleanAbort(format!(
                    "Cannot clear FILE_ATTRIBUTE_READONLY before deletion: {}",
                    io::Error::last_os_error()
                )));
            }
        }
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
    let wide = to_win32_wide_null(&target.canonical_path);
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
        let rd = fs::read_dir(to_win32_path(&dir)).map_err(|e| {
            EffectError::CleanAbort(format!("Cannot read directory '{}': {}", dir.display(), e))
        })?;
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
            let child = dir.join(entry.file_name());
            let fname_l = entry.file_name().to_string_lossy().to_lowercase();
            if matches!(fname_l.as_str(), ".git" | ".hg" | ".svn") {
                return Err(EffectError::CleanAbort(format!(
                    "Blocked: VCS metadata '{}' appeared before deletion",
                    child.display()
                )));
            }
            let meta = fs::symlink_metadata(to_win32_path(&child)).map_err(|e| {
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
        dirs_post_order.push(dir);
    }

    // 3. Unlink files via handle (first mutation starts here -> subsequent errors are Uncertain).
    let mut any_mutated = false;
    for file_path in files_to_delete {
        if let Err(err) = delete_handle_verified(&file_path, false, None, &target.canonical_path) {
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

    // Fail closed BEFORE mutating any target if the audit journal cannot be written.
    if let Err(err) = journal::verify_audit_writable(&data_dir) {
        return json!({
            "ok": false,
            "session_id": session_id,
            "plan_id": plan_id,
            "permanent": true,
            "irreversible": true,
            "deleted_count": 0,
            "failed_count": 1,
            "freed_bytes": 0,
            "total_freed_mb": 0.0,
            "results": [],
            "error": format!("Audit storage unavailable (fail-closed, zero files deleted): {}", err),
            "code": "AUDIT_STORAGE_UNAVAILABLE",
        });
    }

    let operation_record = match journal::reserve_plan_execution(&data_dir, &plan_id) {
        Ok(()) => {
            match receipts::record_operation_in_flight(&data_dir, &plan_id, "danger_delete") {
                Ok(rec) => rec,
                Err(err) => {
                    return json!({
                        "ok": false,
                        "session_id": session_id,
                        "plan_id": plan_id,
                        "permanent": true,
                        "irreversible": true,
                        "deleted_count": 0,
                        "failed_count": 1,
                        "freed_bytes": 0,
                        "total_freed_mb": 0.0,
                        "results": [],
                        "error": format!("Operation state storage unavailable (fail-closed, zero files deleted): {}", err),
                        "code": "AUDIT_STORAGE_UNAVAILABLE",
                    });
                }
            }
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            if let Some(recorded) = receipts::lookup_recorded_operation_result(&data_dir, &plan_id)
            {
                return recorded;
            }
            return json!({
                "ok": false,
                "session_id": session_id,
                "plan_id": plan_id,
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
        Err(err) => {
            return json!({
                "ok": false,
                "session_id": session_id,
                "plan_id": plan_id,
                "permanent": true,
                "irreversible": true,
                "deleted_count": 0,
                "failed_count": 1,
                "freed_bytes": 0,
                "total_freed_mb": 0.0,
                "results": [],
                "error": format!("Audit reservation storage unavailable (fail-closed, zero files deleted): {}", err),
                "code": "AUDIT_STORAGE_UNAVAILABLE",
            });
        }
    };

    let safety_ctx = SafetyContext::for_data_dir(Some(&data_dir));
    let items = match selection.revalidate(&safety_ctx) {
        Ok(items) => items,
        Err(err) => {
            let resp = json!({
                "ok": false,
                "session_id": session_id,
                "plan_id": plan_id,
                "operation_id": operation_record.operation_id,
                "operation_state": "aborted_clean",
                "replayed": false,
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
            let _ = receipts::record_operation_outcome(
                &data_dir,
                &operation_record,
                OperationState::AbortedClean,
                Some(resp.clone()),
                Some(err.message),
            );
            return resp;
        }
    };

    let _lock = match RecycleLock::acquire() {
        Ok(l) => l,
        Err(msg) => {
            let resp = json!({
                "ok": false,
                "session_id": session_id,
                "plan_id": plan_id,
                "operation_id": operation_record.operation_id,
                "operation_state": "aborted_clean",
                "replayed": false,
                "permanent": true,
                "irreversible": true,
                "deleted_count": 0,
                "failed_count": items.len(),
                "freed_bytes": 0,
                "total_freed_mb": 0.0,
                "results": [],
                "error": msg,
            });
            let _ = receipts::record_operation_outcome(
                &data_dir,
                &operation_record,
                OperationState::AbortedClean,
                Some(resp.clone()),
                Some(msg),
            );
            return resp;
        }
    };

    let duplicate_report = load_json(&data_dir, "duplicates.json");
    let duplicate_scope = RecycleScope::new(&items);

    let mut deleted_count = 0usize;
    let mut failed_count = 0usize;
    let mut freed_bytes: u64 = 0;
    let mut has_uncertain = false;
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

        let target = match check_deletable_for_permanent_delete(Path::new(&p), &safety_ctx) {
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
                    "offending_path": block_reason.offending_path,
                    "remediation_hint": block_reason.resolved_remediation_hint(),
                }));
                continue;
            }
        };

        let duplicate_guard = if let Some(ref proof) = item.duplicate_proof {
            match proof.verify_live(
                &p,
                &target.canonical_path,
                &duplicate_report,
                &duplicate_scope,
            ) {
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
        let del_res = with_receipt_classified_outcome(
            Some(&data_dir),
            "permanent_delete",
            &canon_str,
            || {
                journal::verify_audit_writable(&data_dir).map_err(|e| {
                    EffectError::CleanAbort(format!(
                        "Audit journal unavailable before permanent deletion (fail-closed): {e}"
                    ))
                })?;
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
            Err(err) => {
                if matches!(err, EffectError::Uncertain(_)) {
                    has_uncertain = true;
                }
                let e = err.into_message();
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
    let mut response = json!({
        "ok": failed_count == 0 && !has_uncertain,
        "session_id": session_id,
        "plan_id": plan_id,
        "operation_id": operation_record.operation_id,
        "operation_state": state_str,
        "replayed": false,
        "permanent": true,
        "irreversible": true,
        "deleted_count": deleted_count,
        "failed_count": failed_count,
        "freed_bytes": freed_bytes,
        "total_freed_mb": freed_mb,
        "results": results,
    });
    let err_note = has_uncertain.then(|| {
        "One or more permanent deletions ended in an uncertain state; inspect active receipts"
            .to_string()
    });
    if let Err(persist_err) = receipts::record_operation_outcome(
        &data_dir,
        &operation_record,
        final_state,
        Some(response.clone()),
        err_note,
    ) {
        if let Some(obj) = response.as_object_mut() {
            obj.insert("operation_state".to_string(), json!("uncertain"));
            obj.insert(
                "error".to_string(),
                json!(format!(
                    "Permanent delete completed but durable operation result could not be saved: {persist_err}"
                )),
            );
        }
    }
    response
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

    // Fail closed BEFORE mutating any target if audit storage cannot be written.
    if let Err(err) = journal::verify_audit_writable(data_dir) {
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
            "error": format!("Audit storage unavailable (fail-closed, zero files deleted): {}", err),
            "code": "AUDIT_STORAGE_UNAVAILABLE",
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
            let meta_opt = fs::symlink_metadata(to_win32_path(Path::new(&p))).ok();
            let exists = meta_opt.is_some();
            let is_dir = meta_opt.as_ref().is_some_and(|m| m.is_dir());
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
                block_code: None,
                offending_path: None,
                remediation_hint: None,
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

        let target = match check_deletable_for_permanent_delete(Path::new(&p), &safety_ctx) {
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
                    "offending_path": block_reason.offending_path,
                    "remediation_hint": block_reason.resolved_remediation_hint(),
                }));
                continue;
            }
        };

        let duplicate_guard = if let Some(ref proof) = item.duplicate_proof {
            match proof.verify_live(
                &p,
                &target.canonical_path,
                &duplicate_report,
                &duplicate_scope,
            ) {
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
        let del_res =
            with_receipt_classified_outcome(Some(data_dir), "permanent_delete", &canon_str, || {
                journal::verify_audit_writable(data_dir).map_err(|e| {
                    EffectError::CleanAbort(format!(
                        "Audit journal unavailable before permanent deletion (fail-closed): {e}"
                    ))
                })?;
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
            })
            .map_err(EffectError::into_message);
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

    #[test]
    fn danger_mode_deletes_readonly_file_and_readonly_dir_tree_cleanly() {
        let root = std::env::temp_dir().join(format!(
            "atlas_danger_ro_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let settings = crate::settings::AtlasSettings {
            danger_mode_enabled: true,
            danger_mode_expires_at_unix: Some(
                crate::settings::current_unix_secs()
                    .saturating_add(crate::settings::DANGER_MODE_TTL_SECS),
            ),
            ..Default::default()
        };
        crate::settings::save_settings(&data_dir, &settings).unwrap();

        // 1. Standalone read-only temp file
        let ro_file = root.join("readonly_cache.tmp");
        fs::write(&ro_file, b"read-only cache payload").unwrap();
        let mut perms = fs::metadata(&ro_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_file, perms).unwrap();
        assert!(fs::metadata(&ro_file).unwrap().permissions().readonly());

        // 2. Directory tree containing a read-only file
        let ro_dir = root.join("readonly_dir");
        fs::create_dir_all(&ro_dir).unwrap();
        let nested_ro = ro_dir.join("locked_attr.obj");
        fs::write(&nested_ro, b"nested read-only object").unwrap();
        let mut perms2 = fs::metadata(&nested_ro).unwrap().permissions();
        perms2.set_readonly(true);
        fs::set_permissions(&nested_ro, perms2).unwrap();

        // Even with Recycle Bin unavailable (capacity 0), Danger Mode must succeed!
        let _zero_bin = crate::safety::bin_fixture::capacity(0);
        let paths = vec![
            ro_file.to_string_lossy().to_string(),
            ro_dir.to_string_lossy().to_string(),
        ];
        let (stored, body) =
            crate::action::build_danger_delete_plan(&paths, &data_dir).expect("danger plan");
        assert_eq!(body["executable_count"], 2, "plan body: {body}");
        let challenge = body["challenge_code"].as_str().unwrap().to_string();
        let item_ids: Vec<String> = stored.items.iter().map(|i| i.id.clone()).collect();
        let approval = stored
            .approve_danger(stored.plan_id(), &item_ids, &challenge, &data_dir)
            .expect("approve danger");
        let exec = execute_approved_danger_delete(approval, Some("readonly test"));
        assert_eq!(exec["ok"], true, "exec: {exec}");
        assert_eq!(exec["deleted_count"], 2);
        assert!(!ro_file.exists(), "read-only file must be deleted");
        assert!(!ro_dir.exists(), "dir with read-only file must be deleted");

        // Idempotent replay of the exact same approved plan returns the recorded outcome without re-executing
        let replay_approval = stored
            .approve_danger(stored.plan_id(), &item_ids, &challenge, &data_dir)
            .expect("re-approve for replay test");
        let replayed = execute_approved_danger_delete(replay_approval, Some("replay test"));
        assert_eq!(replayed["replayed"], true, "replayed: {replayed}");
        assert_eq!(replayed["operation_state"], "completed");
        assert_eq!(replayed["deleted_count"], 2);
        assert_eq!(replayed["operation_id"], stored.plan_id());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn danger_mode_fails_closed_with_zero_deletions_when_audit_storage_is_unwritable() {
        let root = std::env::temp_dir().join(format!(
            "atlas_danger_audit_fail_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let settings = crate::settings::AtlasSettings {
            danger_mode_enabled: true,
            danger_mode_expires_at_unix: Some(
                crate::settings::current_unix_secs()
                    .saturating_add(crate::settings::DANGER_MODE_TTL_SECS),
            ),
            ..Default::default()
        };
        crate::settings::save_settings(&data_dir, &settings).unwrap();

        let target_a = root.join("must_survive_a.tmp");
        let target_b = root.join("must_survive_b.tmp");
        let target_c = root.join("must_survive_c.tmp");
        fs::write(&target_a, b"precious-a").unwrap();
        fs::write(&target_b, b"precious-b").unwrap();
        fs::write(&target_c, b"precious-c").unwrap();

        // Case 1: journal.jsonl is blocked by a directory -> verify_audit_writable fails BEFORE any deletion
        let journal_blocker = data_dir.join(journal::JOURNAL_FILENAME);
        fs::create_dir_all(&journal_blocker).unwrap();
        let p_a = target_a.to_string_lossy().to_string();
        let (stored_a, body_a) =
            crate::action::build_danger_delete_plan(std::slice::from_ref(&p_a), &data_dir)
                .expect("plan a");
        let chal_a = body_a["challenge_code"].as_str().unwrap().to_string();
        let ids_a = vec![stored_a.items[0].id.clone()];
        let sel_a = stored_a
            .approve_danger(stored_a.plan_id(), &ids_a, &chal_a, &data_dir)
            .expect("approve a");
        let res_a = execute_approved_danger_delete(sel_a, Some("audit fail test"));
        assert_eq!(res_a["ok"], false, "{res_a}");
        assert_eq!(res_a["deleted_count"], 0);
        assert_eq!(res_a["code"], "AUDIT_STORAGE_UNAVAILABLE");
        assert!(
            target_a.exists(),
            "target_a MUST survive when journal.jsonl is unwritable"
        );

        let direct_a = permanent_delete_paths_with_journal(
            std::slice::from_ref(&p_a),
            &data_dir,
            Some("direct audit fail"),
            None,
        );
        assert_eq!(direct_a["ok"], false, "{direct_a}");
        assert_eq!(direct_a["deleted_count"], 0);
        assert_eq!(direct_a["code"], "AUDIT_STORAGE_UNAVAILABLE");
        assert!(
            target_a.exists(),
            "target_a MUST survive direct call when journal.jsonl is unwritable"
        );
        fs::remove_dir_all(&journal_blocker).unwrap();

        // Case 2: operation-receipts directory is blocked by a regular file -> receipt creation fails BEFORE deletion
        let receipt_blocker = data_dir.join("operation-receipts");
        fs::write(&receipt_blocker, b"not a directory").unwrap();
        let p_b = target_b.to_string_lossy().to_string();
        let (stored_b, body_b) =
            crate::action::build_danger_delete_plan(std::slice::from_ref(&p_b), &data_dir)
                .expect("plan b");
        let chal_b = body_b["challenge_code"].as_str().unwrap().to_string();
        let ids_b = vec![stored_b.items[0].id.clone()];
        let sel_b = stored_b
            .approve_danger(stored_b.plan_id(), &ids_b, &chal_b, &data_dir)
            .expect("approve b");
        let res_b = execute_approved_danger_delete(sel_b, Some("receipt fail test"));
        assert_eq!(res_b["ok"], false, "{res_b}");
        assert_eq!(res_b["deleted_count"], 0);
        assert!(
            target_b.exists(),
            "target_b MUST survive when operation-receipts cannot be created"
        );
        fs::remove_file(&receipt_blocker).unwrap();

        // Case 3: operation-results directory is blocked by a regular file -> fails BEFORE any deletion
        let results_blocker = data_dir.join("operation-results");
        let _ = fs::remove_dir_all(&results_blocker);
        fs::write(&results_blocker, b"not a directory").unwrap();
        let p_c = target_c.to_string_lossy().to_string();
        let (stored_c, body_c) =
            crate::action::build_danger_delete_plan(std::slice::from_ref(&p_c), &data_dir)
                .expect("plan c");
        let chal_c = body_c["challenge_code"].as_str().unwrap().to_string();
        let ids_c = vec![stored_c.items[0].id.clone()];
        let sel_c = stored_c
            .approve_danger(stored_c.plan_id(), &ids_c, &chal_c, &data_dir)
            .expect("approve c");
        let res_c = execute_approved_danger_delete(sel_c, Some("results fail test"));
        assert_eq!(res_c["ok"], false, "{res_c}");
        assert_eq!(res_c["deleted_count"], 0);
        assert_eq!(res_c["code"], "AUDIT_STORAGE_UNAVAILABLE");
        assert!(
            target_c.exists(),
            "target_c MUST survive when operation-results cannot be created"
        );
        fs::remove_file(&results_blocker).unwrap();

        // Case 4: execution-reservations directory is blocked by a regular file -> fails BEFORE deletion
        let resv_blocker = data_dir.join("execution-reservations");
        let _ = fs::remove_dir_all(&resv_blocker);
        fs::write(&resv_blocker, b"not a directory").unwrap();
        let (stored_d, body_d) =
            crate::action::build_danger_delete_plan(std::slice::from_ref(&p_c), &data_dir)
                .expect("plan d");
        let chal_d = body_d["challenge_code"].as_str().unwrap().to_string();
        let ids_d = vec![stored_d.items[0].id.clone()];
        let sel_d = stored_d
            .approve_danger(stored_d.plan_id(), &ids_d, &chal_d, &data_dir)
            .expect("approve d");
        let res_d = execute_approved_danger_delete(sel_d, Some("reservation fail test"));
        assert_eq!(res_d["ok"], false, "{res_d}");
        assert_eq!(res_d["deleted_count"], 0);
        assert_eq!(res_d["code"], "AUDIT_STORAGE_UNAVAILABLE");
        assert!(
            target_c.exists(),
            "target_c MUST survive when execution-reservations cannot be created"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
