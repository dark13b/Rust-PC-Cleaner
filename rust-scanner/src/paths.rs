use serde_json::Value;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static PORTABLE_MODE: AtomicBool = AtomicBool::new(false);

/// Marker filename adjacent to `atlas.exe` that automatically activates portable mode.
pub const PORTABLE_MARKER_FILE: &str = "atlas.portable";

/// Enables or disables process-wide portable storage mode (`--portable`).
pub fn set_portable_mode(enabled: bool) {
    PORTABLE_MODE.store(enabled, Ordering::Relaxed);
}

/// Returns whether portable mode is active (via `--portable` or `atlas.portable` marker).
pub fn is_portable_mode() -> bool {
    if PORTABLE_MODE.load(Ordering::Relaxed) {
        return true;
    }
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(PORTABLE_MARKER_FILE).exists()))
        .unwrap_or(false)
}

/// Pure testable data directory resolver.
/// Priority:
/// 1. Explicit `portable_flag == true` -> `<exe_dir>/atlas-data` (or `./atlas-data`).
/// 2. `ATLAS_DATA_DIR` environment variable if set and non-empty.
/// 3. Portable auto-detection: `<exe_dir>/atlas.portable` marker file OR `<exe_dir>/atlas-data` dir exists.
/// 4. `%LOCALAPPDATA%\ATLAS\data` on Windows.
/// 5. Fallback: `<exe_dir>/atlas-data` or `./atlas-data`.
pub fn resolve_data_dir_with(
    portable_flag: bool,
    env_data_dir: Option<&str>,
    exe_dir: Option<&Path>,
    local_app_data: Option<&str>,
) -> PathBuf {
    let exe_portable = exe_dir.map(|d| d.join("atlas-data"));

    if portable_flag {
        return exe_portable.unwrap_or_else(|| PathBuf::from("atlas-data"));
    }

    if let Some(env_dir) = env_data_dir {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    if let Some(dir) = exe_dir {
        if dir.join(PORTABLE_MARKER_FILE).exists() || dir.join("atlas-data").exists() {
            return dir.join("atlas-data");
        }
    }

    if let Some(local) = local_app_data {
        let trimmed = local.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("ATLAS").join("data");
        }
    }

    exe_portable.unwrap_or_else(|| PathBuf::from("atlas-data"))
}

/// Resolve a writable ATLAS data directory.
/// Automatically creates `data/` and `data/snapshots/`.
pub fn resolve_data_dir(portable: bool) -> PathBuf {
    let dir = resolve_data_dir_path(portable);
    let _ = ensure_data_dirs(&dir);
    dir
}

pub fn resolve_data_dir_path(portable: bool) -> PathBuf {
    let effective_portable = portable || PORTABLE_MODE.load(Ordering::Relaxed);
    let env_dir = env::var("ATLAS_DATA_DIR").ok();
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let local_app_data = env::var("LOCALAPPDATA").ok();
    resolve_data_dir_with(
        effective_portable,
        env_dir.as_deref(),
        exe_dir.as_deref(),
        local_app_data.as_deref(),
    )
}

/// Legacy CLI data directory resolution (for `atlas-scanner` and `atlas_action` CLI compatibility).
/// Uses `ATLAS_DATA_DIR` if set, otherwise walks up from `target/release/<bin>.exe` to repo `data/`,
/// falling back to `resolve_data_dir(false)`.
pub fn resolve_legacy_cli_data_dir() -> PathBuf {
    if is_portable_mode() {
        return resolve_data_dir(true);
    }
    if let Ok(env_dir) = env::var("ATLAS_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            let _ = ensure_data_dirs(&p);
            return p;
        }
    }

    if let Ok(exe) = env::current_exe() {
        if let Some(root) = exe
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
        {
            if root.join("rust-scanner").exists() || root.join("data").exists() {
                let d = root.join("data");
                if ensure_data_dirs(&d).is_ok() {
                    return d;
                }
            }
        }
    }

    resolve_data_dir(false)
}

pub fn ensure_data_dirs(data_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    fs::create_dir_all(data_dir.join("snapshots"))?;
    Ok(())
}

/// Ensures `data_dir` exists and is writable, failing with a clear error if read-only.
pub fn ensure_writable_data_dir(data_dir: &Path) -> std::io::Result<()> {
    ensure_data_dirs(data_dir)?;
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let probe = data_dir.join(format!(".atlas_write_probe_{}_{}", std::process::id(), seq));
    let mut f = fs::File::create(&probe).map_err(|e| {
        std::io::Error::new(
            e.kind(),
            format!(
                "ATLAS data directory '{}' is not writable (check permissions or read-only media): {}",
                data_dir.display(),
                e
            ),
        )
    })?;
    f.write_all(b"ok")?;
    drop(f);
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// Crash-safe atomic file replacement without a remove-before-rename data-loss window.
/// Uses Win32 `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on Windows
/// and atomic `fs::rename` on Unix.
pub fn atomic_replace_file(src_tmp: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };

        let src_wide: Vec<u16> = src_tmp
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_wide: Vec<u16> = dst
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            MoveFileExW(
                PCWSTR(src_wide.as_ptr()),
                PCWSTR(dst_wide.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(|_| std::io::Error::last_os_error())
    }
    #[cfg(not(windows))]
    {
        fs::rename(src_tmp, dst)
    }
}

/// Safely read a JSON file, returning `None` if missing or malformed.
pub fn safe_read_json(path: &Path) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Atomically write JSON via a same-directory temp file, flush/sync, then rename.
pub fn atomic_write_json(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let fname = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "atlas".to_string());
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{}.{}.{}.{}.tmp", fname, pid, nanos, seq));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(&bytes)?;
        f.flush()?;
        let _ = f.sync_all();
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    if let Err(e) = atomic_replace_file(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn atomic_write_and_read_roundtrip() {
        let base = env::temp_dir().join(format!("atlas_paths_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        ensure_data_dirs(&base).expect("create dirs");
        assert!(base.join("snapshots").is_dir());

        let target = base.join("test.json");
        atomic_write_json(&target, &json!({"ok": true, "n": 42})).expect("write json");
        let parsed = safe_read_json(&target).expect("read json");
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["n"], 42);

        // Overwrite atomically via MoveFileExW
        atomic_write_json(&target, &json!({"ok": true, "n": 99})).expect("overwrite json");
        let parsed2 = safe_read_json(&target).expect("read json 2");
        assert_eq!(parsed2["n"], 99);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_data_dir_handles_standard_portable_flag_and_marker_file() {
        let base = env::temp_dir().join(format!("atlas_portable_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let exe_dir = base.join("usb_bin");
        let local_app = base.join("local_app");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&local_app).unwrap();

        let local_str = local_app.to_string_lossy().to_string();

        // Standard mode: uses LOCALAPPDATA\ATLAS\data
        let std_dir = resolve_data_dir_with(false, None, Some(&exe_dir), Some(&local_str));
        assert_eq!(std_dir, local_app.join("ATLAS").join("data"));

        // Explicit --portable flag: uses <exe_dir>/atlas-data even if LOCALAPPDATA is set
        let flag_dir = resolve_data_dir_with(true, None, Some(&exe_dir), Some(&local_str));
        assert_eq!(flag_dir, exe_dir.join("atlas-data"));

        // Marker file `atlas.portable` next to exe activates portable mode automatically
        fs::write(exe_dir.join(PORTABLE_MARKER_FILE), "").unwrap();
        let marker_dir = resolve_data_dir_with(false, None, Some(&exe_dir), Some(&local_str));
        assert_eq!(marker_dir, exe_dir.join("atlas-data"));

        // Writable check succeeds on writable portable directory
        ensure_writable_data_dir(&marker_dir).expect("portable dir should be writable");
        assert!(marker_dir.join("snapshots").is_dir());

        let _ = fs::remove_dir_all(&base);
    }
}
