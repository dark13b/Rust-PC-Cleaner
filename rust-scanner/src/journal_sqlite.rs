//! Crash-safe SQLite WAL mirror for `journal.jsonl` using Windows' built-in
//! `winsqlite3.dll` (zero external crates). `journal.jsonl` stays the append-only
//! source of truth; `journal.sqlite` accelerates `read_history` queries and is
//! safely rebuilt by `atlas journal repair`.

use super::{
    is_recycle_action_kind, HistoryItemView, HistoryResponse, HistorySession, JournalRecord,
};
use std::path::{Path, PathBuf};

pub(crate) const JOURNAL_SQLITE_FILENAME: &str = "journal.sqlite";

pub(crate) fn sqlite_path(data_dir: &Path) -> PathBuf {
    data_dir.join(JOURNAL_SQLITE_FILENAME)
}

#[derive(Clone, Debug)]
pub(crate) struct MirrorEntry {
    pub(crate) record: JournalRecord,
    pub(crate) prev_hash: Option<String>,
    pub(crate) entry_hash: Option<String>,
    pub(crate) irreversible: bool,
    pub(crate) reason: Option<String>,
}

#[cfg(windows)]
pub(crate) mod imp {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::fs;
    use std::ptr;
    use std::time::UNIX_EPOCH;

    const SQLITE_OK: c_int = 0;
    const SQLITE_ROW: c_int = 100;
    const SQLITE_DONE: c_int = 101;
    const SQLITE_NULL: c_int = 5;
    const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
    const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
    // SQLITE_TRANSIENT = (sqlite3_destructor_type)-1
    const SQLITE_TRANSIENT: isize = -1;

    pub(crate) enum Sqlite3 {}
    pub(crate) enum Sqlite3Stmt {}

    #[link(name = "winsqlite3")]
    extern "system" {
        pub(crate) fn sqlite3_open_v2(
            filename: *const c_char,
            pp_db: *mut *mut Sqlite3,
            flags: c_int,
            z_vfs: *const c_char,
        ) -> c_int;
        pub(crate) fn sqlite3_close(db: *mut Sqlite3) -> c_int;
        pub(crate) fn sqlite3_busy_timeout(db: *mut Sqlite3, ms: c_int) -> c_int;
        pub(crate) fn sqlite3_exec(
            db: *mut Sqlite3,
            sql: *const c_char,
            callback: Option<
                extern "system" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int,
            >,
            arg: *mut c_void,
            errmsg: *mut *mut c_char,
        ) -> c_int;
        pub(crate) fn sqlite3_free(ptr: *mut c_void);
        pub(crate) fn sqlite3_errmsg(db: *mut Sqlite3) -> *const c_char;
        pub(crate) fn sqlite3_prepare_v2(
            db: *mut Sqlite3,
            z_sql: *const c_char,
            n_byte: c_int,
            pp_stmt: *mut *mut Sqlite3Stmt,
            pz_tail: *mut *const c_char,
        ) -> c_int;
        pub(crate) fn sqlite3_step(stmt: *mut Sqlite3Stmt) -> c_int;
        fn sqlite3_reset(stmt: *mut Sqlite3Stmt) -> c_int;
        fn sqlite3_clear_bindings(stmt: *mut Sqlite3Stmt) -> c_int;
        pub(crate) fn sqlite3_finalize(stmt: *mut Sqlite3Stmt) -> c_int;
        fn sqlite3_bind_text(
            stmt: *mut Sqlite3Stmt,
            idx: c_int,
            val: *const c_char,
            n_bytes: c_int,
            destructor: isize,
        ) -> c_int;
        fn sqlite3_bind_int64(stmt: *mut Sqlite3Stmt, idx: c_int, val: i64) -> c_int;
        fn sqlite3_bind_null(stmt: *mut Sqlite3Stmt, idx: c_int) -> c_int;
        fn sqlite3_column_type(stmt: *mut Sqlite3Stmt, col: c_int) -> c_int;
        pub(crate) fn sqlite3_column_text(stmt: *mut Sqlite3Stmt, col: c_int) -> *const u8;
        pub(crate) fn sqlite3_column_bytes(stmt: *mut Sqlite3Stmt, col: c_int) -> c_int;
        pub(crate) fn sqlite3_column_int64(stmt: *mut Sqlite3Stmt, col: c_int) -> i64;
    }

    struct Db(*mut Sqlite3);

    impl Db {
        fn open(path: &Path) -> Result<Self, String> {
            let c_path = CString::new(path.to_string_lossy().as_bytes())
                .map_err(|_| "invalid SQLite path containing NUL".to_string())?;
            let mut raw: *mut Sqlite3 = ptr::null_mut();
            let rc = unsafe {
                sqlite3_open_v2(
                    c_path.as_ptr(),
                    &mut raw,
                    SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
                    ptr::null(),
                )
            };
            if rc != SQLITE_OK {
                let msg = if raw.is_null() {
                    format!("sqlite3_open_v2 failed (code {rc})")
                } else {
                    let s = err_msg(raw);
                    unsafe { sqlite3_close(raw) };
                    format!("sqlite3_open_v2 failed (code {rc}): {s}")
                };
                return Err(msg);
            }
            unsafe {
                sqlite3_busy_timeout(raw, 5_000);
            }
            let db = Self(raw);
            db.exec(
                "PRAGMA journal_mode=WAL; 
                 PRAGMA synchronous=NORMAL; 
                 CREATE TABLE IF NOT EXISTS journal_records ( 
                   seq INTEGER PRIMARY KEY AUTOINCREMENT, 
                   item_id TEXT NOT NULL, 
                   session_id TEXT NOT NULL, 
                   timestamp TEXT NOT NULL, 
                   action_kind TEXT NOT NULL, 
                   original_path TEXT NOT NULL, 
                   size INTEGER NOT NULL, 
                   mtime INTEGER, 
                   plan_id TEXT, 
                   result TEXT NOT NULL, 
                   error TEXT, 
                   restored_path TEXT, 
                   restored_item_id TEXT, 
                   prev_hash TEXT, 
                   entry_hash TEXT, 
                   irreversible INTEGER NOT NULL DEFAULT 0, 
                   reason TEXT 
                 ); 
                 CREATE INDEX IF NOT EXISTS idx_journal_session_ts 
                   ON journal_records(session_id, timestamp DESC); 
                 CREATE INDEX IF NOT EXISTS idx_journal_item_id 
                   ON journal_records(item_id); 
                 CREATE INDEX IF NOT EXISTS idx_journal_restored_item_id 
                   ON journal_records(restored_item_id) 
                   WHERE restored_item_id IS NOT NULL; 
                 CREATE TABLE IF NOT EXISTS journal_meta ( 
                   key TEXT PRIMARY KEY, 
                   val TEXT NOT NULL 
                 );",
            )?;
            Ok(db)
        }

        fn exec(&self, sql: &str) -> Result<(), String> {
            let c_sql = CString::new(sql).map_err(|_| "invalid SQL containing NUL".to_string())?;
            let mut errmsg: *mut c_char = ptr::null_mut();
            let rc =
                unsafe { sqlite3_exec(self.0, c_sql.as_ptr(), None, ptr::null_mut(), &mut errmsg) };
            if rc != SQLITE_OK {
                let msg = if !errmsg.is_null() {
                    let s = unsafe { CStr::from_ptr(errmsg).to_string_lossy().into_owned() };
                    unsafe { sqlite3_free(errmsg.cast()) };
                    s
                } else {
                    err_msg(self.0)
                };
                return Err(format!("sqlite3_exec failed (code {rc}): {msg}"));
            }
            Ok(())
        }

        fn prepare(&self, sql: &str) -> Result<Stmt, String> {
            let c_sql = CString::new(sql).map_err(|_| "invalid SQL containing NUL".to_string())?;
            let mut raw: *mut Sqlite3Stmt = ptr::null_mut();
            let rc = unsafe {
                sqlite3_prepare_v2(self.0, c_sql.as_ptr(), -1, &mut raw, ptr::null_mut())
            };
            if rc != SQLITE_OK || raw.is_null() {
                return Err(format!(
                    "sqlite3_prepare_v2 failed (code {rc}): {}",
                    err_msg(self.0)
                ));
            }
            Ok(Stmt(raw))
        }

        fn get_meta(&self, key: &str) -> Option<String> {
            let stmt = self
                .prepare("SELECT val FROM journal_meta WHERE key = ?1;")
                .ok()?;
            stmt.bind_text(1, key).ok()?;
            if stmt.step() == SQLITE_ROW {
                stmt.col_text(0)
            } else {
                None
            }
        }

        fn set_meta(&self, key: &str, val: &str) -> Result<(), String> {
            let stmt = self.prepare(
                "INSERT INTO journal_meta(key, val) VALUES(?1, ?2) 
                 ON CONFLICT(key) DO UPDATE SET val = excluded.val;",
            )?;
            stmt.bind_text(1, key)?;
            stmt.bind_text(2, val)?;
            let rc = stmt.step();
            if rc != SQLITE_DONE {
                return Err(format!("failed to update journal_meta (code {rc})"));
            }
            Ok(())
        }

        #[cfg(test)]
        fn last_entry_hash(&self) -> Option<String> {
            let stmt = self
                .prepare("SELECT entry_hash FROM journal_records ORDER BY seq DESC LIMIT 1;")
                .ok()?;
            if stmt.step() == SQLITE_ROW {
                stmt.col_text(0)
            } else {
                None
            }
        }
    }

    impl Drop for Db {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { sqlite3_close(self.0) };
            }
        }
    }

    struct Stmt(*mut Sqlite3Stmt);

    impl Stmt {
        fn bind_text(&self, idx: c_int, s: &str) -> Result<(), String> {
            let bytes = s.as_bytes();
            let rc = unsafe {
                sqlite3_bind_text(
                    self.0,
                    idx,
                    bytes.as_ptr().cast(),
                    bytes.len() as c_int,
                    SQLITE_TRANSIENT,
                )
            };
            if rc != SQLITE_OK {
                return Err(format!("sqlite3_bind_text failed (code {rc})"));
            }
            Ok(())
        }

        fn bind_opt_text(&self, idx: c_int, s: Option<&str>) -> Result<(), String> {
            match s {
                Some(val) => self.bind_text(idx, val),
                None => {
                    let rc = unsafe { sqlite3_bind_null(self.0, idx) };
                    if rc != SQLITE_OK {
                        return Err(format!("sqlite3_bind_null failed (code {rc})"));
                    }
                    Ok(())
                }
            }
        }

        fn bind_i64(&self, idx: c_int, val: i64) -> Result<(), String> {
            let rc = unsafe { sqlite3_bind_int64(self.0, idx, val) };
            if rc != SQLITE_OK {
                return Err(format!("sqlite3_bind_int64 failed (code {rc})"));
            }
            Ok(())
        }

        fn bind_opt_u64(&self, idx: c_int, val: Option<u64>) -> Result<(), String> {
            match val {
                Some(v) => self.bind_i64(idx, v as i64),
                None => self.bind_opt_text(idx, None),
            }
        }

        fn step(&self) -> c_int {
            unsafe { sqlite3_step(self.0) }
        }

        fn reset(&self) {
            unsafe {
                sqlite3_reset(self.0);
                sqlite3_clear_bindings(self.0);
            }
        }

        fn col_text(&self, col: c_int) -> Option<String> {
            if unsafe { sqlite3_column_type(self.0, col) } == SQLITE_NULL {
                return None;
            }
            let ptr = unsafe { sqlite3_column_text(self.0, col) };
            let len = unsafe { sqlite3_column_bytes(self.0, col) };
            if ptr.is_null() || len < 0 {
                return None;
            }
            let slice = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
            Some(String::from_utf8_lossy(slice).into_owned())
        }

        fn col_i64(&self, col: c_int) -> i64 {
            unsafe { sqlite3_column_int64(self.0, col) }
        }

        fn col_opt_u64(&self, col: c_int) -> Option<u64> {
            if unsafe { sqlite3_column_type(self.0, col) } == SQLITE_NULL {
                None
            } else {
                Some(self.col_i64(col) as u64)
            }
        }
    }

    impl Drop for Stmt {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { sqlite3_finalize(self.0) };
            }
        }
    }

    fn err_msg(db: *mut Sqlite3) -> String {
        let p = unsafe { sqlite3_errmsg(db) };
        if p.is_null() {
            "unknown sqlite error".to_string()
        } else {
            unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() }
        }
    }

    const INSERT_SQL: &str = " 
        INSERT INTO journal_records( 
          item_id, session_id, timestamp, action_kind, original_path, size, mtime, 
          plan_id, result, error, restored_path, restored_item_id, 
          prev_hash, entry_hash, irreversible, reason 
        ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16);";

    fn bind_mirror_entry(stmt: &Stmt, entry: &MirrorEntry) -> Result<(), String> {
        let r = &entry.record;
        stmt.bind_text(1, &r.item_id)?;
        stmt.bind_text(2, &r.session_id)?;
        stmt.bind_text(3, &r.timestamp)?;
        stmt.bind_text(4, &r.action_kind)?;
        stmt.bind_text(5, &r.original_path)?;
        stmt.bind_i64(6, r.size as i64)?;
        stmt.bind_opt_u64(7, r.mtime)?;
        stmt.bind_opt_text(8, r.plan_id.as_deref())?;
        stmt.bind_text(9, &r.result)?;
        stmt.bind_opt_text(10, r.error.as_deref())?;
        stmt.bind_opt_text(11, r.restored_path.as_deref())?;
        stmt.bind_opt_text(12, r.restored_item_id.as_deref())?;
        stmt.bind_opt_text(13, entry.prev_hash.as_deref())?;
        stmt.bind_opt_text(14, entry.entry_hash.as_deref())?;
        stmt.bind_i64(15, i64::from(entry.irreversible))?;
        stmt.bind_opt_text(16, entry.reason.as_deref())?;
        Ok(())
    }

    pub(crate) fn jsonl_stamp(jsonl_path: &Path) -> Option<String> {
        let meta = fs::metadata(jsonl_path).ok()?;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        Some(format!("{}:{mtime_ns}", meta.len()))
    }

    fn update_stamp(db: &Db, jsonl_path: &Path) {
        if let Some(stamp) = jsonl_stamp(jsonl_path) {
            let _ = db.set_meta("jsonl_stamp", &stamp);
        }
    }

    pub(crate) fn append_mirror(
        data_dir: &Path,
        jsonl_path: &Path,
        prev_stamp: Option<&str>,
        entry: &MirrorEntry,
    ) -> Result<(), String> {
        let db_path = sqlite_path(data_dir);
        if !db_path.exists() {
            // Defer creation until full backfill so pre-existing legacy JSONL lines are never skipped.
            return Ok(());
        }
        let db = Db::open(&db_path)?;
        let cached = db.get_meta("jsonl_stamp");
        let was_in_sync = match (prev_stamp, cached.as_deref()) {
            (Some(p), Some(c)) => p == c,
            (None, None) => true,
            _ => false,
        };
        if !was_in_sync {
            // Leave stamp mismatched so the next read_history performs a full backfill.
            return Ok(());
        }
        let stmt = db.prepare(INSERT_SQL)?;
        bind_mirror_entry(&stmt, entry)?;
        let rc = stmt.step();
        if rc != SQLITE_DONE {
            return Err(format!("sqlite insert failed (code {rc})"));
        }
        update_stamp(&db, jsonl_path);
        Ok(())
    }

    pub(crate) fn rebuild_from_entries(
        data_dir: &Path,
        jsonl_path: &Path,
        entries: &[MirrorEntry],
    ) -> Result<(), String> {
        fs::create_dir_all(data_dir).map_err(|e| format!("create data_dir failed: {e}"))?;
        let db = Db::open(&sqlite_path(data_dir))?;
        db.exec("BEGIN IMMEDIATE;")?;
        let res = (|| -> Result<(), String> {
            db.exec("DELETE FROM journal_records;")?;
            let stmt = db.prepare(INSERT_SQL)?;
            for entry in entries {
                stmt.reset();
                bind_mirror_entry(&stmt, entry)?;
                let rc = stmt.step();
                if rc != SQLITE_DONE {
                    return Err(format!("sqlite bulk insert failed (code {rc})"));
                }
            }
            if let Some(stamp) = jsonl_stamp(jsonl_path) {
                db.set_meta("jsonl_stamp", &stamp)?;
            }
            Ok(())
        })();
        match res {
            Ok(()) => {
                db.exec("COMMIT;")?;
                Ok(())
            }
            Err(e) => {
                let _ = db.exec("ROLLBACK;");
                Err(e)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn last_entry_hash(data_dir: &Path) -> Option<String> {
        let path = sqlite_path(data_dir);
        if !path.exists() {
            return None;
        }
        let db = Db::open(&path).ok()?;
        db.last_entry_hash()
    }

    /// Ensures `journal.sqlite` matches `journal.jsonl` (backfilling once when missing or stale)
    /// and executes indexed session history reads in O(limit) time.
    pub(crate) fn read_history_indexed(
        data_dir: &Path,
        jsonl_path: &Path,
        limit: Option<usize>,
        load_entries: impl FnOnce() -> Vec<MirrorEntry>,
    ) -> Option<HistoryResponse> {
        let db_path = sqlite_path(data_dir);
        let stamp = jsonl_stamp(jsonl_path);
        let db = if db_path.exists() || stamp.is_some() {
            Db::open(&db_path).ok()?
        } else {
            return Some(HistoryResponse {
                total_sessions: 0,
                returned_sessions: 0,
                last_restorable_session_id: None,
                last_restorable_item_count: 0,
                last_restorable_bytes: 0,
                sessions: Vec::new(),
            });
        };

        let cached_stamp = db.get_meta("jsonl_stamp");
        let in_sync = match (&stamp, &cached_stamp) {
            (Some(curr), Some(prev)) => curr == prev,
            (None, None) => true,
            _ => false,
        };
        if !in_sync {
            let entries = load_entries();
            db.exec("BEGIN IMMEDIATE;").ok()?;
            let ok = (|| -> Result<(), String> {
                db.exec("DELETE FROM journal_records;")?;
                let stmt = db.prepare(INSERT_SQL)?;
                for entry in &entries {
                    stmt.reset();
                    bind_mirror_entry(&stmt, entry)?;
                    if stmt.step() != SQLITE_DONE {
                        return Err("insert failed".to_string());
                    }
                }
                if let Some(s) = &stamp {
                    db.set_meta("jsonl_stamp", s)?;
                }
                Ok(())
            })()
            .is_ok();
            if ok {
                let _ = db.exec("COMMIT;");
            } else {
                let _ = db.exec("ROLLBACK;");
                return None;
            }
        }

        let max_sessions = limit.unwrap_or(50).clamp(1, 500);

        let total_sessions = {
            let stmt = db
                .prepare("SELECT COUNT(DISTINCT session_id) FROM journal_records;")
                .ok()?;
            if stmt.step() == SQLITE_ROW {
                stmt.col_i64(0).max(0) as usize
            } else {
                0
            }
        };

        if total_sessions == 0 {
            return Some(HistoryResponse {
                total_sessions: 0,
                returned_sessions: 0,
                last_restorable_session_id: None,
                last_restorable_item_count: 0,
                last_restorable_bytes: 0,
                sessions: Vec::new(),
            });
        }

        // Lookup restored item_id -> restored_path using the partial index.
        let mut restored_map: HashMap<String, String> = HashMap::new();
        {
            let stmt = db
                .prepare(
                    "SELECT restored_item_id, restored_path, original_path 
                     FROM journal_records 
                     WHERE action_kind = 'restore' AND result = 'ok' AND restored_item_id IS NOT NULL;",
                )
                .ok()?;
            while stmt.step() == SQLITE_ROW {
                if let Some(target_id) = stmt.col_text(0) {
                    let dest = stmt
                        .col_text(1)
                        .or_else(|| stmt.col_text(2))
                        .unwrap_or_default();
                    restored_map.insert(target_id, dest);
                }
            }
        }

        // Select top-N sessions sorted newest-first using the (session_id, timestamp DESC) index.
        let mut session_ids: Vec<String> = Vec::with_capacity(max_sessions);
        {
            let stmt = db
                .prepare(
                    "SELECT session_id FROM journal_records 
                     GROUP BY session_id 
                     ORDER BY MAX(timestamp) DESC 
                     LIMIT ?1;",
                )
                .ok()?;
            stmt.bind_i64(1, max_sessions as i64).ok()?;
            while stmt.step() == SQLITE_ROW {
                if let Some(sid) = stmt.col_text(0) {
                    session_ids.push(sid);
                }
            }
        }

        let item_stmt = db
            .prepare(
                "SELECT item_id, session_id, timestamp, action_kind, original_path, size, mtime, 
                        plan_id, result, error 
                 FROM journal_records 
                 WHERE session_id = ?1 
                 ORDER BY seq ASC;",
            )
            .ok()?;

        let mut sessions = Vec::with_capacity(session_ids.len());
        let mut seen_sessions = HashSet::new();
        for sid in session_ids {
            if !seen_sessions.insert(sid.clone()) {
                continue;
            }
            item_stmt.reset();
            item_stmt.bind_text(1, &sid).ok()?;

            let mut started_at = String::new();
            let mut ended_at = String::new();
            let mut plan_id = None;
            let mut kinds_set: Vec<String> = Vec::new();
            let mut succeeded_count = 0usize;
            let mut failed_count = 0usize;
            let mut total_bytes = 0u64;
            let mut restorable_count = 0usize;
            let mut restored_count = 0usize;
            let mut items = Vec::new();

            while item_stmt.step() == SQLITE_ROW {
                let item_id = item_stmt.col_text(0).unwrap_or_default();
                let session_id = item_stmt.col_text(1).unwrap_or_default();
                let timestamp = item_stmt.col_text(2).unwrap_or_default();
                let action_kind = item_stmt.col_text(3).unwrap_or_default();
                let original_path = item_stmt.col_text(4).unwrap_or_default();
                let size = item_stmt.col_i64(5).max(0) as u64;
                let mtime = item_stmt.col_opt_u64(6);
                let item_plan_id = item_stmt.col_text(7);
                let result = item_stmt.col_text(8).unwrap_or_default();
                let error = item_stmt.col_text(9);

                if started_at.is_empty() {
                    started_at = timestamp.clone();
                }
                ended_at = timestamp.clone();
                if plan_id.is_none() {
                    plan_id = item_plan_id.clone();
                }
                if !kinds_set.contains(&action_kind) {
                    kinds_set.push(action_kind.clone());
                }
                if result == "ok" {
                    succeeded_count += 1;
                    total_bytes = total_bytes.saturating_add(size);
                } else {
                    failed_count += 1;
                }
                let restored_to = restored_map.get(&item_id).cloned();
                let already_restored = restored_to.is_some();
                let restorable =
                    is_recycle_action_kind(&action_kind) && result == "ok" && !already_restored;
                if restorable {
                    restorable_count += 1;
                }
                if already_restored {
                    restored_count += 1;
                }
                items.push(HistoryItemView {
                    item_id,
                    session_id,
                    timestamp,
                    action_kind,
                    original_path,
                    size,
                    mtime,
                    plan_id: item_plan_id,
                    result,
                    error,
                    restorable,
                    already_restored,
                    restored_to,
                });
            }

            if !items.is_empty() {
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
        }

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
        let returned_sessions = sessions.len();

        Some(HistoryResponse {
            total_sessions,
            returned_sessions,
            last_restorable_session_id,
            last_restorable_item_count,
            last_restorable_bytes,
            sessions,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub(crate) fn jsonl_stamp(_jsonl_path: &Path) -> Option<String> {
        None
    }

    pub(crate) fn append_mirror(
        _data_dir: &Path,
        _jsonl_path: &Path,
        _prev_stamp: Option<&str>,
        _entry: &MirrorEntry,
    ) -> Result<(), String> {
        Ok(())
    }

    pub(crate) fn rebuild_from_entries(
        _data_dir: &Path,
        _jsonl_path: &Path,
        _entries: &[MirrorEntry],
    ) -> Result<(), String> {
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn last_entry_hash(_data_dir: &Path) -> Option<String> {
        None
    }

    pub(crate) fn read_history_indexed(
        _data_dir: &Path,
        _jsonl_path: &Path,
        _limit: Option<usize>,
        _load_entries: impl FnOnce() -> Vec<MirrorEntry>,
    ) -> Option<HistoryResponse> {
        None
    }
}

#[cfg(test)]
pub(crate) use imp::last_entry_hash;
pub(crate) use imp::{append_mirror, jsonl_stamp, read_history_indexed, rebuild_from_entries};
