use super::duplicate_proof::RecycleLock;
use super::receipts::{with_receipt_classified, EffectError};
use crate::journal::{self, JournalRecord};
use crate::safety::{
    self, canonicalize_with_winapi, check_deletable, check_deletable_with_context,
    extract_volume_root, normalize_path_lower, SafetyContext,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::{implement, Error as WinError, HRESULT, PCWSTR};
use windows::Win32::Foundation::{E_ABORT, RPC_E_CHANGED_MODE};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, FILE_ATTRIBUTE_REPARSE_POINT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
    IShellItem, SHCreateItemFromParsingName, FOFX_RECYCLEONDELETE, FOF_NOCONFIRMATION,
    FOF_NOERRORUI, FOF_SILENT,
};

const TSF_DELETE_RECYCLE_IF_POSSIBLE: u32 = 0x0080;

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

pub(super) struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub(super) fn init() -> Result<Self, String> {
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

pub(super) fn target_still_intact(target: &safety::CanonicalTarget) -> bool {
    let win_path = safety::to_win32_path(&target.canonical_path);
    let Some((vol, idx, _)) = crate::scanner::query_hardlink_identity(&win_path) else {
        return false;
    };
    vol == target.volume_serial && idx == target.file_index
}

/// Attempts to resolve an 8.3 short path (without `\\?\`) for paths exceeding Windows Shell's
/// 259-character `SHCreateItemFromParsingName` limit.
fn try_short_path_for_shell(canonical_path: &Path) -> Option<Vec<u16>> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetShortPathNameW(
            lpszLongPath: *const u16,
            lpszShortPath: *mut u16,
            cchBuffer: u32,
        ) -> u32;
    }

    let extended = safety::to_win32_wide_null(canonical_path);
    let needed = unsafe { GetShortPathNameW(extended.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 || needed > 32_768 {
        return None;
    }
    let mut buf = vec![0u16; needed as usize];
    let written = unsafe { GetShortPathNameW(extended.as_ptr(), buf.as_mut_ptr(), needed) };
    if written == 0 || written >= needed {
        return None;
    }
    let short_str = String::from_utf16_lossy(&buf[..written as usize]);
    let stripped = short_str
        .strip_prefix(r"\\?\")
        .unwrap_or(short_str.as_str());
    let plain_wide = to_wide_null(OsStr::new(stripped));
    let plain_len = plain_wide.len().saturating_sub(1);
    if plain_len == 0 || plain_len > 259 {
        return None;
    }
    Some(plain_wide)
}

/// Creates a Windows Shell `IShellItem` for `IFileOperation::DeleteItem` WITHOUT passing a `\\?\`
/// verbatim prefix (which `SHCreateItemFromParsingName` rejects with `E_INVALIDARG`).
/// For paths exceeding 259 UTF-16 code units, attempts an 8.3 short-path fallback via
/// `GetShortPathNameW` (stripping `\\?\`), or returns a clear actionable error explaining
/// Windows Shell's 260-character Recycle Bin limit.
unsafe fn create_shell_item_for_recycle(canonical_path: &Path) -> Result<IShellItem, String> {
    let plain_wide = to_wide_null(canonical_path.as_os_str());
    match SHCreateItemFromParsingName(PCWSTR(plain_wide.as_ptr()), None) {
        Ok(item) => Ok(item),
        Err(err) => {
            let utf16_len = plain_wide.len().saturating_sub(1);
            if utf16_len > 259 {
                if let Some(short_wide) = try_short_path_for_shell(canonical_path) {
                    if let Ok(item) = SHCreateItemFromParsingName(PCWSTR(short_wide.as_ptr()), None)
                    {
                        return Ok(item);
                    }
                }
                return Err(format!(
                    "Windows Shell Recycle Bin does not support paths longer than 259 characters (path is {} chars; 260-char MAX_PATH limit) and no 8.3 short path is available on this volume. Shorten parent folder names or use Danger Mode permanent delete. (SHCreateItemFromParsingName: {})",
                    utf16_len, err
                ));
            }
            Err(format!("SHCreateItemFromParsingName failed: {}", err))
        }
    }
}

pub(super) fn recycle_canonical_target(target: &safety::CanonicalTarget) -> Result<(), String> {
    if !target_still_intact(target) {
        return Err(
            "Target identity or reparse state changed before Recycle Bin operation".to_string(),
        );
    }
    let _com = ComGuard::init()?;

    let aborted_permanent = Arc::new(AtomicBool::new(false));
    let recycled_verified = Arc::new(AtomicBool::new(false));

    let sink: IFileOperationProgressSink = SafeRecycleProgressSink {
        aborted_permanent: Arc::clone(&aborted_permanent),
        recycled_verified: Arc::clone(&recycled_verified),
    }
    .into();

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

        let shell_item: IShellItem = match create_shell_item_for_recycle(&target.canonical_path) {
            Ok(item) => item,
            Err(msg) => {
                let _ = file_op.Unadvise(cookie);
                return Err(msg);
            }
        };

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
    if fs::symlink_metadata(safety::to_win32_path(&target.canonical_path)).is_ok() {
        return Err("Item still exists on disk after IFileOperation".to_string());
    }

    let in_bin_via_sink = recycled_verified.load(Ordering::SeqCst);
    if !in_bin_via_sink {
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
    // Validate `data_dir` upfront BEFORE acquiring locks or calling `recycle_canonical_target`,
    // so a missing `data_dir` never recycles a file before failing with an error.
    let Some(dir) = data_dir else {
        let err_msg = "A data directory is required for durable operation receipts and journaling";
        let results: Vec<Value> = paths
            .iter()
            .map(|raw_p| {
                json!({
                    "path": raw_p.trim(),
                    "ok": false,
                    "error": err_msg,
                })
            })
            .collect();
        return json!({
            "session_id": session_id,
            "moved_count": 0,
            "failed_count": paths.len(),
            "freed_mb": 0.0,
            "estimated_freed_bytes": 0,
            "measured_freed_bytes": 0,
            "measured_freed_mb": 0.0,
            "results": results,
            "error": err_msg,
        });
    };
    let _lock = match RecycleLock::acquire() {
        Ok(l) => l,
        Err(msg) => {
            return json!({
                "session_id": session_id,
                "moved_count": 0,
                "failed_count": paths.len(),
                "freed_mb": 0.0,
                "estimated_freed_bytes": 0,
                "measured_freed_bytes": 0,
                "measured_freed_mb": 0.0,
                "results": [],
                "error": msg,
            });
        }
    };
    let mut results: Vec<Value> = Vec::with_capacity(paths.len());
    let mut estimated_freed_bytes: u64 = 0;
    let mut moved_count: usize = 0;
    let mut failed_count: usize = 0;
    let safety_ctx = SafetyContext::for_data_dir(Some(dir));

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
                results.push(json!({
                    "path": p,
                    "ok": false,
                    "error": err_msg,
                    "block_code": reason.code,
                    "offending_path": reason.offending_path,
                    "remediation_hint": reason.resolved_remediation_hint(),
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
        let before_ts = journal::now_rfc3339();
        match with_receipt_classified(Some(dir), "recycle", &canon_str, || {
            if let Err(err) = recycle_canonical_target(&target) {
                return Err(if target_still_intact(&target) {
                    EffectError::CleanAbort(err)
                } else {
                    EffectError::Uncertain(err)
                });
            }
            journal::append_record(
                dir,
                &JournalRecord {
                    item_id: journal::new_item_id(),
                    session_id: session_id.clone(),
                    timestamp: before_ts.clone(),
                    action_kind: kind.to_string(),
                    original_path: canon_str.clone(),
                    size: sz,
                    mtime: target.mtime_secs,
                    plan_id: plan_id.map(str::to_string),
                    result: "ok".to_string(),
                    error: None,
                    restored_path: None,
                    restored_item_id: None,
                },
            )
            .map_err(|e| {
                EffectError::Uncertain(format!(
                    "Recycle completed but journal could not be persisted: {e}"
                ))
            })
        }) {
            Ok(()) => {
                moved_count += 1;
                estimated_freed_bytes = estimated_freed_bytes.saturating_add(sz);
                let mb = ((sz as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                results.push(json!({
                    "path": p,
                    "ok": true,
                    "freed_mb": mb,
                }));
            }
            Err(e) => {
                failed_count += 1;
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
                let locked_by = if target.is_dir {
                    Vec::new()
                } else {
                    crate::platform::file_locks::inspect_locking_processes(&target.canonical_path)
                };
                results.push(json!({
                    "path": p,
                    "ok": false,
                    "error": e,
                    "locked_by": locked_by,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycle_paths_without_data_dir_fails_before_mutating_target() {
        let root = env::temp_dir().join(format!(
            "atlas_recycle_nodir_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("keep_intact.tmp");
        fs::write(&file, b"must not be recycled when data_dir is None").unwrap();
        let path_str = file.to_string_lossy().to_string();

        let res1 = recycle_paths(std::slice::from_ref(&path_str));
        assert_eq!(res1["moved_count"], 0);
        assert_eq!(res1["failed_count"], 1);
        assert!(res1["error"]
            .as_str()
            .unwrap_or("")
            .contains("data directory"));
        assert!(
            file.exists(),
            "recycle_paths must never recycle when data_dir is None"
        );

        let res2 = recycle_paths_with_data_dir(std::slice::from_ref(&path_str), None);
        assert_eq!(res2["moved_count"], 0);
        assert_eq!(res2["failed_count"], 1);
        assert!(
            file.exists(),
            "recycle_paths_with_data_dir(..., None) must leave file intact"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
