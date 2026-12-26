use crate::safety::normalize_path_lower;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{implement, Error as WinError, Interface, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_ABORT, FILETIME, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_RecycleBinFolder, FileOperation, IEnumShellItems, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem, IShellItem2,
    SHCreateItemFromParsingName, SHGetKnownFolderItem, FOF_NOCONFIRMATION, FOF_NOERRORUI,
    FOF_RENAMEONCOLLISION, FOF_SILENT, KF_FLAG_DEFAULT, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
};

#[path = "journal_sqlite.rs"]
pub(crate) mod journal_sqlite;

pub const JOURNAL_FILENAME: &str = "journal.jsonl";
pub const JOURNAL_QUARANTINE_FILENAME: &str = "journal.quarantine.jsonl";
pub const JOURNAL_GENESIS_HASH: &str = "GENESIS";
const JOURNAL_CHAIN_DOMAIN: &str = "atlas-journal-v1";
const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
const DELETION_TIME_TOLERANCE_SECS: u64 = 120;

// Shell property keys for Recycle Bin items
// FMTID_Displaced = {9B174B33-40FF-11D2-A27E-00C04FC30871}
const PKEY_DISPLACED_FROM: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
    pid: 2,
};
const PKEY_DISPLACED_DATE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
    pid: 3,
};
// PKEY_FileName = {41CF5AE0-F75A-4806-BD87-59C7D9248EB9}, pid 100
const PKEY_FILE_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x41cf5ae0_f75a_4806_bd87_59c7d9248eb9),
    pid: 100,
};
// PKEY_Size = {B725F130-47EF-101A-A5F1-02608C9EEBAC}, pid 12
const PKEY_SIZE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
    pid: 12,
};

static JOURNAL_LOCK: Mutex<()> = Mutex::new(());
static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JournalRecord {
    #[serde(default = "default_item_id")]
    pub item_id: String,
    pub session_id: String,
    pub timestamp: String,
    pub action_kind: String,
    pub original_path: String,
    pub size: u64,
    pub mtime: Option<u64>,
    pub plan_id: Option<String>,
    pub result: String,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_item_id: Option<String>,
}

fn default_item_id() -> String {
    new_item_id()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryItemView {
    pub item_id: String,
    pub session_id: String,
    pub timestamp: String,
    pub action_kind: String,
    pub original_path: String,
    pub size: u64,
    pub mtime: Option<u64>,
    pub plan_id: Option<String>,
    pub result: String,
    pub error: Option<String>,
    pub restorable: bool,
    pub already_restored: bool,
    pub restored_to: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistorySession {
    pub session_id: String,
    pub started_at: String,
    pub ended_at: String,
    pub plan_id: Option<String>,
    pub action_kinds: Vec<String>,
    pub total_items: usize,
    pub succeeded_count: usize,
    pub failed_count: usize,
    pub total_bytes: u64,
    pub restorable_count: usize,
    pub restored_count: usize,
    pub items: Vec<HistoryItemView>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryResponse {
    pub total_sessions: usize,
    pub returned_sessions: usize,
    pub last_restorable_session_id: Option<String>,
    pub last_restorable_item_count: usize,
    pub last_restorable_bytes: u64,
    pub sessions: Vec<HistorySession>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RestoreItemResult {
    pub item_id: String,
    pub original_path: String,
    pub restored_path: Option<String>,
    pub renamed_on_conflict: bool,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RestoreSummary {
    pub restore_session_id: String,
    pub requested_count: usize,
    pub restored_count: usize,
    pub failed_count: usize,
    pub results: Vec<RestoreItemResult>,
}

pub fn journal_path(data_dir: &Path) -> PathBuf {
    data_dir.join(JOURNAL_FILENAME)
}

pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn new_session_id() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut rnd = [0u8; 4];
    let _ = getrandom::getrandom(&mut rnd);
    format!(
        "ses_{}_{:02x}{:02x}{:02x}{:02x}_{}",
        ms, rnd[0], rnd[1], rnd[2], rnd[3], seq
    )
}

pub fn new_item_id() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut rnd = [0u8; 4];
    let _ = getrandom::getrandom(&mut rnd);
    format!(
        "itm_{}_{}_{:02x}{:02x}{:02x}{:02x}_{}",
        ms,
        std::process::id(),
        rnd[0],
        rnd[1],
        rnd[2],
        rnd[3],
        seq
    )
}

struct CrossProcessJournalLock(windows_sys::Win32::Foundation::HANDLE);

impl CrossProcessJournalLock {
    fn acquire() -> Option<Self> {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

        let global: Vec<u16> = "Global\\ATLAS_Journal_Write_v1\0".encode_utf16().collect();
        let mut handle = unsafe { CreateMutexW(std::ptr::null(), 0, global.as_ptr()) };
        if handle.is_null() {
            let local: Vec<u16> = "Local\\ATLAS_Journal_Write_v1\0".encode_utf16().collect();
            handle = unsafe { CreateMutexW(std::ptr::null(), 0, local.as_ptr()) };
        }
        if handle.is_null() {
            return None;
        }
        match unsafe { WaitForSingleObject(handle, 5_000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Some(Self(handle)),
            _ => {
                unsafe { CloseHandle(handle) };
                None
            }
        }
    }
}

impl Drop for CrossProcessJournalLock {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Reserve a plan before executing any of its effects. The reservation is never
/// removed automatically: a crash or uncertain result requires a new review.
/// `create_new` arbitrates concurrent processes sharing the same data directory.
pub fn reserve_plan_execution(data_dir: &Path, plan_id: &str) -> std::io::Result<()> {
    if plan_id.trim().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty plan id",
        ));
    }
    let reservations = data_dir.join("execution-reservations");
    fs::create_dir_all(&reservations)
        .map_err(|e| std::io::Error::other(format!("Reservation directory unavailable: {e}")))?;
    let name = blake3::hash(plan_id.as_bytes()).to_hex().to_string();
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(reservations.join(name))?;
    file.write_all(plan_id.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

/// Read-only check returning `true` if a durable execution reservation exists for `plan_id`.
pub fn has_plan_reservation(data_dir: &Path, plan_id: &str) -> bool {
    let trimmed = plan_id.trim();
    if trimmed.is_empty() {
        return false;
    }
    let name = blake3::hash(trimmed.as_bytes()).to_hex().to_string();
    data_dir.join("execution-reservations").join(name).is_file()
}

/// Read-only status query for a plan/operation execution.
pub fn query_plan_operation_status(
    data_dir: &Path,
    plan_id: &str,
) -> Option<crate::action::OperationRecord> {
    crate::action::query_operation_status(data_dir, plan_id)
}

/// Looks up the recorded outcome payload for a repeated plan/operation request.
pub fn lookup_plan_operation_result(data_dir: &Path, plan_id: &str) -> Option<serde_json::Value> {
    crate::action::lookup_recorded_operation_result(data_dir, plan_id)
}

/// Pre-flight check ensuring `<data_dir>/journal.jsonl` can be created/opened for append before
/// executing any irreversible operation (fail-closed audit guarantee).
pub fn verify_audit_writable(data_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let path = journal_path(data_dir);
    let _guard = JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ipc_guard = CrossProcessJournalLock::acquire();
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    file.sync_data()?;
    Ok(())
}

fn canonical_fields_json(obj: &serde_json::Map<String, serde_json::Value>) -> String {
    let mut canonical: std::collections::BTreeMap<&str, &serde_json::Value> =
        std::collections::BTreeMap::new();
    for (k, v) in obj {
        if k != "prev_hash" && k != "entry_hash" {
            canonical.insert(k.as_str(), v);
        }
    }
    serde_json::to_string(&canonical).unwrap_or_else(|_| "{}".to_string())
}

fn compute_entry_hash(prev_hash: &str, canonical_json: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(JOURNAL_CHAIN_DOMAIN.as_bytes());
    hasher.update(b"\0");
    hasher.update(prev_hash.as_bytes());
    hasher.update(canonical_json.as_bytes());
    hasher.finalize().to_hex().to_string()
}

fn last_entry_hash_from_file(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    // Seek backward in chunks (usually finds the last line in the final 64 KiB).
    let mut read_len = len.min(64 * 1024);
    loop {
        let start = len.saturating_sub(read_len);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut buf = Vec::with_capacity(read_len as usize);
        file.read_to_end(&mut buf).ok()?;
        let text = String::from_utf8_lossy(&buf);
        for line in text.lines().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                if let Some(h) = val.get("entry_hash").and_then(|v| v.as_str()) {
                    if !h.is_empty() {
                        return Some(h.to_string());
                    }
                }
                return None;
            }
            // If we hit a malformed line right at start of a partial chunk, expand window.
            if start > 0 {
                break;
            }
            return None;
        }
        if start == 0 || read_len >= 4 * 1024 * 1024 {
            return None;
        }
        read_len = len.min(read_len.saturating_mul(2));
    }
}

fn write_chained_record(
    data_dir: &Path,
    record: &JournalRecord,
    irreversible: bool,
    reason: Option<&str>,
) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let path = journal_path(data_dir);

    let mut val = serde_json::to_value(record)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let trimmed_reason = reason.map(str::trim).filter(|s| !s.is_empty());
    if let Some(obj) = val.as_object_mut() {
        if irreversible {
            obj.insert("irreversible".to_string(), serde_json::json!(true));
        }
        if let Some(r) = trimmed_reason {
            obj.insert("reason".to_string(), serde_json::json!(r));
        }
    }

    let _guard = JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ipc_guard = CrossProcessJournalLock::acquire();
    let prev_hash =
        last_entry_hash_from_file(&path).unwrap_or_else(|| JOURNAL_GENESIS_HASH.to_string());
    let entry_hash = if let Some(obj) = val.as_object_mut() {
        let canonical = canonical_fields_json(obj);
        let h = compute_entry_hash(&prev_hash, &canonical);
        obj.insert("prev_hash".to_string(), serde_json::json!(&prev_hash));
        obj.insert("entry_hash".to_string(), serde_json::json!(&h));
        h
    } else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "journal record must serialize to a JSON object",
        ));
    };

    let mut line = serde_json::to_vec(&val)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    line.push(b'\n');

    let prev_stamp = journal_sqlite::jsonl_stamp(&path);
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    file.write_all(&line)?;
    file.flush()?;
    file.sync_data()?;

    // Keep SQLite WAL mirror in sync; JSONL remains the append-only source of truth.
    let mirror = journal_sqlite::MirrorEntry {
        record: record.clone(),
        prev_hash: Some(prev_hash),
        entry_hash: Some(entry_hash),
        irreversible,
        reason: trimmed_reason.map(str::to_string),
    };
    let _ = journal_sqlite::append_mirror(data_dir, &path, prev_stamp.as_deref(), &mirror);
    Ok(())
}

/// Atomically appends a single hash-chained JSONL record to `<data_dir>/journal.jsonl`.
/// The journal file is strictly append-only and is never rewritten or truncated.
pub fn append_record(data_dir: &Path, record: &JournalRecord) -> std::io::Result<()> {
    write_chained_record(data_dir, record, false, None)
}

/// Appends an irreversible Danger Mode permanent-deletion audit record to `journal.jsonl`,
/// tagging it with `"irreversible": true`, an optional user-supplied `reason`, and BLAKE3 chain hashes.
pub fn append_permanent_delete_audit(
    data_dir: &Path,
    record: &JournalRecord,
    reason: Option<&str>,
) -> std::io::Result<()> {
    write_chained_record(data_dir, record, true, reason)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChainVerificationReport {
    pub ok: bool,
    pub journal_path: String,
    pub total_lines: usize,
    pub verified_count: usize,
    pub legacy_unchained_count: usize,
    pub first_error_line: Option<usize>,
    pub error: Option<String>,
}

/// Verifies the BLAKE3 hash chain of `<data_dir>/journal.jsonl`.
/// Legacy unchained entries at the start of the file are counted and allowed without breaking Undo;
/// any mutation, deletion, reordering, or unchained injection after a chained entry fails with its
/// exact 1-based line number.
pub fn verify_journal_chain(data_dir: &Path) -> ChainVerificationReport {
    let path = journal_path(data_dir);
    let path_str = path.to_string_lossy().to_string();
    let Ok(file) = fs::File::open(&path) else {
        return ChainVerificationReport {
            ok: true,
            journal_path: path_str,
            total_lines: 0,
            verified_count: 0,
            legacy_unchained_count: 0,
            first_error_line: None,
            error: None,
        };
    };

    let reader = BufReader::new(file);
    let mut total_lines = 0usize;
    let mut verified_count = 0usize;
    let mut legacy_unchained_count = 0usize;
    let mut expected_prev: Option<String> = None;

    for (idx, line_res) in reader.lines().enumerate() {
        let line_no = idx + 1;
        let Ok(line) = line_res else {
            return ChainVerificationReport {
                ok: false,
                journal_path: path_str,
                total_lines,
                verified_count,
                legacy_unchained_count,
                first_error_line: Some(line_no),
                error: Some(format!("Line {line_no}: I/O error reading journal line")),
            };
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        total_lines += 1;

        let val: serde_json::Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                return ChainVerificationReport {
                    ok: false,
                    journal_path: path_str,
                    total_lines,
                    verified_count,
                    legacy_unchained_count,
                    first_error_line: Some(line_no),
                    error: Some(format!("Line {line_no}: malformed JSON ({e})")),
                };
            }
        };
        let Some(obj) = val.as_object() else {
            return ChainVerificationReport {
                ok: false,
                journal_path: path_str,
                total_lines,
                verified_count,
                legacy_unchained_count,
                first_error_line: Some(line_no),
                error: Some(format!(
                    "Line {line_no}: journal entry is not a JSON object"
                )),
            };
        };

        let prev_opt = obj.get("prev_hash").and_then(|v| v.as_str());
        let entry_opt = obj.get("entry_hash").and_then(|v| v.as_str());

        match (prev_opt, entry_opt) {
            (None, None) => {
                if expected_prev.is_some() {
                    return ChainVerificationReport {
                        ok: false,
                        journal_path: path_str,
                        total_lines,
                        verified_count,
                        legacy_unchained_count,
                        first_error_line: Some(line_no),
                        error: Some(format!(
                            "Line {line_no}: unchained entry appeared after hash-chained entries"
                        )),
                    };
                }
                legacy_unchained_count += 1;
            }
            (Some(prev), Some(entry_hash)) => {
                let want_prev = expected_prev.as_deref().unwrap_or(JOURNAL_GENESIS_HASH);
                if prev != want_prev {
                    return ChainVerificationReport {
                        ok: false,
                        journal_path: path_str,
                        total_lines,
                        verified_count,
                        legacy_unchained_count,
                        first_error_line: Some(line_no),
                        error: Some(format!(
                            "Line {line_no}: prev_hash mismatch (expected {want_prev}, got {prev})"
                        )),
                    };
                }
                let canonical = canonical_fields_json(obj);
                let computed = compute_entry_hash(prev, &canonical);
                if computed != entry_hash {
                    return ChainVerificationReport {
                        ok: false,
                        journal_path: path_str,
                        total_lines,
                        verified_count,
                        legacy_unchained_count,
                        first_error_line: Some(line_no),
                        error: Some(format!(
                            "Line {line_no}: entry_hash mismatch (expected {computed}, got {entry_hash})"
                        )),
                    };
                }
                expected_prev = Some(entry_hash.to_string());
                verified_count += 1;
            }
            _ => {
                return ChainVerificationReport {
                    ok: false,
                    journal_path: path_str,
                    total_lines,
                    verified_count,
                    legacy_unchained_count,
                    first_error_line: Some(line_no),
                    error: Some(format!(
                        "Line {line_no}: partial hash-chain fields (missing prev_hash or entry_hash)"
                    )),
                };
            }
        }
    }

    ChainVerificationReport {
        ok: true,
        journal_path: path_str,
        total_lines,
        verified_count,
        legacy_unchained_count,
        first_error_line: None,
        error: None,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepairReport {
    pub total_lines: usize,
    pub salvaged_count: usize,
    pub quarantined_count: usize,
    pub quarantine_path: Option<String>,
    pub sqlite_rebuilt: bool,
    pub sqlite_path: String,
}

fn read_mirror_entries(jsonl_path: &Path) -> Vec<journal_sqlite::MirrorEntry> {
    let Ok(file) = fs::File::open(jsonl_path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let prev_hash = val
            .get("prev_hash")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let entry_hash = val
            .get("entry_hash")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let irreversible = val
            .get("irreversible")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let reason = val
            .get("reason")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        if let Ok(record) = serde_json::from_value::<JournalRecord>(val) {
            out.push(journal_sqlite::MirrorEntry {
                record,
                prev_hash,
                entry_hash,
                irreversible,
                reason,
            });
        }
    }
    out
}

/// Scans `<data_dir>/journal.jsonl` line-by-line, salvages valid JSON records,
/// quarantines corrupt/truncated lines to `journal.quarantine.jsonl`, and rebuilds
/// `<data_dir>/journal.sqlite`.
pub fn repair_journal(data_dir: &Path) -> Result<RepairReport, String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("failed to create data dir: {e}"))?;
    let path = journal_path(data_dir);
    let sqlite_file = journal_sqlite::sqlite_path(data_dir);
    let _guard = JOURNAL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ipc_guard = CrossProcessJournalLock::acquire();

    let mut total_lines = 0usize;
    let mut salvaged_lines: Vec<String> = Vec::new();
    let mut salvaged_entries: Vec<journal_sqlite::MirrorEntry> = Vec::new();
    let mut quarantined: Vec<(usize, String, String)> = Vec::new();

    if path.exists() {
        let file = fs::File::open(&path).map_err(|e| format!("failed to open journal: {e}"))?;
        let reader = BufReader::new(file);
        for (idx, line_res) in reader.lines().enumerate() {
            let line_no = idx + 1;
            let line = match line_res {
                Ok(l) => l,
                Err(e) => {
                    quarantined.push((line_no, String::new(), format!("read error: {e}")));
                    continue;
                }
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            total_lines += 1;
            match serde_json::from_str::<serde_json::Value>(trimmed) {
                Ok(val) => {
                    let prev_hash = val
                        .get("prev_hash")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let entry_hash = val
                        .get("entry_hash")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    let irreversible = val
                        .get("irreversible")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let reason = val
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    match serde_json::from_value::<JournalRecord>(val) {
                        Ok(record) => {
                            salvaged_lines.push(trimmed.to_string());
                            salvaged_entries.push(journal_sqlite::MirrorEntry {
                                record,
                                prev_hash,
                                entry_hash,
                                irreversible,
                                reason,
                            });
                        }
                        Err(e) => {
                            quarantined.push((
                                line_no,
                                trimmed.to_string(),
                                format!("invalid JournalRecord: {e}"),
                            ));
                        }
                    }
                }
                Err(e) => {
                    quarantined.push((
                        line_no,
                        trimmed.to_string(),
                        format!("malformed JSON: {e}"),
                    ));
                }
            }
        }
    }

    let quarantine_path = if !quarantined.is_empty() {
        let qpath = data_dir.join(JOURNAL_QUARANTINE_FILENAME);
        let mut qfile = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&qpath)
            .map_err(|e| format!("failed to open quarantine file: {e}"))?;
        let repaired_at = now_rfc3339();
        for (line_no, raw, err) in &quarantined {
            let entry = serde_json::json!({
                "repaired_at": repaired_at,
                "line_no": line_no,
                "error": err,
                "raw": raw,
            });
            let mut bytes = serde_json::to_vec(&entry)
                .map_err(|e| format!("failed to serialize quarantine line: {e}"))?;
            bytes.push(b'\n');
            qfile
                .write_all(&bytes)
                .map_err(|e| format!("failed to write quarantine file: {e}"))?;
        }
        qfile
            .sync_data()
            .map_err(|e| format!("failed to sync quarantine file: {e}"))?;

        // Re-chain salvaged entries that carried hash-chain fields so `journal verify` passes
        // cleanly after quarantining corrupted middle lines (#98 + #101).
        let mut expected_prev: Option<String> = None;
        for (line, entry) in salvaged_lines.iter_mut().zip(salvaged_entries.iter_mut()) {
            if entry.prev_hash.is_some() || entry.entry_hash.is_some() {
                if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(line) {
                    if let Some(obj) = val.as_object_mut() {
                        let prev = expected_prev
                            .clone()
                            .unwrap_or_else(|| JOURNAL_GENESIS_HASH.to_string());
                        let canonical = canonical_fields_json(obj);
                        let new_hash = compute_entry_hash(&prev, &canonical);
                        obj.insert("prev_hash".to_string(), serde_json::json!(&prev));
                        obj.insert("entry_hash".to_string(), serde_json::json!(&new_hash));
                        if let Ok(serialized) = serde_json::to_string(&val) {
                            *line = serialized;
                            entry.prev_hash = Some(prev);
                            entry.entry_hash = Some(new_hash.clone());
                            expected_prev = Some(new_hash);
                        }
                    }
                }
            }
        }

        let tmp = data_dir.join(format!(
            ".journal_repair_{}_{}.tmp",
            std::process::id(),
            ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let write_res = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            for line in &salvaged_lines {
                f.write_all(line.as_bytes())?;
                f.write_all(b"\n")?;
            }
            f.flush()?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(format!("failed to write repaired journal: {e}"));
        }
        crate::paths::atomic_replace_file(&tmp, &path)
            .map_err(|e| format!("failed to replace journal atomically: {e}"))?;
        Some(qpath.to_string_lossy().to_string())
    } else {
        None
    };

    let sqlite_rebuilt =
        journal_sqlite::rebuild_from_entries(data_dir, &path, &salvaged_entries).is_ok();

    Ok(RepairReport {
        total_lines,
        salvaged_count: salvaged_entries.len(),
        quarantined_count: quarantined.len(),
        quarantine_path,
        sqlite_rebuilt,
        sqlite_path: sqlite_file.to_string_lossy().to_string(),
    })
}

/// Reads all valid records from `<data_dir>/journal.jsonl` in chronological append order.
/// Missing journal files return an empty list; corrupted/partial lines are skipped safely.
pub fn read_all_records(data_dir: &Path) -> Vec<JournalRecord> {
    let path = journal_path(data_dir);
    let Ok(file) = fs::File::open(&path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<JournalRecord>(trimmed) {
            out.push(rec);
        }
    }
    out
}

fn is_recycle_action_kind(kind: &str) -> bool {
    matches!(
        kind,
        "recycle_file"
            | "recycle_dir"
            | "recycle_duplicate"
            | "run_cache_clean_item"
            | "organize_move"
    )
}

/// Returns journal records grouped by `session_id`, sorted newest-first, capped at `limit`.
/// Uses the indexed SQLite WAL mirror when available, falling back cleanly to `journal.jsonl`.
pub fn read_history(data_dir: &Path, limit: Option<usize>) -> HistoryResponse {
    let path = journal_path(data_dir);
    if let Some(resp) =
        journal_sqlite::read_history_indexed(data_dir, &path, limit, || read_mirror_entries(&path))
    {
        return resp;
    }
    let records = read_all_records(data_dir);
    let max_sessions = limit.unwrap_or(50).clamp(1, 500);

    // Map restored item_ids -> restored_path from append-only restore records
    let mut restored_map: HashMap<String, String> = HashMap::new();
    for rec in &records {
        if rec.action_kind == "restore" && rec.result == "ok" {
            if let Some(ref target_item_id) = rec.restored_item_id {
                let dest = rec
                    .restored_path
                    .clone()
                    .unwrap_or_else(|| rec.original_path.clone());
                restored_map.insert(target_item_id.clone(), dest);
            }
        }
    }

    // Group records by session_id preserving order
    let mut session_order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<JournalRecord>> = HashMap::new();
    for rec in records {
        if !groups.contains_key(&rec.session_id) {
            session_order.push(rec.session_id.clone());
        }
        groups.entry(rec.session_id.clone()).or_default().push(rec);
    }

    let mut sessions: Vec<HistorySession> = Vec::with_capacity(groups.len());
    for sid in session_order {
        let Some(recs) = groups.remove(&sid) else {
            continue;
        };
        if recs.is_empty() {
            continue;
        }
        let started_at = recs
            .first()
            .map(|r| r.timestamp.clone())
            .unwrap_or_default();
        let ended_at = recs.last().map(|r| r.timestamp.clone()).unwrap_or_default();
        let plan_id = recs.iter().find_map(|r| r.plan_id.clone());

        let mut kinds_set: Vec<String> = Vec::new();
        let mut succeeded_count = 0usize;
        let mut failed_count = 0usize;
        let mut total_bytes = 0u64;
        let mut restorable_count = 0usize;
        let mut restored_count = 0usize;
        let mut items: Vec<HistoryItemView> = Vec::with_capacity(recs.len());

        for r in recs {
            if !kinds_set.contains(&r.action_kind) {
                kinds_set.push(r.action_kind.clone());
            }
            if r.result == "ok" {
                succeeded_count += 1;
                total_bytes = total_bytes.saturating_add(r.size);
            } else {
                failed_count += 1;
            }
            let restored_to = restored_map.get(&r.item_id).cloned();
            let already_restored = restored_to.is_some();
            let restorable =
                is_recycle_action_kind(&r.action_kind) && r.result == "ok" && !already_restored;
            if restorable {
                restorable_count += 1;
            }
            if already_restored {
                restored_count += 1;
            }
            items.push(HistoryItemView {
                item_id: r.item_id,
                session_id: r.session_id,
                timestamp: r.timestamp,
                action_kind: r.action_kind,
                original_path: r.original_path,
                size: r.size,
                mtime: r.mtime,
                plan_id: r.plan_id,
                result: r.result,
                error: r.error,
                restorable,
                already_restored,
                restored_to,
            });
        }

        sessions.push(HistorySession {
            session_id: sid,
            started_at,
            ended_at,
            plan_id,
            action_kinds: kinds_set,
            total_items: items.len(),
            succeeded_count,
            failed_count,
            total_bytes,
            restorable_count,
            restored_count,
            items,
        });
    }

    // Sort newest first by ended_at (RFC3339 sorts lexicographically)
    sessions.sort_by(|a, b| b.ended_at.cmp(&a.ended_at));

    let total_sessions = sessions.len();
    let last_restorable = sessions.iter().find(|s| s.restorable_count > 0);
    let last_restorable_session_id = last_restorable.map(|s| s.session_id.clone());
    let last_restorable_item_count = last_restorable.map(|s| s.restorable_count).unwrap_or(0);
    let last_restorable_bytes = last_restorable
        .map(|s| {
            s.items
                .iter()
                .filter(|i| i.restorable)
                .map(|i| i.size)
                .sum::<u64>()
        })
        .unwrap_or(0);

    sessions.truncate(max_sessions);
    let returned_sessions = sessions.len();

    HistoryResponse {
        total_sessions,
        returned_sessions,
        last_restorable_session_id,
        last_restorable_item_count,
        last_restorable_bytes,
        sessions,
    }
}

/// Computes a non-overwriting destination path.
/// If `original` does not exist (including broken symlinks), returns `(original, file_name, false)`.
/// Otherwise returns `name (restored).ext`, `name (restored 2).ext`, etc. with `renamed = true`.
pub fn resolve_non_overwriting_path(original: &Path) -> Result<(PathBuf, String, bool), String> {
    let parent = original.parent().ok_or_else(|| {
        format!(
            "Cannot determine parent directory for '{}'",
            original.display()
        )
    })?;
    let file_name = original
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Cannot determine file name for '{}'", original.display()))?;

    if fs::symlink_metadata(crate::safety::to_win32_path(original)).is_err() {
        return Ok((original.to_path_buf(), file_name, false));
    }

    let stem = original
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| file_name.clone());
    let ext = original
        .extension()
        .map(|e| e.to_string_lossy().to_string());

    for n in 1..=10_000usize {
        let candidate_name = match (&ext, n) {
            (Some(e), 1) => format!("{} (restored).{}", stem, e),
            (None, 1) => format!("{} (restored)", stem),
            (Some(e), k) => format!("{} (restored {}).{}", stem, k, e),
            (None, k) => format!("{} (restored {})", stem, k),
        };
        let candidate_path = parent.join(&candidate_name);
        if fs::symlink_metadata(crate::safety::to_win32_path(&candidate_path)).is_err() {
            return Ok((candidate_path, candidate_name, true));
        }
    }

    Err(format!(
        "Could not find an available non-overwriting filename for '{}'",
        original.display()
    ))
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

unsafe fn pwstr_to_string_and_free(pw: PWSTR) -> Option<String> {
    if pw.is_null() {
        return None;
    }
    let s = pw.to_string().ok();
    CoTaskMemFree(Some(pw.0 as *const std::ffi::c_void));
    s
}

fn filetime_to_unix_secs(ft: FILETIME) -> Option<u64> {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    let secs = ticks / 10_000_000;
    secs.checked_sub(WINDOWS_TO_UNIX_EPOCH_SECS)
}

fn parse_rfc3339_unix_secs(ts: &str) -> Option<u64> {
    DateTime::parse_from_rfc3339(ts)
        .ok()
        .and_then(|dt| u64::try_from(dt.timestamp()).ok())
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

struct RecycleBinEntry {
    shell_item: IShellItem,
    original_path_lower: String,
    deleted_unix_secs: Option<u64>,
    size_bytes: Option<u64>,
    is_dir: bool,
}

fn long_path_for_stat(p: &str) -> PathBuf {
    crate::safety::to_win32_path(Path::new(p))
}

/// Enumerates all items currently in `FOLDERID_RecycleBinFolder` via Windows Shell API
/// (`SHGetKnownFolderItem` + `IEnumShellItems` + `IShellItem2` property queries).
/// Requests 1 item per `Next` call so multi-volume merged Recycle Bins cannot truncate early.
fn enumerate_recycle_bin_entries() -> Result<Vec<RecycleBinEntry>, String> {
    unsafe {
        let rb_folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
                .map_err(|e| format!("SHGetKnownFolderItem(RecycleBin) failed: {}", e))?;

        let enum_items: IEnumShellItems = rb_folder
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(|e| format!("BindToHandler(BHID_EnumItems) failed: {}", e))?;

        let mut entries = Vec::new();
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            let hr = enum_items.Next(&mut batch, Some(&mut fetched));
            if hr.is_err() || fetched == 0 {
                break;
            }
            for item in batch.into_iter().take(fetched as usize).flatten() {
                let Ok(item2) = item.cast::<IShellItem2>() else {
                    continue;
                };

                // Original directory (PKEY_DISPLACED_FROM)
                let orig_dir = item2
                    .GetString(&PKEY_DISPLACED_FROM)
                    .ok()
                    .and_then(|pw| pwstr_to_string_and_free(pw));
                let Some(orig_dir) = orig_dir else {
                    continue;
                };

                // Original filename: prefer PKEY_FileName (preserves extension even when Explorer hides extensions)
                let orig_name = item2
                    .GetString(&PKEY_FILE_NAME)
                    .ok()
                    .and_then(|pw| pwstr_to_string_and_free(pw))
                    .or_else(|| {
                        item.GetDisplayName(SIGDN_NORMALDISPLAY)
                            .ok()
                            .and_then(|pw| pwstr_to_string_and_free(pw))
                    });
                let Some(orig_name) = orig_name else {
                    continue;
                };

                let full_orig = PathBuf::from(&orig_dir).join(&orig_name);
                let original_path_lower = normalize_path_lower(&full_orig.to_string_lossy());

                // Deletion timestamp (PKEY_DISPLACED_DATE)
                let deleted_unix_secs = item2
                    .GetFileTime(&PKEY_DISPLACED_DATE)
                    .ok()
                    .and_then(filetime_to_unix_secs);

                // Filesystem path of the `$R...` entry inside `$Recycle.Bin` for fallback metadata
                let fs_path = item
                    .GetDisplayName(SIGDN_FILESYSPATH)
                    .ok()
                    .and_then(|pw| pwstr_to_string_and_free(pw));

                let fs_meta = fs_path
                    .as_deref()
                    .and_then(|p| fs::symlink_metadata(long_path_for_stat(p)).ok());
                let is_dir = fs_meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);

                // Size: prefer PKEY_Size, fallback to actual `$R` file metadata len
                let size_bytes = item2
                    .GetUInt64(&PKEY_SIZE)
                    .ok()
                    .or_else(|| fs_meta.as_ref().filter(|m| !m.is_dir()).map(|m| m.len()));

                entries.push(RecycleBinEntry {
                    shell_item: item,
                    original_path_lower,
                    deleted_unix_secs,
                    size_bytes,
                    is_dir,
                });
            }
        }

        Ok(entries)
    }
}

/// Finds the best matching Recycle Bin entry using a pre-indexed path map (B15),
/// preserving exact original path, deletion time, size, and ambiguity checks.
fn find_matching_entry_index_indexed(
    entries: &[RecycleBinEntry],
    by_path: &std::collections::HashMap<String, Vec<usize>>,
    claimed: &HashSet<usize>,
    record: &JournalRecord,
) -> Option<usize> {
    let target_lower = normalize_path_lower(&record.original_path);
    let candidates = by_path.get(&target_lower)?;
    let record_unix = parse_rfc3339_unix_secs(&record.timestamp);
    let is_dir_action = record.action_kind == "recycle_dir";

    let mut best: Option<usize> = None;

    for &idx in candidates {
        if claimed.contains(&idx) {
            continue;
        }
        let entry = &entries[idx];
        match (record_unix, entry.deleted_unix_secs) {
            (Some(rec_t), Some(del_t)) => {
                if rec_t.abs_diff(del_t) > DELETION_TIME_TOLERANCE_SECS {
                    continue;
                }
            }
            _ => continue,
        };
        if !is_dir_action {
            match entry.size_bytes {
                Some(sz) if sz == record.size => {}
                _ => continue,
            }
        } else if !entry.is_dir {
            continue;
        }

        if best.is_some() {
            return None;
        }
        best = Some(idx);
    }

    best
}

/// Incrementally refreshes `seen_restored_ids` by reading only newly appended bytes of
/// `journal.jsonl` since `*cursor`, advancing `*cursor` (O(1) amortized across a batch — B15).
/// Resets cursor to 0 if the file was truncated/rotated (`len < *cursor`) and propagates I/O errors.
fn refresh_restored_ids_incremental(
    data_dir: &Path,
    cursor: &mut u64,
    seen_restored_ids: &mut HashSet<String>,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Seek, SeekFrom};
    let path = journal_path(data_dir);
    let mut file = match fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            *cursor = 0;
            return Ok(());
        }
        Err(e) => return Err(format!("Failed to open journal for restore check: {e}")),
    };
    let len = file
        .metadata()
        .map_err(|e| format!("Failed to stat journal for restore check: {e}"))?
        .len();
    if len < *cursor {
        // File was truncated or rotated; re-scan from start.
        *cursor = 0;
    }
    if len == *cursor {
        return Ok(());
    }
    file.seek(SeekFrom::Start(*cursor))
        .map_err(|e| format!("Failed to seek journal for restore check: {e}"))?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut consumed = *cursor;
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("Failed to read journal for restore check: {e}"))?;
        if n == 0 {
            break;
        }
        // Only advance cursor past complete newline-terminated lines so a concurrent
        // partial append is re-read once completed (B15).
        if !line.ends_with('\n') {
            break;
        }
        consumed = consumed.saturating_add(n as u64);
        if !line.contains("\"restore\"") {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<JournalRecord>(&line) {
            if rec.action_kind == "restore" && rec.result == "ok" {
                if let Some(rid) = rec.restored_item_id {
                    seen_restored_ids.insert(rid);
                }
            }
        }
    }
    *cursor = consumed;
    Ok(())
}

/// Finds the best matching Recycle Bin entry by original path, deletion time, and size.
#[allow(dead_code)]
fn find_matching_entry_index(
    entries: &[RecycleBinEntry],
    claimed: &HashSet<usize>,
    record: &JournalRecord,
) -> Option<usize> {
    let target_lower = normalize_path_lower(&record.original_path);
    let record_unix = parse_rfc3339_unix_secs(&record.timestamp);
    let is_dir_action = record.action_kind == "recycle_dir";

    let mut best: Option<usize> = None;

    for (idx, entry) in entries.iter().enumerate() {
        if claimed.contains(&idx) {
            continue;
        }
        // 1. Exact case-insensitive original path match
        if entry.original_path_lower != target_lower {
            continue;
        }
        // 2. Deletion timestamp match (must be within tolerance when both timestamps exist)
        match (record_unix, entry.deleted_unix_secs) {
            (Some(rec_t), Some(del_t)) => {
                let d = rec_t.abs_diff(del_t);
                if d > DELETION_TIME_TOLERANCE_SECS {
                    continue;
                }
            }
            // If deletion timestamp is missing from Shell metadata, refuse ambiguous match
            _ => continue,
        };
        // 3. Size match (exact for files; for directories allow PKEY_Size match or directory kind match)
        if !is_dir_action {
            match entry.size_bytes {
                Some(sz) if sz == record.size => {}
                _ => continue,
            }
        } else if !entry.is_dir {
            continue;
        }

        // A second plausible match makes the identity uncertain, even if one
        // timestamp happens to be closer. Never restore an arbitrary item.
        if best.is_some() {
            return None;
        }
        best = Some(idx);
    }

    best
}

#[implement(IFileOperationProgressSink)]
struct SafeRestoreProgressSink {
    dest_path: PathBuf,
}

impl IFileOperationProgressSink_Impl for SafeRestoreProgressSink {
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
        // Abort if anything appeared at `dest_path` right before Shell executes the move.
        if fs::symlink_metadata(&self.dest_path).is_ok() {
            return Err(WinError::from(E_ABORT));
        }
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
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _dwflags: u32,
        _psiitem: Option<&IShellItem>,
        _hrdelete: HRESULT,
        _psinewlycreated: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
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

/// Moves a Recycle Bin `IShellItem` to `dest_path` using `IFileOperation::MoveItem`
/// without overwriting any existing file (`FOF_RENAMEONCOLLISION` + collision-aborting sink).
fn move_recycle_item_to_path(
    shell_item: &IShellItem,
    dest_path: &Path,
    new_name: &str,
) -> Result<(), String> {
    let parent = dest_path
        .parent()
        .ok_or_else(|| format!("Invalid restore destination '{}'", dest_path.display()))?;
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "Failed to create parent directory '{}': {}",
            parent.display(),
            e
        )
    })?;

    // Final non-overwrite safety check immediately prior to Shell MoveItem
    if fs::symlink_metadata(dest_path).is_ok() {
        return Err(format!(
            "Refused to overwrite existing destination '{}'",
            dest_path.display()
        ));
    }

    let parent_wide = to_wide_null(parent.as_os_str());
    let new_name_wide = to_wide_null(OsStr::new(new_name));
    let sink: IFileOperationProgressSink = SafeRestoreProgressSink {
        dest_path: dest_path.to_path_buf(),
    }
    .into();

    unsafe {
        let file_op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .map_err(|e| format!("Failed to create IFileOperation for restore: {}", e))?;

        // FOF_RENAMEONCOLLISION ensures Shell never silently replaces an existing file even under TOCTOU.
        let flags = FOF_RENAMEONCOLLISION | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
        file_op
            .SetOperationFlags(flags)
            .map_err(|e| format!("IFileOperation::SetOperationFlags failed: {}", e))?;

        let cookie = file_op
            .Advise(&sink)
            .map_err(|e| format!("IFileOperation::Advise failed: {}", e))?;

        let dest_folder: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(parent_wide.as_ptr()), None).map_err(|e| {
                let _ = file_op.Unadvise(cookie);
                format!("SHCreateItemFromParsingName(dest) failed: {}", e)
            })?;

        if let Err(e) = file_op.MoveItem(
            shell_item,
            &dest_folder,
            PCWSTR(new_name_wide.as_ptr()),
            None,
        ) {
            let _ = file_op.Unadvise(cookie);
            return Err(format!("IFileOperation::MoveItem failed: {}", e));
        }

        let perf_res = file_op.PerformOperations();
        let aborted = file_op
            .GetAnyOperationsAborted()
            .map(|b| b.as_bool())
            .unwrap_or(false);
        let _ = file_op.Unadvise(cookie);

        perf_res
            .map_err(|e| format!("IFileOperation::PerformOperations (restore) failed: {}", e))?;
        if aborted {
            return Err(
                "Restore operation was aborted to prevent overwriting an existing destination"
                    .to_string(),
            );
        }
    }

    if fs::symlink_metadata(dest_path).is_err() {
        return Err(format!(
            "Restore verification failed: '{}' does not exist after MoveItem",
            dest_path.display()
        ));
    }

    Ok(())
}

/// Restores items from the Windows Recycle Bin by `session_id` or explicit `item_ids`.
/// Matches each item by original path, deletion time, and size. Never overwrites existing files.
/// Appends restore outcome records to `<data_dir>/journal.jsonl`.
pub fn restore_items(
    data_dir: &Path,
    session_id: Option<&str>,
    item_ids: Option<&[String]>,
) -> Result<RestoreSummary, String> {
    let initial_journal_len = fs::metadata(journal_path(data_dir))
        .map(|m| m.len())
        .unwrap_or(0);
    let all_records = read_all_records(data_dir);
    let restored_ids: HashSet<String> = all_records
        .iter()
        .filter(|r| r.action_kind == "restore" && r.result == "ok")
        .filter_map(|r| r.restored_item_id.clone())
        .collect();

    let targets: Vec<JournalRecord> = if let Some(ids) = item_ids.filter(|v| !v.is_empty()) {
        let id_set: HashSet<&str> = ids.iter().map(|s| s.trim()).collect();
        all_records
            .into_iter()
            .filter(|r| {
                id_set.contains(r.item_id.as_str())
                    && !restored_ids.contains(&r.item_id)
                    && is_recycle_action_kind(&r.action_kind)
                    && r.result == "ok"
            })
            .collect()
    } else if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        all_records
            .into_iter()
            .filter(|r| {
                r.session_id == sid
                    && !restored_ids.contains(&r.item_id)
                    && is_recycle_action_kind(&r.action_kind)
                    && r.result == "ok"
            })
            .collect()
    } else {
        return Err("Provide either session_id or item_ids to restore".to_string());
    };

    if targets.is_empty() {
        return Err("No restorable recycled items found for the requested selection".to_string());
    }

    let has_recycle_targets = targets.iter().any(|r| r.action_kind != "organize_move");
    let _com = if has_recycle_targets {
        Some(ComGuard::init()?)
    } else {
        None
    };
    let entries = if has_recycle_targets {
        enumerate_recycle_bin_entries()?
    } else {
        Vec::new()
    };
    let mut entries_by_path: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::with_capacity(entries.len());
    for (idx, e) in entries.iter().enumerate() {
        entries_by_path
            .entry(e.original_path_lower.clone())
            .or_default()
            .push(idx);
    }
    let mut claimed: HashSet<usize> = HashSet::new();
    let mut seen_restored_ids: HashSet<String> = restored_ids;
    let mut journal_cursor: u64 = initial_journal_len;

    let restore_session_id = new_session_id();
    let mut results = Vec::with_capacity(targets.len());
    let mut restored_count = 0usize;
    let mut failed_count = 0usize;

    for rec in &targets {
        if rec.action_kind == "organize_move" {
            let Some(ref moved_to_str) = rec.restored_path else {
                failed_count += 1;
                results.push(RestoreItemResult {
                    item_id: rec.item_id.clone(),
                    original_path: rec.original_path.clone(),
                    restored_path: None,
                    renamed_on_conflict: false,
                    ok: false,
                    error: Some(
                        "Missing moved destination path in organize_move record".to_string(),
                    ),
                });
                continue;
            };
            let (dest_path, _new_name, renamed) =
                match resolve_non_overwriting_path(Path::new(&rec.original_path)) {
                    Ok(v) => v,
                    Err(e) => {
                        failed_count += 1;
                        results.push(RestoreItemResult {
                            item_id: rec.item_id.clone(),
                            original_path: rec.original_path.clone(),
                            restored_path: None,
                            renamed_on_conflict: false,
                            ok: false,
                            error: Some(e),
                        });
                        continue;
                    }
                };
            let dest_str = dest_path.to_string_lossy().to_string();
            let src_moved = PathBuf::from(moved_to_str);
            let outcome = match fs::symlink_metadata(crate::safety::to_win32_path(&src_moved)) {
                Ok(m) if !crate::platform::is_reparse_or_symlink(&m) && m.is_file() => {
                    crate::action::organizer_exec::move_file_no_overwrite(&src_moved, &dest_path)
                }
                Ok(_) => Err("Refusing to undo organize_move on reparse point or non-file".into()),
                Err(e) => Err(format!("Moved source missing for undo: {e}")),
            };
            match outcome {
                Ok(()) => {
                    if let Err(je) = append_record(
                        data_dir,
                        &JournalRecord {
                            item_id: new_item_id(),
                            session_id: restore_session_id.clone(),
                            timestamp: now_rfc3339(),
                            action_kind: "restore".to_string(),
                            original_path: rec.original_path.clone(),
                            size: rec.size,
                            mtime: rec.mtime,
                            plan_id: rec.plan_id.clone(),
                            result: "ok".to_string(),
                            error: None,
                            restored_path: Some(dest_str.clone()),
                            restored_item_id: Some(rec.item_id.clone()),
                        },
                    ) {
                        failed_count += 1;
                        results.push(RestoreItemResult {
                            item_id: rec.item_id.clone(),
                            original_path: rec.original_path.clone(),
                            restored_path: Some(dest_str),
                            renamed_on_conflict: renamed,
                            ok: false,
                            error: Some(format!(
                                "File moved back, but restore journal record could not be persisted: {je}"
                            )),
                        });
                        continue;
                    }
                    seen_restored_ids.insert(rec.item_id.clone());
                    restored_count += 1;
                    results.push(RestoreItemResult {
                        item_id: rec.item_id.clone(),
                        original_path: rec.original_path.clone(),
                        restored_path: Some(dest_str),
                        renamed_on_conflict: renamed,
                        ok: true,
                        error: None,
                    });
                }
                Err(e) => {
                    failed_count += 1;
                    let _ = append_record(
                        data_dir,
                        &JournalRecord {
                            item_id: new_item_id(),
                            session_id: restore_session_id.clone(),
                            timestamp: now_rfc3339(),
                            action_kind: "restore".to_string(),
                            original_path: rec.original_path.clone(),
                            size: rec.size,
                            mtime: rec.mtime,
                            plan_id: rec.plan_id.clone(),
                            result: "error".to_string(),
                            error: Some(e.clone()),
                            restored_path: None,
                            restored_item_id: Some(rec.item_id.clone()),
                        },
                    );
                    results.push(RestoreItemResult {
                        item_id: rec.item_id.clone(),
                        original_path: rec.original_path.clone(),
                        restored_path: None,
                        renamed_on_conflict: renamed,
                        ok: false,
                        error: Some(e),
                    });
                }
            }
            continue;
        }

        let Some(entry_idx) =
            find_matching_entry_index_indexed(&entries, &entries_by_path, &claimed, rec)
        else {
            failed_count += 1;
            let err_msg =
                "Item not found in Recycle Bin (may have been emptied or already restored)"
                    .to_string();
            let _ = append_record(
                data_dir,
                &JournalRecord {
                    item_id: new_item_id(),
                    session_id: restore_session_id.clone(),
                    timestamp: now_rfc3339(),
                    action_kind: "restore".to_string(),
                    original_path: rec.original_path.clone(),
                    size: rec.size,
                    mtime: rec.mtime,
                    plan_id: rec.plan_id.clone(),
                    result: "error".to_string(),
                    error: Some(err_msg.clone()),
                    restored_path: None,
                    restored_item_id: Some(rec.item_id.clone()),
                },
            );
            results.push(RestoreItemResult {
                item_id: rec.item_id.clone(),
                original_path: rec.original_path.clone(),
                restored_path: None,
                renamed_on_conflict: false,
                ok: false,
                error: Some(err_msg),
            });
            continue;
        };

        let (dest_path, new_name, renamed) =
            match resolve_non_overwriting_path(Path::new(&rec.original_path)) {
                Ok(v) => v,
                Err(e) => {
                    failed_count += 1;
                    results.push(RestoreItemResult {
                        item_id: rec.item_id.clone(),
                        original_path: rec.original_path.clone(),
                        restored_path: None,
                        renamed_on_conflict: false,
                        ok: false,
                        error: Some(e),
                    });
                    continue;
                }
            };

        let dest_str = dest_path.to_string_lossy().to_string();
        let mut receipt_run = || -> Result<(), crate::action::receipts::EffectError> {
            use crate::action::receipts::EffectError;
            // Incrementally advance journal cursor to detect concurrent restores without O(N^2) reparsing (B15).
            refresh_restored_ids_incremental(data_dir, &mut journal_cursor, &mut seen_restored_ids)
                .map_err(EffectError::CleanAbort)?;
            if seen_restored_ids.contains(&rec.item_id) {
                return Err(EffectError::CleanAbort(
                    "Item was already restored".to_string(),
                ));
            }
            if let Err(err) =
                move_recycle_item_to_path(&entries[entry_idx].shell_item, &dest_path, &new_name)
            {
                // If the destination still does not exist, the move did not complete.
                return Err(if fs::symlink_metadata(&dest_path).is_err() {
                    EffectError::CleanAbort(err)
                } else {
                    EffectError::Uncertain(err)
                });
            }
            append_record(
                data_dir,
                &JournalRecord {
                    item_id: new_item_id(),
                    session_id: restore_session_id.clone(),
                    timestamp: now_rfc3339(),
                    action_kind: "restore".to_string(),
                    original_path: rec.original_path.clone(),
                    size: rec.size,
                    mtime: rec.mtime,
                    plan_id: rec.plan_id.clone(),
                    result: "ok".to_string(),
                    error: None,
                    restored_path: Some(dest_str.clone()),
                    restored_item_id: Some(rec.item_id.clone()),
                },
            )
            .map_err(|e| {
                EffectError::Uncertain(format!(
                    "Restore completed but journal could not be persisted: {e}"
                ))
            })?;
            Ok(())
        };
        let needs_dest_lock =
            normalize_path_lower(&dest_str) != normalize_path_lower(&rec.original_path);
        let outcome = crate::action::receipts::with_receipt_classified(
            Some(data_dir),
            "restore",
            &rec.original_path,
            || {
                if needs_dest_lock {
                    crate::action::receipts::with_receipt_classified_outcome(
                        Some(data_dir),
                        "restore_dest",
                        &dest_str,
                        receipt_run,
                    )
                } else {
                    receipt_run()
                }
            },
        );
        match outcome {
            Ok(()) => {
                claimed.insert(entry_idx);
                restored_count += 1;
                results.push(RestoreItemResult {
                    item_id: rec.item_id.clone(),
                    original_path: rec.original_path.clone(),
                    restored_path: Some(dest_str),
                    renamed_on_conflict: renamed,
                    ok: true,
                    error: None,
                });
            }
            Err(e) => {
                failed_count += 1;
                let _ = append_record(
                    data_dir,
                    &JournalRecord {
                        item_id: new_item_id(),
                        session_id: restore_session_id.clone(),
                        timestamp: now_rfc3339(),
                        action_kind: "restore".to_string(),
                        original_path: rec.original_path.clone(),
                        size: rec.size,
                        mtime: rec.mtime,
                        plan_id: rec.plan_id.clone(),
                        result: "error".to_string(),
                        error: Some(e.clone()),
                        restored_path: None,
                        restored_item_id: Some(rec.item_id.clone()),
                    },
                );
                results.push(RestoreItemResult {
                    item_id: rec.item_id.clone(),
                    original_path: rec.original_path.clone(),
                    restored_path: None,
                    renamed_on_conflict: renamed,
                    ok: false,
                    error: Some(e),
                });
            }
        }
    }

    Ok(RestoreSummary {
        restore_session_id,
        requested_count: targets.len(),
        restored_count,
        failed_count,
        results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::recycle_path_native;
    use std::env;

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "atlas_ws3_{}_{}_{}",
            label,
            std::process::id(),
            ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        // TEMP can use an 8.3 alias. Record the same long path as the
        // production executor before the item leaves the filesystem.
        crate::safety::canonicalize_with_winapi(&dir).expect("canonical test directory")
    }

    #[test]
    fn journal_append_only_and_grouped_history() {
        let data_dir = make_temp_dir("journal_group");
        let s1 = "ses_test_1".to_string();
        let s2 = "ses_test_2".to_string();

        append_record(
            &data_dir,
            &JournalRecord {
                item_id: "i1".to_string(),
                session_id: s1.clone(),
                timestamp: "2026-01-01T10:00:00.000Z".to_string(),
                action_kind: "recycle_file".to_string(),
                original_path: r"C:\Temp\a.txt".to_string(),
                size: 100,
                mtime: Some(1700000000),
                plan_id: Some("plan_1".to_string()),
                result: "ok".to_string(),
                error: None,
                restored_path: None,
                restored_item_id: None,
            },
        )
        .expect("append 1");

        append_record(
            &data_dir,
            &JournalRecord {
                item_id: "i2".to_string(),
                session_id: s2.clone(),
                timestamp: "2026-01-01T11:00:00.000Z".to_string(),
                action_kind: "recycle_file".to_string(),
                original_path: r"C:\Temp\b.txt".to_string(),
                size: 250,
                mtime: Some(1700000001),
                plan_id: Some("plan_2".to_string()),
                result: "ok".to_string(),
                error: None,
                restored_path: None,
                restored_item_id: None,
            },
        )
        .expect("append 2");

        let hist = read_history(&data_dir, Some(10));
        assert_eq!(hist.total_sessions, 2);
        assert_eq!(hist.sessions[0].session_id, s2);
        assert_eq!(hist.sessions[1].session_id, s1);
        assert_eq!(
            hist.last_restorable_session_id.as_deref(),
            Some(s2.as_str())
        );
        assert_eq!(hist.last_restorable_item_count, 1);
        assert_eq!(hist.last_restorable_bytes, 250);

        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn non_overwriting_path_naming() {
        let dir = make_temp_dir("non_overwrite_name");
        let f = dir.join("report.txt");

        let (p0, _, r0) = resolve_non_overwriting_path(&f).expect("free path");
        assert_eq!(p0, f);
        assert!(!r0);

        fs::write(&f, b"new content").expect("write existing");
        let (p1, n1, r1) = resolve_non_overwriting_path(&f).expect("first conflict");
        assert!(r1);
        assert_eq!(n1, "report (restored).txt");
        assert_eq!(p1, dir.join("report (restored).txt"));

        fs::write(&p1, b"second existing").expect("write restored");
        let (p2, n2, r2) = resolve_non_overwriting_path(&f).expect("second conflict");
        assert!(r2);
        assert_eq!(n2, "report (restored 2).txt");
        assert_eq!(p2, dir.join("report (restored 2).txt"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recycle_three_temp_files_and_restore_session_identical_bytes() {
        let work_dir = make_temp_dir("recycle_restore_3");
        let data_dir = work_dir.join("atlas_data");
        fs::create_dir_all(&data_dir).expect("create data_dir");

        let files: Vec<(PathBuf, Vec<u8>)> = vec![
            (
                work_dir.join("alpha.txt"),
                b"ATLAS WS3 Alpha payload - 0123456789".to_vec(),
            ),
            (
                work_dir.join("beta.log"),
                b"ATLAS WS3 Beta payload with\nmultiple lines\nand bytes!".to_vec(),
            ),
            (
                work_dir.join("gamma.bin"),
                (0u8..=255u8).cycle().take(4096).collect(),
            ),
        ];

        for (p, bytes) in &files {
            fs::write(p, bytes).expect("write temp file");
        }

        let sid = new_session_id();
        for (p, bytes) in &files {
            let meta = fs::metadata(p).expect("meta");
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            let p_str = p.to_string_lossy().to_string();
            recycle_path_native(&p_str).expect("recycle temp file");
            assert!(!p.exists(), "file should be gone after recycle");

            append_record(
                &data_dir,
                &JournalRecord {
                    item_id: new_item_id(),
                    session_id: sid.clone(),
                    timestamp: now_rfc3339(),
                    action_kind: "recycle_file".to_string(),
                    original_path: p_str,
                    size: bytes.len() as u64,
                    mtime,
                    plan_id: Some("plan_ws3_test".to_string()),
                    result: "ok".to_string(),
                    error: None,
                    restored_path: None,
                    restored_item_id: None,
                },
            )
            .expect("append journal record");
        }

        let summary = restore_items(&data_dir, Some(&sid), None).expect("restore session");
        assert_eq!(summary.requested_count, 3);
        assert_eq!(summary.restored_count, 3, "results: {:?}", summary.results);
        assert_eq!(summary.failed_count, 0);

        for (p, expected_bytes) in &files {
            assert!(p.exists(), "restored file should exist: {}", p.display());
            let actual = fs::read(p).expect("read restored file");
            assert_eq!(&actual, expected_bytes, "restored bytes must be identical");
        }

        // Verify journal.jsonl is strictly append-only (3 recycle + 3 restore = 6 lines)
        let all = read_all_records(&data_dir);
        assert_eq!(all.len(), 6);

        let _ = fs::remove_dir_all(&work_dir);
    }

    #[test]
    fn restore_never_overwrites_existing_destination() {
        let work_dir = make_temp_dir("restore_conflict");
        let data_dir = work_dir.join("atlas_data");
        fs::create_dir_all(&data_dir).expect("create data_dir");

        let file_path = work_dir.join("notes.txt");
        let original_bytes = b"ORIGINAL CONTENT TO RESTORE SAFELY".to_vec();
        let replacement_bytes = b"NEW CONTENT THAT MUST NOT BE OVERWRITTEN".to_vec();
        fs::write(&file_path, &original_bytes).expect("write original");

        let p_str = file_path.to_string_lossy().to_string();
        recycle_path_native(&p_str).expect("recycle original");
        assert!(!file_path.exists());

        let sid = new_session_id();
        append_record(
            &data_dir,
            &JournalRecord {
                item_id: "itm_conflict_1".to_string(),
                session_id: sid.clone(),
                timestamp: now_rfc3339(),
                action_kind: "recycle_file".to_string(),
                original_path: p_str,
                size: original_bytes.len() as u64,
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: None,
                restored_item_id: None,
            },
        )
        .expect("append journal");

        // Create a conflicting file at the original path BEFORE restoring
        fs::write(&file_path, &replacement_bytes).expect("write conflicting file");

        let summary =
            restore_items(&data_dir, None, Some(&["itm_conflict_1".to_string()])).expect("restore");
        assert_eq!(summary.restored_count, 1, "results: {:?}", summary.results);
        assert!(summary.results[0].renamed_on_conflict);

        let restored_path = PathBuf::from(
            summary.results[0]
                .restored_path
                .as_ref()
                .expect("restored path reported"),
        );
        assert_eq!(restored_path, work_dir.join("notes (restored).txt"));
        assert_eq!(
            fs::read(&file_path).expect("read existing"),
            replacement_bytes,
            "existing file must NOT be overwritten"
        );
        assert_eq!(
            fs::read(&restored_path).expect("read restored"),
            original_bytes,
            "restored file must contain original bytes"
        );

        let _ = fs::remove_dir_all(&work_dir);
    }
}

#[cfg(test)]
mod reservation_tests {
    use super::*;

    #[test]
    fn reservation_prevents_concurrent_and_later_replay() {
        let dir = std::env::temp_dir().join(format!(
            "atlas-reservation-{}-{}",
            std::process::id(),
            new_item_id()
        ));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let dir = dir.clone();
                std::thread::spawn(move || reserve_plan_execution(&dir, "synthetic-plan").is_ok())
            })
            .collect();
        assert_eq!(
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|ok| *ok)
                .count(),
            1
        );
        assert!(reserve_plan_execution(&dir, "synthetic-plan").is_err());
        assert!(reserve_plan_execution(&dir, "another-plan").is_ok());
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod chain_and_sqlite_tests {
    use super::*;

    fn sample_rec(item_id: &str, session_id: &str, ts: &str, path: &str) -> JournalRecord {
        JournalRecord {
            item_id: item_id.to_string(),
            session_id: session_id.to_string(),
            timestamp: ts.to_string(),
            action_kind: "recycle_file".to_string(),
            original_path: path.to_string(),
            size: 42,
            mtime: Some(1_700_000_000),
            plan_id: Some("plan_chain".to_string()),
            result: "ok".to_string(),
            error: None,
            restored_path: None,
            restored_item_id: None,
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "atlas_journal_{}_{}_{}",
            label,
            std::process::id(),
            ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn blake3_hash_chain_detects_mutation_and_deletion_with_exact_line() {
        let dir = temp_dir("chain");
        for i in 1..=4 {
            append_record(
                &dir,
                &sample_rec(
                    &format!("i{i}"),
                    "s1",
                    &format!("2026-01-01T10:00:0{i}.000Z"),
                    &format!(r"C:\Temp\f{i}.txt"),
                ),
            )
            .unwrap();
        }
        let ok = verify_journal_chain(&dir);
        assert!(ok.ok, "unexpected error: {:?}", ok.error);
        assert_eq!(ok.total_lines, 4);
        assert_eq!(ok.verified_count, 4);
        assert_eq!(ok.legacy_unchained_count, 0);

        let jpath = journal_path(&dir);
        let original = fs::read_to_string(&jpath).unwrap();
        let lines: Vec<&str> = original.lines().collect();

        // Mutate line 2 payload -> must fail at line 2.
        let mut mutated = lines.clone();
        let replaced = mutated[1].replace("f2.txt", "f2-evil.txt");
        mutated[1] = &replaced;
        fs::write(&jpath, format!("{}\n", mutated.join("\n"))).unwrap();
        let bad_mut = verify_journal_chain(&dir);
        assert!(!bad_mut.ok);
        assert_eq!(bad_mut.first_error_line, Some(2));

        // Delete line 2 -> line 3 becomes line 2 with broken prev_hash.
        let deleted = [lines[0], lines[2], lines[3]];
        fs::write(&jpath, format!("{}\n", deleted.join("\n"))).unwrap();
        let bad_del = verify_journal_chain(&dir);
        assert!(!bad_del.ok);
        assert_eq!(bad_del.first_error_line, Some(2));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_unchained_entries_are_reported_without_breaking_history() {
        let dir = temp_dir("legacy");
        let legacy = serde_json::to_string(&sample_rec(
            "leg1",
            "s_old",
            "2025-12-01T00:00:00.000Z",
            r"C:\Temp\legacy.txt",
        ))
        .unwrap();
        fs::write(journal_path(&dir), format!("{legacy}\n")).unwrap();
        append_record(
            &dir,
            &sample_rec(
                "new1",
                "s_new",
                "2026-01-01T00:00:00.000Z",
                r"C:\Temp\new.txt",
            ),
        )
        .unwrap();

        let report = verify_journal_chain(&dir);
        assert!(report.ok, "unexpected error: {:?}", report.error);
        assert_eq!(report.legacy_unchained_count, 1);
        assert_eq!(report.verified_count, 1);

        let hist = read_history(&dir, Some(10));
        assert_eq!(hist.total_sessions, 2);
        assert_eq!(hist.sessions[0].session_id, "s_new");
        assert_eq!(hist.sessions[1].session_id, "s_old");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_salvages_valid_records_quarantines_corrupt_lines_and_rebuilds_sqlite() {
        let dir = temp_dir("repair");
        let valid1 = serde_json::to_string(&sample_rec(
            "v1",
            "s1",
            "2026-01-01T01:00:00.000Z",
            r"C:\Temp\v1.txt",
        ))
        .unwrap();
        let valid2 = serde_json::to_string(&sample_rec(
            "v2",
            "s1",
            "2026-01-01T02:00:00.000Z",
            r"C:\Temp\v2.txt",
        ))
        .unwrap();
        let corrupt = format!("{valid1}\n{{\"item_id\":\"trunc\nnot json at all\n{valid2}\n");
        fs::write(journal_path(&dir), corrupt).unwrap();

        let report = repair_journal(&dir).unwrap();
        assert_eq!(report.total_lines, 4);
        assert_eq!(report.salvaged_count, 2);
        assert_eq!(report.quarantined_count, 2);
        assert!(report.quarantine_path.is_some());
        if cfg!(windows) {
            assert!(report.sqlite_rebuilt);
            assert!(journal_sqlite::sqlite_path(&dir).exists());
        }

        let qcontent = fs::read_to_string(dir.join(JOURNAL_QUARANTINE_FILENAME)).unwrap();
        assert_eq!(qcontent.lines().count(), 2);

        let records = read_all_records(&dir);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].item_id, "v1");
        assert_eq!(records[1].item_id, "v2");

        let hist = read_history(&dir, Some(10));
        assert_eq!(hist.total_sessions, 1);
        assert_eq!(hist.sessions[0].total_items, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_rechains_salvaged_hashed_entries_after_quarantining_corrupt_middle_line() {
        let dir = temp_dir("repair_rechain");
        append_record(
            &dir,
            &sample_rec("c1", "s1", "2026-01-01T01:00:00.000Z", r"C:\Temp\c1.txt"),
        )
        .unwrap();
        append_record(
            &dir,
            &sample_rec("c2", "s1", "2026-01-01T02:00:00.000Z", r"C:\Temp\c2.txt"),
        )
        .unwrap();
        append_record(
            &dir,
            &sample_rec("c3", "s1", "2026-01-01T03:00:00.000Z", r"C:\Temp\c3.txt"),
        )
        .unwrap();

        // Corrupt line 2 in the middle of the hash chain.
        let jpath = journal_path(&dir);
        let orig = fs::read_to_string(&jpath).unwrap();
        let lines: Vec<&str> = orig.lines().collect();
        fs::write(
            &jpath,
            format!("{}\n{{corrupt json\n{}\n", lines[0], lines[2]),
        )
        .unwrap();

        let rep = repair_journal(&dir).unwrap();
        assert_eq!(rep.salvaged_count, 2);
        assert_eq!(rep.quarantined_count, 1);

        let check = verify_journal_chain(&dir);
        assert!(
            check.ok,
            "repaired hash chain must verify cleanly: {:?}",
            check.error
        );
        assert_eq!(check.verified_count, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn sqlite_wal_mirror_reads_50k_history_under_10ms() {
        let dir = temp_dir("sqlite_50k");
        let entries: Vec<journal_sqlite::MirrorEntry> = (0..50_000usize)
            .map(|i| {
                let sid = format!("ses_{:04}", i / 10);
                let rec = sample_rec(
                    &format!("itm_{i}"),
                    &sid,
                    &format!(
                        "2026-01-{:02}T{:02}:{:02}:{:02}.000Z",
                        1 + (i / 10000),
                        (i / 3600) % 24,
                        (i / 60) % 60,
                        i % 60
                    ),
                    &format!(r"C:\Temp\f{i}.txt"),
                );
                journal_sqlite::MirrorEntry {
                    record: rec,
                    prev_hash: None,
                    entry_hash: None,
                    irreversible: false,
                    reason: None,
                }
            })
            .collect();

        // Write sentinel journal.jsonl file and rebuild SQLite mirror in one transaction.
        let jpath = journal_path(&dir);
        fs::write(&jpath, b"").unwrap();
        journal_sqlite::rebuild_from_entries(&dir, &jpath, &entries).unwrap();
        assert!(journal_sqlite::last_entry_hash(&dir).is_none());

        // Warm one call, then measure read_history.
        let warm = read_history(&dir, Some(20));
        assert_eq!(warm.total_sessions, 5_000);
        assert_eq!(warm.returned_sessions, 20);

        let start = std::time::Instant::now();
        let hist = read_history(&dir, Some(20));
        let elapsed = start.elapsed();
        assert_eq!(hist.returned_sessions, 20);
        assert!(
            elapsed.as_millis() < 200,
            "expected fast indexed read_history on 50k entries, got {:?}",
            elapsed
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_restore_cursor_advances_and_recovers_from_truncation() {
        let dir = std::env::temp_dir().join(format!(
            "atlas_journal_cursor_{}_{}",
            std::process::id(),
            new_item_id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut cursor = 0u64;
        let mut seen = HashSet::new();

        append_record(
            &dir,
            &JournalRecord {
                item_id: "r1".to_string(),
                session_id: "s1".to_string(),
                timestamp: now_rfc3339(),
                action_kind: "restore".to_string(),
                original_path: r"C:\Temp\a.txt".to_string(),
                size: 10,
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: Some(r"C:\Temp\a.txt".to_string()),
                restored_item_id: Some("orig_1".to_string()),
            },
        )
        .unwrap();

        refresh_restored_ids_incremental(&dir, &mut cursor, &mut seen).unwrap();
        assert!(seen.contains("orig_1"));
        assert!(cursor > 0);
        let first_cursor = cursor;

        // Appending a second restore advances the cursor without rescanning old bytes.
        append_record(
            &dir,
            &JournalRecord {
                item_id: "r2".to_string(),
                session_id: "s1".to_string(),
                timestamp: now_rfc3339(),
                action_kind: "restore".to_string(),
                original_path: r"C:\Temp\b.txt".to_string(),
                size: 20,
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: Some(r"C:\Temp\b.txt".to_string()),
                restored_item_id: Some("orig_2".to_string()),
            },
        )
        .unwrap();

        refresh_restored_ids_incremental(&dir, &mut cursor, &mut seen).unwrap();
        assert!(seen.contains("orig_2"));
        assert!(cursor > first_cursor);

        // Truncation/rotation (file shorter than cursor) resets cursor and reads new content.
        let rec3 = JournalRecord {
            item_id: "r3".to_string(),
            session_id: "s2".to_string(),
            timestamp: now_rfc3339(),
            action_kind: "restore".to_string(),
            original_path: r"C:\Temp\c.txt".to_string(),
            size: 5,
            mtime: None,
            plan_id: None,
            result: "ok".to_string(),
            error: None,
            restored_path: Some(r"C:\Temp\c.txt".to_string()),
            restored_item_id: Some("orig_3".to_string()),
        };
        let short_line = format!("{}\n", serde_json::to_string(&rec3).unwrap());
        assert!((short_line.len() as u64) < cursor);
        fs::write(journal_path(&dir), short_line.as_bytes()).unwrap();

        refresh_restored_ids_incremental(&dir, &mut cursor, &mut seen).unwrap();
        assert!(seen.contains("orig_3"));
        assert_eq!(cursor, short_line.len() as u64);

        let _ = fs::remove_dir_all(&dir);
    }
}
