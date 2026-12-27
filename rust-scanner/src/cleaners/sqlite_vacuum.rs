//! Automated safe SQLite `VACUUM` cleaner using Windows' built-in `winsqlite3.dll`.
//!
//! Zero external crates: mirrors `journal_sqlite.rs`.
//! - Discovers bloated non-auth SQLite DBs for Chrome, Edge, Firefox, VS Code, and Discord.
//! - Strictly skips credential/session DBs (`Login Data`, `Cookies`, `Web Data`, `key4.db`, etc.).
//! - Checks file locks via `crate::platform::file_locks::inspect_locking_processes`.
//! - Creates an atomic `.atlas-bak` backup before `VACUUM`, verifies `PRAGMA quick_check;`,
//!   measures exact bytes saved, and automatically restores the backup on any error.

use crate::cleaners::compress::is_cloud_placeholder_attr;
use crate::journal::{self, JournalRecord};
use crate::platform::file_locks::inspect_locking_processes;
use crate::safety::{canonicalize_with_winapi, check_path_syntactic};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
#[cfg(target_os = "windows")]
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
#[cfg(target_os = "windows")]
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

static SQLITE_VACUUM_LOCK: Mutex<()> = Mutex::new(());

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const MIN_RECLAIM_BYTES: u64 = 64 * 1024; // 64 KiB

/// Explicit non-auth browser SQLite databases permitted for in-place VACUUM maintenance
/// (never deleted). Keeps `safety.rs` deletion protections completely intact (A24).
const ALLOWED_BROWSER_VACUUM_DB_NAMES: &[&str] = &[
    "history",
    "favicons",
    "shortcuts",
    "top sites",
    "network action predictor",
    "places.sqlite",
    "favicons.sqlite",
    "content-prefs.sqlite",
    "permissions.sqlite",
];

const FORBIDDEN_DB_NAMES: &[&str] = &[
    "login data",
    "login data for account",
    "cookies",
    "web data",
    "trust tokens",
    "key4.db",
    "key3.db",
    "cert9.db",
    "cookies.sqlite",
    "signons.sqlite",
    "logins.json",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SqliteVacuumCandidate {
    pub path: String,
    pub app: String,
    pub name: String,
    pub size_bytes: u64,
    pub freelist_bytes: u64,
    pub locked: bool,
    pub locked_by: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SqliteVacuumScanReport {
    pub total_databases: usize,
    pub total_bytes: u64,
    pub estimated_reclaimable_bytes: u64,
    pub items: Vec<SqliteVacuumCandidate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SqliteVacuumExecItem {
    pub path: String,
    pub ok: bool,
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub saved_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SqliteVacuumExecReport {
    pub ok: bool,
    pub dry_run: bool,
    pub session_id: String,
    pub vacuumed_count: usize,
    pub reclaimed_bytes: u64,
    pub items: Vec<SqliteVacuumExecItem>,
}

fn has_sqlite_magic(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 16];
    f.read_exact(&mut magic).is_ok() && &magic == SQLITE_MAGIC
}

fn is_forbidden_db_name(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    FORBIDDEN_DB_NAMES.iter().any(|f| name == *f)
}

fn is_allowed_browser_vacuum_db(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    !is_forbidden_db_name(path) && ALLOWED_BROWSER_VACUUM_DB_NAMES.iter().any(|a| name == *a)
}

fn can_safely_rollback(
    before_identity: Option<(u32, u64)>,
    current_identity: Option<(u32, u64)>,
    locks_empty: bool,
) -> bool {
    locks_empty
        && matches!(
            (before_identity, current_identity),
            (Some(before), Some(curr)) if before == curr
        )
}

#[cfg(target_os = "windows")]
fn query_file_identity(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    let idx = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    (idx != 0).then_some((info.dwVolumeSerialNumber, idx))
}

#[cfg(not(target_os = "windows"))]
fn query_file_identity(_path: &Path) -> Option<(u32, u64)> {
    None
}

fn has_nonempty_wal(path: &Path) -> bool {
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    fs::metadata(wal).map(|m| m.len() > 0).unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn is_reparse_or_cloud_placeholder(meta: &fs::Metadata) -> bool {
    let attrs = meta.file_attributes();
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 || is_cloud_placeholder_attr(attrs)
}

#[cfg(not(target_os = "windows"))]
fn is_reparse_or_cloud_placeholder(_meta: &fs::Metadata) -> bool {
    false
}

/// Validates that a SQLite DB path is outside protected system/AI-agent/traversal roots.
/// Allows `.sqlite` / `.sqlite3` / `.db` extensions even though `check_path_syntactic`
/// classifies them as `protected_pro_asset` for deletion, and allows explicitly allowlisted
/// non-auth browser maintenance DBs (A24) since VACUUM never deletes the database.
fn validate_sqlite_vacuum_path(path: &Path) -> Result<PathBuf, String> {
    let raw = path.to_string_lossy();
    let allow_pro_db = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "sqlite" | "sqlite3" | "db"));
    let allow_browser_db = is_allowed_browser_vacuum_db(path);
    let is_exempt = |code: &str| {
        (allow_pro_db && code == "protected_pro_asset")
            || (allow_browser_db && code == "browser_profile_protected")
    };
    if let Some(reason) = check_path_syntactic(&raw) {
        if !is_exempt(reason.code) {
            return Err(format!("Blocked by safety gate: {}", reason.message));
        }
    }
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("Cannot inspect '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() || is_reparse_or_cloud_placeholder(&meta) {
        return Err(
            "Target must be a regular local non-reparse, non-cloud-placeholder file".to_string(),
        );
    }
    let canonical = canonicalize_with_winapi(path)
        .map_err(|r| format!("Cannot canonicalize '{}': {}", path.display(), r.message))?;
    let canon_str = canonical.to_string_lossy();
    if let Some(reason) = check_path_syntactic(&canon_str) {
        if !is_exempt(reason.code) {
            return Err(format!("Blocked by safety gate: {}", reason.message));
        }
    }
    Ok(canonical)
}

#[cfg(windows)]
mod sqlite_ffi {
    use std::ffi::{c_char, c_int, CStr, CString};
    use std::path::Path;
    use std::ptr;

    const SQLITE_OK: c_int = 0;
    const SQLITE_ROW: c_int = 100;
    const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
    const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;

    use crate::journal::journal_sqlite::imp::{
        sqlite3_busy_timeout, sqlite3_close, sqlite3_column_bytes, sqlite3_column_int64,
        sqlite3_column_text, sqlite3_errmsg, sqlite3_exec, sqlite3_finalize, sqlite3_free,
        sqlite3_open_v2, sqlite3_prepare_v2, sqlite3_step, Sqlite3, Sqlite3Stmt,
    };

    pub struct Conn(*mut Sqlite3);

    impl Conn {
        pub fn open(path: &Path, read_only: bool) -> Result<Self, String> {
            let c_path = CString::new(path.to_string_lossy().as_bytes())
                .map_err(|_| "SQLite path contains NUL byte".to_string())?;
            let mut raw: *mut Sqlite3 = ptr::null_mut();
            let flags = if read_only {
                SQLITE_OPEN_READONLY
            } else {
                SQLITE_OPEN_READWRITE
            };
            let rc = unsafe { sqlite3_open_v2(c_path.as_ptr(), &mut raw, flags, ptr::null()) };
            if rc != SQLITE_OK {
                let msg = if raw.is_null() {
                    format!("sqlite3_open_v2 failed ({rc})")
                } else {
                    let s = unsafe { CStr::from_ptr(sqlite3_errmsg(raw)) }
                        .to_string_lossy()
                        .into_owned();
                    unsafe { sqlite3_close(raw) };
                    format!("sqlite3_open_v2 failed ({rc}): {s}")
                };
                return Err(msg);
            }
            unsafe { sqlite3_busy_timeout(raw, 2_000) };
            Ok(Self(raw))
        }

        pub fn query_i64(&self, sql: &str) -> Result<u64, String> {
            let c_sql = CString::new(sql).map_err(|_| "SQL contains NUL".to_string())?;
            let mut stmt: *mut Sqlite3Stmt = ptr::null_mut();
            let rc = unsafe {
                sqlite3_prepare_v2(self.0, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut())
            };
            if rc != SQLITE_OK || stmt.is_null() {
                return Err(format!("sqlite3_prepare_v2 failed ({rc})"));
            }
            let step_rc = unsafe { sqlite3_step(stmt) };
            let val = if step_rc == SQLITE_ROW {
                unsafe { sqlite3_column_int64(stmt, 0).max(0) as u64 }
            } else {
                0
            };
            unsafe { sqlite3_finalize(stmt) };
            if step_rc != SQLITE_ROW {
                return Err(format!("PRAGMA query returned no row (rc={step_rc})"));
            }
            Ok(val)
        }

        pub fn query_text(&self, sql: &str) -> Result<String, String> {
            let c_sql = CString::new(sql).map_err(|_| "SQL contains NUL".to_string())?;
            let mut stmt: *mut Sqlite3Stmt = ptr::null_mut();
            let rc = unsafe {
                sqlite3_prepare_v2(self.0, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut())
            };
            if rc != SQLITE_OK || stmt.is_null() {
                return Err(format!("sqlite3_prepare_v2 failed ({rc})"));
            }
            let step_rc = unsafe { sqlite3_step(stmt) };
            let out = if step_rc == SQLITE_ROW {
                let ptr = unsafe { sqlite3_column_text(stmt, 0) };
                let len = unsafe { sqlite3_column_bytes(stmt, 0) }.max(0) as usize;
                if ptr.is_null() || len == 0 {
                    String::new()
                } else {
                    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
                    String::from_utf8_lossy(slice).into_owned()
                }
            } else {
                String::new()
            };
            unsafe { sqlite3_finalize(stmt) };
            if step_rc != SQLITE_ROW {
                return Err(format!("query returned no row (rc={step_rc})"));
            }
            Ok(out)
        }

        pub fn exec(&self, sql: &str) -> Result<(), String> {
            let c_sql = CString::new(sql).map_err(|_| "SQL contains NUL".to_string())?;
            let mut errmsg: *mut c_char = ptr::null_mut();
            let rc =
                unsafe { sqlite3_exec(self.0, c_sql.as_ptr(), None, ptr::null_mut(), &mut errmsg) };
            if rc != SQLITE_OK {
                let msg = if !errmsg.is_null() {
                    let s = unsafe { CStr::from_ptr(errmsg).to_string_lossy().into_owned() };
                    unsafe { sqlite3_free(errmsg.cast()) };
                    s
                } else {
                    unsafe { CStr::from_ptr(sqlite3_errmsg(self.0)) }
                        .to_string_lossy()
                        .into_owned()
                };
                return Err(format!("sqlite3_exec failed ({rc}): {msg}"));
            }
            Ok(())
        }
    }

    impl Drop for Conn {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { sqlite3_close(self.0) };
            }
        }
    }
}

pub fn inspect_sqlite_db(app: &str, path: &Path) -> Option<SqliteVacuumCandidate> {
    if is_forbidden_db_name(path) || !path.is_file() {
        return None;
    }
    let canonical = validate_sqlite_vacuum_path(path).ok()?;
    let meta = fs::symlink_metadata(&canonical).ok()?;
    if !has_sqlite_magic(&canonical) {
        return None;
    }
    let conn = sqlite_ffi::Conn::open(&canonical, true).ok()?;
    let page_size = conn.query_i64("PRAGMA page_size;").ok()?;
    let freelist_count = conn.query_i64("PRAGMA freelist_count;").ok()?;
    drop(conn);

    let size_bytes = meta.len();
    let freelist_bytes = freelist_count.saturating_mul(page_size);
    let locks = inspect_locking_processes(&canonical);
    let locked_by: Vec<String> = locks
        .into_iter()
        .map(|l| format!("{} (PID {})", l.app_name, l.pid))
        .collect();
    let name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    Some(SqliteVacuumCandidate {
        path: canonical.to_string_lossy().to_string(),
        app: app.to_string(),
        name,
        size_bytes,
        freelist_bytes,
        locked: !locked_by.is_empty(),
        locked_by,
    })
}

fn collect_named_files_in_profiles(
    parent_dir: &Path,
    file_names: &[&str],
    app: &str,
    out: &mut Vec<SqliteVacuumCandidate>,
) {
    let Ok(rd) = fs::read_dir(parent_dir) else {
        return;
    };
    for entry in rd.flatten() {
        let profile = entry.path();
        if !profile.is_dir() {
            continue;
        }
        for name in file_names {
            let p = profile.join(name);
            if let Some(cand) = inspect_sqlite_db(app, &p) {
                if cand.freelist_bytes >= MIN_RECLAIM_BYTES {
                    out.push(cand);
                }
            }
        }
    }
}

pub fn scan_sqlite_dbs_in_roots(roots: &[PathBuf]) -> SqliteVacuumScanReport {
    let mut items = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        let mut seen = 0usize;
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                seen += 1;
                if seen > 10_000 {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(p);
                } else if !is_forbidden_db_name(&p) && has_sqlite_magic(&p) {
                    if let Some(c) = inspect_sqlite_db("Custom", &p) {
                        items.push(c);
                    }
                }
            }
        }
    }
    items.sort_by_key(|c| std::cmp::Reverse(c.freelist_bytes));
    let total_bytes = items.iter().map(|c| c.size_bytes).sum();
    let estimated_reclaimable_bytes = items.iter().map(|c| c.freelist_bytes).sum();
    SqliteVacuumScanReport {
        total_databases: items.len(),
        total_bytes,
        estimated_reclaimable_bytes,
        items,
    }
}

/// Contract-aligned discovery across Chrome, Edge, Firefox, VS Code, and Discord.
pub fn scan_sqlite_vacuum_candidates() -> SqliteVacuumScanReport {
    let mut items = Vec::new();
    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let roaming = env::var_os("APPDATA").map(PathBuf::from);

    if let Some(ref la) = local {
        let chromium_dbs = [
            "History",
            "Favicons",
            "Shortcuts",
            "Top Sites",
            "Network Action Predictor",
        ];
        collect_named_files_in_profiles(
            &la.join("Google").join("Chrome").join("User Data"),
            &chromium_dbs,
            "Chrome",
            &mut items,
        );
        collect_named_files_in_profiles(
            &la.join("Microsoft").join("Edge").join("User Data"),
            &chromium_dbs,
            "Edge",
            &mut items,
        );
    }

    if let Some(ref ra) = roaming {
        collect_named_files_in_profiles(
            &ra.join("Mozilla").join("Firefox").join("Profiles"),
            &[
                "places.sqlite",
                "favicons.sqlite",
                "content-prefs.sqlite",
                "permissions.sqlite",
            ],
            "Firefox",
            &mut items,
        );
        let vscode_global = ra
            .join("Code")
            .join("User")
            .join("globalStorage")
            .join("state.vscdb");
        if let Some(c) = inspect_sqlite_db("VS Code", &vscode_global) {
            if c.freelist_bytes >= MIN_RECLAIM_BYTES {
                items.push(c);
            }
        }
        collect_named_files_in_profiles(
            &ra.join("Code").join("User").join("workspaceStorage"),
            &["state.vscdb"],
            "VS Code",
            &mut items,
        );
        collect_named_files_in_profiles(
            &ra.join("discord"),
            &["Cache.sqlite", "storage.sqlite"],
            "Discord",
            &mut items,
        );
    }

    items.sort_by_key(|c| std::cmp::Reverse(c.freelist_bytes));
    let total_bytes = items.iter().map(|c| c.size_bytes).sum();
    let estimated_reclaimable_bytes = items.iter().map(|c| c.freelist_bytes).sum();
    SqliteVacuumScanReport {
        total_databases: items.len(),
        total_bytes,
        estimated_reclaimable_bytes,
        items,
    }
}

fn vacuum_one_db(
    path: &Path,
    dry_run: bool,
    session_id: &str,
    data_dir: Option<&Path>,
) -> SqliteVacuumExecItem {
    let raw_path = path.to_string_lossy().to_string();
    if is_forbidden_db_name(path) {
        return SqliteVacuumExecItem {
            path: raw_path,
            ok: false,
            before_bytes: 0,
            after_bytes: 0,
            saved_bytes: 0,
            error: Some("Refusing to VACUUM protected credential/session database".to_string()),
        };
    }
    let canonical = match validate_sqlite_vacuum_path(path) {
        Ok(p) => p,
        Err(reason) => {
            return SqliteVacuumExecItem {
                path: raw_path,
                ok: false,
                before_bytes: 0,
                after_bytes: 0,
                saved_bytes: 0,
                error: Some(reason),
            };
        }
    };
    let raw_path = canonical.to_string_lossy().to_string();
    let meta = match fs::symlink_metadata(&canonical) {
        Ok(m) => m,
        Err(e) => {
            return SqliteVacuumExecItem {
                path: raw_path,
                ok: false,
                before_bytes: 0,
                after_bytes: 0,
                saved_bytes: 0,
                error: Some(e.to_string()),
            };
        }
    };
    let before_bytes = meta.len();
    // Check locks FIRST — an exclusively locked DB cannot be opened to read its magic header.
    let locks = inspect_locking_processes(&canonical);
    if !locks.is_empty() {
        let names = locks
            .iter()
            .map(|l| format!("{} (PID {})", l.app_name, l.pid))
            .collect::<Vec<_>>()
            .join(", ");
        return SqliteVacuumExecItem {
            path: raw_path,
            ok: false,
            before_bytes,
            after_bytes: before_bytes,
            saved_bytes: 0,
            error: Some(format!("Database is locked by: {names}")),
        };
    }
    if !has_sqlite_magic(&canonical) {
        return SqliteVacuumExecItem {
            path: raw_path,
            ok: false,
            before_bytes,
            after_bytes: before_bytes,
            saved_bytes: 0,
            error: Some("Target is not a valid local SQLite 3 database".to_string()),
        };
    }
    if has_nonempty_wal(&canonical) {
        return SqliteVacuumExecItem {
            path: raw_path,
            ok: false,
            before_bytes,
            after_bytes: before_bytes,
            saved_bytes: 0,
            error: Some("Database has an active WAL sidecar (-wal)".to_string()),
        };
    }

    if dry_run {
        let est = inspect_sqlite_db("Custom", &canonical)
            .map(|c| c.freelist_bytes)
            .unwrap_or(0);
        return SqliteVacuumExecItem {
            path: raw_path,
            ok: true,
            before_bytes,
            after_bytes: before_bytes.saturating_sub(est),
            saved_bytes: est,
            error: None,
        };
    }

    let _vac_lock = SQLITE_VACUUM_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let before_identity = query_file_identity(&canonical);

    // Open and run pre-VACUUM quick_check BEFORE creating a backup or mutating the database.
    // Failures here leave the database untouched and never trigger a backup overwrite (A04).
    let conn = match sqlite_ffi::Conn::open(&canonical, false) {
        Ok(c) => c,
        Err(err) => {
            return SqliteVacuumExecItem {
                path: raw_path,
                ok: false,
                before_bytes,
                after_bytes: before_bytes,
                saved_bytes: 0,
                error: Some(format!("Cannot open database for VACUUM: {err}")),
            };
        }
    };
    match conn.query_text("PRAGMA quick_check;") {
        Ok(pre) if pre.eq_ignore_ascii_case("ok") => {}
        Ok(pre) => {
            return SqliteVacuumExecItem {
                path: raw_path,
                ok: false,
                before_bytes,
                after_bytes: before_bytes,
                saved_bytes: 0,
                error: Some(format!(
                    "Pre-VACUUM quick_check failed (database untouched): {pre}"
                )),
            };
        }
        Err(err) => {
            return SqliteVacuumExecItem {
                path: raw_path,
                ok: false,
                before_bytes,
                after_bytes: before_bytes,
                saved_bytes: 0,
                error: Some(format!(
                    "Pre-VACUUM quick_check error (database untouched): {err}"
                )),
            };
        }
    }

    // Unique per-attempt recovery backup path created via SQLite's consistent online
    // `VACUUM INTO` snapshot (never raw fs::copy of a live DB) and validated with quick_check (A04).
    let backup_path = PathBuf::from(format!(
        "{}.atlas-bak-{}-{}",
        canonical.display(),
        std::process::id(),
        journal::new_item_id()
    ));
    let backup_res = (|| -> Result<(), String> {
        let escaped = backup_path.to_string_lossy().replace('\'', "''");
        conn.exec(&format!("VACUUM INTO '{escaped}';"))
            .map_err(|e| format!("SQLite online backup (VACUUM INTO) failed: {e}"))?;
        let bf = OpenOptions::new()
            .write(true)
            .open(&backup_path)
            .map_err(|e| format!("open backup for sync failed: {e}"))?;
        bf.sync_all()
            .map_err(|e| format!("sync_all on backup failed: {e}"))?;
        drop(bf);
        let bak_conn = sqlite_ffi::Conn::open(&backup_path, true)
            .map_err(|e| format!("open backup for verification failed: {e}"))?;
        let bak_check = bak_conn
            .query_text("PRAGMA quick_check;")
            .map_err(|e| format!("backup quick_check failed: {e}"))?;
        if !bak_check.eq_ignore_ascii_case("ok") {
            return Err(format!("backup quick_check returned: {bak_check}"));
        }
        Ok(())
    })();
    if let Err(e) = backup_res {
        let _ = fs::remove_file(&backup_path);
        return SqliteVacuumExecItem {
            path: raw_path,
            ok: false,
            before_bytes,
            after_bytes: before_bytes,
            saved_bytes: 0,
            error: Some(format!("Failed to create verified SQLite backup: {e}")),
        };
    }

    let attempt = (|| -> Result<(), String> {
        conn.exec("VACUUM;")?;
        let post = conn.query_text("PRAGMA quick_check;")?;
        if !post.eq_ignore_ascii_case("ok") {
            return Err(format!("Post-VACUUM quick_check failed: {post}"));
        }
        Ok(())
    })();
    drop(conn);

    if let Err(err) = attempt {
        // Refuse automatic rollback unless BOTH before & current identities are verified equal
        // and no locks exist; otherwise preserve backup and report uncertain state (A04).
        let current_identity = query_file_identity(&canonical);
        let current_locks = inspect_locking_processes(&canonical);
        let msg = if !can_safely_rollback(
            before_identity,
            current_identity,
            current_locks.is_empty(),
        ) {
            format!(
                "VACUUM failed ({err}); refused automatic rollback because database identity could not be verified as unchanged or is locked — verified backup preserved at '{}'",
                backup_path.display()
            )
        } else {
            let restored = fs::copy(&backup_path, &canonical)
                .and_then(|_| {
                    OpenOptions::new()
                        .write(true)
                        .open(&canonical)
                        .and_then(|f| f.sync_all())
                })
                .is_ok();
            if restored {
                let _ = fs::remove_file(&backup_path);
                format!("VACUUM failed ({err}); original database restored from backup")
            } else {
                format!(
                    "VACUUM failed ({err}); restore failed — backup preserved at '{}'",
                    backup_path.display()
                )
            }
        };
        return SqliteVacuumExecItem {
            path: raw_path,
            ok: false,
            before_bytes,
            after_bytes: before_bytes,
            saved_bytes: 0,
            error: Some(msg),
        };
    }

    let after_bytes = fs::metadata(&canonical)
        .map(|m| m.len())
        .unwrap_or(before_bytes);
    let saved_bytes = before_bytes.saturating_sub(after_bytes);
    let _ = fs::remove_file(&backup_path);

    if let Some(dd) = data_dir {
        let _ = journal::append_record(
            dd,
            &JournalRecord {
                item_id: journal::new_item_id(),
                session_id: session_id.to_string(),
                timestamp: journal::now_rfc3339(),
                action_kind: "sqlite_vacuum".to_string(),
                original_path: raw_path.clone(),
                size: saved_bytes,
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: None,
                restored_item_id: None,
            },
        );
    }

    SqliteVacuumExecItem {
        path: raw_path,
        ok: true,
        before_bytes,
        after_bytes,
        saved_bytes,
        error: None,
    }
}

/// Contract-aligned safe batch `VACUUM` executor.
pub fn execute_sqlite_vacuum(
    paths: &[PathBuf],
    dry_run: bool,
    data_dir: Option<&Path>,
) -> SqliteVacuumExecReport {
    let session_id = journal::new_session_id();
    let mut items = Vec::with_capacity(paths.len());
    let mut vacuumed_count = 0usize;
    let mut reclaimed_bytes = 0u64;

    for p in paths {
        let item = vacuum_one_db(p, dry_run, &session_id, data_dir);
        if item.ok {
            vacuumed_count += 1;
            reclaimed_bytes = reclaimed_bytes.saturating_add(item.saved_bytes);
        }
        items.push(item);
    }

    let ok = items.iter().all(|i| i.ok);

    SqliteVacuumExecReport {
        ok,
        dry_run,
        session_id,
        vacuumed_count,
        reclaimed_bytes,
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_and_vacuums_bloated_sqlite_db_and_blocks_auth_dbs() {
        let root = std::env::temp_dir().join(format!(
            "atlas_sql_vac_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        let data_dir = root.join("data");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let db_path = root.join("cache.sqlite");
        use crate::journal::journal_sqlite::imp::{sqlite3_close, sqlite3_open_v2, Sqlite3};
        let c_db = std::ffi::CString::new(db_path.to_string_lossy().as_bytes()).unwrap();
        let mut raw: *mut Sqlite3 = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                sqlite3_open_v2(
                    c_db.as_ptr(),
                    &mut raw,
                    0x0000_0002 | 0x0000_0004,
                    std::ptr::null(),
                )
            },
            0
        );
        unsafe { sqlite3_close(raw) };

        let conn = sqlite_ffi::Conn::open(&db_path, false).unwrap();
        conn.exec("CREATE TABLE items(id INTEGER PRIMARY KEY, blob TEXT);")
            .unwrap();
        conn.exec("BEGIN;").unwrap();
        let big = "x".repeat(4096);
        let ins = format!("INSERT INTO items(blob) VALUES('{big}');");
        for _ in 0..80 {
            conn.exec(&ins).unwrap();
        }
        conn.exec("COMMIT;").unwrap();
        conn.exec("DELETE FROM items WHERE id > 5;").unwrap();
        drop(conn);

        let auth_db = root.join("Login Data");
        fs::copy(&db_path, &auth_db).unwrap();

        let scan = scan_sqlite_dbs_in_roots(std::slice::from_ref(&root));
        assert_eq!(scan.total_databases, 1);
        assert!(scan.estimated_reclaimable_bytes > 0);
        assert!(!scan.items[0].locked);

        let exec = execute_sqlite_vacuum(&[auth_db, db_path.clone()], false, Some(&data_dir));
        assert!(!exec.items[0].ok);
        assert!(exec.items[1].ok);
        assert!(exec.reclaimed_bytes > 0);
        assert!(exec.items[1].after_bytes < exec.items[1].before_bytes);
        assert!(!PathBuf::from(format!("{}.atlas-bak", db_path.display())).exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_vacuum_when_locked_exclusively() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::temp_dir().join(format!(
            "atlas_sql_lock_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db_path = root.join("locked.sqlite");
        let mut bytes = SQLITE_MAGIC.to_vec();
        bytes.resize(4096, 0);
        fs::write(&db_path, &bytes).unwrap();

        let _lock = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&db_path)
            .unwrap();

        let res = execute_sqlite_vacuum(&[db_path], false, None);
        assert!(!res.ok, "report.ok must be false when all items fail");
        assert_eq!(res.vacuumed_count, 0);
        assert!(res.items[0].error.as_deref().unwrap().contains("locked"));

        drop(_lock);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn allows_non_auth_browser_history_db_while_blocking_auth_dbs() {
        let root = std::env::temp_dir().join(format!(
            "atlas_sql_browser_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        let profile = root
            .join("Google")
            .join("Chrome")
            .join("User Data")
            .join("Default");
        fs::create_dir_all(&profile).unwrap();

        let history = profile.join("History");
        let login = profile.join("Login Data");
        fs::write(&history, SQLITE_MAGIC).unwrap();
        fs::write(&login, SQLITE_MAGIC).unwrap();

        assert!(
            validate_sqlite_vacuum_path(&history).is_ok(),
            "allowlisted non-auth Chrome History DB should pass VACUUM validator"
        );
        assert!(
            validate_sqlite_vacuum_path(&login).is_err(),
            "credential DB Login Data must remain blocked"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_protected_system_and_ai_agent_sqlite_paths() {
        assert!(
            validate_sqlite_vacuum_path(Path::new(r"C:\Windows\System32\test.sqlite")).is_err()
        );
        if let Some(home) = env::var_os("USERPROFILE").map(PathBuf::from) {
            assert!(
                validate_sqlite_vacuum_path(&home.join(".claude").join("data.sqlite")).is_err()
            );
            assert!(validate_sqlite_vacuum_path(&home.join(".codex").join("data.sqlite")).is_err());
        }
    }

    #[test]
    fn refuses_automatic_rollback_when_identity_missing_or_mismatched() {
        assert!(!can_safely_rollback(None, Some((1, 42)), true));
        assert!(!can_safely_rollback(None, None, true));
        assert!(!can_safely_rollback(Some((1, 42)), None, true));
        assert!(!can_safely_rollback(Some((1, 42)), Some((1, 99)), true));
        assert!(!can_safely_rollback(Some((1, 42)), Some((1, 42)), false));
        assert!(can_safely_rollback(Some((1, 42)), Some((1, 42)), true));
    }
}
