//! Path-scoped receipts for effects whose result may be uncertain after a crash.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

/// Run an effect only after its path-specific intent has been flushed. An error
/// leaves the active receipt in place because the effect may have occurred.
/// A successful effect is released only after its outcome has been flushed and
/// the receipt has been moved to the retained archive.
pub(crate) fn with_receipt<F>(
    data_dir: Option<&Path>,
    operation: &str,
    path: &str,
    effect: F,
) -> Result<(), String>
where
    F: FnOnce() -> Result<(), String>,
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
        Err(e) => {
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
}
