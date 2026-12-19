//! Two-phase verified cold archive (#105):
//! 1. `copy_and_verify`: copies sources to `<destination_root>\ATLAS_Archive_<ticket_id>\...`,
//!    computes BLAKE3 hashes, reads back every destination file to verify 100% match, writes
//!    `archive_manifest.json`, and persists a ticket under `<data_dir>\archive-tickets\`.
//! 2. `recycle_verified_sources`: re-verifies 100% of destination AND source files against the
//!    manifest's BLAKE3 hashes and sizes; any mismatch aborts immediately with 0 source deletions.

use crate::action::recycle_paths_with_journal;
use crate::journal::{self, JournalRecord};
use crate::platform::is_reparse_or_symlink;
use crate::safety::{check_path_syntactic, normalize_path_lower, to_win32_path};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const HASH_BUF_SIZE: usize = 64 * 1024;
const ARCHIVE_TICKETS_DIR: &str = "archive-tickets";
const MANIFEST_FILENAME: &str = "archive_manifest.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveManifestEntry {
    pub source_path: String,
    pub dest_path: String,
    pub relative_path: String,
    pub size_bytes: u64,
    pub blake3: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveManifest {
    pub archive_ticket_id: String,
    pub created_at: String,
    pub destination_root: String,
    pub archive_dir: String,
    pub sources: Vec<String>,
    pub verified_files: usize,
    pub verified_bytes: u64,
    pub entries: Vec<ArchiveManifestEntry>,
    pub session_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CopyVerifyResult {
    pub ok: bool,
    pub archive_ticket_id: String,
    pub manifest_path: String,
    pub verified_files: usize,
    pub verified_bytes: u64,
    pub session_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecycleSourceResult {
    pub ok: bool,
    pub archive_ticket_id: String,
    pub verified_files: usize,
    pub recycled_count: usize,
    pub failed_count: usize,
    pub session_id: String,
    pub recycle_report: serde_json::Value,
}

fn tickets_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(ARCHIVE_TICKETS_DIR)
}

fn ticket_path(data_dir: &Path, ticket_id: &str) -> Result<PathBuf, String> {
    let trimmed = ticket_id.trim();
    if trimmed.is_empty()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("Invalid archive_ticket_id".to_string());
    }
    Ok(tickets_dir(data_dir).join(format!("{trimmed}.json")))
}

fn hash_file_blake3(path: &Path) -> Result<(u64, String), String> {
    let win_path = to_win32_path(path);
    let mut file =
        File::open(&win_path).map_err(|e| format!("Failed to open '{}': {e}", path.display()))?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; HASH_BUF_SIZE];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read '{}': {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, hasher.finalize().to_hex().to_string()))
}

fn collect_source_files(
    root: &Path,
    base_rel: &Path,
    out: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), String> {
    let meta = fs::symlink_metadata(to_win32_path(root))
        .map_err(|e| format!("Cannot inspect '{}': {e}", root.display()))?;
    if is_reparse_or_symlink(&meta) {
        return Err(format!(
            "Refusing to archive reparse point or symlink '{}'",
            root.display()
        ));
    }
    if meta.is_file() {
        out.push((root.to_path_buf(), base_rel.to_path_buf()));
        return Ok(());
    }
    if !meta.is_dir() {
        return Err(format!("Unsupported source entry '{}'", root.display()));
    }
    let rd = fs::read_dir(to_win32_path(root))
        .map_err(|e| format!("Cannot read directory '{}': {e}", root.display()))?;
    for entry in rd {
        let entry =
            entry.map_err(|e| format!("Directory entry error under '{}': {e}", root.display()))?;
        let child = entry.path();
        let child_meta = fs::symlink_metadata(to_win32_path(&child))
            .map_err(|e| format!("Cannot inspect '{}': {e}", child.display()))?;
        if is_reparse_or_symlink(&child_meta) {
            return Err(format!(
                "Refusing to archive reparse point or symlink '{}'",
                child.display()
            ));
        }
        let child_rel = base_rel.join(entry.file_name());
        if child_meta.is_dir() {
            collect_source_files(&child, &child_rel, out)?;
        } else if child_meta.is_file() {
            out.push((child, child_rel));
        }
    }
    Ok(())
}

fn is_cloud_placeholder(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    let attrs = meta.file_attributes();
    (attrs
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
        != 0
}

fn is_same_or_descendant(candidate_lower: &str, ancestor_lower: &str) -> bool {
    if candidate_lower == ancestor_lower {
        return true;
    }
    let prefix = if ancestor_lower.ends_with('\\') {
        ancestor_lower.to_string()
    } else {
        format!("{ancestor_lower}\\")
    };
    candidate_lower.starts_with(&prefix)
}

pub fn copy_and_verify(
    data_dir: &Path,
    sources: &[String],
    destination_root: &str,
) -> Result<CopyVerifyResult, String> {
    if sources.is_empty() {
        return Err("No source paths provided".to_string());
    }
    let dest_trimmed = destination_root.trim();
    if dest_trimmed.is_empty() {
        return Err("Destination root is required".to_string());
    }
    if dest_trimmed.contains('\0') || crate::safety::has_path_traversal(dest_trimmed) {
        return Err("Invalid destination root".to_string());
    }
    let dest_root = PathBuf::from(dest_trimmed);
    if !dest_root.is_absolute() {
        return Err("Destination root must be an absolute path".to_string());
    }
    let dest_root_meta = fs::symlink_metadata(to_win32_path(&dest_root)).map_err(|e| {
        format!(
            "Destination root '{}' is inaccessible: {e}",
            dest_root.display()
        )
    })?;
    if !dest_root_meta.is_dir() || is_reparse_or_symlink(&dest_root_meta) {
        return Err("Destination root must be a regular non-reparse directory".to_string());
    }
    let dest_norm = normalize_path_lower(dest_trimmed);

    let mut clean_sources = Vec::with_capacity(sources.len());
    let mut files_to_copy: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (idx, raw) in sources.iter().enumerate() {
        let s = raw.trim();
        if let Some(reason) = check_path_syntactic(s) {
            return Err(format!("Blocked source '{}': {}", s, reason.message));
        }
        let src_path = PathBuf::from(s);
        let src_norm = normalize_path_lower(s);
        if is_same_or_descendant(&dest_norm, &src_norm) {
            return Err(format!(
                "Destination '{}' cannot be inside source '{}'",
                dest_trimmed, s
            ));
        }
        let meta = fs::symlink_metadata(to_win32_path(&src_path))
            .map_err(|e| format!("Source '{}' is inaccessible: {e}", s))?;
        if is_reparse_or_symlink(&meta) {
            return Err(format!("Refusing to archive reparse point '{}'", s));
        }
        if is_cloud_placeholder(&meta) {
            return Err(format!("Refusing to hydrate cloud placeholder '{}'", s));
        }
        let leaf = src_path
            .file_name()
            .map(|n| n.to_os_string())
            .ok_or_else(|| format!("Cannot determine filename for '{}'", s))?;
        let base_rel = PathBuf::from(format!("{idx:03}_")).join(leaf);
        collect_source_files(&src_path, &base_rel, &mut files_to_copy)?;
        clean_sources.push(s.to_string());
    }

    if files_to_copy.is_empty() {
        return Err("No regular files found in the selected sources".to_string());
    }

    let session_id = journal::new_session_id();
    let mut rnd = [0u8; 4];
    let _ = getrandom::getrandom(&mut rnd);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let ticket_id = format!(
        "arc_{ms}_{:02x}{:02x}{:02x}{:02x}",
        rnd[0], rnd[1], rnd[2], rnd[3]
    );
    let archive_dir = dest_root.join(format!("ATLAS_Archive_{ticket_id}"));
    fs::create_dir_all(to_win32_path(&archive_dir)).map_err(|e| {
        format!(
            "Failed to create archive dir '{}': {e}",
            archive_dir.display()
        )
    })?;

    let mut entries = Vec::with_capacity(files_to_copy.len());
    let mut verified_bytes = 0u64;

    for (src_file, rel) in files_to_copy {
        let src_meta = fs::symlink_metadata(to_win32_path(&src_file))
            .map_err(|e| format!("Cannot inspect '{}': {e}", src_file.display()))?;
        if is_cloud_placeholder(&src_meta) {
            return Err(format!(
                "Refusing to hydrate cloud placeholder '{}'",
                src_file.display()
            ));
        }
        let (src_size, src_hash) = hash_file_blake3(&src_file)?;
        let dst_file = archive_dir.join(&rel);
        if let Some(parent) = dst_file.parent() {
            fs::create_dir_all(to_win32_path(parent))
                .map_err(|e| format!("Failed to create archive subdir: {e}"))?;
        }
        fs::copy(to_win32_path(&src_file), to_win32_path(&dst_file)).map_err(|e| {
            format!(
                "Failed to copy '{}' to '{}': {e}",
                src_file.display(),
                dst_file.display()
            )
        })?;
        // Flush destination before read-back verification.
        if let Ok(f) = File::open(to_win32_path(&dst_file)) {
            let _ = f.sync_all();
        }
        let (dst_size, dst_hash) = hash_file_blake3(&dst_file)?;
        if src_size != dst_size || src_hash != dst_hash {
            return Err(format!(
                "Verification failed after copying '{}' (hash/size mismatch)",
                src_file.display()
            ));
        }
        verified_bytes = verified_bytes.saturating_add(dst_size);
        entries.push(ArchiveManifestEntry {
            source_path: src_file.to_string_lossy().to_string(),
            dest_path: dst_file.to_string_lossy().to_string(),
            relative_path: rel.to_string_lossy().to_string(),
            size_bytes: dst_size,
            blake3: dst_hash,
        });
    }

    let manifest_path = archive_dir.join(MANIFEST_FILENAME);
    let manifest = ArchiveManifest {
        archive_ticket_id: ticket_id.clone(),
        created_at: journal::now_rfc3339(),
        destination_root: dest_trimmed.to_string(),
        archive_dir: archive_dir.to_string_lossy().to_string(),
        sources: clean_sources,
        verified_files: entries.len(),
        verified_bytes,
        entries,
        session_id: session_id.clone(),
    };
    let manifest_json = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("Failed to serialize archive manifest: {e}"))?;
    write_synced_file(&manifest_path, &manifest_json)?;

    fs::create_dir_all(tickets_dir(data_dir))
        .map_err(|e| format!("Failed to create archive tickets dir: {e}"))?;
    let t_path = ticket_path(data_dir, &ticket_id)?;
    let ticket_meta = serde_json::json!({
        "archive_ticket_id": ticket_id,
        "manifest_path": manifest_path.to_string_lossy(),
        "created_at": manifest.created_at,
        "session_id": session_id,
    });
    let ticket_bytes = serde_json::to_vec_pretty(&ticket_meta)
        .map_err(|e| format!("Failed to serialize archive ticket: {e}"))?;
    write_synced_file(&t_path, &ticket_bytes)?;

    let _ = journal::append_record(
        data_dir,
        &JournalRecord {
            item_id: journal::new_item_id(),
            session_id: session_id.clone(),
            timestamp: journal::now_rfc3339(),
            action_kind: "archive_copy_verify".to_string(),
            original_path: archive_dir.to_string_lossy().to_string(),
            size: verified_bytes,
            mtime: None,
            plan_id: Some(ticket_id.clone()),
            result: "ok".to_string(),
            error: None,
            restored_path: None,
            restored_item_id: None,
        },
    );

    Ok(CopyVerifyResult {
        ok: true,
        archive_ticket_id: ticket_id,
        manifest_path: manifest_path.to_string_lossy().to_string(),
        verified_files: manifest.verified_files,
        verified_bytes,
        session_id,
    })
}

fn write_synced_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut f = File::create(to_win32_path(path))
        .map_err(|e| format!("Failed to write '{}': {e}", path.display()))?;
    f.write_all(bytes)
        .map_err(|e| format!("Failed to write '{}': {e}", path.display()))?;
    f.sync_all()
        .map_err(|e| format!("Failed to sync '{}': {e}", path.display()))?;
    Ok(())
}

fn verify_manifest_100_percent(manifest: &ArchiveManifest) -> Result<(), String> {
    if manifest.entries.is_empty() {
        return Err("Archive manifest contains zero entries; refusing source recycle".to_string());
    }
    for entry in &manifest.entries {
        let dst = Path::new(&entry.dest_path);
        let dst_meta = fs::symlink_metadata(to_win32_path(dst)).map_err(|e| {
            format!(
                "Archive verification failed: destination missing '{}' ({e}); 0 sources deleted",
                entry.dest_path
            )
        })?;
        if !dst_meta.is_file() || is_reparse_or_symlink(&dst_meta) {
            return Err(format!(
                "Archive verification failed: destination '{}' is not a regular file; 0 sources deleted",
                entry.dest_path
            ));
        }
        let (dst_size, dst_hash) = hash_file_blake3(dst)?;
        if dst_size != entry.size_bytes || dst_hash != entry.blake3 {
            return Err(format!(
                "Archive verification failed: destination '{}' was tampered or corrupted (expected {} bytes / {}, got {} bytes / {}); 0 sources deleted",
                entry.dest_path, entry.size_bytes, entry.blake3, dst_size, dst_hash
            ));
        }
        let src = Path::new(&entry.source_path);
        let src_meta = fs::symlink_metadata(to_win32_path(src)).map_err(|e| {
            format!(
                "Archive verification failed: source missing '{}' ({e}); 0 sources deleted",
                entry.source_path
            )
        })?;
        if !src_meta.is_file() || is_reparse_or_symlink(&src_meta) {
            return Err(format!(
                "Archive verification failed: source '{}' is not a regular file; 0 sources deleted",
                entry.source_path
            ));
        }
        let (src_size, src_hash) = hash_file_blake3(src)?;
        if src_size != entry.size_bytes || src_hash != entry.blake3 {
            return Err(format!(
                "Archive verification failed: source '{}' changed after copy; 0 sources deleted",
                entry.source_path
            ));
        }
    }
    Ok(())
}

/// Re-verifies 100% of destination and source BLAKE3 hashes from `archive_ticket_id`
/// before calling `recycler`. Any mismatch blocks recycling completely (0 source deletions).
pub fn verify_and_recycle_with<F>(
    data_dir: &Path,
    archive_ticket_id: &str,
    confirmed: bool,
    recycler: F,
) -> Result<RecycleSourceResult, String>
where
    F: FnOnce(&[String], &Path, &str) -> serde_json::Value,
{
    if !confirmed {
        return Err(
            "Explicit confirmation (confirmed: true) is required to recycle archived sources"
                .to_string(),
        );
    }
    let t_path = ticket_path(data_dir, archive_ticket_id)?;
    let ticket_raw = fs::read_to_string(&t_path)
        .map_err(|e| format!("Archive ticket '{}' not found: {e}", archive_ticket_id))?;
    let ticket_val: serde_json::Value = serde_json::from_str(&ticket_raw)
        .map_err(|e| format!("Archive ticket '{}' is corrupt: {e}", archive_ticket_id))?;
    let manifest_path_str = ticket_val["manifest_path"]
        .as_str()
        .ok_or_else(|| "Archive ticket missing manifest_path".to_string())?;
    let manifest_raw = fs::read_to_string(to_win32_path(Path::new(manifest_path_str)))
        .map_err(|e| format!("Archive manifest missing at '{}': {e}", manifest_path_str))?;
    let manifest: ArchiveManifest = serde_json::from_str(&manifest_raw)
        .map_err(|e| format!("Archive manifest is corrupt: {e}"))?;
    if manifest.archive_ticket_id != archive_ticket_id.trim() {
        return Err("Archive manifest ticket ID mismatch; 0 sources deleted".to_string());
    }

    // Gate: 100% BLAKE3 re-verification of BOTH destination and source before ANY deletion.
    verify_manifest_100_percent(&manifest)?;

    let report = recycler(&manifest.sources, data_dir, &manifest.archive_ticket_id);
    let recycled_count = report["moved_count"].as_u64().unwrap_or(0) as usize;
    let failed_count = report["failed_count"].as_u64().unwrap_or(0) as usize;
    let session_id = report["session_id"]
        .as_str()
        .unwrap_or(&manifest.session_id)
        .to_string();

    Ok(RecycleSourceResult {
        ok: failed_count == 0,
        archive_ticket_id: manifest.archive_ticket_id,
        verified_files: manifest.verified_files,
        recycled_count,
        failed_count,
        session_id,
        recycle_report: report,
    })
}

pub fn recycle_verified_sources(
    data_dir: &Path,
    archive_ticket_id: &str,
    confirmed: bool,
) -> Result<RecycleSourceResult, String> {
    verify_and_recycle_with(
        data_dir,
        archive_ticket_id,
        confirmed,
        |sources, dd, tid| recycle_paths_with_journal(sources, Some(dd), Some(tid)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "atlas_p3_archive_{}_{}_{}",
            label,
            std::process::id(),
            journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tampered_destination_blocks_source_recycle_with_zero_deletions() {
        let root = temp_dir("tamper");
        let data_dir = root.join("data");
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src_file = src_dir.join("video.bin");
        fs::write(&src_file, b"important archival payload 12345").unwrap();

        let copy_res = copy_and_verify(
            &data_dir,
            &[src_file.to_string_lossy().to_string()],
            &dst_dir.to_string_lossy(),
        )
        .expect("copy_and_verify succeeds");
        assert_eq!(copy_res.verified_files, 1);

        // Tamper 1 byte in the archived destination copy.
        let manifest: ArchiveManifest =
            serde_json::from_str(&fs::read_to_string(&copy_res.manifest_path).unwrap()).unwrap();
        let archived_file = PathBuf::from(&manifest.entries[0].dest_path);
        fs::write(&archived_file, b"important archival payload 1234X").unwrap();

        let recycler_called = Arc::new(AtomicBool::new(false));
        let flag = recycler_called.clone();
        let err =
            verify_and_recycle_with(&data_dir, &copy_res.archive_ticket_id, true, |_, _, _| {
                flag.store(true, Ordering::SeqCst);
                serde_json::json!({"moved_count": 1, "failed_count": 0})
            });
        assert!(err.is_err(), "tampered destination must block recycle");
        assert!(
            !recycler_called.load(Ordering::SeqCst),
            "recycler must NOT be called when verification fails"
        );
        assert!(src_file.exists(), "source file must remain untouched");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn valid_archive_logs_to_journal_and_allows_recycle() {
        let root = temp_dir("valid");
        let data_dir = root.join("data");
        let src_dir = root.join("src");
        let dst_dir = root.join("dst");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        let src_file = src_dir.join("notes.txt");
        fs::write(&src_file, b"verified cold archive bytes").unwrap();

        let copy_res = copy_and_verify(
            &data_dir,
            &[src_file.to_string_lossy().to_string()],
            &dst_dir.to_string_lossy(),
        )
        .expect("copy_and_verify succeeds");

        let records = journal::read_all_records(&data_dir);
        assert!(
            records
                .iter()
                .any(|r| r.action_kind == "archive_copy_verify" && r.result == "ok"),
            "valid archive must log to journal.jsonl"
        );

        let recycler_called = Arc::new(AtomicBool::new(false));
        let flag = recycler_called.clone();
        let rec_res = verify_and_recycle_with(
            &data_dir,
            &copy_res.archive_ticket_id,
            true,
            |srcs, _, _| {
                flag.store(true, Ordering::SeqCst);
                serde_json::json!({
                    "session_id": "ses_mock",
                    "moved_count": srcs.len(),
                    "failed_count": 0,
                })
            },
        )
        .expect("valid archive passes re-verification");
        assert!(rec_res.ok);
        assert!(recycler_called.load(Ordering::SeqCst));
        assert_eq!(rec_res.recycled_count, 1);

        let _ = fs::remove_dir_all(&root);
    }
}
