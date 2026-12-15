use serde_json::Value;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Resolve a writable ATLAS data directory.
/// Priority:
/// 1. `ATLAS_DATA_DIR` environment variable if set and non-empty.
/// 2. Portable mode: `<exe_dir>/atlas-data` if `portable == true` or it already exists.
/// 3. `%LOCALAPPDATA%\ATLAS\data` on Windows.
/// 4. Fallback: `./atlas-data`.
///
/// Automatically creates `data/` and `data/snapshots/`.
pub fn resolve_data_dir(portable: bool) -> PathBuf {
    let dir = resolve_data_dir_path(portable);
    let _ = ensure_data_dirs(&dir);
    dir
}

pub fn resolve_data_dir_path(portable: bool) -> PathBuf {
    if let Ok(env_dir) = env::var("ATLAS_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    let exe_portable = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("atlas-data")));

    if portable {
        if let Some(p) = exe_portable {
            return p;
        }
        return PathBuf::from("atlas-data");
    }

    if let Some(ref p) = exe_portable {
        if p.exists() {
            return p.clone();
        }
    }

    if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
        let trimmed = local_app_data.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("ATLAS").join("data");
        }
    }

    exe_portable.unwrap_or_else(|| PathBuf::from("atlas-data"))
}

/// Legacy CLI data directory resolution (for `atlas-scanner` and `atlas_action` CLI compatibility).
/// Uses `ATLAS_DATA_DIR` if set, otherwise walks up from `target/release/<bin>.exe` to repo `data/`,
/// falling back to `resolve_data_dir(false)`.
pub fn resolve_legacy_cli_data_dir() -> PathBuf {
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

    // On Windows, fs::rename replaces existing files on modern NTFS in Rust std,
    // but if a brief lock occurs we fall back to remove + rename cleanly.
    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            let _ = fs::remove_file(path);
            if let Err(e2) = fs::rename(&tmp_path, path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(e2);
            }
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(rename_err);
        }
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

        // Overwrite atomically
        atomic_write_json(&target, &json!({"ok": true, "n": 99})).expect("overwrite json");
        let parsed2 = safe_read_json(&target).expect("read json 2");
        assert_eq!(parsed2["n"], 99);

        let _ = fs::remove_dir_all(&base);
    }
}
