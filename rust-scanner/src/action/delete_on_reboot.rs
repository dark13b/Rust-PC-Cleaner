//! Safe opt-in Delete-on-Reboot scheduler (`MoveFileExW` with `MOVEFILE_DELAY_UNTIL_REBOOT`).
//!
//! Strictly restricted to actively locked temp/cache files verified by
//! `safety::check_deletable_with_context` AND `platform::file_locks`.
//! Requires explicit `confirmed == true`, fails closed if the audit journal is unwritable,
//! and records every scheduled item in `<data_dir>/reboot_queue.json` and `journal.jsonl`.

use crate::action::receipts::{with_receipt_classified, EffectError};
use crate::journal::{append_record, new_item_id, new_session_id, now_rfc3339, JournalRecord};
use crate::paths::{atomic_write_json, safe_read_json};
use crate::safety::{check_deletable_with_context, to_win32_path, SafetyContext};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

pub const REBOOT_QUEUE_FILENAME: &str = "reboot_queue.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduledRebootDeletion {
    pub item_id: String,
    pub session_id: String,
    pub path: String,
    pub size_bytes: u64,
    pub queued_at: String,
    #[serde(default)]
    pub locked_by: Vec<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct RebootQueue {
    #[serde(default)]
    items: Vec<ScheduledRebootDeletion>,
}

fn queue_path(data_dir: &Path) -> PathBuf {
    data_dir.join(REBOOT_QUEUE_FILENAME)
}

fn load_queue(data_dir: &Path) -> RebootQueue {
    safe_read_json(&queue_path(data_dir))
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn save_queue(data_dir: &Path, queue: &RebootQueue) -> Result<(), String> {
    let val = serde_json::to_value(queue).map_err(|e| format!("Serialize reboot queue: {e}"))?;
    atomic_write_json(&queue_path(data_dir), &val).map_err(|e| format!("Write reboot queue: {e}"))
}

fn verify_audit_writable(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Audit data directory unavailable (fail-closed): {e}"))?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("journal.jsonl"))
        .map_err(|e| format!("Audit journal is not writable (fail-closed): {e}"))?;
    Ok(())
}

const USER_LIBRARY_SEGMENTS: &[&str] = &[
    r"\documents\",
    r"\desktop\",
    r"\pictures\",
    r"\music\",
    r"\videos\",
    "/documents/",
    "/desktop/",
    "/pictures/",
    "/music/",
    "/videos/",
];

const APPDATA_CACHE_COMPONENTS: &[&str] = &[
    "temp",
    "tmp",
    "cache",
    "caches",
    "code cache",
    "gpucache",
    "shader cache",
    "crashdumps",
    "inetcache",
];

/// Checks whether a path is strictly inside a real temp/cache root so Delete-on-Reboot
/// can never target user libraries (`Documents`, `Desktop`, etc.) or arbitrary directories
/// that merely happen to have a subfolder named `temp` or `cache`.
pub fn is_temp_or_cache_path(path: &Path) -> bool {
    let resolved =
        crate::safety::canonicalize_with_winapi(path).unwrap_or_else(|_| path.to_path_buf());
    let lower = resolved
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();

    if USER_LIBRARY_SEGMENTS.iter().any(|seg| lower.contains(seg)) {
        return false;
    }

    // 1. Process / OS temp directory (`std::env::temp_dir()`)
    let env_tmp = std::env::temp_dir();
    let env_tmp_canon = crate::safety::canonicalize_with_winapi(&env_tmp).unwrap_or(env_tmp);
    let tmp_prefix = format!(
        "{}\\",
        env_tmp_canon
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    );
    if tmp_prefix.len() > 3 && lower.starts_with(&tmp_prefix) {
        return true;
    }

    // 2. Windows system temp / SoftwareDistribution download caches
    if lower.starts_with(r"c:\windows\temp\")
        || lower.starts_with(r"c:\windows\softwaredistribution\download\")
    {
        return true;
    }

    // 3. `%LOCALAPPDATA%` or `%APPDATA%` (or `\appdata\local\` / `\appdata\roaming\`)
    //    AND must contain a recognized temp/cache component.
    let mut in_appdata = lower.contains(r"\appdata\local\") || lower.contains(r"\appdata\roaming\");
    for var in ["LOCALAPPDATA", "APPDATA"] {
        if let Ok(base) = std::env::var(var) {
            let b = base
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase();
            if !b.is_empty() && lower.starts_with(&format!("{b}\\")) {
                in_appdata = true;
            }
        }
    }
    if !in_appdata {
        return false;
    }

    resolved.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| APPDATA_CACHE_COMPONENTS.contains(&s.to_ascii_lowercase().as_str()))
    })
}

#[cfg(target_os = "windows")]
fn schedule_move_file_delay_until_reboot(path: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};

    let wide: Vec<u16> = OsStr::new(&to_win32_path(path))
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ok = unsafe { MoveFileExW(wide.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
    if ok == 0 {
        let err = std::io::Error::last_os_error();
        return Err(format!(
            "MoveFileExW(MOVEFILE_DELAY_UNTIL_REBOOT) failed ({err}) — Administrator rights are required on Windows."
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn schedule_move_file_delay_until_reboot(_path: &Path) -> Result<(), String> {
    Err("Delete-on-Reboot scheduling is only supported on Windows".to_string())
}

/// Lists all items currently recorded as scheduled for Delete-on-Reboot.
pub fn list_scheduled_reboot_deletions(data_dir: &Path) -> Vec<ScheduledRebootDeletion> {
    load_queue(data_dir).items
}

/// Schedules a single validated actively locked temp/cache file for removal on next reboot.
pub fn schedule_delete_on_reboot_with_hooks<L, F>(
    data_dir: &Path,
    path: &Path,
    confirmed: bool,
    reason: &str,
    lock_inspector: L,
    schedule_fn: F,
) -> Result<ScheduledRebootDeletion, String>
where
    L: FnOnce(&Path) -> Vec<String>,
    F: FnOnce(&Path) -> Result<(), String>,
{
    if !confirmed {
        return Err(
            "Explicit confirmation (confirmed: true) required to schedule Delete-on-Reboot"
                .to_string(),
        );
    }
    if !is_temp_or_cache_path(path) {
        return Err(format!(
            "Delete-on-Reboot is restricted strictly to temp/cache files: '{}'",
            path.display()
        ));
    }
    let safety_ctx = SafetyContext::for_data_dir(Some(data_dir));
    check_deletable_with_context(path, &safety_ctx).map_err(|r| r.message)?;

    let meta = fs::symlink_metadata(to_win32_path(path))
        .map_err(|e| format!("Cannot inspect target '{}': {e}", path.display()))?;
    if crate::platform::is_reparse_or_symlink(&meta) {
        return Err(
            "Refusing to schedule symlink or reparse point for Delete-on-Reboot".to_string(),
        );
    }
    if meta.is_dir() {
        return Err(
            "Delete-on-Reboot only supports individual locked temp/cache files".to_string(),
        );
    }

    let locked_by = lock_inspector(path);
    if locked_by.is_empty() {
        // Distinguish Restart Manager returning empty on an actually locked or inaccessible
        // file from a truly unlocked file by probing an exclusive open (A14).
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let probe = OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(to_win32_path(path));
            if let Err(e) = probe {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(format!(
                        "File could not be verified as unlocked ({e}), and Windows Restart Manager returned no lock owner; close any owning application or inspect locks manually."
                    ));
                }
            }
        }
        return Err("File is not actively locked by any process; use Recycle Bin or Quarantine Vault instead.".to_string());
    }

    verify_audit_writable(data_dir)?;

    let item_id = new_item_id();
    let session_id = new_session_id();
    let path_str = path.to_string_lossy().to_string();
    let size_bytes = meta.len();
    let timestamp = now_rfc3339();

    with_receipt_classified(
        Some(data_dir),
        "delete_on_reboot_schedule",
        &path_str,
        || {
            verify_audit_writable(data_dir).map_err(EffectError::CleanAbort)?;
            schedule_fn(path).map_err(EffectError::CleanAbort)?;
            append_record(
                data_dir,
                &JournalRecord {
                    item_id: item_id.clone(),
                    session_id: session_id.clone(),
                    timestamp: timestamp.clone(),
                    action_kind: "delete_on_reboot_schedule".to_string(),
                    original_path: path_str.clone(),
                    size: size_bytes,
                    mtime: None,
                    plan_id: None,
                    result: "ok".to_string(),
                    error: None,
                    restored_path: None,
                    restored_item_id: None,
                },
            )
            .map_err(|e| {
                EffectError::Uncertain(format!(
                    "Scheduled Delete-on-Reboot for '{}' but audit journal append failed: {e}",
                    path_str
                ))
            })
        },
    )?;

    let entry = ScheduledRebootDeletion {
        item_id,
        session_id,
        path: path_str,
        size_bytes,
        queued_at: timestamp,
        locked_by,
        reason: reason.trim().to_string(),
    };
    let mut queue = load_queue(data_dir);
    queue.items.push(entry.clone());
    save_queue(data_dir, &queue)?;
    Ok(entry)
}

/// Production entry point verifying active lock via Windows Restart Manager and scheduling
/// `MoveFileExW(path, NULL, MOVEFILE_DELAY_UNTIL_REBOOT)`.
pub fn schedule_delete_on_reboot(
    data_dir: &Path,
    path: &Path,
    confirmed: bool,
    reason: &str,
) -> Result<ScheduledRebootDeletion, String> {
    schedule_delete_on_reboot_with_hooks(
        data_dir,
        path,
        confirmed,
        reason,
        |p| {
            crate::platform::file_locks::inspect_locking_processes(p)
                .into_iter()
                .map(|proc_info| format!("{} (PID {})", proc_info.app_name, proc_info.pid))
                .collect()
        },
        schedule_move_file_delay_until_reboot,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_cache_allowlist_accepts_temp_and_rejects_documents() {
        assert!(is_temp_or_cache_path(Path::new(
            r"C:\Users\alice\AppData\Local\Temp\locked.tmp"
        )));
        assert!(is_temp_or_cache_path(Path::new(
            r"C:\Users\alice\AppData\Local\Google\Chrome\User Data\Default\Cache\f_001"
        )));
        assert!(!is_temp_or_cache_path(Path::new(
            r"C:\Users\alice\Documents\budget.xlsx"
        )));
        assert!(!is_temp_or_cache_path(Path::new(
            r"C:\Users\alice\Documents\temp\notes.txt"
        )));
        assert!(!is_temp_or_cache_path(Path::new(r"D:\src\cache\data.bin")));
    }

    #[test]
    fn schedule_requires_active_lock_confirmation_temp_path_and_journals() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = std::env::temp_dir().join(format!(
            "atlas_reboot_del_test_{}_{}",
            std::process::id(),
            new_session_id()
        ));
        let data_dir = root.join("data");
        let cache_dir = root.join("Cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let locked_file = cache_dir.join("shader.bin");
        fs::write(&locked_file, b"cache data").unwrap();

        // Unconfirmed rejected
        assert!(schedule_delete_on_reboot_with_hooks(
            &data_dir,
            &locked_file,
            false,
            "locked",
            |_| vec!["app.exe (PID 1234)".to_string()],
            |_| Ok(()),
        )
        .is_err());

        // Unlocked file rejected (use Recycle Bin instead)
        let err_unlocked = schedule_delete_on_reboot_with_hooks(
            &data_dir,
            &locked_file,
            true,
            "not locked",
            |_| Vec::new(),
            |_| panic!("must not schedule unlocked file"),
        );
        assert!(err_unlocked.is_err());

        // Actively locked temp/cache file succeeds and journals
        let mut called = false;
        let entry = schedule_delete_on_reboot_with_hooks(
            &data_dir,
            &locked_file,
            true,
            "locked by gpu",
            |_| vec!["gpu_host.exe (PID 42)".to_string()],
            |_| {
                called = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(called);
        assert_eq!(entry.locked_by, vec!["gpu_host.exe (PID 42)"]);
        assert_eq!(list_scheduled_reboot_deletions(&data_dir).len(), 1);

        let _ = fs::remove_dir_all(&root);
    }
}
