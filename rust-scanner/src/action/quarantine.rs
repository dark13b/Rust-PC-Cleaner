//! Same-volume local Quarantine Vault with configurable TTL (7/14/30 days).
//!
//! Moves files/directories atomically on the same NTFS volume into
//! `<volume>\.atlas-quarantine\<session_id>\` via `MoveFileExW` (without
//! `MOVEFILE_COPY_ALLOWED`), avoiding Recycle Bin quota blocks while keeping
//! every move 100% reversible and audited in `journal.jsonl`.

use crate::action::receipts::{with_receipt_classified, EffectError};
use crate::journal::{append_record, new_item_id, new_session_id, now_rfc3339, JournalRecord};
use crate::paths::{atomic_write_json, safe_read_json};
use crate::safety::{check_deletable_for_permanent_delete, to_win32_path, SafetyContext};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static QUARANTINE_LOCK: Mutex<()> = Mutex::new(());

fn default_item_state() -> String {
    "moved".to_string()
}

pub const QUARANTINE_DIR_NAME: &str = ".atlas-quarantine";
pub const QUARANTINE_INDEX_FILENAME: &str = "quarantine_index.json";
pub const ALLOWED_TTL_DAYS: &[u64] = &[7, 14, 30];
pub const DEFAULT_TTL_DAYS: u64 = 14;
const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuarantineItem {
    pub item_id: String,
    pub session_id: String,
    pub original_path: String,
    pub vault_path: String,
    pub volume_root: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub quarantined_at_unix: u64,
    pub expires_at_unix: u64,
    pub ttl_days: u64,
    #[serde(default)]
    pub restored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    #[serde(default = "default_item_state")]
    pub state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuarantineMoveOutcome {
    pub session_id: String,
    pub ttl_days: u64,
    pub moved: Vec<QuarantineItem>,
    pub skipped: Vec<(String, String)>,
    pub errors: Vec<(String, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuarantineListing {
    pub now_unix: u64,
    pub active: Vec<QuarantineItem>,
    pub expired: Vec<QuarantineItem>,
    pub total_active_bytes: u64,
    pub total_expired_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuarantineRestoreOutcome {
    pub ok: bool,
    pub item_id: String,
    pub session_id: String,
    pub restored_to: String,
    pub renamed_due_to_collision: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct QuarantineIndex {
    #[serde(default)]
    items: Vec<QuarantineItem>,
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Validates and normalizes quarantine TTL to one of 7, 14, or 30 days.
pub fn validate_ttl_days(ttl_days: u64) -> Result<u64, String> {
    if ALLOWED_TTL_DAYS.contains(&ttl_days) {
        Ok(ttl_days)
    } else {
        Err(format!(
            "Invalid quarantine TTL '{ttl_days}'. Allowed values: 7, 14, or 30 days."
        ))
    }
}

/// Extracts the volume root for a local path (e.g. `C:\` on Windows, `/` on Unix).
pub fn volume_root_for(path: &Path) -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        let s = path.to_string_lossy();
        let trimmed = s.strip_prefix(r"\\?\").unwrap_or(&s);
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let drive = (bytes[0] as char).to_ascii_uppercase();
            return Ok(PathBuf::from(format!(r"{drive}:\")));
        }
        Err(format!(
            "Path '{}' is not on a local drive letter volume",
            path.display()
        ))
    }
    #[cfg(not(target_os = "windows"))]
    {
        if path.is_absolute() {
            Ok(PathBuf::from("/"))
        } else {
            Err(format!("Path '{}' must be absolute", path.display()))
        }
    }
}

fn index_path(data_dir: &Path) -> PathBuf {
    data_dir.join(QUARANTINE_INDEX_FILENAME)
}

/// Cross-process lock guard for quarantine index mutations.
struct QuarantineFileLock {
    _file: File,
}

impl QuarantineFileLock {
    fn acquire(data_dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(data_dir)
            .map_err(|e| format!("Quarantine data directory unavailable: {e}"))?;
        let lock_path = data_dir.join("quarantine_index.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| format!("Failed to open quarantine lock file: {e}"))?;
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK};
            use windows_sys::Win32::System::IO::OVERLAPPED;
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                LockFileEx(
                    file.as_raw_handle(),
                    LOCKFILE_EXCLUSIVE_LOCK,
                    0,
                    u32::MAX,
                    u32::MAX,
                    &mut overlapped,
                )
            };
            if ok == 0 {
                return Err(format!(
                    "Failed to acquire quarantine lock: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        Ok(Self { _file: file })
    }
}

fn load_index(data_dir: &Path) -> QuarantineIndex {
    safe_read_json(&index_path(data_dir))
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Strict index loader for mutating operations: returns empty ONLY if the index file
/// does not exist; preserves corrupt/unreadable indexes untouched and fails closed.
fn load_index_strict(data_dir: &Path) -> Result<QuarantineIndex, String> {
    let path = index_path(data_dir);
    let content = match fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(QuarantineIndex::default()),
        Err(e) => {
            return Err(format!(
                "Quarantine index '{}' could not be read (preserved untouched; refusing to overwrite): {e}",
                path.display()
            ));
        }
    };
    serde_json::from_str(&content).map_err(|e| {
        format!(
            "Quarantine index '{}' is corrupt (preserved untouched; refusing to overwrite): {e}",
            path.display()
        )
    })
}

fn save_index(data_dir: &Path, index: &QuarantineIndex) -> Result<(), String> {
    let val =
        serde_json::to_value(index).map_err(|e| format!("Serialize quarantine index: {e}"))?;
    atomic_write_json(&index_path(data_dir), &val)
        .map_err(|e| format!("Write quarantine index: {e}"))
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

#[cfg(target_os = "windows")]
fn atomic_move_same_volume(src: &Path, dst: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};

    let src_w: Vec<u16> = OsStr::new(&to_win32_path(src))
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = OsStr::new(&to_win32_path(dst))
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // Intentionally omit MOVEFILE_COPY_ALLOWED and MOVEFILE_REPLACE_EXISTING:
    // strictly same-volume atomic rename and never overwrites an existing file.
    let ok = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok == 0 {
        let err = std::io::Error::last_os_error();
        return Err(format!(
            "MoveFileExW failed ({}): '{}' -> '{}'",
            err,
            src.display(),
            dst.display()
        ));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn atomic_move_same_volume(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        return Err(format!("Destination already exists: '{}'", dst.display()));
    }
    fs::rename(src, dst).map_err(|e| {
        format!(
            "Atomic rename failed ({e}): '{}' -> '{}'",
            src.display(),
            dst.display()
        )
    })
}

/// Computes a non-overwriting destination path when restoring a file whose original path is occupied.
pub fn non_overwriting_restore_path(original: &Path) -> (PathBuf, bool) {
    if !original.exists() {
        return (original.to_path_buf(), false);
    }
    let parent = original.parent().unwrap_or_else(|| Path::new("."));
    let stem = original
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "restored".to_string());
    let ext = original
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();

    for n in 1..=9_999u32 {
        let candidate = parent.join(format!("{stem} (restored {n}){ext}"));
        if !candidate.exists() {
            return (candidate, true);
        }
    }
    (
        parent.join(format!("{stem} (restored {}){ext}", new_item_id())),
        true,
    )
}

fn measure_item_bytes(path: &Path, is_dir: bool) -> u64 {
    if is_dir {
        crate::platform::dir_size_no_follow_bounded(path, 16, 50_000).0
    } else {
        fs::symlink_metadata(to_win32_path(path))
            .map(|m| m.len())
            .unwrap_or(0)
    }
}

fn write_session_manifest(session_dir: &Path, items: &[QuarantineItem]) -> Result<(), String> {
    let manifest_path = session_dir.join("manifest.json");
    let val = serde_json::to_value(items).map_err(|e| format!("Serialize manifest: {e}"))?;
    atomic_write_json(&manifest_path, &val).map_err(|e| format!("Write manifest: {e}"))
}

fn is_inside_quarantine_vault(path: &Path) -> bool {
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(QUARANTINE_DIR_NAME))
    })
}

/// Atomically quarantines validated paths onto the same volume with a 7/14/30-day TTL.
/// Pass `vault_root_override` in tests to avoid creating `<drive>:\.atlas-quarantine`.
pub fn quarantine_paths_with_options(
    data_dir: &Path,
    paths: &[PathBuf],
    ttl_days: u64,
    plan_id: Option<&str>,
    vault_root_override: Option<&Path>,
) -> Result<QuarantineMoveOutcome, String> {
    let ttl = validate_ttl_days(ttl_days)?;
    if paths.is_empty() {
        return Ok(QuarantineMoveOutcome {
            session_id: new_session_id(),
            ttl_days: ttl,
            moved: Vec::new(),
            skipped: Vec::new(),
            errors: Vec::new(),
        });
    }

    // Fail closed before any filesystem move if audit journal is not writable.
    verify_audit_writable(data_dir)?;

    let _mem_lock = QUARANTINE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _file_lock = QuarantineFileLock::acquire(data_dir)?;

    let session_id = new_session_id();
    let now = unix_now_secs();
    let expires_at = now.saturating_add(ttl.saturating_mul(SECONDS_PER_DAY));
    let safety_ctx = SafetyContext::for_data_dir(Some(data_dir));

    let mut moved = Vec::new();
    let mut skipped = Vec::new();
    let mut errors = Vec::new();
    let mut session_items_by_dir: Vec<(PathBuf, Vec<QuarantineItem>)> = Vec::new();
    let mut index = load_index_strict(data_dir)?;

    for raw_path in paths {
        if is_inside_quarantine_vault(raw_path) {
            skipped.push((
                raw_path.to_string_lossy().to_string(),
                "Refusing to recursively quarantine items already inside .atlas-quarantine"
                    .to_string(),
            ));
            continue;
        }
        // Enforces every safety guard (protected roots, Known Folders, reparse points,
        // git/CAD/AI guards, exclusions, fixed volume) while allowing same-volume
        // quarantine even when Windows Recycle Bin is full or disabled.
        if let Err(reason) = check_deletable_for_permanent_delete(raw_path, &safety_ctx) {
            skipped.push((raw_path.to_string_lossy().to_string(), reason.message));
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(to_win32_path(raw_path)) else {
            skipped.push((
                raw_path.to_string_lossy().to_string(),
                "Path does not exist or cannot be inspected".to_string(),
            ));
            continue;
        };
        if crate::platform::is_reparse_or_symlink(&meta) {
            skipped.push((
                raw_path.to_string_lossy().to_string(),
                "Refusing to quarantine symlink or reparse point".to_string(),
            ));
            continue;
        }

        let volume_root = match vault_root_override {
            Some(ov) => ov.to_path_buf(),
            None => match volume_root_for(raw_path) {
                Ok(v) => v,
                Err(e) => {
                    skipped.push((raw_path.to_string_lossy().to_string(), e));
                    continue;
                }
            },
        };
        let session_dir = if vault_root_override.is_some() {
            volume_root.join(&session_id)
        } else {
            volume_root.join(QUARANTINE_DIR_NAME).join(&session_id)
        };
        if let Err(e) = fs::create_dir_all(&session_dir) {
            errors.push((
                raw_path.to_string_lossy().to_string(),
                format!("Failed to create quarantine session dir: {e}"),
            ));
            continue;
        }

        let item_id = new_item_id();
        let file_name = raw_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "item".to_string());
        let vault_path = session_dir.join(format!("{item_id}__{file_name}"));
        let is_dir = meta.is_dir();
        let size_bytes = measure_item_bytes(raw_path, is_dir);
        let orig_str = raw_path.to_string_lossy().to_string();
        let vault_str = vault_path.to_string_lossy().to_string();

        // Transactional step 1: persist pending entry BEFORE moving the file so a crash
        // mid-move can never orphan a payload outside quarantine_index.json.
        let pending_item = QuarantineItem {
            item_id: item_id.clone(),
            session_id: session_id.clone(),
            original_path: orig_str.clone(),
            vault_path: vault_str.clone(),
            volume_root: volume_root.to_string_lossy().to_string(),
            is_dir,
            size_bytes,
            quarantined_at_unix: now,
            expires_at_unix: expires_at,
            ttl_days: ttl,
            restored: false,
            restored_to: None,
            plan_id: plan_id.map(str::to_string),
            state: "pending".to_string(),
        };
        index.items.push(pending_item.clone());
        if let Err(e) = save_index(data_dir, &index) {
            index.items.pop();
            errors.push((
                orig_str,
                format!("Failed to persist pending quarantine index entry: {e}"),
            ));
            continue;
        }

        let mut moved_on_disk = false;
        let step = with_receipt_classified(Some(data_dir), "quarantine_move", &orig_str, || {
            verify_audit_writable(data_dir).map_err(EffectError::CleanAbort)?;
            atomic_move_same_volume(raw_path, &vault_path).map_err(EffectError::CleanAbort)?;
            moved_on_disk = true;
            // Transactional step 2: immediately mark entry as "moved" and persist index
            // BEFORE journal append so a journal failure can never lose track of the moved file.
            if let Some(entry) = index.items.iter_mut().rev().find(|i| i.item_id == item_id) {
                entry.state = "moved".to_string();
            }
            if let Err(e) = save_index(data_dir, &index) {
                return Err(EffectError::Uncertain(format!(
                    "Moved to quarantine '{}' (tracked as pending), but updating index state failed: {e}",
                    vault_str
                )));
            }
            append_record(
                data_dir,
                &JournalRecord {
                    item_id: item_id.clone(),
                    session_id: session_id.clone(),
                    timestamp: now_rfc3339(),
                    action_kind: "quarantine_move".to_string(),
                    original_path: orig_str.clone(),
                    size: size_bytes,
                    mtime: None,
                    plan_id: plan_id.map(str::to_string),
                    result: "ok".to_string(),
                    error: None,
                    restored_path: Some(vault_str.clone()),
                    restored_item_id: None,
                },
            )
            .map_err(|e| {
                EffectError::Uncertain(format!(
                    "Moved to quarantine '{}' (tracked in index), but journal append failed: {e}",
                    vault_str
                ))
            })
        });

        match step {
            Ok(()) => {
                let mut item = pending_item;
                item.state = "moved".to_string();
                if let Some((_, list)) = session_items_by_dir
                    .iter_mut()
                    .find(|(d, _)| d == &session_dir)
                {
                    list.push(item.clone());
                } else {
                    session_items_by_dir.push((session_dir, vec![item.clone()]));
                }
                moved.push(item);
            }
            Err(e) => {
                if !moved_on_disk {
                    index.items.retain(|i| i.item_id != item_id);
                    if let Err(se) = save_index(data_dir, &index) {
                        errors.push((
                            orig_str.clone(),
                            format!("Failed to clean up pending quarantine index entry: {se}"),
                        ));
                    }
                }
                errors.push((orig_str, e));
            }
        }
    }

    for (dir, items) in &session_items_by_dir {
        if let Err(e) = write_session_manifest(dir, items) {
            errors.push((dir.to_string_lossy().to_string(), e));
        }
    }

    Ok(QuarantineMoveOutcome {
        session_id,
        ttl_days: ttl,
        moved,
        skipped,
        errors,
    })
}

/// Public entry point quarantining paths onto their respective local volumes.
pub fn quarantine_paths(
    data_dir: &Path,
    paths: &[PathBuf],
    ttl_days: u64,
    plan_id: Option<&str>,
) -> Result<QuarantineMoveOutcome, String> {
    quarantine_paths_with_options(data_dir, paths, ttl_days, plan_id, None)
}

/// Lists active and expired quarantine entries (read-only; never auto-deletes expired items).
pub fn list_quarantine_entries(data_dir: &Path, now_unix: Option<u64>) -> QuarantineListing {
    let now = now_unix.unwrap_or_else(unix_now_secs);
    let index = load_index(data_dir);
    let mut active = Vec::new();
    let mut expired = Vec::new();
    let mut total_active_bytes = 0u64;
    let mut total_expired_bytes = 0u64;

    for item in index.items {
        if item.restored || item.state == "restored" {
            continue;
        }
        if item.state == "pending"
            && fs::symlink_metadata(to_win32_path(Path::new(&item.vault_path))).is_err()
        {
            continue;
        }
        if item.expires_at_unix <= now {
            total_expired_bytes = total_expired_bytes.saturating_add(item.size_bytes);
            expired.push(item);
        } else {
            total_active_bytes = total_active_bytes.saturating_add(item.size_bytes);
            active.push(item);
        }
    }

    QuarantineListing {
        now_unix: now,
        active,
        expired,
        total_active_bytes,
        total_expired_bytes,
    }
}

/// Restores a quarantined item back to its original path without overwriting existing files.
pub fn restore_quarantine_item(
    data_dir: &Path,
    session_id: &str,
    item_id: &str,
) -> Result<QuarantineRestoreOutcome, String> {
    verify_audit_writable(data_dir)?;
    let _mem_lock = QUARANTINE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _file_lock = QuarantineFileLock::acquire(data_dir)?;
    let mut index = load_index_strict(data_dir)?;
    let pos = index
        .items
        .iter()
        .position(|it| it.session_id == session_id && it.item_id == item_id)
        .ok_or_else(|| {
            format!("Quarantine item '{item_id}' in session '{session_id}' not found")
        })?;
    if index.items[pos].restored {
        return Err(format!("Quarantine item '{item_id}' was already restored"));
    }

    let vault_path = PathBuf::from(&index.items[pos].vault_path);
    let vault_meta = fs::symlink_metadata(to_win32_path(&vault_path)).map_err(|_| {
        format!(
            "Quarantined payload missing on disk: '{}'",
            vault_path.display()
        )
    })?;
    if crate::platform::is_reparse_or_symlink(&vault_meta) {
        return Err(format!(
            "Refusing to restore symlink or reparse point from vault: '{}'",
            vault_path.display()
        ));
    }

    let orig_raw = &index.items[pos].original_path;
    let clean_orig = crate::server::validate_local_fs_path(orig_raw)
        .map_err(|e| format!("Invalid restore target '{orig_raw}': {e}"))?;
    if let Some(reason) = crate::safety::check_path_syntactic(&clean_orig) {
        return Err(format!(
            "Refusing to restore into protected path '{clean_orig}': {}",
            reason.message
        ));
    }
    let original = PathBuf::from(&clean_orig);
    if is_inside_quarantine_vault(&original) {
        return Err("Refusing to restore into .atlas-quarantine".to_string());
    }
    if let Some(parent) = original.parent() {
        if let Ok(pm) = fs::symlink_metadata(to_win32_path(parent)) {
            if crate::platform::is_reparse_or_symlink(&pm) {
                return Err(format!(
                    "Refusing to restore into symlink/reparse parent directory: '{}'",
                    parent.display()
                ));
            }
        }
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Failed to recreate parent directory '{}': {e}",
                parent.display()
            )
        })?;
    }
    let (target, renamed) = non_overwriting_restore_path(&original);
    let target_str = target.to_string_lossy().to_string();
    let restore_id = new_item_id();

    atomic_move_same_volume(&vault_path, &target)?;

    let size_bytes = index.items[pos].size_bytes;
    let orig_str = index.items[pos].original_path.clone();
    index.items[pos].restored = true;
    index.items[pos].state = "restored".to_string();
    index.items[pos].restored_to = Some(target_str.clone());
    save_index(data_dir, &index)?;

    let mut manifest_err: Option<String> = None;
    if let Some(session_dir) = vault_path.parent() {
        let session_items: Vec<QuarantineItem> = index
            .items
            .iter()
            .filter(|i| i.session_id == session_id)
            .cloned()
            .collect();
        if let Err(e) = write_session_manifest(session_dir, &session_items) {
            manifest_err = Some(e);
        }
    }

    let journal_err = append_record(
        data_dir,
        &JournalRecord {
            item_id: restore_id,
            session_id: session_id.to_string(),
            timestamp: now_rfc3339(),
            action_kind: "quarantine_restore".to_string(),
            original_path: orig_str,
            size: size_bytes,
            mtime: None,
            plan_id: None,
            result: "ok".to_string(),
            error: None,
            restored_path: Some(target_str.clone()),
            restored_item_id: Some(item_id.to_string()),
        },
    )
    .err();

    match (manifest_err, journal_err) {
        (Some(me), Some(je)) => {
            return Err(format!(
                "Restored item to '{}' and updated quarantine index, but session manifest ({me}) and journal append ({je}) failed",
                target_str
            ));
        }
        (Some(me), None) => {
            return Err(format!(
                "Restored item to '{}' and recorded journal entry, but session manifest update failed: {me}",
                target_str
            ));
        }
        (None, Some(je)) => {
            return Err(format!(
                "Restored item to '{}' and updated quarantine index, but journal append failed: {je}",
                target_str
            ));
        }
        (None, None) => {}
    }

    Ok(QuarantineRestoreOutcome {
        ok: true,
        item_id: item_id.to_string(),
        session_id: session_id.to_string(),
        restored_to: target_str,
        renamed_due_to_collision: renamed,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuarantinePurgeOutcome {
    pub ok: bool,
    pub purged_count: usize,
    pub freed_bytes: u64,
    pub errors: Vec<String>,
}

/// Permanently removes ONLY expired quarantine items when explicitly confirmed (`confirmed == true`).
/// Never touches active (non-expired) items. Fails closed if audit journal is unwritable.
pub fn purge_expired_quarantine(
    data_dir: &Path,
    confirmed: bool,
    now_unix: Option<u64>,
) -> Result<QuarantinePurgeOutcome, String> {
    if !confirmed {
        return Err(
            "Explicit confirmation (confirmed: true) required to purge expired quarantine items"
                .to_string(),
        );
    }
    verify_audit_writable(data_dir)?;
    let _mem_lock = QUARANTINE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _file_lock = QuarantineFileLock::acquire(data_dir)?;
    let now = now_unix.unwrap_or_else(unix_now_secs);
    let mut index = load_index_strict(data_dir)?;
    let mut purged_count = 0usize;
    let mut freed_bytes = 0u64;
    let mut errors = Vec::new();
    let mut keep = Vec::with_capacity(index.items.len());
    let session_id = new_session_id();

    for item in index.items.drain(..) {
        if item.restored || item.state == "restored" || item.expires_at_unix > now {
            keep.push(item);
            continue;
        }
        if item.state == "pending" {
            errors.push(format!(
                "Refusing to purge unresolved pending quarantine record '{}' ('{}'); reconcile or restore first",
                item.item_id, item.vault_path
            ));
            keep.push(item);
            continue;
        }
        let vp = Path::new(&item.vault_path);
        // Guard against tampered index entries pointing outside a quarantine session dir or to symlinks.
        let safe_vault = vp
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|sid| sid == item.session_id)
            && vp
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|fname| fname.starts_with(&format!("{}__", item.item_id)));
        if !safe_vault {
            errors.push(format!(
                "Refusing to purge unexpected vault path: '{}'",
                item.vault_path
            ));
            keep.push(item);
            continue;
        }
        let meta = match fs::symlink_metadata(to_win32_path(vp)) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                errors.push(format!(
                    "Quarantined payload missing on disk (preserved in index, not counted as freed): '{}'",
                    item.vault_path
                ));
                keep.push(item);
                continue;
            }
            Err(e) => {
                errors.push(format!(
                    "Quarantined payload inaccessible (preserved in index): '{}': {e}",
                    item.vault_path
                ));
                keep.push(item);
                continue;
            }
        };
        let remove_res = if crate::platform::is_reparse_or_symlink(&meta) {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Refusing to purge symlink or reparse point",
            ))
        } else if item.is_dir {
            fs::remove_dir_all(to_win32_path(vp))
        } else {
            fs::remove_file(to_win32_path(vp))
        };
        let confirmed_bytes = if item.is_dir {
            item.size_bytes
        } else {
            meta.len()
        };
        match remove_res {
            Ok(()) => {
                purged_count += 1;
                freed_bytes = freed_bytes.saturating_add(confirmed_bytes);
                if let Err(je) = append_record(
                    data_dir,
                    &JournalRecord {
                        item_id: new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: now_rfc3339(),
                        action_kind: "quarantine_purge_expired".to_string(),
                        original_path: item.original_path.clone(),
                        size: confirmed_bytes,
                        mtime: None,
                        plan_id: item.plan_id.clone(),
                        result: "ok".to_string(),
                        error: None,
                        restored_path: None,
                        restored_item_id: None,
                    },
                ) {
                    errors.push(format!(
                        "Purged '{}', but audit journal append failed: {je}",
                        item.vault_path
                    ));
                }
            }
            Err(e) => {
                errors.push(format!("{}: {e}", item.vault_path));
                keep.push(item);
            }
        }
    }

    index.items = keep;
    save_index(data_dir, &index)?;
    Ok(QuarantinePurgeOutcome {
        ok: errors.is_empty(),
        purged_count,
        freed_bytes,
        errors,
    })
}

/// Restores a quarantined item by `item_id` alone (for API convenience).
pub fn restore_quarantine_by_id(
    data_dir: &Path,
    item_id: &str,
) -> Result<QuarantineRestoreOutcome, String> {
    let index = load_index_strict(data_dir)?;
    let session_id = index
        .items
        .iter()
        .find(|i| i.item_id == item_id && !i.restored && i.state != "restored")
        .map(|i| i.session_id.clone())
        .ok_or_else(|| format!("Active quarantine item '{item_id}' not found"))?;
    restore_quarantine_item(data_dir, &session_id, item_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "atlas_quarantine_test_{tag}_{}_{}",
            std::process::id(),
            new_session_id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ttl_validation_allows_only_7_14_30() {
        assert_eq!(validate_ttl_days(7).unwrap(), 7);
        assert_eq!(validate_ttl_days(14).unwrap(), 14);
        assert_eq!(validate_ttl_days(30).unwrap(), 30);
        assert!(validate_ttl_days(0).is_err());
        assert!(validate_ttl_days(10).is_err());
        assert!(validate_ttl_days(90).is_err());
    }

    #[test]
    fn quarantine_move_list_expiry_and_non_overwriting_restore() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = temp_root("roundtrip");
        let data_dir = root.join("data");
        let vault_root = root.join("vault");
        let target = root.join("stale.log");
        fs::write(&target, b"hello quarantine").unwrap();

        let out = quarantine_paths_with_options(
            &data_dir,
            std::slice::from_ref(&target),
            7,
            Some("plan-1"),
            Some(&vault_root),
        )
        .unwrap();
        assert_eq!(out.moved.len(), 1);
        assert!(out.skipped.is_empty());
        assert!(out.errors.is_empty());
        assert!(!target.exists());
        let item = &out.moved[0];
        assert!(Path::new(&item.vault_path).exists());

        let active_list = list_quarantine_entries(&data_dir, Some(item.quarantined_at_unix + 60));
        assert_eq!(active_list.active.len(), 1);
        assert_eq!(active_list.expired.len(), 0);

        let expired_list = list_quarantine_entries(&data_dir, Some(item.expires_at_unix + 1));
        assert_eq!(expired_list.active.len(), 0);
        assert_eq!(expired_list.expired.len(), 1);
        // Expiry listing must never silently delete payload.
        assert!(Path::new(&item.vault_path).exists());

        // Place a conflicting file at the original path before restoring.
        fs::write(&target, b"new user file").unwrap();
        let restored = restore_quarantine_item(&data_dir, &item.session_id, &item.item_id).unwrap();
        assert!(restored.ok);
        assert!(restored.renamed_due_to_collision);
        assert_eq!(fs::read(&target).unwrap(), b"new user file");
        assert_eq!(
            fs::read(&restored.restored_to).unwrap(),
            b"hello quarantine"
        );

        let after_restore = list_quarantine_entries(&data_dir, Some(item.quarantined_at_unix + 60));
        assert!(after_restore.active.is_empty());
        assert!(after_restore.expired.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quarantine_blocks_protected_path_and_unwritable_journal() {
        let root = temp_root("fail_closed");
        let data_dir = root.join("bad_data");
        fs::create_dir_all(data_dir.join("journal.jsonl")).unwrap();
        let target = root.join("file.tmp");
        fs::write(&target, b"keep").unwrap();

        let err = quarantine_paths_with_options(
            &data_dir,
            std::slice::from_ref(&target),
            14,
            None,
            Some(&root.join("vault")),
        );
        assert!(err.is_err());
        assert!(target.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_quarantine_index_is_preserved_and_fails_closed() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = temp_root("corrupt_idx");
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let idx_file = data_dir.join(QUARANTINE_INDEX_FILENAME);
        fs::write(&idx_file, b"{corrupt json!!!").unwrap();

        let target = root.join("file.tmp");
        fs::write(&target, b"keep me").unwrap();

        let err = quarantine_paths_with_options(
            &data_dir,
            std::slice::from_ref(&target),
            14,
            None,
            Some(&root.join("vault")),
        );
        assert!(err.is_err(), "mutating with corrupt index must fail closed");
        assert!(target.exists(), "target must not be moved on corrupt index");
        assert_eq!(
            fs::read(&idx_file).unwrap(),
            b"{corrupt json!!!",
            "corrupt index must be preserved untouched"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn purge_does_not_count_missing_payload_as_freed_and_preserves_record() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = temp_root("purge_missing");
        let data_dir = root.join("data");
        let vault_root = root.join("vault");
        let target = root.join("gone.log");
        fs::write(&target, b"1234567890").unwrap();

        let out = quarantine_paths_with_options(
            &data_dir,
            std::slice::from_ref(&target),
            7,
            None,
            Some(&vault_root),
        )
        .unwrap();
        let item = &out.moved[0];
        // Simulate missing payload on disk (e.g. disconnected drive or external deletion)
        fs::remove_file(&item.vault_path).unwrap();

        let purge = purge_expired_quarantine(&data_dir, true, Some(item.expires_at_unix + 10))
            .unwrap();
        assert!(!purge.ok);
        assert_eq!(purge.purged_count, 0);
        assert_eq!(purge.freed_bytes, 0);
        assert_eq!(purge.errors.len(), 1);
        let still_listed = list_quarantine_entries(&data_dir, Some(item.expires_at_unix + 10));
        assert_eq!(still_listed.expired.len(), 1);

        let _ = fs::remove_dir_all(&root);
    }
}
