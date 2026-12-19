//! Path-scoped receipts and durable operation outcome records for crash recovery and idempotent replay.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) enum EffectError {
    /// Effect failed deterministically BEFORE mutating the target (e.g. sharing violation with
    /// untouched file identity, or already restored). Safe to archive the receipt instead of
    /// permanently wedging the path.
    CleanAbort(String),
    /// Effect may have partially or fully occurred before failing. Preserve the active receipt
    /// until explicitly reconciled.
    Uncertain(String),
}

impl EffectError {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::CleanAbort(msg) | Self::Uncertain(msg) => msg,
        }
    }
}

/// Durable lifecycle state of a cleanup/danger operation keyed by `operation_id` / `plan_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    /// Plan reservation was acquired and execution started; final outcome not yet persisted.
    InFlight,
    /// Execution finished and its exact outcome payload was durably persisted.
    Completed,
    /// Execution encountered an uncertain post-effect error or crashed after reservation.
    Uncertain,
    /// Execution aborted cleanly before mutating any target.
    AbortedClean,
}

/// Durable record of a plan/operation execution stored under `<data_dir>/operation-results/`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OperationRecord {
    pub operation_id: String,
    pub plan_id: String,
    pub operation_kind: String,
    pub state: OperationState,
    pub started_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Deterministic `operation_id` derived from a `plan_id`.
pub fn operation_id_for_plan(plan_id: &str) -> String {
    plan_id.trim().to_string()
}

fn operation_results_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("operation-results")
}

fn operation_record_path(data_dir: &Path, operation_id: &str) -> PathBuf {
    let key = operation_id.trim();
    let hash = blake3::hash(key.as_bytes()).to_hex().to_string();
    operation_results_dir(data_dir).join(format!("{hash}.json"))
}

/// Durably writes an `OperationRecord` using a unique temp file + `sync_all()` + atomic rename.
pub fn write_operation_record(data_dir: &Path, record: &OperationRecord) -> std::io::Result<()> {
    let dir = operation_results_dir(data_dir);
    fs::create_dir_all(&dir)?;
    let final_path = operation_record_path(data_dir, &record.operation_id);
    let tmp_path = dir.join(format!(
        ".tmp-{}-{}-{}.json",
        std::process::id(),
        blake3::hash(record.operation_id.as_bytes()).to_hex(),
        crate::journal::new_item_id()
    ));
    let bytes = serde_json::to_vec_pretty(record)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src_w = crate::safety::to_win32_wide_null(&tmp_path);
        let dst_w = crate::safety::to_win32_wide_null(&final_path);
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Err(err) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }
}

/// Records an initial `InFlight` durable operation state before any filesystem mutation occurs.
pub fn record_operation_in_flight(
    data_dir: &Path,
    plan_id: &str,
    operation_kind: &str,
) -> std::io::Result<OperationRecord> {
    let op_id = operation_id_for_plan(plan_id);
    let now = crate::journal::now_rfc3339();
    let rec = OperationRecord {
        operation_id: op_id,
        plan_id: plan_id.trim().to_string(),
        operation_kind: operation_kind.to_string(),
        state: OperationState::InFlight,
        started_at: now.clone(),
        updated_at: now,
        result: None,
        error: None,
    };
    write_operation_record(data_dir, &rec)?;
    Ok(rec)
}

/// Updates a previously started operation record with its final state (`Completed`, `Uncertain`,
/// or `AbortedClean`) and exact outcome payload.
pub fn record_operation_outcome(
    data_dir: &Path,
    started: &OperationRecord,
    state: OperationState,
    result: Option<Value>,
    error: Option<String>,
) -> std::io::Result<OperationRecord> {
    let rec = OperationRecord {
        operation_id: started.operation_id.clone(),
        plan_id: started.plan_id.clone(),
        operation_kind: started.operation_kind.clone(),
        state,
        started_at: started.started_at.clone(),
        updated_at: crate::journal::now_rfc3339(),
        result,
        error,
    };
    write_operation_record(data_dir, &rec)?;
    Ok(rec)
}

/// Read-only status query for an `operation_id` / `plan_id`.
///
/// Inspects `<data_dir>/operation-results/` first; if no result record exists yet but an
/// execution reservation exists under `<data_dir>/execution-reservations/`, reports
/// `OperationState::Uncertain` (e.g., process crashed after reservation before writing the
/// outcome) so callers never fabricate success or re-run an uncertain effect.
pub fn query_operation_status(data_dir: &Path, operation_id: &str) -> Option<OperationRecord> {
    let key = operation_id.trim();
    if key.is_empty() {
        return None;
    }
    let path = operation_record_path(data_dir, key);
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(rec) = serde_json::from_str::<OperationRecord>(&raw) {
            return Some(rec);
        }
        // Corrupt/partially-written record must fail closed as Uncertain.
        return Some(OperationRecord {
            operation_id: key.to_string(),
            plan_id: key.to_string(),
            operation_kind: "unknown".to_string(),
            state: OperationState::Uncertain,
            started_at: String::new(),
            updated_at: crate::journal::now_rfc3339(),
            result: None,
            error: Some(
                "Recorded operation outcome could not be parsed (uncertain state)".to_string(),
            ),
        });
    }
    if crate::journal::has_plan_reservation(data_dir, key) {
        return Some(OperationRecord {
            operation_id: key.to_string(),
            plan_id: key.to_string(),
            operation_kind: "unknown".to_string(),
            state: OperationState::InFlight,
            started_at: String::new(),
            updated_at: crate::journal::now_rfc3339(),
            result: None,
            error: Some(
                "Operation reservation exists without a completed outcome (in-flight or crashed before completion)"
                    .to_string(),
            ),
        });
    }
    None
}

/// Looks up the recorded outcome for a repeated request (`operation_id` / `plan_id`).
///
/// - For `Completed` operations, returns the recorded outcome payload annotated with
///   `"replayed": true`, `"operation_id"`, and `"operation_state": "completed"`.
/// - For `InFlight` or `Uncertain` operations, returns a non-success response explaining that
///   the operation is still in flight or ended with an uncertain outcome (NEVER fabricates success).
/// - For `AbortedClean` operations, returns the recorded clean-abort payload (never fabricated success).
pub fn lookup_recorded_operation_result(data_dir: &Path, operation_id: &str) -> Option<Value> {
    let rec = query_operation_status(data_dir, operation_id)?;
    match rec.state {
        OperationState::Completed => {
            if let Some(mut val) = rec.result {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("replayed".to_string(), json!(true));
                    obj.insert("operation_id".to_string(), json!(rec.operation_id));
                    obj.insert("operation_state".to_string(), json!("completed"));
                }
                return Some(val);
            }
            // Completed without a result payload is treated conservatively as uncertain.
            Some(json!({
                "ok": false,
                "replayed": true,
                "operation_id": rec.operation_id,
                "plan_id": rec.plan_id,
                "operation_state": "uncertain",
                "code": "OPERATION_RESULT_MISSING",
                "error": "Operation marked completed without a stored result payload; inspect journal before retrying",
                "succeeded": 0,
                "failed": 0,
                "deleted_count": 0,
                "failed_count": 0,
                "logs": [],
                "results": [],
                "recycled_paths": [],
            }))
        }
        OperationState::AbortedClean => {
            if let Some(mut val) = rec.result {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("replayed".to_string(), json!(true));
                    obj.insert("operation_id".to_string(), json!(rec.operation_id));
                    obj.insert("operation_state".to_string(), json!("aborted_clean"));
                }
                return Some(val);
            }
            Some(json!({
                "ok": false,
                "replayed": true,
                "operation_id": rec.operation_id,
                "plan_id": rec.plan_id,
                "operation_state": "aborted_clean",
                "code": "OPERATION_ABORTED_CLEAN",
                "error": rec.error.unwrap_or_else(|| "Operation aborted cleanly before mutating any files".to_string()),
                "succeeded": 0,
                "failed": 0,
                "deleted_count": 0,
                "failed_count": 0,
                "logs": [],
                "results": [],
                "recycled_paths": [],
            }))
        }
        OperationState::InFlight | OperationState::Uncertain => {
            let state_str = if rec.state == OperationState::InFlight {
                "in_flight"
            } else {
                "uncertain"
            };
            let is_danger = rec.operation_kind == "danger_delete";
            let mut body = json!({
                "ok": false,
                "replayed": true,
                "operation_id": rec.operation_id,
                "plan_id": rec.plan_id,
                "operation_state": state_str,
                "code": "OPERATION_IN_FLIGHT_OR_UNCERTAIN",
                "error": rec.error.unwrap_or_else(|| {
                    "Operation is already in flight or ended with an uncertain outcome; inspect receipts/journal before retrying".to_string()
                }),
                "succeeded": 0,
                "failed": 0,
                "deleted_count": 0,
                "failed_count": 0,
                "logs": [],
                "results": [],
                "recycled_paths": [],
            });
            if is_danger {
                if let Some(obj) = body.as_object_mut() {
                    obj.insert("permanent".to_string(), json!(true));
                    obj.insert("irreversible".to_string(), json!(true));
                    obj.insert("freed_bytes".to_string(), json!(0));
                    obj.insert("total_freed_mb".to_string(), json!(0.0));
                }
            }
            Some(body)
        }
    }
}

/// Run an effect only after its path-specific intent has been flushed. An error
/// leaves the active receipt in place because the effect may have occurred.
/// A successful effect is released only after its outcome has been flushed and
/// the receipt has been moved to the retained archive.
#[allow(dead_code)]
pub(crate) fn with_receipt<F>(
    data_dir: Option<&Path>,
    operation: &str,
    path: &str,
    effect: F,
) -> Result<(), String>
where
    F: FnOnce() -> Result<(), String>,
{
    with_receipt_classified(data_dir, operation, path, || {
        effect().map_err(EffectError::Uncertain)
    })
}

pub(crate) fn with_receipt_classified<F>(
    data_dir: Option<&Path>,
    operation: &str,
    path: &str,
    effect: F,
) -> Result<(), String>
where
    F: FnOnce() -> Result<(), EffectError>,
{
    with_receipt_classified_outcome(data_dir, operation, path, effect)
        .map_err(EffectError::into_message)
}

/// Variant of `with_receipt_classified` that preserves the classified `EffectError` (`CleanAbort`
/// vs `Uncertain`) so nested receipts (such as journal restore with a conflict destination path)
/// never downgrade an inner `Uncertain` error into an outer `CleanAbort`.
pub(crate) fn with_receipt_classified_outcome<F>(
    data_dir: Option<&Path>,
    operation: &str,
    path: &str,
    effect: F,
) -> Result<(), EffectError>
where
    F: FnOnce() -> Result<(), EffectError>,
{
    let data_dir = data_dir.ok_or_else(|| {
        EffectError::CleanAbort(
            "A data directory is required for a durable operation receipt".to_string(),
        )
    })?;
    let root = data_dir.join("operation-receipts");
    let active = root.join("active");
    let archive = root.join("archive");
    fs::create_dir_all(&active)
        .map_err(|e| EffectError::CleanAbort(format!("Receipt directory: {e}")))?;
    fs::create_dir_all(&archive)
        .map_err(|e| EffectError::CleanAbort(format!("Receipt archive: {e}")))?;
    let key = crate::safety::normalize_path_lower(path);
    let filename = blake3::hash(key.as_bytes()).to_hex().to_string();
    let active_path = active.join(&filename);
    let mut receipt = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&active_path)
        .map_err(|e| {
            EffectError::CleanAbort(format!(
                "Operation already active or unresolved, or receipt unavailable: {e}"
            ))
        })?;
    let mut intent = serde_json::json!({"operation": operation, "path": path, "state": "intent"});
    let win_target = crate::safety::to_win32_path(Path::new(path));
    if let Ok(meta) = fs::symlink_metadata(&win_target) {
        let is_dir = meta.is_dir();
        if let Some(obj) = intent.as_object_mut() {
            obj.insert("is_dir".to_string(), json!(is_dir));
            obj.insert("size".to_string(), json!(meta.len()));
            if let Ok(dur) = meta.modified().and_then(|t| {
                t.duration_since(std::time::UNIX_EPOCH)
                    .map_err(std::io::Error::other)
            }) {
                obj.insert("mtime_secs".to_string(), json!(dur.as_secs()));
                obj.insert("mtime_nanos".to_string(), json!(dur.subsec_nanos()));
            }
            if !is_dir {
                if let Some((vol_serial, file_index, _)) =
                    crate::scanner::query_hardlink_identity(&win_target)
                {
                    obj.insert("volume_serial".to_string(), json!(vol_serial));
                    obj.insert("file_index".to_string(), json!(file_index));
                }
            }
        }
    }
    writeln!(receipt, "{intent}")
        .and_then(|_| receipt.sync_all())
        .map_err(|e| EffectError::CleanAbort(format!("Could not persist operation intent: {e}")))?;
    match effect() {
        Err(EffectError::CleanAbort(e)) => {
            let _ = writeln!(
                receipt,
                "{}",
                serde_json::json!({"state":"aborted_clean", "error":e})
            )
            .and_then(|_| receipt.sync_all());
            drop(receipt);
            let dest = archive.join(format!(
                "{}-{}-{}-aborted",
                filename,
                std::process::id(),
                crate::journal::new_item_id()
            ));
            let _ = fs::rename(&active_path, dest);
            Err(EffectError::CleanAbort(e))
        }
        Err(EffectError::Uncertain(e)) => {
            // Even an error from the effect may mean it happened. Preserve intent.
            match writeln!(
                receipt,
                "{}",
                serde_json::json!({"state":"uncertain", "error":e})
            )
            .and_then(|_| receipt.sync_all())
            {
                Ok(()) => Err(EffectError::Uncertain(e)),
                Err(write_error) => Err(EffectError::Uncertain(format!(
                    "{e}; could not persist uncertain outcome: {write_error}"
                ))),
            }
        }
        Ok(()) => {
            writeln!(receipt, "{}", serde_json::json!({"state":"completed"}))
                .and_then(|_| receipt.sync_all())
                .map_err(|e| {
                    EffectError::Uncertain(format!(
                        "Effect completed but receipt outcome could not be persisted: {e}"
                    ))
                })?;
            drop(receipt);
            let dest = archive.join(format!(
                "{}-{}-{}",
                filename,
                std::process::id(),
                crate::journal::new_item_id()
            ));
            fs::rename(&active_path, dest).map_err(|e| {
                EffectError::Uncertain(format!(
                    "Effect completed but receipt could not be archived: {e}"
                ))
            })?;
            Ok(())
        }
    }
}

fn uncertain_file_still_matches_intent(intent: &serde_json::Value, target_path: &str) -> bool {
    if target_path.is_empty() {
        return false;
    }
    // Never auto-reconcile directory receipts or receipts without explicit non-directory snapshot proof.
    if intent.get("is_dir").and_then(|v| v.as_bool()) != Some(false) {
        return false;
    }
    let Some(expected_vol) = intent
        .get("volume_serial")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
    else {
        return false;
    };
    let Some(expected_index) = intent.get("file_index").and_then(|v| v.as_u64()) else {
        return false;
    };
    let Some(expected_size) = intent.get("size").and_then(|v| v.as_u64()) else {
        return false;
    };
    let Some(expected_mtime_secs) = intent.get("mtime_secs").and_then(|v| v.as_u64()) else {
        return false;
    };
    let expected_mtime_nanos = intent
        .get("mtime_nanos")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok());

    let win_path = crate::safety::to_win32_path(Path::new(target_path));
    let Ok(meta) = fs::symlink_metadata(&win_path) else {
        return false;
    };
    if meta.is_dir() || crate::platform::is_reparse_or_symlink(&meta) {
        return false;
    }
    if meta.len() != expected_size {
        return false;
    }
    let Ok(live_dur) = meta.modified().and_then(|t| {
        t.duration_since(std::time::UNIX_EPOCH)
            .map_err(std::io::Error::other)
    }) else {
        return false;
    };
    if live_dur.as_secs() != expected_mtime_secs {
        return false;
    }
    if let Some(nanos) = expected_mtime_nanos {
        if live_dur.subsec_nanos() != nanos {
            return false;
        }
    }
    let Some((live_vol, live_index, _)) = crate::scanner::query_hardlink_identity(&win_path) else {
        return false;
    };
    live_vol == expected_vol && live_index == expected_index
}

/// Read-only view of an active path-scoped receipt or unresolved operation record (#151).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActiveReceiptView {
    pub operation_id: String,
    pub plan_id: String,
    pub operation_kind: String,
    pub state: String,
    pub started_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn metadata_rfc3339(meta: &fs::Metadata, created: bool) -> String {
    let st = if created {
        meta.created().or_else(|_| meta.modified())
    } else {
        meta.modified()
    };
    st.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| chrono::DateTime::<chrono::Utc>::from_timestamp(d.as_secs() as i64, 0))
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

/// Lists active path-scoped receipts under `<data_dir>/operation-receipts/active/` plus any
/// unresolved (`in_flight` / `uncertain`) records under `<data_dir>/operation-results/`.
pub fn list_active_receipts(data_dir: &Path) -> Vec<ActiveReceiptView> {
    let mut out = Vec::new();
    let active_dir = data_dir.join("operation-receipts").join("active");
    if let Ok(rd) = fs::read_dir(&active_dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let op_id = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let meta = fs::metadata(&path).ok();
            let started_at = meta
                .as_ref()
                .map(|m| metadata_rfc3339(m, true))
                .unwrap_or_default();
            let updated_at = meta
                .as_ref()
                .map(|m| metadata_rfc3339(m, false))
                .unwrap_or_default();
            let content = fs::read_to_string(&path).unwrap_or_default();
            let mut lines = content.lines().filter(|l| !l.trim().is_empty());
            let intent = lines
                .next()
                .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok());
            let last = lines
                .next_back()
                .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok());
            let operation_kind = intent
                .as_ref()
                .and_then(|v| v["operation"].as_str())
                .unwrap_or("unknown")
                .to_string();
            let state = last
                .as_ref()
                .and_then(|v| v["state"].as_str())
                .unwrap_or("in_flight")
                .to_string();
            let error = last
                .as_ref()
                .and_then(|v| v["error"].as_str())
                .map(str::to_string)
                .or_else(|| {
                    intent
                        .as_ref()
                        .and_then(|v| v["path"].as_str())
                        .map(|p| format!("Active receipt for {p}"))
                });
            out.push(ActiveReceiptView {
                operation_id: op_id.clone(),
                plan_id: op_id,
                operation_kind,
                state,
                started_at,
                updated_at,
                error,
            });
        }
    }

    let results_dir = operation_results_dir(data_dir);
    if let Ok(rd) = fs::read_dir(&results_dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(rec) = serde_json::from_str::<OperationRecord>(&raw) {
                    if matches!(
                        rec.state,
                        OperationState::InFlight | OperationState::Uncertain
                    ) {
                        let state = if rec.state == OperationState::InFlight {
                            "in_flight"
                        } else {
                            "uncertain"
                        };
                        out.push(ActiveReceiptView {
                            operation_id: rec.operation_id,
                            plan_id: rec.plan_id,
                            operation_kind: rec.operation_kind,
                            state: state.to_string(),
                            started_at: rec.started_at,
                            updated_at: rec.updated_at,
                            error: rec.error,
                        });
                    }
                }
            }
        }
    }

    out.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.operation_id.cmp(&b.operation_id))
    });
    out
}

/// Reconciles active receipts that were recorded as `uncertain` or `aborted_clean` when the
/// underlying non-directory file is demonstrably still identical on disk (for `recycle`/`permanent_delete`)
/// or already recorded as completed/aborted_clean, archiving resolved receipts so paths are not wedged.
pub fn reconcile_stale_receipts(data_dir: &Path) -> usize {
    let root = data_dir.join("operation-receipts");
    let active = root.join("active");
    let archive = root.join("archive");
    let Ok(rd) = fs::read_dir(&active) else {
        return 0;
    };
    let _ = fs::create_dir_all(&archive);
    let mut reconciled = 0usize;
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let mut lines = content.lines();
        let Some(first_line) = lines.next() else {
            continue;
        };
        let Ok(intent) = serde_json::from_str::<serde_json::Value>(first_line) else {
            continue;
        };
        let Some(last_line) = content.lines().last() else {
            continue;
        };
        let Ok(last) = serde_json::from_str::<serde_json::Value>(last_line) else {
            continue;
        };
        let state = last["state"].as_str().unwrap_or("");
        let op = intent["operation"].as_str().unwrap_or("");
        let target_path = intent["path"].as_str().unwrap_or("");
        let can_archive = match state {
            "aborted_clean" | "completed" => true,
            "uncertain" => match op {
                // Only auto-reconcile `uncertain` receipts for non-directory files whose live
                // identity + mtime + size still match the pre-effect intent snapshot identically.
                // NEVER auto-reconcile `uncertain` directory receipts (a partial directory tree
                // deletion leaves the root directory intact on disk even though children were lost).
                "recycle" | "permanent_delete" => {
                    uncertain_file_still_matches_intent(&intent, target_path)
                }
                _ => false,
            },
            _ => false,
        };
        if can_archive {
            let fname = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "receipt".to_string());
            let dest = archive.join(format!(
                "{}-{}-{}-reconciled",
                fname,
                std::process::id(),
                crate::journal::new_item_id()
            ));
            if fs::rename(&path, dest).is_ok() {
                reconciled += 1;
            }
        }
    }
    reconciled
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    #[test]
    fn concurrent_effects_are_excluded() {
        let dir = std::env::temp_dir().join(format!(
            "atlas-receipt-{}-{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let other_dir = dir.clone();
        let worker = std::thread::spawn(move || {
            with_receipt(Some(&other_dir), "recycle", r"C:\temp\a", || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
        });
        entered_rx.recv().unwrap();
        assert!(with_receipt(Some(&dir), "restore", r"c:/temp/a", || panic!(
            "second effect must not run"
        ))
        .is_err());
        release_tx.send(()).unwrap();
        assert!(worker.join().unwrap().is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn uncertain_effect_blocks_new_plan_and_success_allows_new_effect() {
        let dir = std::env::temp_dir().join(format!(
            "atlas-receipt-{}-{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let calls = Arc::new(AtomicUsize::new(0));
        assert!(with_receipt(Some(&dir), "recycle", r"C:\test\a", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("uncertain".into())
        })
        .is_err());
        assert!(with_receipt(Some(&dir), "recycle", r"c:/TEST/a", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for _ in 0..2 {
            assert!(with_receipt(Some(&dir), "recycle", r"C:\test\b", || Ok(())).is_ok());
        }
        assert!(with_receipt(None, "recycle", r"C:\test\c", || panic!(
            "effect must not run"
        ))
        .is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clean_abort_archives_receipt_so_path_is_not_permanently_wedged() {
        let dir = std::env::temp_dir().join(format!(
            "atlas-receipt-clean-{}-{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let res = with_receipt_classified(Some(&dir), "recycle", r"C:\test\locked.log", || {
            Err(EffectError::CleanAbort("file locked".into()))
        });
        assert!(res.is_err());
        assert_eq!(
            fs::read_dir(dir.join("operation-receipts").join("active"))
                .unwrap()
                .count(),
            0,
            "CleanAbort must archive receipt instead of wedging path"
        );
        // Subsequent retry after unlocking succeeds!
        assert!(
            with_receipt_classified(Some(&dir), "recycle", r"C:\test\locked.log", || Ok(()))
                .is_ok()
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nested_receipt_preserves_inner_uncertain_without_archiving_outer_receipt() {
        let dir = std::env::temp_dir().join(format!(
            "atlas-receipt-nested-{}-{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let outer_target = r"C:\test\orig.txt";
        let inner_target = r"C:\test\orig (restored).txt";

        // Inner Uncertain MUST keep BOTH outer and inner receipts active (not downgraded to CleanAbort)
        let res = with_receipt_classified(Some(&dir), "restore", outer_target, || {
            with_receipt_classified_outcome(Some(&dir), "restore_dest", inner_target, || {
                Err(EffectError::Uncertain(
                    "moved back but journal write failed".to_string(),
                ))
            })
        });
        assert!(res.is_err());
        let active_dir = dir.join("operation-receipts").join("active");
        assert_eq!(
            fs::read_dir(&active_dir).unwrap().count(),
            2,
            "Both outer and inner receipts must remain active on inner Uncertain"
        );

        // Inner CleanAbort MUST cleanly archive BOTH inner and outer receipts
        let outer_clean = r"C:\test\clean_orig.txt";
        let inner_clean = r"C:\test\clean_orig (restored).txt";
        let res_clean = with_receipt_classified(Some(&dir), "restore", outer_clean, || {
            with_receipt_classified_outcome(Some(&dir), "restore_dest", inner_clean, || {
                Err(EffectError::CleanAbort("already restored".to_string()))
            })
        });
        assert!(res_clean.is_err());
        assert_eq!(
            fs::read_dir(&active_dir).unwrap().count(),
            2,
            "CleanAbort nested receipts must be archived (only prior 2 uncertain receipts remain)"
        );

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn crash_boundaries_and_reconcile_stale_receipts() {
        let dir = std::env::temp_dir().join(format!(
            "atlas-receipt-crash-{}-{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let active = dir.join("operation-receipts").join("active");
        let archive = dir.join("operation-receipts").join("archive");
        fs::create_dir_all(&active).unwrap();
        fs::create_dir_all(&archive).unwrap();

        let existing_file = dir.join("still_here.tmp");
        fs::write(&existing_file, b"alive").unwrap();
        let gone_file = dir.join("already_gone.tmp");

        // 1. Pre-effect / mid-effect crash: intent-only receipt (no terminal state line) -> MUST NOT reconcile
        let intent_only_path = active.join("intent_only");
        fs::write(
            &intent_only_path,
            format!(
                "{}\n",
                json!({"operation": "recycle", "path": existing_file.to_string_lossy(), "state": "intent"})
            ),
        )
        .unwrap();

        // 2. Uncertain receipt for a non-directory file whose live identity+mtime+size match -> SHOULD reconcile
        let existing_meta = fs::symlink_metadata(&existing_file).unwrap();
        let existing_dur = existing_meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let (existing_vol, existing_idx, _) =
            crate::scanner::query_hardlink_identity(&existing_file).unwrap();
        let uncertain_intact_path = active.join("uncertain_intact");
        fs::write(
            &uncertain_intact_path,
            format!(
                "{}\n{}\n",
                json!({
                    "operation": "recycle",
                    "path": existing_file.to_string_lossy(),
                    "state": "intent",
                    "is_dir": false,
                    "volume_serial": existing_vol,
                    "file_index": existing_idx,
                    "size": existing_meta.len(),
                    "mtime_secs": existing_dur.as_secs(),
                    "mtime_nanos": existing_dur.subsec_nanos(),
                }),
                json!({"state": "uncertain", "error": "transient error"})
            ),
        )
        .unwrap();

        // 2b. Legacy uncertain receipt lacking identity/mtime/size snapshot -> MUST NOT reconcile (fail-closed)
        let uncertain_legacy_path = active.join("uncertain_legacy");
        fs::write(
            &uncertain_legacy_path,
            format!(
                "{}\n{}\n",
                json!({"operation": "recycle", "path": existing_file.to_string_lossy(), "state": "intent"}),
                json!({"state": "uncertain", "error": "legacy uncertain without snapshot"})
            ),
        )
        .unwrap();

        // 2c. Partial directory deletion uncertain receipt (root dir still exists on disk!) -> MUST NOT reconcile
        let partial_dir = dir.join("partial_dir");
        fs::create_dir_all(&partial_dir).unwrap();
        fs::write(partial_dir.join("locked_child.tmp"), b"locked").unwrap();
        let uncertain_dir_res = with_receipt_classified(
            Some(&dir),
            "permanent_delete",
            &partial_dir.to_string_lossy(),
            || {
                Err(EffectError::Uncertain(
                    "deleted 50 children then failed on locked file #51".to_string(),
                ))
            },
        );
        assert!(uncertain_dir_res.is_err());

        // 2d. Non-directory file whose contents/size changed after intent -> MUST NOT reconcile
        let mutated_file = dir.join("mutated_after_intent.tmp");
        fs::write(&mutated_file, b"before").unwrap();
        let mutated_res = with_receipt_classified(
            Some(&dir),
            "recycle",
            &mutated_file.to_string_lossy(),
            || {
                fs::write(&mutated_file, b"after_longer_payload").unwrap();
                Err(EffectError::Uncertain("modified mid-flight".to_string()))
            },
        );
        assert!(mutated_res.is_err());

        // 3. Uncertain receipt where target is GONE from disk -> MUST NOT reconcile (preserve for audit)
        let uncertain_gone_path = active.join("uncertain_gone");
        fs::write(
            &uncertain_gone_path,
            format!(
                "{}\n{}\n",
                json!({"operation": "permanent_delete", "path": gone_file.to_string_lossy(), "state": "intent"}),
                json!({"state": "uncertain", "error": "journal write failed after delete"})
            ),
        )
        .unwrap();

        // 4. Post-effect crash: completed written, crashed right before rename to archive -> SHOULD reconcile
        let post_crash_completed_path = active.join("post_crash_completed");
        fs::write(
            &post_crash_completed_path,
            format!(
                "{}\n{}\n",
                json!({"operation": "recycle", "path": gone_file.to_string_lossy(), "state": "intent"}),
                json!({"state": "completed"})
            ),
        )
        .unwrap();

        // 5. Aborted-clean crash before archive rename -> SHOULD reconcile
        let aborted_clean_path = active.join("aborted_clean");
        fs::write(
            &aborted_clean_path,
            format!(
                "{}\n{}\n",
                json!({"operation": "recycle", "path": existing_file.to_string_lossy(), "state": "intent"}),
                json!({"state": "aborted_clean", "error": "locked"})
            ),
        )
        .unwrap();

        let reconciled = reconcile_stale_receipts(&dir);
        assert_eq!(
            reconciled, 3,
            "Must reconcile uncertain-intact, post-crash-completed, and aborted_clean only"
        );
        assert!(
            intent_only_path.exists(),
            "intent-only crash receipt must remain active"
        );
        assert!(
            uncertain_gone_path.exists(),
            "uncertain receipt for missing file must remain active"
        );
        assert!(
            uncertain_legacy_path.exists(),
            "legacy uncertain receipt without identity proof must remain active"
        );
        assert!(
            partial_dir.exists(),
            "partial_dir root still exists on disk"
        );
        // Active directory must still contain: intent_only, uncertain_gone, uncertain_legacy,
        // partial_dir uncertain receipt, and mutated_file uncertain receipt (5 total).
        assert_eq!(
            fs::read_dir(&active).unwrap().count(),
            5,
            "uncertain directory receipt, mutated file receipt, legacy receipt, intent-only, and gone receipt must NOT be archived"
        );
        assert!(!uncertain_intact_path.exists());
        assert!(!post_crash_completed_path.exists());
        assert!(!aborted_clean_path.exists());
        assert_eq!(fs::read_dir(&archive).unwrap().count(), 3);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn operation_status_query_and_idempotent_replay_across_crash_boundaries() {
        let dir = std::env::temp_dir().join(format!(
            "atlas-op-replay-{}-{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        fs::create_dir_all(&dir).unwrap();

        // Unknown operation -> None
        assert!(query_operation_status(&dir, "plan_missing").is_none());
        assert!(lookup_recorded_operation_result(&dir, "plan_missing").is_none());

        // Pre-effect crash: reservation created, crashed BEFORE record_operation_in_flight
        crate::journal::reserve_plan_execution(&dir, "plan_pre_crash").unwrap();
        let pre_status = query_operation_status(&dir, "plan_pre_crash").expect("reserved status");
        assert_eq!(pre_status.state, OperationState::InFlight);
        let pre_replay =
            lookup_recorded_operation_result(&dir, "plan_pre_crash").expect("replay response");
        assert_eq!(pre_replay["ok"], false);
        assert_eq!(pre_replay["replayed"], true);
        assert_eq!(pre_replay["operation_state"], "in_flight");

        // Mid-effect crash: InFlight written, then uncertain outcome recorded
        let mid_started =
            record_operation_in_flight(&dir, "plan_mid_crash", "recycle").expect("in_flight");
        assert_eq!(
            query_operation_status(&dir, "plan_mid_crash")
                .unwrap()
                .state,
            OperationState::InFlight
        );
        record_operation_outcome(
            &dir,
            &mid_started,
            OperationState::Uncertain,
            None,
            Some("crashed mid-effect".to_string()),
        )
        .expect("record uncertain");
        let mid_replay =
            lookup_recorded_operation_result(&dir, "plan_mid_crash").expect("uncertain replay");
        assert_eq!(mid_replay["ok"], false);
        assert_eq!(mid_replay["operation_state"], "uncertain");
        assert!(mid_replay["error"]
            .as_str()
            .unwrap()
            .contains("crashed mid-effect"));

        // Post-effect completion: repeated lookup returns exact recorded outcome with replayed=true
        let done_started =
            record_operation_in_flight(&dir, "plan_done", "recycle").expect("in_flight done");
        record_operation_outcome(
            &dir,
            &done_started,
            OperationState::Completed,
            Some(json!({"succeeded": 2, "failed": 0, "recycled_paths": ["C:\\t\\a.tmp", "C:\\t\\b.tmp"]})),
            None,
        )
        .expect("record completed");
        let status = query_operation_status(&dir, "plan_done").expect("completed status");
        assert_eq!(status.state, OperationState::Completed);
        let replayed = lookup_recorded_operation_result(&dir, "plan_done").expect("replay done");
        assert_eq!(replayed["replayed"], true);
        assert_eq!(replayed["operation_id"], "plan_done");
        assert_eq!(replayed["operation_state"], "completed");
        assert_eq!(replayed["succeeded"], 2);
        assert_eq!(replayed["failed"], 0);

        fs::remove_dir_all(dir).unwrap();
    }
}
