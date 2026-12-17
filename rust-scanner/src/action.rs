use crate::journal::{self, JournalRecord};
use crate::paths::safe_read_json;
use crate::safety::{
    self, canonicalize_with_winapi, check_deletable, check_deletable_with_context,
    check_path_syntactic, extract_volume_root, normalize_path_lower, SafetyContext,
};
use chrono::DateTime;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{implement, Error as WinError, HRESULT, PCWSTR};
use windows::Win32::Foundation::{E_ABORT, RPC_E_CHANGED_MODE};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, FILE_ATTRIBUTE_REPARSE_POINT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
    IShellItem, SHCreateItemFromParsingName, SHQueryRecycleBinW, FOFX_RECYCLEONDELETE,
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHQUERYRBINFO,
};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_SAFE_THRESHOLD_BYTES: f64 = 1_125_899_906_842_624.0; // 1 PB upper bound to prevent overflow
const TSF_DELETE_RECYCLE_IF_POSSIBLE: u32 = 0x0080;
pub const PLAN_TTL: Duration = Duration::from_secs(15 * 60);

pub fn normalize_windows_path(p: &str) -> String {
    normalize_path_lower(p)
}

pub fn has_path_traversal(p: &str) -> bool {
    safety::has_path_traversal(p)
}

pub fn is_protected_path(p: &str) -> Option<&'static str> {
    let reason = check_path_syntactic(p)?;
    match reason.code {
        "empty_path" => Some("Empty Path"),
        "path_traversal" => Some("Path Traversal Blocked"),
        "protected_pro_asset" => Some("Protected Engineering/Creative Source Asset"),
        "protected_drive_root" => Some("Protected Drive Root"),
        "protected_profile_root" => Some("Protected Profile Root"),
        "protected_known_folder" => Some("Protected Known Folder"),
        "protected_ai_agent_data" | "protected_ai_agent_memory" => Some("Protected AI-Agent Data"),
        _ => Some("Protected Windows System Path"),
    }
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Queries free bytes available on a volume root (e.g. `"C:\\"`) via `GetDiskFreeSpaceExW`.
pub fn query_volume_free_bytes(volume_root: &str) -> Option<u64> {
    let wide = to_wide_null(OsStr::new(volume_root));
    let mut free_avail: u64 = 0;
    let mut total: u64 = 0;
    let mut total_free: u64 = 0;
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(wide.as_ptr()),
            Some(&mut free_avail),
            Some(&mut total),
            Some(&mut total_free),
        )
        .ok()?;
    }
    Some(total_free)
}

fn query_recycle_bin_count(volume_root: &str) -> Option<i64> {
    let wide = to_wide_null(OsStr::new(volume_root));
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    unsafe { SHQueryRecycleBinW(PCWSTR(wide.as_ptr()), &mut info).ok()? };
    Some(info.i64NumItems)
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // COM is already initialized on this thread in another apartment model
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(format!("CoInitializeEx failed: {:?}", hr))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

#[implement(IFileOperationProgressSink)]
struct SafeRecycleProgressSink {
    aborted_permanent: Arc<AtomicBool>,
    recycled_verified: Arc<AtomicBool>,
}

impl IFileOperationProgressSink_Impl for SafeRecycleProgressSink {
    fn StartOperations(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn FinishOperations(&self, _hrresult: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreRenameItem(
        &self,
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
        _psznewname: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostRenameItem(
        &self,
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
        _psznewname: &PCWSTR,
        _hrrename: HRESULT,
        _psinewlycreated: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreMoveItem(
        &self,
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
        _psidestinationfolder: Option<&IShellItem>,
        _psznewname: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
        _psidestinationfolder: Option<&IShellItem>,
        _psznewname: &PCWSTR,
        _hrmove: HRESULT,
        _psinewlycreated: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreCopyItem(
        &self,
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
        _psidestinationfolder: Option<&IShellItem>,
        _psznewname: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostCopyItem(
        &self,
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
        _psidestinationfolder: Option<&IShellItem>,
        _psznewname: &PCWSTR,
        _hrcopy: HRESULT,
        _psinewlycreated: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreDeleteItem(
        &self,
        dwflags: u32,
        _psiitem: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        // Abort immediately if Windows Shell intends to permanently delete instead of recycling.
        if (dwflags & TSF_DELETE_RECYCLE_IF_POSSIBLE) == 0 {
            self.aborted_permanent.store(true, Ordering::SeqCst);
            return Err(WinError::from(E_ABORT));
        }
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
        hrdelete: HRESULT,
        psinewlycreated: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        // When Windows recycles an item, `psinewlycreated` is populated with the Recycle Bin IShellItem.
        if hrdelete.is_ok() && psinewlycreated.is_some() {
            self.recycled_verified.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    fn PreNewItem(
        &self,
        _dwflags: u32,
        _psidestinationfolder: Option<&IShellItem>,
        _psznewname: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostNewItem(
        &self,
        _dwflags: u32,
        _psidestinationfolder: Option<&IShellItem>,
        _psznewname: &PCWSTR,
        _psztemplatename: &PCWSTR,
        _dwfileattributes: u32,
        _hrnew: HRESULT,
        _psinewitem: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn UpdateProgress(&self, _iworktotal: u32, _iworksofar: u32) -> windows::core::Result<()> {
        Ok(())
    }

    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Safely recycles a single path via COM `IFileOperation` with `FOFX_RECYCLEONDELETE`
/// and an `IFileOperationProgressSink` that aborts if the item would be permanently deleted.
/// Always enforces `safety::check_deletable` before invoking COM, and verifies after the
/// operation that the item is gone AND confirmed in the Recycle Bin.
pub fn recycle_path_native(path: &str) -> Result<(), String> {
    let target = check_deletable(Path::new(path)).map_err(|r| format!("Blocked: {}", r.message))?;
    recycle_canonical_target(&target)
}

fn recycle_canonical_target(target: &safety::CanonicalTarget) -> Result<(), String> {
    let before_rb_count = query_recycle_bin_count(&target.volume_root);
    let _com = ComGuard::init()?;

    let aborted_permanent = Arc::new(AtomicBool::new(false));
    let recycled_verified = Arc::new(AtomicBool::new(false));

    let sink: IFileOperationProgressSink = SafeRecycleProgressSink {
        aborted_permanent: Arc::clone(&aborted_permanent),
        recycled_verified: Arc::clone(&recycled_verified),
    }
    .into();

    let wide = to_wide_null(target.canonical_path.as_os_str());
    let result: Result<(), String> = unsafe {
        let file_op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .map_err(|e| format!("Failed to create IFileOperation: {}", e))?;

        // FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI
        // Deliberately NO FOF_ALLOWUNDO silent-nuke fallback.
        let flags = FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
        file_op
            .SetOperationFlags(flags)
            .map_err(|e| format!("IFileOperation::SetOperationFlags failed: {}", e))?;

        let cookie = file_op
            .Advise(&sink)
            .map_err(|e| format!("IFileOperation::Advise failed: {}", e))?;

        let shell_item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
            .map_err(|e| {
                let _ = file_op.Unadvise(cookie);
                format!("SHCreateItemFromParsingName failed: {}", e)
            })?;

        if let Err(e) = file_op.DeleteItem(&shell_item, None) {
            let _ = file_op.Unadvise(cookie);
            return Err(format!("IFileOperation::DeleteItem failed: {}", e));
        }

        let perf_res = file_op.PerformOperations();
        let any_aborted = file_op
            .GetAnyOperationsAborted()
            .map(|b| b.as_bool())
            .unwrap_or(false);
        let _ = file_op.Unadvise(cookie);

        if aborted_permanent.load(Ordering::SeqCst) {
            return Err(
                "Aborted: item would be permanently deleted instead of moved to Recycle Bin"
                    .to_string(),
            );
        }
        if let Err(e) = perf_res {
            return Err(format!("IFileOperation::PerformOperations failed: {}", e));
        }
        if any_aborted {
            return Err("IFileOperation was aborted before completion".to_string());
        }
        Ok(())
    };

    result?;

    // Post-operation verification: item must be gone AND confirmed in the Recycle Bin.
    if target.canonical_path.exists() {
        return Err("Item still exists on disk after IFileOperation".to_string());
    }

    let in_bin_via_sink = recycled_verified.load(Ordering::SeqCst);
    let in_bin_via_count = match (
        before_rb_count,
        query_recycle_bin_count(&target.volume_root),
    ) {
        (Some(before), Some(after)) => after > before,
        _ => false,
    };

    if !in_bin_via_sink && !in_bin_via_count {
        return Err(
            "Recycle Bin verification failed: item removed but could not confirm presence in Recycle Bin"
                .to_string(),
        );
    }

    Ok(())
}

/// Server-side allowlist of known safe cache directories for `run_cache_clean`.
pub fn allowlisted_cache_dirs() -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    let mut add = |p: PathBuf| {
        if let Ok(canon) = canonicalize_with_winapi(&p) {
            let norm = normalize_path_lower(&canon.to_string_lossy());
            if !norm.is_empty() && !dirs.contains(&norm) {
                dirs.push(norm);
            }
        }
    };

    for var in ["TEMP", "TMP"] {
        if let Ok(v) = env::var(var) {
            if !v.trim().is_empty() {
                add(PathBuf::from(v));
            }
        }
    }
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        for sub in [
            "Temp",
            "npm-cache",
            r"pip\Cache",
            r"uv\cache",
            r"Yarn\Cache",
            r"pnpm\store",
            r"Microsoft\Windows\INetCache",
            "CrashDumps",
        ] {
            add(base.join(sub));
        }
    }
    if let Ok(roaming) = env::var("APPDATA") {
        add(PathBuf::from(roaming).join("npm-cache"));
    }

    dirs
}

/// Returns true ONLY if `path` is not a reparse point and its canonical path matches
/// one of the server-allowlisted cache directories.
pub fn is_allowlisted_cache_dir(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    let Ok(sym_meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if (sym_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 || !sym_meta.is_dir() {
        return false;
    }
    let Ok(canon) = canonicalize_with_winapi(path) else {
        return false;
    };
    let norm = normalize_path_lower(&canon.to_string_lossy());
    allowlisted_cache_dirs()
        .iter()
        .any(|allowed| allowed == &norm)
}

pub fn recycle_paths(paths: &[String]) -> Value {
    recycle_paths_with_journal(paths, None, None)
}

/// Safely moves user-confirmed paths to the Windows Recycle Bin via COM `IFileOperation`
/// (`FOFX_RECYCLEONDELETE`), enforcing `safety::check_deletable_with_context` (including user
/// exclusions from `settings.json`) on every item and running each item isolated so one failure
/// never aborts the rest of the batch.
pub fn recycle_paths_with_data_dir(paths: &[String], data_dir: Option<&Path>) -> Value {
    recycle_paths_with_journal(paths, data_dir, None)
}

pub fn recycle_paths_with_journal(
    paths: &[String],
    data_dir: Option<&Path>,
    plan_id: Option<&str>,
) -> Value {
    let session_id = journal::new_session_id();
    let mut results: Vec<Value> = Vec::with_capacity(paths.len());
    let mut estimated_freed_bytes: u64 = 0;
    let mut moved_count: usize = 0;
    let mut failed_count: usize = 0;
    let safety_ctx = SafetyContext {
        settings_dir: data_dir.map(|d| d.to_path_buf()),
        ..Default::default()
    };

    // Snapshot free disk space per volume before execution
    let mut volume_free_before: HashMap<String, u64> = HashMap::new();
    for raw_p in paths {
        let norm = normalize_path_lower(raw_p);
        if let Some(vol) = extract_volume_root(&norm) {
            volume_free_before
                .entry(vol.clone())
                .or_insert_with(|| query_volume_free_bytes(&vol).unwrap_or(0));
        }
    }

    for raw_p in paths {
        let p = raw_p.trim();
        let target = match check_deletable_with_context(Path::new(p), &safety_ctx) {
            Ok(t) => t,
            Err(reason) => {
                failed_count += 1;
                let err_msg = format!("Blocked: {}", reason.message);
                if let Some(dir) = data_dir {
                    let _ = journal::append_record(
                        dir,
                        &JournalRecord {
                            item_id: journal::new_item_id(),
                            session_id: session_id.clone(),
                            timestamp: journal::now_rfc3339(),
                            action_kind: "recycle_file".to_string(),
                            original_path: p.to_string(),
                            size: 0,
                            mtime: None,
                            plan_id: plan_id.map(str::to_string),
                            result: "blocked".to_string(),
                            error: Some(err_msg.clone()),
                            restored_path: None,
                            restored_item_id: None,
                        },
                    );
                }
                results.push(json!({
                    "path": p,
                    "ok": false,
                    "error": err_msg,
                    "block_code": reason.code,
                }));
                continue;
            }
        };

        let sz = target.size_bytes;
        let kind = if target.is_dir {
            "recycle_dir"
        } else {
            "recycle_file"
        };
        let canon_str = target.canonical_path.to_string_lossy().to_string();
        match recycle_canonical_target(&target) {
            Ok(()) => {
                moved_count += 1;
                estimated_freed_bytes = estimated_freed_bytes.saturating_add(sz);
                let mb = ((sz as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                if let Some(dir) = data_dir {
                    let _ = journal::append_record(
                        dir,
                        &JournalRecord {
                            item_id: journal::new_item_id(),
                            session_id: session_id.clone(),
                            timestamp: journal::now_rfc3339(),
                            action_kind: kind.to_string(),
                            original_path: canon_str,
                            size: sz,
                            mtime: target.mtime_secs,
                            plan_id: plan_id.map(str::to_string),
                            result: "ok".to_string(),
                            error: None,
                            restored_path: None,
                            restored_item_id: None,
                        },
                    );
                }
                results.push(json!({
                    "path": p,
                    "ok": true,
                    "freed_mb": mb,
                }));
            }
            Err(e) => {
                failed_count += 1;
                if let Some(dir) = data_dir {
                    let _ = journal::append_record(
                        dir,
                        &JournalRecord {
                            item_id: journal::new_item_id(),
                            session_id: session_id.clone(),
                            timestamp: journal::now_rfc3339(),
                            action_kind: kind.to_string(),
                            original_path: canon_str,
                            size: sz,
                            mtime: target.mtime_secs,
                            plan_id: plan_id.map(str::to_string),
                            result: "error".to_string(),
                            error: Some(e.clone()),
                            restored_path: None,
                            restored_item_id: None,
                        },
                    );
                }
                results.push(json!({
                    "path": p,
                    "ok": false,
                    "error": e,
                }));
            }
        }
    }

    let mut measured_freed_bytes: u64 = 0;
    for (vol, before) in &volume_free_before {
        if let Some(after) = query_volume_free_bytes(vol) {
            measured_freed_bytes =
                measured_freed_bytes.saturating_add(after.saturating_sub(*before));
        }
    }

    let freed_mb = ((estimated_freed_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0;
    let measured_freed_mb = ((measured_freed_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0;
    json!({
        "session_id": session_id,
        "moved_count": moved_count,
        "failed_count": failed_count,
        "freed_mb": freed_mb,
        "estimated_freed_bytes": estimated_freed_bytes,
        "measured_freed_bytes": measured_freed_bytes,
        "measured_freed_mb": measured_freed_mb,
        "results": results,
    })
}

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

#[derive(Clone, Copy, Debug, PartialEq)]
enum SizeUnit {
    Kb,
    Mb,
    Gb,
    Tb,
}

impl SizeUnit {
    fn to_bytes_multiplier(self) -> f64 {
        match self {
            SizeUnit::Kb => 1024.0,
            SizeUnit::Mb => 1_048_576.0,
            SizeUnit::Gb => 1_073_741_824.0,
            SizeUnit::Tb => 1_099_511_627_776.0,
        }
    }

    fn to_mb_multiplier(self) -> f64 {
        match self {
            SizeUnit::Kb => 1.0 / 1024.0,
            SizeUnit::Mb => 1.0,
            SizeUnit::Gb => 1024.0,
            SizeUnit::Tb => 1_048_576.0,
        }
    }
}

fn match_unit_suffix(token: &str) -> Option<(&str, SizeUnit)> {
    // Check longest suffixes first so "تيرابايت" matches before "تيرا", etc.
    const SUFFIXES: &[(&str, SizeUnit)] = &[
        ("تيرابايت", SizeUnit::Tb),
        ("جيجابايت", SizeUnit::Gb),
        ("غيغابايت", SizeUnit::Gb),
        ("ميجابايت", SizeUnit::Mb),
        ("ميغابايت", SizeUnit::Mb),
        ("كيلوبايت", SizeUnit::Kb),
        ("تيرا", SizeUnit::Tb),
        ("جيجا", SizeUnit::Gb),
        ("غيغا", SizeUnit::Gb),
        ("ميجا", SizeUnit::Mb),
        ("ميغا", SizeUnit::Mb),
        ("كيلو", SizeUnit::Kb),
        ("tib", SizeUnit::Tb),
        ("gib", SizeUnit::Gb),
        ("mib", SizeUnit::Mb),
        ("kib", SizeUnit::Kb),
        ("tb", SizeUnit::Tb),
        ("gb", SizeUnit::Gb),
        ("mb", SizeUnit::Mb),
        ("kb", SizeUnit::Kb),
    ];
    for (suf, unit) in SUFFIXES {
        if let Some(num_part) = token.strip_suffix(suf) {
            if !num_part.is_empty() {
                return Some((num_part, *unit));
            }
        }
    }
    None
}

fn match_standalone_unit(token: &str) -> Option<SizeUnit> {
    let clean = token.trim_matches(|c: char| !c.is_alphanumeric());
    match clean {
        "kb" | "kib" | "كيلو" | "كيلوبايت" => Some(SizeUnit::Kb),
        "mb" | "mib" | "ميجا" | "ميغا" | "ميجابايت" | "ميغابايت" => {
            Some(SizeUnit::Mb)
        }
        "gb" | "gib" | "جيجا" | "غيغا" | "جيجابايت" | "غيغابايت" => {
            Some(SizeUnit::Gb)
        }
        "tb" | "tib" | "تيرا" | "تيرابايت" => Some(SizeUnit::Tb),
        _ => None,
    }
}

fn safe_size_to_mb(value: f64, unit: SizeUnit) -> Option<f64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let bytes = value * unit.to_bytes_multiplier();
    if !bytes.is_finite() || bytes > MAX_SAFE_THRESHOLD_BYTES {
        return None;
    }
    let mb = value * unit.to_mb_multiplier();
    if mb.is_finite() {
        Some(mb)
    } else {
        None
    }
}

/// Extracts a size threshold in bytes from English or Arabic prompts (KB, MB, GB, TB).
/// Returns `None` on overflow, negative values, or when no size threshold is present.
pub fn extract_size_threshold_bytes(prompt: &str) -> Option<u64> {
    let mb = extract_mb_threshold(prompt)?;
    let bytes = mb * 1_048_576.0;
    if !bytes.is_finite() || bytes < 0.0 || bytes > (u64::MAX as f64) {
        return None;
    }
    Some(bytes.round() as u64)
}

pub fn extract_mb_threshold(prompt: &str) -> Option<f64> {
    // Matches numbers like "512kb", "512 KB", "100mb", "0.5 GB", "1.5 TB",
    // "500 كيلوبايت", "50 ميجا", "2 جيجابايت", "1.5 تيرابايت"
    let prompt_lower = prompt.to_lowercase();
    let tokens: Vec<&str> = prompt_lower.split_whitespace().collect();
    for (i, tok) in tokens.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '.');
        if clean.is_empty() {
            continue;
        }
        if let Some((num_part, unit)) = match_unit_suffix(clean) {
            if let Ok(v) = num_part.parse::<f64>() {
                if let Some(mb) = safe_size_to_mb(v, unit) {
                    return Some(mb);
                }
            }
        } else if let Ok(v) = clean.parse::<f64>() {
            if let Some(next) = tokens.get(i + 1) {
                if let Some(unit) = match_standalone_unit(next) {
                    if let Some(mb) = safe_size_to_mb(v, unit) {
                        return Some(mb);
                    }
                }
            }
        }
    }
    None
}

/// Extracts an age threshold in days from prompts such as `> 90d`, `> 1y`,
/// `older than 30 days`, `أقدم من 90 يوم`, `6 months`, etc.
pub fn extract_age_days_threshold(prompt: &str) -> Option<u64> {
    let pl = prompt.to_lowercase();
    let tokens: Vec<&str> = pl.split_whitespace().collect();

    fn parse_age_multiplier(unit: &str) -> Option<u64> {
        let u = unit.trim_matches(|c: char| !c.is_alphanumeric());
        match u {
            "d" | "day" | "days" | "يوم" | "أيام" | "ايام" | "يوما" | "tag" | "tage" | "tagen"
            | "día" | "días" | "dia" | "dias" | "天" | "gün" | "gun" | "日" | "일" => Some(1),
            "w" | "wk" | "wks" | "week" | "weeks" | "أسبوع" | "اسبوع" | "أسابيع" | "اسابيع"
            | "woche" | "wochen" | "semana" | "semanas" | "周" | "hafta" | "週間" | "주" => {
                Some(7)
            }
            "mo" | "mos" | "month" | "months" | "شهر" | "أشهر" | "اشهر" | "شهور" | "monat"
            | "monate" | "monaten" | "mes" | "meses" | "个月" | "ay" | "ヶ月" | "개월" => {
                Some(30)
            }
            "y" | "yr" | "yrs" | "year" | "years" | "سنة" | "سنه" | "سنوات" | "عام" | "أعوام"
            | "اعوام" | "jahr" | "jahre" | "jahren" | "año" | "años" | "ano" | "anos" | "年"
            | "yıl" | "yil" | "년" => Some(365),
            _ => None,
        }
    }

    const ATTACHED_SUFFIXES: &[(&str, u64)] = &[
        ("months", 30),
        ("month", 30),
        ("weeks", 7),
        ("week", 7),
        ("years", 365),
        ("year", 365),
        ("days", 1),
        ("day", 1),
        ("mos", 30),
        ("mo", 30),
        ("yrs", 365),
        ("yr", 365),
        ("wks", 7),
        ("wk", 7),
        ("يوم", 1),
        ("أيام", 1),
        ("ايام", 1),
        ("شهر", 30),
        ("أشهر", 30),
        ("سنة", 365),
        ("سنوات", 365),
        ("个月", 30),
        ("天", 1),
        ("年", 365),
        ("日", 1),
        ("일", 1),
        ("년", 365),
        ("d", 1),
        ("w", 7),
        ("y", 365),
    ];

    for (i, tok) in tokens.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| !c.is_alphanumeric());
        if clean.is_empty() {
            continue;
        }
        // Check attached form like "90d", "1y", "30days", "90يوم"
        for (suf, mult) in ATTACHED_SUFFIXES {
            if let Some(num_part) = clean.strip_suffix(suf) {
                if !num_part.is_empty() && num_part.chars().all(|c| c.is_ascii_digit()) {
                    if let Ok(v) = num_part.parse::<u64>() {
                        if v > 0 {
                            return v.checked_mul(*mult);
                        }
                    }
                }
            }
        }
        // Check separated form like "30 days", "90 يوم", "1 year"
        if clean.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(v) = clean.parse::<u64>() {
                if v > 0 {
                    if let Some(next) = tokens.get(i + 1) {
                        if let Some(mult) = parse_age_multiplier(next) {
                            return v.checked_mul(mult);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Extracts extension filters from prompts like `*.log`, `*.zip`, `*.tmp`, `.log`, `.mp4`.
/// Returns normalized lowercase extensions with leading dot (e.g. `[".log", ".zip"]`).
pub fn extract_extension_filters(prompt: &str) -> Vec<String> {
    let mut exts: Vec<String> = Vec::new();
    for raw_tok in prompt.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'')
    }) {
        let tok = raw_tok.trim();
        let candidate = tok.strip_prefix("*.").or_else(|| tok.strip_prefix('.'));
        if let Some(raw_ext) = candidate {
            let ext_clean = raw_ext.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
            if !ext_clean.is_empty()
                && ext_clean.len() <= 12
                && ext_clean
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_alphabetic())
                    .unwrap_or(false)
                && ext_clean.chars().all(|c| c.is_ascii_alphanumeric())
            {
                let norm = format!(".{}", ext_clean.to_lowercase());
                if !exts.contains(&norm) {
                    exts.push(norm);
                }
            }
        }
    }
    exts
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

pub fn prompt_wants_mutation(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            // English
            "delete",
            "clean",
            "remove",
            "recycle",
            "prune",
            "clear",
            "purge",
            "erase",
            "wipe",
            // Arabic
            "حذف",
            "احذف",
            "نظف",
            "تنظيف",
            "امسح",
            "مسح",
            "ازل",
            "إزالة",
            "ازالة",
            "تطهير",
            // German
            "löschen",
            "loeschen",
            "bereinigen",
            "entfernen",
            "aufräumen",
            "aufraeumen",
            "leeren",
            // Spanish
            "eliminar",
            "limpiar",
            "borrar",
            "quitar",
            "vaciar",
            "depurar",
            // Chinese
            "删除",
            "清理",
            "清除",
            "移除",
            "删掉",
            "清空",
            // Turkish
            "sil",
            "temizle",
            "kaldır",
            "kaldir",
            "temizlik",
            "boşalt",
            // Japanese
            "削除",
            "クリーン",
            "消去",
            "整理",
            "片付け",
            "掃除",
            // Korean
            "삭제",
            "정리",
            "제거",
            "청소",
            "비우기",
            "지우기",
        ],
    )
}

pub fn prompt_mentions_duplicates(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "duplicate",
            "dup",
            "مكرر",
            "المكررة",
            "duplikat",
            "doppelt",
            "duplicado",
            "重复",
            "yinelenen",
            "kopya",
            "重複",
            "중복",
        ],
    )
}

pub fn prompt_mentions_cache(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "cache",
            "كاش",
            "ذاكرة مؤقتة",
            "zwischenspeicher",
            "caché",
            "缓存",
            "önbellek",
            "onbellek",
            "キャッシュ",
            "캐시",
        ],
    )
}

pub fn prompt_mentions_temp(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "temp",
            "tmp",
            "dump",
            "مؤقت",
            "مؤقتة",
            "temporär",
            "temporario",
            "temporal",
            "临时",
            "geçici",
            "gecici",
            "一時",
            "임시",
        ],
    )
}

pub fn prompt_mentions_downloads(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "download",
            "تنزيل",
            "التنزيلات",
            "descarga",
            "下载",
            "indirilen",
            "ダウンロード",
            "다운로드",
        ],
    )
}

pub fn prompt_mentions_worktrees(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "worktree",
            "شجرة عمل",
            "أشجار العمل",
            "arbeitsbaum",
            "árbol de trabajo",
            "工作树",
            "çalışma ağacı",
            "ワークツリー",
            "워크트리",
        ],
    )
}

pub fn prompt_mentions_branches(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    contains_any(
        &pl,
        &[
            "branch",
            "branches",
            "merged",
            "فرع",
            "فروع",
            "مدمج",
            "zweig",
            "zweige",
            "rama",
            "ramas",
            "分支",
            "dal",
            "dallar",
            "ブランチ",
            "브랜치",
        ],
    )
}

fn prompt_mentions_video(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "video",
            "فيديو",
            "vídeo",
            "视频",
            "ビデオ",
            "동영상",
            "비디오",
        ],
    )
}

fn prompt_mentions_image(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "image",
            "photo",
            "صور",
            "صورة",
            "bild",
            "imagen",
            "图片",
            "图像",
            "resim",
            "görsel",
            "画像",
            "이미지",
            "사진",
        ],
    )
}

fn prompt_mentions_ai_models(pl: &str) -> bool {
    contains_any(
        pl,
        &[
            "ai",
            "model",
            "hugging",
            "ollama",
            "نموذج",
            "نماذج",
            "ذكاء",
            "modell",
            "modelo",
            "模型",
            "モデル",
            "모델",
        ],
    )
}

/// Validates that a local Git branch deletion is strictly safe:
/// - Never allows `main`, `master`, or `HEAD`
/// - Never allows flag-like branch names (starting with `-`, preventing `-D` / `--force` injection)
/// - Never allows invalid git ref characters or protected/traversal repo paths
pub fn validate_safe_branch_delete(repo: &str, branch: &str) -> Result<(), &'static str> {
    let repo_t = repo.trim();
    if repo_t.is_empty() {
        return Err("Empty repository path");
    }
    if is_protected_path(repo_t).is_some() {
        return Err("Protected or unsafe repository path");
    }
    let br = branch.trim();
    if br.is_empty() {
        return Err("Empty branch name");
    }
    if br.starts_with('-') {
        return Err("Invalid branch name: flag injection blocked");
    }
    let lower = br.to_lowercase();
    if matches!(lower.as_str(), "main" | "master" | "head") {
        return Err("Protected primary branch (main/master/HEAD) cannot be deleted");
    }
    if br.contains("..")
        || br.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '~' | '^' | ':' | '\\' | '?' | '*' | '[')
        })
    {
        return Err("Invalid characters in branch name");
    }
    Ok(())
}

fn run_git_quiet(repo: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

/// Lists local branches already merged into HEAD that are safe to delete with `git branch -d`.
/// Returns an empty Vec if the working tree is dirty, git is unavailable, or no safe branches exist.
pub fn list_safe_merged_branches(repo: &Path) -> Vec<String> {
    let Some(status) = run_git_quiet(repo, &["status", "--porcelain"]) else {
        return Vec::new();
    };
    if !status.is_empty() {
        return Vec::new();
    }
    let current = run_git_quiet(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap_or_else(|| "HEAD".to_string());
    let Some(merged_out) = run_git_quiet(repo, &["branch", "--merged"]) else {
        return Vec::new();
    };
    let repo_str = repo.to_string_lossy();
    merged_out
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('*') || trimmed.starts_with('+') {
                return None;
            }
            if trimmed == current || trimmed.starts_with('(') {
                return None;
            }
            if validate_safe_branch_delete(&repo_str, trimmed).is_ok() {
                Some(trimmed.to_string())
            } else {
                None
            }
        })
        .collect()
}

fn file_age_days(mtime_iso: Option<&str>, path: &str) -> Option<u64> {
    let now_ts = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    if let Some(iso) = mtime_iso {
        if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
            let ts = dt.timestamp().max(0) as u64;
            return Some(now_ts.saturating_sub(ts) / 86400);
        }
    }
    let mtime = fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(now_ts.saturating_sub(mtime) / 86400)
}

fn path_matches_extensions(path: &str, ext_filters: &[String]) -> bool {
    if ext_filters.is_empty() {
        return true;
    }
    Path::new(path)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .map(|ext| ext_filters.iter().any(|f| f == &ext))
        .unwrap_or(false)
}

fn load_json(data_dir: &Path, name: &str) -> Value {
    safe_read_json(&data_dir.join(name)).unwrap_or(Value::Null)
}

fn default_risk_tier() -> String {
    "moderate".to_string()
}

fn default_item_category() -> String {
    "General".to_string()
}

/// Classifies a filesystem path into WS5 risk tiers: `"safe" | "moderate" | "advanced"`.
/// AI models, Downloads, old installers, and user-authored folders are always `"advanced"`.
pub fn classify_path_risk(path: &str) -> &'static str {
    let norm = normalize_path_lower(path);
    // Advanced: AI models, Downloads, installers, user-authored libraries
    if norm.contains("\\downloads\\")
        || norm.contains("\\documents\\")
        || norm.contains("\\desktop\\")
        || norm.contains("\\pictures\\")
        || norm.contains("\\videos\\")
        || norm.contains("\\music\\")
        || norm.contains("\\.ollama\\")
        || norm.contains("\\huggingface\\")
        || norm.contains("\\lm-studio\\")
        || norm.contains("\\comfyui\\")
        || norm.ends_with(".exe")
        || norm.ends_with(".msi")
        || norm.ends_with(".msix")
        || norm.ends_with(".iso")
        || norm.ends_with(".gguf")
        || norm.ends_with(".safetensors")
        || norm.ends_with(".ckpt")
    {
        return "advanced";
    }
    // Safe: transient temp/crash dumps and reproducible package caches
    if norm.contains("\\temp\\")
        || norm.contains("\\tmp\\")
        || norm.contains("\\crashdumps\\")
        || norm.contains("\\npm-cache\\")
        || norm.contains("\\pip\\cache\\")
        || norm.contains("\\uv\\cache\\")
        || norm.contains("\\yarn\\cache\\")
        || norm.contains("\\pnpm\\store\\")
        || norm.contains("\\inetcache\\")
        || norm.ends_with(".tmp")
        || norm.ends_with(".dmp")
        || norm.ends_with(".mdmp")
    {
        return "safe";
    }
    "moderate"
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PlannedItem {
    pub id: String,
    pub kind: String, // "recycle_file" | "recycle_dir" | "git_worktree_remove" | "git_branch_delete" | "run_cache_clean" | "info"
    pub label: String,
    pub target: String,
    pub size_mb: f64,
    pub reason: String,
    #[serde(default = "default_risk_tier")]
    pub risk: String, // "safe" | "moderate" | "advanced"
    #[serde(default = "default_item_category")]
    pub category: String,
    #[serde(default)]
    pub excluded_by_rule: bool,
    pub exists_live: bool,
    pub blocked_reason: Option<String>,
    /// Server-side TOCTOU snapshot captured at plan creation time.
    #[serde(default, skip_serializing)]
    pub snapshot_size_bytes: Option<u64>,
    #[serde(default, skip_serializing)]
    pub snapshot_mtime_secs: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct StoredPlan {
    pub plan_id: String,
    pub section: String,
    pub prompt: String,
    pub created_at: Instant,
    pub items: Vec<PlannedItem>,
}

#[derive(Default)]
pub struct PlanStore {
    plans: HashMap<String, StoredPlan>,
}

impl PlanStore {
    pub fn prune_expired(&mut self) {
        self.plans.retain(|_, p| p.created_at.elapsed() <= PLAN_TTL);
    }

    pub fn insert(&mut self, plan: StoredPlan) {
        self.prune_expired();
        self.plans.insert(plan.plan_id.clone(), plan);
    }

    pub fn get_valid(&mut self, plan_id: &str) -> Option<StoredPlan> {
        self.prune_expired();
        self.plans.get(plan_id).cloned()
    }
}

pub fn generate_plan_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("OS CSPRNG unavailable for plan_id generation");
    let mut hex = String::with_capacity(37);
    hex.push_str("plan_");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

fn capture_live_snapshot(path: &str) -> (Option<u64>, Option<u64>) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (None, None);
    };
    let size = if meta.is_dir() {
        None
    } else {
        Some(meta.len())
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    (size, mtime)
}

/// Builds a server-side recycle plan for arbitrary user-inspected paths (e.g. File Intelligence,
/// Forgotten Files, Inspector drawer). Every path is checked with `safety::check_deletable` and
/// snapshotted for TOCTOU verification.
pub fn build_recycle_plan_for_paths(paths: &[String]) -> (StoredPlan, Value) {
    build_recycle_plan_for_paths_with_data_dir(paths, None)
}

pub fn build_recycle_plan_for_paths_with_data_dir(
    paths: &[String],
    data_dir: Option<&Path>,
) -> (StoredPlan, Value) {
    let plan_id = generate_plan_id();
    let mut items: Vec<PlannedItem> = Vec::with_capacity(paths.len());
    let mut excluded_by_rules_count = 0usize;
    let safety_ctx = SafetyContext {
        settings_dir: data_dir.map(|d| d.to_path_buf()),
        ..Default::default()
    };

    for (idx, raw) in paths.iter().take(100).enumerate() {
        let p = raw.trim().to_string();
        let path_obj = Path::new(&p);
        let exists = path_obj.exists();
        let is_dir = path_obj.is_dir();
        let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
        let (size_mb, blocked, excluded_by_rule) =
            match check_deletable_with_context(path_obj, &safety_ctx) {
                Ok(target) => (
                    ((target.size_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0,
                    None,
                    false,
                ),
                Err(reason) => {
                    let is_user_ex = reason.code == "user_excluded";
                    if is_user_ex {
                        excluded_by_rules_count += 1;
                    }
                    (
                        snap_sz
                            .map(|b| ((b as f64) / 1_048_576.0 * 100.0).round() / 100.0)
                            .unwrap_or(0.0),
                        Some(reason.message),
                        is_user_ex,
                    )
                }
            };
        let label = path_obj
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| p.clone());
        let risk = classify_path_risk(&p).to_string();
        items.push(PlannedItem {
            id: format!("REC-{}", idx + 1),
            kind: if is_dir {
                "recycle_dir".to_string()
            } else {
                "recycle_file".to_string()
            },
            label,
            target: p,
            size_mb,
            reason: "User-selected item for Recycle Bin".to_string(),
            risk,
            category: "Direct Selection".to_string(),
            excluded_by_rule,
            exists_live: exists,
            blocked_reason: blocked,
            snapshot_size_bytes: snap_sz,
            snapshot_mtime_secs: snap_mtime,
        });
    }

    let safe_count = items.iter().filter(|i| i.blocked_reason.is_none()).count();
    let blocked_count = items.iter().filter(|i| i.blocked_reason.is_some()).count();
    let stored = StoredPlan {
        plan_id: plan_id.clone(),
        section: "recycle".to_string(),
        prompt: "direct_recycle".to_string(),
        created_at: Instant::now(),
        items: items.clone(),
    };
    let body = json!({
        "plan_id": plan_id,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "executable_count": safe_count,
        "blocked_protected_count": blocked_count,
        "excluded_by_rules_count": excluded_by_rules_count,
        "items": items,
    });
    (stored, body)
}

/// Validates a duplicate-group recycle request (`{group_hash, paths}`):
/// 1. Looks up `group_hash` in `<data_dir>/duplicates.json`.
/// 2. Ensures every requested path belongs to that verified duplicate group.
/// 3. Verifies on disk that at least one verified copy in the group remains after deletion.
pub fn validate_duplicate_group_recycle(
    data_dir: &Path,
    group_hash: &str,
    requested_paths: &[String],
) -> Result<Vec<String>, String> {
    let hash_clean = group_hash.trim();
    if hash_clean.is_empty() {
        return Err("Missing duplicate group_hash".to_string());
    }
    if requested_paths.is_empty() {
        return Err("No paths provided for duplicate group".to_string());
    }

    let dups = load_json(data_dir, "duplicates.json");
    let group_files: Vec<String> = if let Some(group) =
        dups["verified_groups"].as_array().and_then(|groups| {
            groups
                .iter()
                .find(|g| g["hash_sha256"].as_str() == Some(hash_clean))
        }) {
        group["files"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f["path"].as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    } else if let Some(folder_group) = dups["duplicate_folders"].as_array().and_then(|groups| {
        groups
            .iter()
            .find(|g| g["merkle_hash"].as_str() == Some(hash_clean))
    }) {
        folder_group["folders"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        return Err(format!("Unknown duplicate group_hash: {}", hash_clean));
    };

    if group_files.len() < 2 {
        return Err("Duplicate group does not have multiple copies".to_string());
    }

    let group_norm_map: HashMap<String, String> = group_files
        .iter()
        .map(|p| (normalize_path_lower(p), p.clone()))
        .collect();

    let mut requested_norms: HashSet<String> = HashSet::new();
    let mut verified_targets: Vec<String> = Vec::new();
    for raw in requested_paths {
        let norm = normalize_path_lower(raw);
        let Some(canonical_member) = group_norm_map.get(&norm) else {
            return Err(format!(
                "Path '{}' does not belong to duplicate group '{}'",
                raw, hash_clean
            ));
        };
        if requested_norms.insert(norm) {
            verified_targets.push(canonical_member.clone());
        }
    }

    // Count how many copies in this group currently exist on disk and are NOT being deleted.
    let remaining_existing = group_files
        .iter()
        .filter(|p| {
            let norm = normalize_path_lower(p);
            !requested_norms.contains(&norm) && Path::new(p).exists()
        })
        .count();

    if remaining_existing == 0 {
        return Err(
            "Blocked: cannot delete the last remaining copy in a duplicate group (at least one verified copy must remain on disk)"
                .to_string(),
        );
    }

    Ok(verified_targets)
}

pub fn build_section_plan(data_dir: &Path, section: &str, prompt: &str) -> Value {
    build_section_plan_with_store(data_dir, section, prompt).1
}

pub fn build_section_plan_with_store(
    data_dir: &Path,
    section: &str,
    prompt: &str,
) -> (StoredPlan, Value) {
    let t0 = Instant::now();
    let plan_id = generate_plan_id();
    let pl = prompt.to_lowercase();
    let min_mb = extract_mb_threshold(&pl).unwrap_or(0.0);
    let min_age_days = extract_age_days_threshold(&pl);
    let ext_filters = extract_extension_filters(prompt);
    let wants_delete = prompt_wants_mutation(&pl);

    let mut items: Vec<PlannedItem> = Vec::new();
    let mut live_checked = 0usize;
    let mut already_deleted = 0usize;
    let mut excluded_by_rules_count = 0usize;
    let settings = crate::settings::load_settings(data_dir);
    let safety_ctx = SafetyContext {
        settings_dir: Some(data_dir.to_path_buf()),
        ..Default::default()
    };

    let summary_msg: String = match section {
        "duplicates" => {
            let dups = load_json(data_dir, "duplicates.json");
            let groups = dups["verified_groups"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let ignored_set: HashSet<String> = settings
                .ignored_duplicate_groups
                .iter()
                .map(|h| h.to_lowercase())
                .collect();
            let candidates: Vec<(String, String, f64, String, Option<String>)> = groups
                .iter()
                .filter(|g| {
                    let h = g["hash_sha256"].as_str().unwrap_or("").to_lowercase();
                    !ignored_set.contains(&h)
                })
                .flat_map(|g| {
                    let fmb = g["file_size_mb"].as_f64().unwrap_or(0.0);
                    let cat = g["category"].as_str().unwrap_or("File").to_string();
                    g["files"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|f| !f["is_recommended_keep"].as_bool().unwrap_or(false))
                        .map(move |f| {
                            (
                                f["name"].as_str().unwrap_or("file").to_string(),
                                f["path"].as_str().unwrap_or("").to_string(),
                                fmb,
                                cat.clone(),
                                f["mtime"].as_str().map(|s| s.to_string()),
                            )
                        })
                })
                .collect();

            let checked: Vec<(String, String, f64, String, Option<String>, bool)> = candidates
                .into_par_iter()
                .map(|(nm, p, mb, cat, mtime)| {
                    let ex = Path::new(&p).exists();
                    (nm, p, mb, cat, mtime, ex)
                })
                .collect();

            live_checked = checked.len();
            for (idx, (nm, p, mb, cat, mtime, ex)) in checked.into_iter().enumerate() {
                if !ex {
                    already_deleted += 1;
                    continue;
                }
                if mb < min_mb {
                    continue;
                }
                if !path_matches_extensions(&p, &ext_filters) {
                    continue;
                }
                if let Some(min_age) = min_age_days {
                    let age = file_age_days(mtime.as_deref(), &p).unwrap_or(0);
                    if age < min_age {
                        continue;
                    }
                }
                if prompt_mentions_video(&pl) && !cat.to_lowercase().contains("video") {
                    continue;
                }
                if prompt_mentions_image(&pl) && !cat.to_lowercase().contains("image") {
                    continue;
                }
                let (blocked, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => (None, false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (Some(r.message), is_ex)
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                items.push(PlannedItem {
                    id: format!("DUP-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Verified BLAKE3 redundant copy ({})", cat),
                    risk: "safe".to_string(),
                    category: "Duplicates".to_string(),
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                });
                if items.len() >= 120 {
                    break;
                }
            }
            format!(
                "Smart filter live-verified {} duplicate copies ({} already gone). Found {} live redundant file(s) matching your filter.",
                live_checked, already_deleted, items.len()
            )
        }

        "worktrees" => {
            let wt = load_json(data_dir, "worktrees.json");
            let list = wt["worktrees"].as_array().cloned().unwrap_or_default();
            for (idx, w) in list.iter().enumerate() {
                if w["is_primary"].as_bool().unwrap_or(true) {
                    continue;
                }
                let st = w["status"].as_str().unwrap_or("");
                let dirty = w["dirty_changes"].as_u64().unwrap_or(0)
                    + w["untracked_files"].as_u64().unwrap_or(0);
                let path = w["path"].as_str().unwrap_or("").to_string();
                let repo = w["repo_root"].as_str().unwrap_or("").to_string();
                let mb = w["size_mb"].as_f64().unwrap_or(0.0);
                let exists = Path::new(&path).exists();
                live_checked += 1;

                let is_safe_inactive = (st.contains("Completed")
                    || st.contains("Merged")
                    || st.contains("Inactive")
                    || st.contains("Orphaned"))
                    && dirty == 0;

                if !is_safe_inactive {
                    continue;
                }
                let (blocked, excluded_by_rule) =
                    match crate::settings::check_exclusions_list(&path, &settings.exclusions) {
                        Err(r) => {
                            excluded_by_rules_count += 1;
                            (Some(r.message), true)
                        }
                        Ok(()) => (
                            crate::project_guard::validate_worktree_removal(&repo, &path)
                                .err()
                                .map(|r| r.to_block_reason().message),
                            false,
                        ),
                    };
                items.push(PlannedItem {
                    id: format!("WT-{}", idx + 1),
                    kind: "git_worktree_remove".to_string(),
                    label: format!(
                        "{} ({})",
                        w["repo_name"].as_str().unwrap_or("repo"),
                        w["branch"].as_str().unwrap_or("detached")
                    ),
                    target: format!("{}||{}", repo, path),
                    size_mb: mb,
                    reason: format!("{} · Clean working tree (0 uncommitted changes)", st),
                    risk: "moderate".to_string(),
                    category: "Git Worktrees".to_string(),
                    excluded_by_rule,
                    exists_live: exists,
                    blocked_reason: blocked,
                    snapshot_size_bytes: None,
                    snapshot_mtime_secs: None,
                });
            }
            format!(
                "Smart filter inspected {} secondary worktrees. {} clean/inactive worktree(s) ready for safe removal (all dirty worktrees strictly protected).",
                live_checked,
                items.len()
            )
        }

        "storage" | "files" | "forgotten" => {
            let src_name = if section == "forgotten" {
                "forgotten_files.json"
            } else {
                "storage.json"
            };
            let doc = load_json(data_dir, src_name);
            let arr = if section == "forgotten" {
                doc["large_forgotten_files"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            } else {
                doc["largest_files"].as_array().cloned().unwrap_or_default()
            };

            let checked: Vec<(Value, bool)> = arr
                .into_par_iter()
                .map(|f| {
                    let p = f["path"].as_str().unwrap_or("");
                    let ex = Path::new(p).exists();
                    (f, ex)
                })
                .collect();
            live_checked = checked.len();

            for (idx, (f, ex)) in checked.into_iter().enumerate() {
                if !ex {
                    already_deleted += 1;
                    continue;
                }
                let p = f["path"].as_str().unwrap_or("").to_string();
                let nm = f["name"].as_str().unwrap_or("file").to_string();
                let mb = f["mb"]
                    .as_f64()
                    .unwrap_or_else(|| f["gb"].as_f64().unwrap_or(0.0) * 1024.0);
                if mb < min_mb {
                    continue;
                }
                if !path_matches_extensions(&p, &ext_filters) {
                    continue;
                }
                if let Some(min_age) = min_age_days {
                    let age = f["age_days"]
                        .as_u64()
                        .or_else(|| file_age_days(f["mtime"].as_str(), &p))
                        .unwrap_or(0);
                    if age < min_age {
                        continue;
                    }
                }
                let pl_path = p.to_lowercase();
                if prompt_mentions_downloads(&pl) && !pl_path.contains("\\downloads\\") {
                    continue;
                }
                if prompt_mentions_temp(&pl)
                    && !pl_path.contains("\\temp\\")
                    && !pl_path.ends_with(".dmp")
                    && !pl_path.ends_with(".tmp")
                {
                    continue;
                }
                let (blocked, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => (None, false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (Some(r.message), is_ex)
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                let risk = classify_path_risk(&p).to_string();
                let category = if pl_path.contains("\\downloads\\") {
                    "Downloads & Installers"
                } else if pl_path.contains("\\temp\\")
                    || pl_path.ends_with(".tmp")
                    || pl_path.ends_with(".dmp")
                {
                    "Temp & Caches"
                } else {
                    "Large Files"
                }
                .to_string();
                items.push(PlannedItem {
                    id: format!("FIL-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Live-verified active file ({:.1} MB)", mb),
                    risk,
                    category,
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                });
                if items.len() >= 80 {
                    break;
                }
            }
            format!(
                "Smart filter live-verified {} files ({} already deleted). Matched {} active file(s) for review/cleanup.",
                live_checked, already_deleted, items.len()
            )
        }

        "ai_workspaces" | "cleanup" | "command" => {
            let dev = load_json(data_dir, "dev_dependencies.json");
            let caches = dev["package_and_model_caches"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (idx, c) in caches.iter().enumerate() {
                let p = c["path"].as_str().unwrap_or("").to_string();
                let nm = c["name"].as_str().unwrap_or("cache").to_string();
                let mb = c["size_mb"].as_f64().unwrap_or(0.0);
                let repro = c["reproducibility"].as_str().unwrap_or("");
                let ex = Path::new(&p).exists();
                live_checked += 1;
                if !ex || mb < min_mb {
                    continue;
                }
                let is_ai_model = repro.contains("AI Models");
                if is_ai_model && !prompt_mentions_ai_models(&pl) {
                    continue;
                }
                let (blocked, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => (None, false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (Some(r.message), is_ex)
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                let risk = if is_ai_model { "advanced" } else { "safe" }.to_string();
                let category = if is_ai_model {
                    "AI Model Caches"
                } else {
                    "Package Caches"
                }
                .to_string();
                items.push(PlannedItem {
                    id: format!("CAC-{}", idx + 1),
                    kind: "recycle_dir".to_string(),
                    label: nm,
                    target: p,
                    size_mb: mb,
                    reason: format!("{} — safe to clear and auto-rebuilds on demand", repro),
                    risk,
                    category,
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                });
            }
            if let Ok(temp_dir) = env::var("TEMP") {
                if Path::new(&temp_dir).exists() && is_allowlisted_cache_dir(Path::new(&temp_dir)) {
                    let mut t_bytes = 0u64;
                    let mut t_cnt = 0usize;
                    if let Ok(rd) = fs::read_dir(&temp_dir) {
                        for e in rd.flatten().take(500) {
                            if let Ok(m) = e.metadata() {
                                if m.is_file() {
                                    t_bytes += m.len();
                                    t_cnt += 1;
                                }
                            }
                        }
                    }
                    if t_cnt > 0 {
                        items.push(PlannedItem {
                            id: "TMP-001".to_string(),
                            kind: "run_cache_clean".to_string(),
                            label: format!("Windows User Temp ({} files)", t_cnt),
                            target: temp_dir,
                            size_mb: ((t_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0,
                            reason: "Transient temporary files safe to purge".to_string(),
                            risk: "safe".to_string(),
                            category: "Temp & Caches".to_string(),
                            excluded_by_rule: false,
                            exists_live: true,
                            blocked_reason: None,
                            snapshot_size_bytes: None,
                            snapshot_mtime_secs: None,
                        });
                    }
                }
            }
            format!(
                "Smart filter live-checked {} reproducible dev/system cache locations. {} actionable cleanup item(s) ready.",
                live_checked,
                items.len()
            )
        }

        "projects" => {
            let pro = load_json(data_dir, "projects.json");
            let protected_count = pro["summary"]["total_protected_files"]
                .as_u64()
                .unwrap_or(0);
            let caches = pro["project_caches"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (idx, c) in caches.iter().enumerate() {
                let p = c["path"].as_str().unwrap_or("").to_string();
                let mb = c["size_mb"].as_f64().unwrap_or(0.0);
                let ex = Path::new(&p).exists();
                live_checked += 1;
                if !ex || mb < min_mb {
                    continue;
                }
                let pg_cfg =
                    crate::project_guard::ProjectGuardConfig::from_settings(Some(data_dir));
                let pro_safety_ctx = SafetyContext {
                    settings_dir: Some(data_dir.to_path_buf()),
                    min_project_age_days_override: Some(pg_cfg.min_project_age_days),
                    ..Default::default()
                };
                let (blocked, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &pro_safety_ctx) {
                        Ok(_) => (None, false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (Some(r.message), is_ex)
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                items.push(PlannedItem {
                    id: format!("PRO-{}", idx + 1),
                    kind: "recycle_dir".to_string(),
                    label: Path::new(&p)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string(),
                    target: p,
                    size_mb: mb,
                    reason: "Reproducible project cache (Intermediate / DerivedDataCache / Media Cache) — original source files untouched".to_string(),
                    risk: "moderate".to_string(),
                    category: "Project Caches".to_string(),
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                });
                if items.len() >= 40 {
                    break;
                }
            }
            format!(
                "Smart filter verified {} generated project cache folders. All {} engineering/creative source assets remain strictly PROTECTED.",
                live_checked, protected_count
            )
        }

        "git" | "branches" => {
            let git_doc = load_json(data_dir, "git_repos.json");
            let repos = git_doc["repositories"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut br_idx = 0usize;
            for repo in &repos {
                let repo_path = repo["path"].as_str().unwrap_or("");
                let repo_name = repo["name"].as_str().unwrap_or("repo");
                if repo_path.is_empty() {
                    continue;
                }
                let dirty = repo["uncommitted_changes"].as_u64().unwrap_or(0)
                    + repo["untracked_files"].as_u64().unwrap_or(0);
                live_checked += 1;
                if dirty > 0 {
                    continue;
                }
                let path_obj = Path::new(repo_path);
                let safe_branches = if path_obj.exists() {
                    list_safe_merged_branches(path_obj)
                } else {
                    repo["merged_branches"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str())
                                .filter(|b| validate_safe_branch_delete(repo_path, b).is_ok())
                                .map(|b| b.to_string())
                                .collect()
                        })
                        .unwrap_or_default()
                };
                for br in safe_branches {
                    br_idx += 1;
                    let blocked = validate_safe_branch_delete(repo_path, &br)
                        .err()
                        .map(|s| s.to_string());
                    items.push(PlannedItem {
                        id: format!("BR-{}", br_idx),
                        kind: "git_branch_delete".to_string(),
                        label: format!("{} ({})", repo_name, br),
                        target: format!("{}||{}", repo_path, br),
                        size_mb: 0.0,
                        reason:
                            "Merged local branch on clean working tree — safe `git branch -d` only"
                                .to_string(),
                        risk: "moderate".to_string(),
                        category: "Git Branches".to_string(),
                        excluded_by_rule: false,
                        exists_live: path_obj.exists(),
                        blocked_reason: blocked,
                        snapshot_size_bytes: None,
                        snapshot_mtime_secs: None,
                    });
                    if items.len() >= 100 {
                        break;
                    }
                }
                if items.len() >= 100 {
                    break;
                }
            }
            format!(
                "Smart filter inspected {} Git repositories. Found {} safe merged local branch(es) on clean working trees eligible for `git branch -d` (main/master/HEAD and dirty repos strictly protected).",
                live_checked,
                items.len()
            )
        }

        _ => {
            let cls = load_json(data_dir, "classification.json");
            let all_items = cls["items"].as_array().cloned().unwrap_or_default();
            for (idx, it) in all_items.iter().enumerate() {
                let cat = it["category"].as_str().unwrap_or("").to_lowercase();
                let title = it["title"].as_str().unwrap_or("").to_string();
                let action = it["recommended_action"].as_str().unwrap_or("").to_string();
                let gb = it["storage_impact_gb"].as_f64().unwrap_or(0.0);
                let risk_str = it["risk_level"]
                    .as_str()
                    .unwrap_or("moderate")
                    .to_lowercase();
                let risk = match risk_str.as_str() {
                    "safe" | "low-risk" | "low" => "safe",
                    "advanced" | "archive" | "high" => "advanced",
                    _ => "moderate",
                }
                .to_string();
                let matches_sec = match section {
                    "git" => cat.contains("git"),
                    "hardware" => cat.contains("hardware"),
                    "os_health" => cat.contains("operating") || cat.contains("system"),
                    "security" => cat.contains("security"),
                    _ => true,
                };
                if matches_sec {
                    items.push(PlannedItem {
                        id: format!("ADV-{}", idx + 1),
                        kind: "info".to_string(),
                        label: title,
                        target: action,
                        size_mb: (gb * 1024.0 * 100.0).round() / 100.0,
                        reason: format!(
                            "{} · Severity: {}",
                            it["classification"].as_str().unwrap_or("Review"),
                            it["severity"].as_str().unwrap_or("Info")
                        ),
                        risk,
                        category: it["category"].as_str().unwrap_or("Advisory").to_string(),
                        excluded_by_rule: false,
                        exists_live: true,
                        blocked_reason: None,
                        snapshot_size_bytes: None,
                        snapshot_mtime_secs: None,
                    });
                }
            }
            format!(
                "Smart filter analyzed live '{}' section state for filter '{}'. Generated {} targeted diagnostic/remediation recommendation(s).",
                section,
                prompt.chars().take(60).collect::<String>(),
                items.len()
            )
        }
    };

    let safe_items: Vec<&PlannedItem> = items
        .iter()
        .filter(|i| i.blocked_reason.is_none() && i.kind != "info")
        .collect();
    let total_mb: f64 = safe_items.iter().map(|i| i.size_mb).sum();
    let blocked_cnt = items.iter().filter(|i| i.blocked_reason.is_some()).count();

    let stored = StoredPlan {
        plan_id: plan_id.clone(),
        section: section.to_string(),
        prompt: prompt.to_string(),
        created_at: Instant::now(),
        items: items.clone(),
    };

    let response = json!({
        "engine": "ATLAS Native Rust Smart Filter",
        "plan_id": plan_id,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "section": section,
        "prompt": prompt,
        "wants_mutation": wants_delete,
        "filters": {
            "min_mb": min_mb,
            "min_age_days": min_age_days,
            "extensions": ext_filters,
        },
        "elapsed_ms": t0.elapsed().as_millis(),
        "live_checked_count": live_checked,
        "already_deleted_skipped": already_deleted,
        "executable_count": safe_items.len(),
        "blocked_protected_count": blocked_cnt,
        "excluded_by_rules_count": excluded_by_rules_count,
        "estimated_reclaim_mb": (total_mb * 100.0).round() / 100.0,
        "estimated_reclaim_gb": (total_mb / 1024.0 * 100.0).round() / 100.0,
        "summary": summary_msg,
        "items": items,
    });

    (stored, response)
}

pub fn execute_plan_items(items: Vec<PlannedItem>) -> Value {
    execute_plan_items_with_journal(items, None, None)
}

pub fn execute_plan_items_with_data_dir(items: Vec<PlannedItem>, data_dir: Option<&Path>) -> Value {
    execute_plan_items_with_journal(items, data_dir, None)
}

pub fn execute_plan_items_with_journal(
    items: Vec<PlannedItem>,
    data_dir: Option<&Path>,
    plan_id: Option<&str>,
) -> Value {
    let t0 = Instant::now();
    let session_id = journal::new_session_id();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut freed_mb = 0.0f64;
    let mut estimated_freed_bytes = 0u64;
    let mut logs: Vec<Value> = Vec::new();
    let safety_ctx = SafetyContext {
        settings_dir: data_dir.map(|d| d.to_path_buf()),
        ..Default::default()
    };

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

    // Snapshot disk free space per volume before execution
    let mut volume_free_before: HashMap<String, u64> = HashMap::new();
    for it in &items {
        let path_part = it.target.split("||").next().unwrap_or(&it.target);
        let norm = normalize_path_lower(path_part);
        if let Some(vol) = extract_volume_root(&norm) {
            volume_free_before
                .entry(vol.clone())
                .or_insert_with(|| query_volume_free_bytes(&vol).unwrap_or(0));
        }
    }

    // WS12 item 2: Each item runs isolated; a failure on one item NEVER aborts the remaining items.
    for it in items {
        if it.kind == "info" {
            continue;
        }

        match it.kind.as_str() {
            "recycle_file" | "recycle_dir" => {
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
                if !path_obj.exists() {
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

                match recycle_canonical_target(&canonical) {
                    Ok(()) => {
                        succeeded += 1;
                        estimated_freed_bytes =
                            estimated_freed_bytes.saturating_add(canonical.size_bytes);
                        freed_mb += it.size_mb;
                        log_journal(
                            &it.kind,
                            canon_str,
                            canonical.size_bytes,
                            canonical.mtime_secs,
                            "ok",
                            None,
                        );
                        logs.push(json!({"id": it.id, "target": it.target, "ok": true, "message": format!("Moved to Recycle Bin ({:.2} MB)", it.size_mb)}));
                    }
                    Err(e) => {
                        failed += 1;
                        log_journal(
                            &it.kind,
                            canon_str,
                            canonical.size_bytes,
                            canonical.mtime_secs,
                            "error",
                            Some(e.clone()),
                        );
                        logs.push(
                            json!({"id": it.id, "target": it.target, "ok": false, "message": e}),
                        );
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
                match crate::project_guard::remove_worktree_safely(repo, wt_path) {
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
                // Strictly execute `git branch -d -- <branch>` (NEVER `-D`)
                let out = Command::new("git")
                    .args(["-C", repo, "branch", "-d", "--", branch])
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
                match out {
                    Ok(o) if o.status.success() => {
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
                    Ok(o) => {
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
                    Err(e) => {
                        failed += 1;
                        let err = e.to_string();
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
                if let Ok(rd) = fs::read_dir(target_path) {
                    for entry in rd.flatten().take(300) {
                        let p = entry.path();
                        if let Ok(target) = check_deletable_with_context(&p, &safety_ctx) {
                            if !target.is_dir {
                                let canon_str = target.canonical_path.to_string_lossy().to_string();
                                match recycle_canonical_target(&target) {
                                    Ok(()) => {
                                        cleared += 1;
                                        cleared_bytes =
                                            cleared_bytes.saturating_add(target.size_bytes);
                                        log_journal(
                                            "run_cache_clean_item",
                                            canon_str,
                                            target.size_bytes,
                                            target.mtime_secs,
                                            "ok",
                                            None,
                                        );
                                    }
                                    Err(e) => {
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
                succeeded += 1;
                estimated_freed_bytes = estimated_freed_bytes.saturating_add(cleared_bytes);
                let cleared_mb = ((cleared_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                freed_mb += cleared_mb;
                logs.push(json!({
                    "id": it.id,
                    "target": it.target,
                    "ok": true,
                    "message": format!("Safely moved {} unlocked temp file(s) to Recycle Bin ({} skipped/locked)", cleared, child_failed)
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
                match crate::cleaners::compress::execute_compress(
                    Path::new(it.target.trim()),
                    data_dir,
                    plan_id,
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

    json!({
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::atomic_write_json;

    #[test]
    fn blocks_protected_windows_system_paths() {
        let protected = [
            r"C:\Windows\System32\ntdll.dll",
            r"c:\windows\explorer.exe",
            r"C:\WINDOWS",
            r"C:\Program Files\Common Files\app.dll",
            r"C:\Program Files (x86)\Legacy\tool.exe",
            r"C:\ProgramData\Microsoft\Windows Defender\scan.dat",
            r"C:\Recovery\WindowsRE\winre.wim",
            r"C:\System Volume Information\tracking.log",
            "C:/Windows/System32/cmd.exe",
            r"\\?\C:\Program Files\App\bin.exe",
        ];
        for path in protected {
            assert_eq!(
                is_protected_path(path),
                Some("Protected Windows System Path"),
                "Expected system path to be blocked: {}",
                path
            );
        }
    }

    #[test]
    fn allows_safe_user_paths_with_similar_prefixes() {
        let safe = [
            r"C:\WindowsBackup\old.zip",
            r"C:\ProgramDataArchive\notes.txt",
            r"D:\Downloads\installer.exe",
            r"C:\Users\Demo\Downloads\video.mp4",
        ];
        for path in safe {
            assert_eq!(
                is_protected_path(path),
                None,
                "Expected non-system path to be allowed: {}",
                path
            );
        }
    }

    #[test]
    fn blocks_protected_engineering_and_creative_extensions_case_insensitively() {
        let extensions = [
            ".dwg",
            ".rvt",
            ".ifc",
            ".edb",
            ".blend",
            ".uproject",
            ".psd",
            ".ai",
            ".skp",
            ".prproj",
            ".aep",
            ".drp",
        ];
        for ext in extensions {
            let lower = format!(r"D:\Projects\asset{}", ext);
            let upper = format!(r"D:\Projects\ASSET{}", ext.to_uppercase());
            let mixed = format!(r"D:\Projects\Asset.{}", ext[1..].to_uppercase());
            assert_eq!(
                is_protected_path(&lower),
                Some("Protected Engineering/Creative Source Asset")
            );
            assert_eq!(
                is_protected_path(&upper),
                Some("Protected Engineering/Creative Source Asset")
            );
            assert_eq!(
                is_protected_path(&mixed),
                Some("Protected Engineering/Creative Source Asset")
            );
        }
    }

    #[test]
    fn parses_english_and_arabic_prompts_and_thresholds() {
        assert_eq!(
            extract_mb_threshold("delete duplicates over 100mb"),
            Some(100.0)
        );
        assert_eq!(
            extract_mb_threshold("clean files larger than 250 MB"),
            Some(250.0)
        );
        assert_eq!(extract_mb_threshold("remove videos > 1.5gb"), Some(1536.0));
        assert_eq!(
            extract_mb_threshold("prune caches above 2 GB,"),
            Some(2048.0)
        );
        assert_eq!(extract_mb_threshold("list all duplicates"), None);

        assert_eq!(
            extract_mb_threshold("احذف الملفات المكررة أكبر من 50 ميجا"),
            Some(50.0)
        );
        assert_eq!(
            extract_mb_threshold("نظف الملفات أكثر من 2 جيجا"),
            Some(2048.0)
        );
        assert_eq!(extract_mb_threshold("حذف 500 ميغا"), Some(500.0));
        assert_eq!(extract_mb_threshold("تنظيف 1.5 غيغا"), Some(1536.0));
        assert_eq!(extract_mb_threshold("امسح الملفات فوق 75ميجا"), Some(75.0));

        assert!(prompt_wants_mutation("Delete large duplicates"));
        assert!(prompt_wants_mutation("Clean temp folder"));
        assert!(prompt_wants_mutation("Recycle old installers"));
        assert!(prompt_wants_mutation("Prune inactive worktrees"));
        assert!(prompt_wants_mutation("احذف الملفات المكررة"));
        assert!(prompt_wants_mutation("نظف الملفات المؤقتة"));
        assert!(prompt_wants_mutation("امسح الكاش"));
        assert!(prompt_wants_mutation("ازل النسخ الزائدة"));

        assert!(!prompt_wants_mutation("show largest files"));
        assert!(!prompt_wants_mutation("عرض الملفات الكبيرة"));
    }

    #[test]
    fn validates_path_edge_cases_traversal_empty_and_nonexistent() {
        assert_eq!(is_protected_path(""), Some("Empty Path"));
        assert_eq!(is_protected_path("   \t\n  "), Some("Empty Path"));
        assert_eq!(
            is_protected_path(r"C:\Users\Demo\..\..\Windows\System32\cmd.exe"),
            Some("Protected Windows System Path")
        );
        assert_eq!(
            is_protected_path("C:/Temp/../Program Files/app.exe"),
            Some("Protected Windows System Path")
        );
        assert_eq!(
            is_protected_path(r"..\..\secret.txt"),
            Some("Path Traversal Blocked")
        );
        assert_eq!(
            is_protected_path(r"D:\Workspace\..\other.zip"),
            Some("Path Traversal Blocked")
        );

        let nonexistent = r"Z:\__atlas_nonexistent_dir_9999__\missing_file.tmp";
        let plan_items = vec![
            PlannedItem {
                id: "TEST-NONEXIST".to_string(),
                kind: "recycle_file".to_string(),
                label: "missing_file.tmp".to_string(),
                target: nonexistent.to_string(),
                size_mb: 12.5,
                reason: "Test non-existent target".to_string(),
                risk: "safe".to_string(),
                category: "Test".to_string(),
                excluded_by_rule: false,
                exists_live: false,
                blocked_reason: None,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
            },
            PlannedItem {
                id: "TEST-PROTECTED".to_string(),
                kind: "recycle_file".to_string(),
                label: "drawing.dwg".to_string(),
                target: r"D:\Projects\drawing.DWG".to_string(),
                size_mb: 5.0,
                reason: "Test protected extension".to_string(),
                risk: "advanced".to_string(),
                category: "Test".to_string(),
                excluded_by_rule: false,
                exists_live: false,
                blocked_reason: None,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
            },
            PlannedItem {
                id: "TEST-EMPTY".to_string(),
                kind: "recycle_file".to_string(),
                label: "empty".to_string(),
                target: "".to_string(),
                size_mb: 1.0,
                reason: "Test empty target".to_string(),
                risk: "moderate".to_string(),
                category: "Test".to_string(),
                excluded_by_rule: false,
                exists_live: false,
                blocked_reason: None,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
            },
        ];

        let res = execute_plan_items(plan_items);
        assert_eq!(res["succeeded"].as_u64(), Some(0));
        assert_eq!(res["failed"].as_u64(), Some(3));
        let logs = res["logs"].as_array().expect("logs array");
        assert_eq!(logs.len(), 3);
        assert_eq!(logs[0]["ok"].as_bool(), Some(false));
        assert!(logs[0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("not found"));
        assert_eq!(logs[1]["ok"].as_bool(), Some(false));
        assert!(logs[1]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Blocked"));
        assert_eq!(logs[2]["ok"].as_bool(), Some(false));
        assert!(logs[2]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Empty Path"));
    }

    #[test]
    fn projects_plan_interpolates_dynamic_protected_file_count() {
        let dir = env::temp_dir().join(format!("atlas_action_pro_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        atomic_write_json(
            &dir.join("projects.json"),
            &json!({
                "summary": { "total_protected_files": 42 },
                "project_caches": []
            }),
        )
        .unwrap();

        let plan = build_section_plan(&dir, "projects", "clean project caches");
        let summary = plan["summary"].as_str().unwrap_or("");
        assert!(summary.contains("All 42 engineering/creative source assets"));
        assert!(!summary.contains("10,126"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_kb_mb_gb_tb_and_arabic_size_units_with_overflow_guard() {
        assert_eq!(extract_mb_threshold("delete files > 512 KB"), Some(0.5));
        assert_eq!(extract_mb_threshold("clean logs over 512kb"), Some(0.5));
        assert_eq!(extract_mb_threshold("remove files > 0.5 GB"), Some(512.0));
        assert_eq!(
            extract_mb_threshold("find archives > 1.5 TB"),
            Some(1.5 * 1024.0 * 1024.0)
        );
        assert_eq!(
            extract_size_threshold_bytes("clean > 512 KB"),
            Some(512 * 1024)
        );
        assert_eq!(
            extract_size_threshold_bytes("clean > 0.5 GB"),
            Some(512 * 1024 * 1024)
        );
        assert_eq!(
            extract_size_threshold_bytes("clean > 1.5 TB"),
            Some(1_649_267_441_664)
        );

        // Arabic KB / MB / GB / TB units
        assert_eq!(
            extract_mb_threshold("احذف الملفات أكبر من 512 كيلوبايت"),
            Some(0.5)
        );
        assert_eq!(extract_mb_threshold("نظف أكثر من 1024 كيلو"), Some(1.0));
        assert_eq!(
            extract_mb_threshold("احذف أكبر من 250 ميجابايت"),
            Some(250.0)
        );
        assert_eq!(
            extract_mb_threshold("نظف ملفات فوق 2 جيجابايت"),
            Some(2048.0)
        );
        assert_eq!(
            extract_mb_threshold("امسح أكبر من 1.5 تيرابايت"),
            Some(1.5 * 1024.0 * 1024.0)
        );
        assert_eq!(extract_mb_threshold("حذف 1تيرا"), Some(1024.0 * 1024.0));

        // Overflow / invalid guards
        assert_eq!(extract_mb_threshold("delete > 999999999999 TB"), None);
        assert_eq!(extract_mb_threshold("delete > 1e308 GB"), None);
        assert_eq!(
            extract_size_threshold_bytes("delete > 999999999999 TB"),
            None
        );
    }

    #[test]
    fn recognizes_multilingual_action_and_target_synonyms() {
        // Mutation synonyms across 8 languages
        let mutation_prompts = [
            "Clean old cache files",                       // English
            "احذف الملفات المكررة",                        // Arabic
            "Alte Duplikate löschen und Cache bereinigen", // German
            "Eliminar duplicados y limpiar caché",         // Spanish
            "清理重复文件和临时缓存",                      // Chinese
            "Yinelenen dosyaları sil ve önbellek temizle", // Turkish
            "重複ファイルを削除してキャッシュをクリーン",  // Japanese
            "중복 파일 삭제 및 임시 캐시 정리",            // Korean
        ];
        for p in mutation_prompts {
            assert!(
                prompt_wants_mutation(p),
                "Expected mutation intent for prompt: {}",
                p
            );
        }

        // Category synonyms
        assert!(prompt_mentions_duplicates("Duplikate löschen"));
        assert!(prompt_mentions_duplicates("Eliminar duplicados"));
        assert!(prompt_mentions_duplicates("清理重复文件"));
        assert!(prompt_mentions_duplicates("Yinelenen dosyaları sil"));
        assert!(prompt_mentions_duplicates("重複ファイルを削除"));
        assert!(prompt_mentions_duplicates("중복 파일 삭제"));

        assert!(prompt_mentions_cache("Zwischenspeicher leeren"));
        assert!(prompt_mentions_cache("Limpiar caché"));
        assert!(prompt_mentions_cache("清空缓存"));
        assert!(prompt_mentions_cache("Önbellek temizle"));
        assert!(prompt_mentions_cache("キャッシュ削除"));
        assert!(prompt_mentions_cache("캐시 정리"));

        assert!(prompt_mentions_temp("Temporäre Dateien entfernen"));
        assert!(prompt_mentions_temp("Borrar archivos temporales"));
        assert!(prompt_mentions_temp("清理临时文件"));
        assert!(prompt_mentions_temp("Geçici dosyaları sil"));
        assert!(prompt_mentions_temp("一時ファイルを削除"));
        assert!(prompt_mentions_temp("임시 파일 제거"));

        assert!(prompt_mentions_worktrees("Arbeitsbaum entfernen"));
        assert!(prompt_mentions_worktrees("清理工作树"));
        assert!(prompt_mentions_worktrees("ワークツリーを整理"));
        assert!(prompt_mentions_worktrees("워크트리 정리"));

        assert!(prompt_mentions_branches("Gemergte Zweige löschen"));
        assert!(prompt_mentions_branches("Eliminar ramas fusionadas"));
        assert!(prompt_mentions_branches("清理已合并分支"));
        assert!(prompt_mentions_branches("فروع مدمجة"));
        assert!(prompt_mentions_branches("マージ済みブランチを削除"));
        assert!(prompt_mentions_branches("병합된 브랜치 삭제"));
    }

    #[test]
    fn parses_age_thresholds_and_extension_filters_while_blocking_protected_assets() {
        assert_eq!(extract_age_days_threshold("delete logs > 90d"), Some(90));
        assert_eq!(extract_age_days_threshold("clean archives > 1y"), Some(365));
        assert_eq!(
            extract_age_days_threshold("remove files older than 30 days"),
            Some(30)
        );
        assert_eq!(
            extract_age_days_threshold("احذف الملفات أقدم من 90 يوم"),
            Some(90)
        );
        assert_eq!(
            extract_age_days_threshold("archive files older than 6 months"),
            Some(180)
        );

        assert_eq!(
            extract_extension_filters("clean *.log and *.tmp files > 50 MB"),
            vec![".log".to_string(), ".tmp".to_string()]
        );
        assert_eq!(
            extract_extension_filters("delete *.ZIP, *.dwg, *.psd, *.blend > 0.5 GB"),
            vec![
                ".zip".to_string(),
                ".dwg".to_string(),
                ".psd".to_string(),
                ".blend".to_string()
            ]
        );

        // End-to-end plan verification: even when prompt explicitly matches *.dwg, *.psd, *.blend,
        // protected extensions MUST remain strictly blocked!
        let dir = env::temp_dir().join(format!("atlas_ext_filter_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let log_file = dir.join("old.log");
        let dwg_file = dir.join("blueprint.dwg");
        let psd_file = dir.join("poster.psd");
        let blend_file = dir.join("scene.blend");
        fs::write(&log_file, "log data").unwrap();
        fs::write(&dwg_file, "cad data").unwrap();
        fs::write(&psd_file, "psd data").unwrap();
        fs::write(&blend_file, "blend data").unwrap();

        atomic_write_json(
            &dir.join("forgotten_files.json"),
            &json!({
                "large_forgotten_files": [
                    {
                        "path": log_file.to_string_lossy(),
                        "name": "old.log",
                        "mb": 120.0,
                        "age_days": 120
                    },
                    {
                        "path": dwg_file.to_string_lossy(),
                        "name": "blueprint.dwg",
                        "mb": 200.0,
                        "age_days": 400
                    },
                    {
                        "path": psd_file.to_string_lossy(),
                        "name": "poster.psd",
                        "mb": 150.0,
                        "age_days": 200
                    },
                    {
                        "path": blend_file.to_string_lossy(),
                        "name": "scene.blend",
                        "mb": 180.0,
                        "age_days": 250
                    }
                ]
            }),
        )
        .unwrap();

        let plan = build_section_plan(
            &dir,
            "forgotten",
            "delete *.log *.dwg *.psd *.blend older than 90 days > 100 MB",
        );
        assert_eq!(plan["executable_count"].as_u64(), Some(1));
        assert_eq!(plan["blocked_protected_count"].as_u64(), Some(3));
        let items = plan["items"].as_array().expect("items array");
        assert_eq!(items.len(), 4);
        for item in items {
            let label = item["label"].as_str().unwrap_or("");
            if label == "old.log" {
                assert!(item["blocked_reason"].is_null());
            } else {
                assert_eq!(
                    item["blocked_reason"].as_str(),
                    Some("Protected Engineering/Creative Source Asset"),
                    "Protected asset {} MUST be blocked even when explicitly matched",
                    label
                );
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validates_safe_merged_branch_deletion_rules() {
        let repo = r"D:\Projects\my-repo";
        assert!(validate_safe_branch_delete(repo, "feat/old-merged").is_ok());
        assert!(validate_safe_branch_delete(repo, "fix/issue-42").is_ok());

        // Primary branches strictly blocked
        assert!(validate_safe_branch_delete(repo, "main").is_err());
        assert!(validate_safe_branch_delete(repo, "MAIN").is_err());
        assert!(validate_safe_branch_delete(repo, "master").is_err());
        assert!(validate_safe_branch_delete(repo, "HEAD").is_err());

        // Flag injection (including -D / --force) strictly blocked
        assert!(validate_safe_branch_delete(repo, "-D").is_err());
        assert!(validate_safe_branch_delete(repo, "--force").is_err());
        assert!(validate_safe_branch_delete(repo, "-D feat/test").is_err());

        // Invalid ref characters & protected repo paths blocked
        assert!(validate_safe_branch_delete(repo, "feat..bad").is_err());
        assert!(validate_safe_branch_delete(repo, "").is_err());
        assert!(validate_safe_branch_delete(r"C:\Windows\System32", "feat/x").is_err());

        // Execution rejects main/master/-D without invoking force delete
        let res = execute_plan_items(vec![
            PlannedItem {
                id: "BR-MAIN".to_string(),
                kind: "git_branch_delete".to_string(),
                label: "repo (main)".to_string(),
                target: format!("{}||main", repo),
                size_mb: 0.0,
                reason: "test".to_string(),
                risk: "moderate".to_string(),
                category: "Git Branches".to_string(),
                excluded_by_rule: false,
                exists_live: true,
                blocked_reason: None,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
            },
            PlannedItem {
                id: "BR-FORCE".to_string(),
                kind: "git_branch_delete".to_string(),
                label: "repo (-D)".to_string(),
                target: format!("{}||-D", repo),
                size_mb: 0.0,
                reason: "test".to_string(),
                risk: "moderate".to_string(),
                category: "Git Branches".to_string(),
                excluded_by_rule: false,
                exists_live: true,
                blocked_reason: None,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
            },
        ]);
        assert_eq!(res["succeeded"].as_u64(), Some(0));
        assert_eq!(res["failed"].as_u64(), Some(2));
    }

    #[test]
    fn run_cache_clean_on_non_allowlisted_dir_is_blocked() {
        let dir = env::temp_dir().join(format!(
            "atlas_non_allowlisted_cache_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.tmp");
        fs::write(&victim, b"do not touch").unwrap();

        let res = execute_plan_items(vec![PlannedItem {
            id: "CAC-BAD".to_string(),
            kind: "run_cache_clean".to_string(),
            label: "Arbitrary folder".to_string(),
            target: dir.to_string_lossy().to_string(),
            size_mb: 0.01,
            reason: "forged".to_string(),
            risk: "safe".to_string(),
            category: "Temp & Caches".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            snapshot_size_bytes: None,
            snapshot_mtime_secs: None,
        }]);

        assert_eq!(res["succeeded"].as_u64(), Some(0));
        assert_eq!(res["failed"].as_u64(), Some(1));
        assert!(
            victim.exists(),
            "Non-allowlisted cache dir must not be touched"
        );
        let logs = res["logs"].as_array().unwrap();
        assert!(logs[0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("allowlist"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_group_validation_blocks_deleting_last_copy() {
        let dir = env::temp_dir().join(format!("atlas_dup_keep_one_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let copy1 = dir.join("copy1.tmp");
        let copy2 = dir.join("copy2.tmp");
        fs::write(&copy1, b"identical bytes").unwrap();
        fs::write(&copy2, b"identical bytes").unwrap();

        atomic_write_json(
            &dir.join("duplicates.json"),
            &json!({
                "verified_groups": [{
                    "hash_sha256": "deadbeef12345678",
                    "files": [
                        { "name": "copy1.tmp", "path": copy1.to_string_lossy() },
                        { "name": "copy2.tmp", "path": copy2.to_string_lossy() }
                    ]
                }]
            }),
        )
        .unwrap();

        // Deleting both copies -> rejected!
        let err = validate_duplicate_group_recycle(
            &dir,
            "deadbeef12345678",
            &[
                copy1.to_string_lossy().to_string(),
                copy2.to_string_lossy().to_string(),
            ],
        )
        .expect_err("Deleting all copies of a duplicate group must be rejected");
        assert!(err.contains("last remaining copy"));

        // Deleting 1 of 2 copies -> allowed!
        let ok = validate_duplicate_group_recycle(
            &dir,
            "deadbeef12345678",
            &[copy2.to_string_lossy().to_string()],
        )
        .expect("Deleting one redundant copy while keeping one on disk should succeed");
        assert_eq!(ok.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn toctou_size_change_blocks_execution() {
        let dir = env::temp_dir().join(format!("atlas_toctou_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let f = dir.join("changing.tmp");
        fs::write(&f, b"initial").unwrap();
        let (stored, _) = build_recycle_plan_for_paths(&[f.to_string_lossy().to_string()]);
        assert_eq!(stored.items.len(), 1);

        // Mutate file after plan was created
        fs::write(&f, b"initial plus extra bytes").unwrap();

        let res = execute_plan_items(stored.items);
        assert_eq!(res["succeeded"].as_u64(), Some(0));
        assert_eq!(res["failed"].as_u64(), Some(1));
        assert!(f.exists(), "Modified file must not be deleted");
        assert!(res["logs"][0]["message"]
            .as_str()
            .unwrap_or("")
            .contains("changed"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_item_failure_does_not_abort_remaining_items_in_batch() {
        let dir = env::temp_dir().join(format!("atlas_batch_iso_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let good_file = dir.join("deletable.tmp");
        fs::write(&good_file, b"safe to recycle").unwrap();
        let (snap_sz, snap_mtime) = capture_live_snapshot(&good_file.to_string_lossy());

        let items = vec![
            // First item is guaranteed to fail (protected .rvt extension)
            PlannedItem {
                id: "ITEM-FAIL".to_string(),
                kind: "recycle_file".to_string(),
                label: "model.rvt".to_string(),
                target: dir.join("model.rvt").to_string_lossy().to_string(),
                size_mb: 1.0,
                reason: "fail first".to_string(),
                risk: "advanced".to_string(),
                category: "Test".to_string(),
                excluded_by_rule: false,
                exists_live: true,
                blocked_reason: None,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
            },
            // Second item is a valid temp file that should still be recycled via COM IFileOperation
            PlannedItem {
                id: "ITEM-OK".to_string(),
                kind: "recycle_file".to_string(),
                label: "deletable.tmp".to_string(),
                target: good_file.to_string_lossy().to_string(),
                size_mb: 0.01,
                reason: "ok second".to_string(),
                risk: "safe".to_string(),
                category: "Test".to_string(),
                excluded_by_rule: false,
                exists_live: true,
                blocked_reason: None,
                snapshot_size_bytes: snap_sz,
                snapshot_mtime_secs: snap_mtime,
            },
        ];

        let res = execute_plan_items(items);
        assert_eq!(res["failed"].as_u64(), Some(1));
        assert_eq!(res["succeeded"].as_u64(), Some(1));
        assert!(
            !good_file.exists(),
            "Second item must be recycled even though first item failed"
        );
        assert!(
            res["measured_freed_bytes"].is_u64(),
            "Response must include truthful measured_freed_bytes"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_echoes_user_exclusions_and_classifies_risk_tiers() {
        assert_eq!(
            classify_path_risk(r"C:\Users\Dev\AppData\Local\Temp\a.tmp"),
            "safe"
        );
        assert_eq!(
            classify_path_risk(r"C:\Users\Dev\Downloads\setup.exe"),
            "advanced"
        );
        assert_eq!(
            classify_path_risk(r"C:\Users\Dev\.ollama\models\llama.gguf"),
            "advanced"
        );
        assert_eq!(
            classify_path_risk(r"D:\Workspace\Project\Intermediate\cache.bin"),
            "moderate"
        );

        let data_dir = env::temp_dir().join(format!(
            "atlas_action_exclusions_data_{}",
            std::process::id()
        ));
        let work_dir = env::temp_dir().join(format!(
            "atlas_action_exclusions_work_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&work_dir);
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&work_dir).unwrap();

        let keep_file = work_dir.join("keep_me.bak");
        let tmp_file = work_dir.join("clean_me.tmp");
        fs::write(&keep_file, b"keep").unwrap();
        fs::write(&tmp_file, b"clean").unwrap();

        let settings = crate::settings::AtlasSettings {
            exclusions: vec!["*.bak".to_string()],
            ..Default::default()
        };
        crate::settings::save_settings(&data_dir, &settings).unwrap();

        let storage_json = json!({
            "largest_files": [
                { "name": "keep_me.bak", "path": keep_file.to_string_lossy(), "mb": 10.0 },
                { "name": "clean_me.tmp", "path": tmp_file.to_string_lossy(), "mb": 5.0 },
            ]
        });
        crate::paths::atomic_write_json(&data_dir.join("storage.json"), &storage_json).unwrap();

        let (_stored, resp) = build_section_plan_with_store(&data_dir, "storage", "clean");
        assert_eq!(resp["excluded_by_rules_count"].as_u64(), Some(1));
        let items = resp["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        let bak_item = items.iter().find(|i| i["label"] == "keep_me.bak").unwrap();
        assert_eq!(bak_item["excluded_by_rule"], true);
        assert!(bak_item["blocked_reason"]
            .as_str()
            .unwrap()
            .contains("Excluded by user rule"));
        let tmp_item = items.iter().find(|i| i["label"] == "clean_me.tmp").unwrap();
        assert_eq!(tmp_item["risk"], "safe");
        assert!(tmp_item["blocked_reason"].is_null());

        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&work_dir);
    }
}
