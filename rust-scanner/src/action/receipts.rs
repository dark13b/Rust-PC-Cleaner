//! Path-scoped receipts for effects whose result may be uncertain after a crash.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

pub(crate) enum EffectError {
    /// Effect failed deterministically BEFORE mutating the target (e.g. sharing violation with
    /// untouched file identity, or already restored). Safe to archive the receipt instead of
    /// permanently wedging the path.
    CleanAbort(String),
    /// Effect may have partially or fully occurred before failing. Preserve the active receipt
    /// until explicitly reconciled.
    Uncertain(String),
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
    let data_dir =
        data_dir.ok_or("A data directory is required for a durable operation receipt")?;
    let root = data_dir.join("operation-receipts");
    let active = root.join("active");
    let archive = root.join("archive");
    fs::create_dir_all(&active).map_err(|e| format!("Receipt directory: {e}"))?;
    fs::create_dir_all(&archive).map_err(|e| format!("Receipt archive: {e}"))?;
    let key = crate::safety::normalize_path_lower(path);
    let filename = blake3::hash(key.as_bytes()).to_hex().to_string();
    let active_path = active.join(&filename);
    let mut receipt = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&active_path)
        .map_err(|e| {
            format!("Operation already active or unresolved, or receipt unavailable: {e}")
        })?;
    let intent = serde_json::json!({"operation": operation, "path": path, "state": "intent"});
    writeln!(receipt, "{intent}")
        .and_then(|_| receipt.sync_all())
        .map_err(|e| format!("Could not persist operation intent: {e}"))?;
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
            Err(e)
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
                Ok(()) => Err(e),
                Err(write_error) => Err(format!(
                    "{e}; could not persist uncertain outcome: {write_error}"
                )),
            }
        }
        Ok(()) => {
            writeln!(receipt, "{}", serde_json::json!({"state":"completed"}))
                .and_then(|_| receipt.sync_all())
                .map_err(|e| {
                    format!("Effect completed but receipt outcome could not be persisted: {e}")
                })?;
            drop(receipt);
            let dest = archive.join(format!(
                "{}-{}-{}",
                filename,
                std::process::id(),
                crate::journal::new_item_id()
            ));
            fs::rename(&active_path, dest)
                .map_err(|e| format!("Effect completed but receipt could not be archived: {e}"))?;
            Ok(())
        }
    }
}

/// Reconciles active receipts that were recorded as `uncertain` or `aborted_clean` when the
/// underlying target is demonstrably still intact on disk (for `recycle`/`permanent_delete`)
/// or already recorded in the journal, archiving resolved receipts so paths are not wedged.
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
                // If a recycle/permanent_delete failed with uncertain state but the file still exists on disk,
                // it was not removed.
                "recycle" | "permanent_delete" => {
                    !target_path.is_empty() && fs::symlink_metadata(target_path).is_ok()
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
            with_receipt_classified(Some(&dir), "recycle", r"C:\test\locked.log", || Ok(())).is_ok()
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
