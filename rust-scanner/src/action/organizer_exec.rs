//! Native non-overwriting file organizer execution (#123):
//! - `build_organizer_plan`: groups top-level files by `category` or `date` (`YYYY-MM`).
//! - `execute_organizer_plan`: moves via Win32 `MoveFileExW(from, collision_free_to, 0)` (NEVER
//!   overwrites!), auto-renaming collisions to `name (1).ext`, and logs `organize_move` to
//!   `journal.jsonl` for 1-click Undo via `journal::restore_items`.

use crate::action::{generate_plan_id, PlannedItem, StoredPlan};
use crate::journal::{self, JournalRecord};
use crate::platform::is_reparse_or_symlink;
use crate::safety::{check_path_syntactic, to_win32_path, to_win32_wide_null};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, UNIX_EPOCH};

const MAX_ORGANIZER_PLANS: usize = 64;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrganizerMovePreview {
    pub id: String,
    pub from: String,
    pub to: String,
    pub size_bytes: u64,
    pub blocked_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrganizerPlanResponse {
    pub plan_id: String,
    pub moves: Vec<OrganizerMovePreview>,
}

#[derive(Clone, Debug)]
struct PlannedMoveEntry {
    from: String,
    to: String,
    size_bytes: u64,
    mtime: Option<u64>,
    blocked_reason: Option<String>,
}

type OrganizerDestMap = Mutex<HashMap<String, (Instant, HashMap<String, PlannedMoveEntry>)>>;

static ORGANIZER_DEST_MAP: OnceLock<OrganizerDestMap> = OnceLock::new();

fn dest_map() -> &'static OrganizerDestMap {
    ORGANIZER_DEST_MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn store_plan_moves(plan_id: &str, moves: HashMap<String, PlannedMoveEntry>) {
    let mut map = dest_map().lock().unwrap_or_else(|e| e.into_inner());
    if map.len() >= MAX_ORGANIZER_PLANS {
        if let Some(oldest) = map
            .iter()
            .min_by_key(|(_, (ts, _))| *ts)
            .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
    }
    map.insert(plan_id.to_string(), (Instant::now(), moves));
}

fn lookup_plan_moves(plan_id: &str) -> Option<HashMap<String, PlannedMoveEntry>> {
    let mut map = dest_map().lock().unwrap_or_else(|e| e.into_inner());
    let (created, entries) = map.remove(plan_id)?;
    if created.elapsed() > crate::action::PLAN_TTL {
        return None;
    }
    Some(entries)
}

fn classify_extension_bucket(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" | "rtf" => {
            "Documents"
        }
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "heic" | "avif" | "tiff" => {
            "Images"
        }
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" => "Video",
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "opus" => "Audio",
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" => "Archives",
        "exe" | "msi" | "msix" | "appx" => "Installers",
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "java" | "c" | "cpp" | "h" | "json"
        | "toml" | "yaml" | "yml" | "sql" | "sh" | "ps1" => "Code",
        _ => "Other",
    }
}

fn date_bucket(meta: &fs::Metadata) -> String {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| DateTime::<Utc>::from_timestamp(d.as_secs() as i64, 0))
        .map(|dt| dt.format("%Y-%m").to_string())
        .unwrap_or_else(|| "Unknown-Date".to_string())
}

fn is_cloud_placeholder(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    let attrs = meta.file_attributes();
    (attrs & (0x0000_1000 | 0x0004_0000 | 0x0040_0000)) != 0
}

fn validate_organizer_root(root: &Path) -> Result<(), String> {
    let raw = root.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') || crate::safety::has_path_traversal(&raw) {
        return Err("Invalid organizer root directory".to_string());
    }
    if !root.is_absolute() {
        return Err("Organizer root must be an absolute path".to_string());
    }
    // Note: Downloads/Documents/Desktop are *expected* organizer roots, so only reject
    // drive roots, Windows/system directories, profile root, and AI-agent data directories.
    if let Some(reason) = check_path_syntactic(&raw) {
        if reason.code != "protected_known_folder" {
            return Err(format!("Blocked organizer root: {}", reason.message));
        }
    }
    let meta = fs::symlink_metadata(to_win32_path(root))
        .map_err(|e| format!("Organizer root '{}' is inaccessible: {e}", root.display()))?;
    if !meta.is_dir() || is_reparse_or_symlink(&meta) {
        return Err("Organizer root must be a regular non-reparse directory".to_string());
    }
    Ok(())
}

/// Computes a collision-free destination path: returns `target` if unused, otherwise
/// `stem (1).ext`, `stem (2).ext`, etc.
pub fn resolve_collision_free_dest(target: &Path) -> Result<PathBuf, String> {
    if fs::symlink_metadata(to_win32_path(target)).is_err() {
        return Ok(target.to_path_buf());
    }
    let parent = target
        .parent()
        .ok_or_else(|| format!("Invalid destination '{}'", target.display()))?;
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = target.extension().map(|e| e.to_string_lossy().to_string());

    for n in 1..=10_000usize {
        let name = match &ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let cand = parent.join(name);
        if fs::symlink_metadata(to_win32_path(&cand)).is_err() {
            return Ok(cand);
        }
    }
    Err(format!(
        "Could not find a collision-free filename for '{}'",
        target.display()
    ))
}

/// Atomically moves `from` -> `to` WITHOUT overwriting (`MoveFileExW` with flags = `0`).
pub(crate) fn move_file_no_overwrite(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(to_win32_path(parent)).map_err(|e| {
            format!(
                "Failed to create destination folder '{}': {e}",
                parent.display()
            )
        })?;
    }
    if fs::symlink_metadata(to_win32_path(to)).is_ok() {
        return Err(format!(
            "Refusing to overwrite existing file '{}'",
            to.display()
        ));
    }
    let src_w = to_win32_wide_null(from);
    let dst_w = to_win32_wide_null(to);
    // Flags = 0 strictly forbids MOVEFILE_REPLACE_EXISTING.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), 0)
    };
    if ok == 0 {
        return Err(format!(
            "MoveFileExW failed for '{}' -> '{}': {}",
            from.display(),
            to.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

pub fn build_organizer_plan(
    root: &Path,
    mode: &str,
    data_dir: &Path,
) -> Result<(StoredPlan, OrganizerPlanResponse), String> {
    validate_organizer_root(root)?;
    let use_date = match mode.trim().to_ascii_lowercase().as_str() {
        "category" => false,
        "date" => true,
        other => {
            return Err(format!(
                "Unsupported organizer mode '{other}' (use 'category' or 'date')"
            ))
        }
    };

    let plan_id = generate_plan_id();
    let rd = fs::read_dir(to_win32_path(root))
        .map_err(|e| format!("Cannot read '{}': {e}", root.display()))?;

    let mut previews = Vec::new();
    let mut stored_items = Vec::new();
    let mut dest_entries = HashMap::new();
    let mut idx = 0usize;

    let safety_ctx = crate::safety::SafetyContext {
        data_dir: Some(data_dir.to_path_buf()),
        settings_dir: Some(data_dir.to_path_buf()),
        ..crate::safety::SafetyContext::default()
    };

    for entry in rd.flatten() {
        let from_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(to_win32_path(&from_path)) else {
            continue;
        };
        if meta.is_dir() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        idx += 1;
        let id = format!("org_{idx}");
        let bucket = if use_date {
            date_bucket(&meta)
        } else {
            classify_extension_bucket(&from_path).to_string()
        };
        let to_path = root.join(&bucket).join(&file_name);
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());

        let blocked_reason = if is_reparse_or_symlink(&meta) {
            Some("Reparse point or symlink skipped for safety".to_string())
        } else if is_cloud_placeholder(&meta) {
            Some("Cloud placeholder skipped to avoid hydration".to_string())
        } else if let Err(reason) =
            crate::safety::check_deletable_with_context(&from_path, &safety_ctx)
        {
            Some(reason.message)
        } else if crate::settings::check_user_exclusions(&from_path, data_dir).is_err() {
            Some("Excluded by user settings".to_string())
        } else {
            None
        };

        let from_str = from_path.to_string_lossy().to_string();
        let to_str = to_path.to_string_lossy().to_string();
        let size_bytes = meta.len();

        dest_entries.insert(
            id.clone(),
            PlannedMoveEntry {
                from: from_str.clone(),
                to: to_str.clone(),
                size_bytes,
                mtime,
                blocked_reason: blocked_reason.clone(),
            },
        );
        stored_items.push(PlannedItem {
            id: id.clone(),
            kind: "organize_move".to_string(),
            label: file_name,
            target: from_str.clone(),
            size_mb: (size_bytes as f64) / 1_048_576.0,
            reason: format!("Move to {bucket}"),
            risk: "moderate".to_string(),
            category: bucket,
            excluded_by_rule: blocked_reason.is_some(),
            exists_live: true,
            blocked_reason: blocked_reason.clone(),
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: Some(size_bytes),
            snapshot_mtime_secs: mtime,
            duplicate_proof: None,
        });
        previews.push(OrganizerMovePreview {
            id,
            from: from_str,
            to: to_str,
            size_bytes,
            blocked_reason,
        });
    }

    store_plan_moves(&plan_id, dest_entries);

    let stored = StoredPlan {
        plan_id: plan_id.clone(),
        section: "organizer".to_string(),
        prompt: format!("organize:{mode}:{}", root.display()),
        created_at: Instant::now(),
        items: stored_items,
        policy_revision: None,
        evidence: HashMap::new(),
        danger_challenge: None,
    };

    Ok((
        stored,
        OrganizerPlanResponse {
            plan_id,
            moves: previews,
        },
    ))
}

fn verify_audit_writable(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Audit data directory unavailable (fail-closed): {e}"))?;
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("journal.jsonl"))
        .map_err(|e| format!("Audit journal is not writable (fail-closed): {e}"))?;
    Ok(())
}

pub fn execute_organizer_plan(
    data_dir: &Path,
    plan_id: &str,
    item_ids: &[String],
    confirmed: bool,
) -> Result<Value, String> {
    if !confirmed {
        return Err("Explicit confirmation (confirmed: true) is required".to_string());
    }
    verify_audit_writable(data_dir)?;
    let entries = lookup_plan_moves(plan_id)
        .ok_or_else(|| "Organizer plan not found or expired".to_string())?;
    let session_id = journal::new_session_id();
    let mut moved = Vec::new();
    let mut failed = Vec::new();

    let safety_ctx = crate::safety::SafetyContext {
        data_dir: Some(data_dir.to_path_buf()),
        settings_dir: Some(data_dir.to_path_buf()),
        ..crate::safety::SafetyContext::default()
    };

    for item_id in item_ids {
        let Some(entry) = entries.get(item_id.trim()) else {
            failed.push(json!({"id": item_id, "error": "Unknown plan item"}));
            continue;
        };
        if let Some(ref reason) = entry.blocked_reason {
            failed.push(json!({"id": item_id, "from": entry.from, "error": reason}));
            continue;
        }
        let from_path = PathBuf::from(&entry.from);
        // TOCTOU re-verification before moving (size, mtime, type, and safety — A42).
        let Ok(live_meta) = fs::symlink_metadata(to_win32_path(&from_path)) else {
            failed.push(
                json!({"id": item_id, "from": entry.from, "error": "Source file no longer exists"}),
            );
            continue;
        };
        if is_reparse_or_symlink(&live_meta) || !live_meta.is_file() {
            failed.push(json!({"id": item_id, "from": entry.from, "error": "Reparse point or non-regular file blocked"}));
            continue;
        }
        if is_cloud_placeholder(&live_meta) {
            failed.push(
                json!({"id": item_id, "from": entry.from, "error": "Cloud placeholder skipped"}),
            );
            continue;
        }
        let live_mtime = live_meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        if live_meta.len() != entry.size_bytes || live_mtime != entry.mtime {
            failed.push(json!({
                "id": item_id,
                "from": entry.from,
                "error": "Source file size or modification time changed since preview; build a new organizer plan"
            }));
            continue;
        }
        if let Err(reason) = crate::safety::check_deletable_with_context(&from_path, &safety_ctx) {
            failed.push(json!({"id": item_id, "from": entry.from, "error": reason.message}));
            continue;
        }
        let desired_to = PathBuf::from(&entry.to);
        let actual_to = match resolve_collision_free_dest(&desired_to) {
            Ok(p) => p,
            Err(e) => {
                failed.push(json!({"id": item_id, "from": entry.from, "error": e}));
                continue;
            }
        };
        let renamed = actual_to != desired_to;
        match move_file_no_overwrite(&from_path, &actual_to) {
            Ok(()) => {
                let actual_to_str = actual_to.to_string_lossy().to_string();
                let j_item_id = journal::new_item_id();
                if let Err(je) = journal::append_record(
                    data_dir,
                    &JournalRecord {
                        item_id: j_item_id.clone(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "organize_move".to_string(),
                        original_path: entry.from.clone(),
                        size: entry.size_bytes,
                        mtime: entry.mtime,
                        plan_id: Some(plan_id.to_string()),
                        result: "ok".to_string(),
                        error: None,
                        restored_path: Some(actual_to_str.clone()),
                        restored_item_id: None,
                    },
                ) {
                    failed.push(json!({
                        "id": item_id,
                        "from": entry.from,
                        "to": actual_to_str,
                        "error": format!("File moved to '{}', but audit journal append failed: {je}", actual_to_str),
                    }));
                    continue;
                }
                moved.push(json!({
                    "id": item_id,
                    "item_id": j_item_id,
                    "from": entry.from,
                    "to": actual_to_str,
                    "renamed_on_conflict": renamed,
                    "size_bytes": entry.size_bytes,
                }));
            }
            Err(e) => {
                failed.push(json!({"id": item_id, "from": entry.from, "error": e}));
            }
        }
    }

    let ok = failed.is_empty() && (item_ids.is_empty() || !moved.is_empty());
    Ok(json!({
        "ok": ok,
        "session_id": session_id,
        "plan_id": plan_id,
        "moved_count": moved.len(),
        "failed_count": failed.len(),
        "moved": moved,
        "failed": failed,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "atlas_p3_org_{}_{}_{}",
            label,
            std::process::id(),
            journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn organizer_atomic_move_auto_renames_collision_and_restores_via_journal() {
        let root = temp_dir("move_undo");
        let data_dir = root.join("data");
        let inbox = root.join("inbox");
        fs::create_dir_all(&inbox).unwrap();

        let src = inbox.join("report.pdf");
        fs::write(&src, b"original report bytes").unwrap();

        // Pre-populate conflicting destination file that must NEVER be overwritten.
        let docs_dir = inbox.join("Documents");
        fs::create_dir_all(&docs_dir).unwrap();
        let existing_dst = docs_dir.join("report.pdf");
        fs::write(&existing_dst, b"existing file must stay intact").unwrap();

        let (_stored, plan) = build_organizer_plan(&inbox, "category", &data_dir).unwrap();
        assert_eq!(plan.moves.len(), 1);
        let move_id = plan.moves[0].id.clone();

        let res = execute_organizer_plan(&data_dir, &plan.plan_id, &[move_id], true).unwrap();
        assert_eq!(res["moved_count"], 1);
        assert_eq!(res["failed_count"], 0);
        let actual_to = PathBuf::from(res["moved"][0]["to"].as_str().unwrap());
        assert_eq!(actual_to, docs_dir.join("report (1).pdf"));
        assert_eq!(
            fs::read(&existing_dst).unwrap(),
            b"existing file must stay intact"
        );
        assert_eq!(fs::read(&actual_to).unwrap(), b"original report bytes");
        assert!(!src.exists());

        // 1-click Undo via journal::restore_items brings it back to original_path.
        let j_item_id = res["moved"][0]["item_id"].as_str().unwrap().to_string();
        let undo = journal::restore_items(&data_dir, None, Some(&[j_item_id])).unwrap();
        assert_eq!(undo.restored_count, 1, "undo results: {:?}", undo.results);
        assert_eq!(undo.failed_count, 0);
        assert!(src.exists());
        assert_eq!(fs::read(&src).unwrap(), b"original report bytes");
        assert!(!actual_to.exists());
        assert_eq!(
            fs::read(&existing_dst).unwrap(),
            b"existing file must stay intact"
        );

        // Single-use plan consumption: replay must fail.
        assert!(execute_organizer_plan(&data_dir, &plan.plan_id, &[], true).is_err());

        // Protected file (.rvt) must be blocked by safety::check_deletable_with_context.
        let secret = inbox.join("model.rvt");
        fs::write(&secret, b"revit model").unwrap();
        let (_s2, plan2) = build_organizer_plan(&inbox, "category", &data_dir).unwrap();
        let rvt_item = plan2
            .moves
            .iter()
            .find(|m| m.from.ends_with("model.rvt"))
            .unwrap();
        assert!(rvt_item.blocked_reason.is_some());
        let res2 = execute_organizer_plan(
            &data_dir,
            &plan2.plan_id,
            std::slice::from_ref(&rvt_item.id),
            true,
        )
        .unwrap();
        assert_eq!(res2["ok"], false);
        assert_eq!(res2["moved_count"], 0);
        assert_eq!(res2["failed_count"], 1);
        assert!(secret.exists());

        // Source modified after preview must be rejected (A42).
        let mutable = inbox.join("notes.txt");
        fs::write(&mutable, b"v1").unwrap();
        let (_s3, plan3) = build_organizer_plan(&inbox, "category", &data_dir).unwrap();
        let note_item = plan3
            .moves
            .iter()
            .find(|m| m.from.ends_with("notes.txt"))
            .unwrap();
        fs::write(&mutable, b"v2 modified after preview!").unwrap();
        let res3 = execute_organizer_plan(
            &data_dir,
            &plan3.plan_id,
            std::slice::from_ref(&note_item.id),
            true,
        )
        .unwrap();
        assert_eq!(res3["ok"], false);
        assert_eq!(res3["moved_count"], 0);
        assert_eq!(res3["failed_count"], 1);
        assert!(mutable.exists());

        let _ = fs::remove_dir_all(&root);
    }
}
