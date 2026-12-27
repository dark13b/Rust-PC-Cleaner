//! Safe same-NTFS-volume hardlink deduplication with BLAKE3 verification and reversible undo.
//!
//! Replaces exact duplicate files with NTFS hardlinks (`CreateHardLinkW`) to a verified
//! survivor on the same volume, reclaiming 100% of duplicate disk space with zero data loss.
//! Undo (`undo_hardlink_dedup`) copies the shared data back to an independent file identity.

use crate::cleaners::compress::query_volume_filesystem;
use crate::journal::{self, JournalRecord};
use crate::safety::{
    canonicalize_with_winapi, check_deletable_with_context, check_drive_is_fixed,
    check_path_syntactic, extract_volume_root, normalize_path_lower, SafetyContext,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{ERROR_HANDLE_EOF, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateHardLinkW, FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard,
    GetFileInformationByHandle, MoveFileExW, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, WIN32_FIND_STREAM_DATA,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    volume: u32,
    index: u64,
    link_count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HardlinkDedupItem {
    pub path: String,
    /// `"linked" | "would_link" | "blocked" | "error"`
    pub status: String,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HardlinkDedupReport {
    pub ok: bool,
    pub dry_run: bool,
    pub session_id: String,
    pub linked_count: usize,
    pub saved_bytes: u64,
    pub items: Vec<HardlinkDedupItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HardlinkUndoResult {
    pub ok: bool,
    pub path: String,
    pub unlinked: bool,
    pub message: String,
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn is_regular_local_file(meta: &fs::Metadata) -> bool {
    let attrs = meta.file_attributes();
    meta.is_file()
        && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
        && !crate::scanner::should_skip_cloud_placeholder(attrs)
}

fn ensure_no_named_streams(path: &Path) -> io::Result<()> {
    let wide = to_wide_null(path.as_os_str());
    let mut stream = WIN32_FIND_STREAM_DATA::default();
    let buffer = (&mut stream as *mut WIN32_FIND_STREAM_DATA).cast();
    let finder = unsafe { FindFirstStreamW(wide.as_ptr(), FindStreamInfoStandard, buffer, 0) };
    if finder == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let name = stream.cStreamName.split(|u| *u == 0).next().unwrap_or(&[]);
    let unnamed = name.iter().copied().eq("::$DATA".encode_utf16());
    let has_next = unsafe { FindNextStreamW(finder, buffer) } != 0;
    let err = io::Error::last_os_error();
    unsafe { FindClose(finder) };
    if !unnamed || has_next {
        return Err(io::Error::other("file has alternate data streams"));
    }
    if err.raw_os_error() != Some(ERROR_HANDLE_EOF as i32) {
        return Err(err);
    }
    Ok(())
}

fn query_identity_handle(file: &File) -> io::Result<FileIdentity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if index == 0 {
        return Err(io::Error::other(
            "filesystem did not report a stable file index",
        ));
    }
    Ok(FileIdentity {
        volume: info.dwVolumeSerialNumber,
        index,
        link_count: info.nNumberOfLinks,
    })
}

fn hash_file_blake3(file: &mut File) -> io::Result<String> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))?;
    let mut hasher = blake3::Hasher::new();
    io::copy(file, &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

fn require_ntfs_fixed_volume(path: &Path) -> Result<String, String> {
    let norm = normalize_path_lower(&path.to_string_lossy());
    if !path.is_absolute() {
        return Err(format!("Path must be absolute: '{}'", path.display()));
    }
    let root = extract_volume_root(&norm)
        .ok_or_else(|| format!("Path is not on a local drive volume: '{}'", path.display()))?;
    check_drive_is_fixed(&root)
        .map_err(|r| format!("Non-fixed volume '{}': {}", root, r.message))?;
    match query_volume_filesystem(&root) {
        Some(fs_name) if fs_name.eq_ignore_ascii_case("NTFS") => Ok(root),
        Some(other) => Err(format!(
            "Volume '{}' uses '{}' — hardlink dedup requires NTFS",
            root, other
        )),
        None => Err(format!(
            "Cannot determine filesystem for volume '{}' (fail-closed; NTFS required)",
            root
        )),
    }
}

fn create_hardlink_win32(link_path: &Path, existing_target: &Path) -> io::Result<()> {
    let w_link = to_wide_null(link_path.as_os_str());
    let w_target = to_wide_null(existing_target.as_os_str());
    let ok = unsafe { CreateHardLinkW(w_link.as_ptr(), w_target.as_ptr(), std::ptr::null()) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn move_no_replace_win32(src: &Path, dst: &Path) -> io::Result<()> {
    let w_src = to_wide_null(src.as_os_str());
    let w_dst = to_wide_null(dst.as_os_str());
    let ok = unsafe { MoveFileExW(w_src.as_ptr(), w_dst.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn move_replace_win32(src: &Path, dst: &Path) -> io::Result<()> {
    let w_src = to_wide_null(src.as_os_str());
    let w_dst = to_wide_null(dst.as_os_str());
    let ok = unsafe {
        MoveFileExW(
            w_src.as_ptr(),
            w_dst.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct VerifiedSurvivor {
    canon: PathBuf,
    vol_root: String,
    identity: FileIdentity,
    size: u64,
    digest: String,
    /// Held open with `FILE_SHARE_READ` for the duration of the dedup batch so no writer
    /// can mutate or replace the survivor between verification and hardlink creation.
    _guard_handle: File,
}

fn verify_audit_writable(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Audit data directory unavailable (fail-closed): {e}"))?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("journal.jsonl"))
        .map_err(|e| format!("Audit journal is not writable (fail-closed): {e}"))?;
    Ok(())
}

fn verify_survivor(survivor: &Path) -> Result<VerifiedSurvivor, String> {
    let meta = fs::symlink_metadata(survivor)
        .map_err(|e| format!("Cannot inspect survivor '{}': {}", survivor.display(), e))?;
    if !is_regular_local_file(&meta) {
        return Err(format!(
            "Survivor '{}' must be a regular local non-placeholder file",
            survivor.display()
        ));
    }
    let canon = canonicalize_with_winapi(survivor).map_err(|r| {
        format!(
            "Cannot canonicalize survivor '{}': {}",
            survivor.display(),
            r.message
        )
    })?;
    let vol_root = require_ntfs_fixed_volume(&canon)?;
    ensure_no_named_streams(&canon)
        .map_err(|e| format!("Survivor '{}' rejected: {}", canon.display(), e))?;
    let mut f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&canon)
        .map_err(|e| format!("Cannot open survivor '{}': {}", canon.display(), e))?;
    let id = query_identity_handle(&f).map_err(|e| e.to_string())?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let digest = hash_file_blake3(&mut f).map_err(|e| e.to_string())?;
    Ok(VerifiedSurvivor {
        canon,
        vol_root,
        identity: id,
        size,
        digest,
        _guard_handle: f,
    })
}

fn link_one_duplicate(
    survivor: &VerifiedSurvivor,
    duplicate: &Path,
    verify_bytes: bool,
    dry_run: bool,
    safety_ctx: &SafetyContext,
    session_id: &str,
    data_dir: Option<&Path>,
) -> HardlinkDedupItem {
    let raw_path = duplicate.to_string_lossy().to_string();
    let dup_target = match check_deletable_with_context(duplicate, safety_ctx) {
        Ok(t) => t,
        Err(r) => {
            return HardlinkDedupItem {
                path: raw_path,
                status: "blocked".to_string(),
                bytes: 0,
                reason: Some(r.message),
            };
        }
    };
    let dup_canon = dup_target.canonical_path;
    let dup_meta = match fs::symlink_metadata(&dup_canon) {
        Ok(m) => m,
        Err(e) => {
            return HardlinkDedupItem {
                path: dup_canon.to_string_lossy().to_string(),
                status: "error".to_string(),
                bytes: 0,
                reason: Some(e.to_string()),
            };
        }
    };
    if !is_regular_local_file(&dup_meta) {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "blocked".to_string(),
            bytes: 0,
            reason: Some("Expected a regular local non-placeholder file".to_string()),
        };
    }
    let dup_vol = match require_ntfs_fixed_volume(&dup_canon) {
        Ok(v) => v,
        Err(reason) => {
            return HardlinkDedupItem {
                path: dup_canon.to_string_lossy().to_string(),
                status: "blocked".to_string(),
                bytes: 0,
                reason: Some(reason),
            };
        }
    };
    if !dup_vol.eq_ignore_ascii_case(&survivor.vol_root) {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "blocked".to_string(),
            bytes: 0,
            reason: Some(format!(
                "Cross-volume hardlink blocked ({} vs {})",
                dup_vol, survivor.vol_root
            )),
        };
    }
    if let Err(e) = ensure_no_named_streams(&dup_canon) {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "blocked".to_string(),
            bytes: 0,
            reason: Some(e.to_string()),
        };
    }
    if dup_meta.len() != survivor.size {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "blocked".to_string(),
            bytes: 0,
            reason: Some(format!(
                "File sizes differ ({} vs {} bytes)",
                dup_meta.len(),
                survivor.size
            )),
        };
    }

    let open_dup = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&dup_canon);
    let mut df = match open_dup {
        Ok(f) => f,
        Err(e) => {
            return HardlinkDedupItem {
                path: dup_canon.to_string_lossy().to_string(),
                status: "error".to_string(),
                bytes: 0,
                reason: Some(e.to_string()),
            };
        }
    };
    let d_id = match query_identity_handle(&df) {
        Ok(id) => id,
        Err(e) => {
            return HardlinkDedupItem {
                path: dup_canon.to_string_lossy().to_string(),
                status: "error".to_string(),
                bytes: 0,
                reason: Some(e.to_string()),
            };
        }
    };
    if d_id.volume != survivor.identity.volume {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "blocked".to_string(),
            bytes: 0,
            reason: Some("Files reside on different NTFS volume serials".to_string()),
        };
    }
    if d_id.index == survivor.identity.index {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "blocked".to_string(),
            bytes: 0,
            reason: Some("Already hardlinked to survivor".to_string()),
        };
    }
    let d_digest = match hash_file_blake3(&mut df) {
        Ok(h) => h,
        Err(e) => {
            return HardlinkDedupItem {
                path: dup_canon.to_string_lossy().to_string(),
                status: "error".to_string(),
                bytes: 0,
                reason: Some(e.to_string()),
            };
        }
    };
    if d_digest != survivor.digest {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "blocked".to_string(),
            bytes: 0,
            reason: Some("BLAKE3 content digest mismatch".to_string()),
        };
    }
    if verify_bytes {
        let mut kf = match OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&survivor.canon)
        {
            Ok(f) => f,
            Err(e) => {
                return HardlinkDedupItem {
                    path: dup_canon.to_string_lossy().to_string(),
                    status: "error".to_string(),
                    bytes: 0,
                    reason: Some(e.to_string()),
                };
            }
        };
        match crate::action::duplicate_proof::compare_files_byte_for_byte(&mut kf, &mut df) {
            Ok(true) => {}
            Ok(false) => {
                return HardlinkDedupItem {
                    path: dup_canon.to_string_lossy().to_string(),
                    status: "blocked".to_string(),
                    bytes: 0,
                    reason: Some("Byte-for-byte verification detected a mismatch".to_string()),
                };
            }
            Err(e) => {
                return HardlinkDedupItem {
                    path: dup_canon.to_string_lossy().to_string(),
                    status: "error".to_string(),
                    bytes: 0,
                    reason: Some(e.to_string()),
                };
            }
        }
    }
    drop(df);

    if dry_run {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "would_link".to_string(),
            bytes: survivor.size,
            reason: None,
        };
    }

    let Some(parent) = dup_canon.parent() else {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "error".to_string(),
            bytes: 0,
            reason: Some("Duplicate has no parent directory".to_string()),
        };
    };
    let backup_path = parent.join(format!(
        ".atlas-hl-bak-{}-{}",
        std::process::id(),
        journal::new_item_id()
    ));

    if let Err(e) = fs::rename(&dup_canon, &backup_path) {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "error".to_string(),
            bytes: 0,
            reason: Some(format!("Failed to stage duplicate aside: {e}")),
        };
    }

    // Verify staged backup under a write-denying (FILE_SHARE_READ) handle: check BOTH
    // file identity AND full BLAKE3 content digest against survivor before mutating (A02).
    let staged_guard = (|| -> Result<File, String> {
        let mut bf = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&backup_path)
            .map_err(|e| format!("cannot open staged backup: {e}"))?;
        let bi = query_identity_handle(&bf).map_err(|e| e.to_string())?;
        if bi.volume != d_id.volume || bi.index != d_id.index {
            return Err("staged backup identity mismatch".to_string());
        }
        let staged_digest = hash_file_blake3(&mut bf).map_err(|e| e.to_string())?;
        if staged_digest != survivor.digest {
            return Err("staged backup content changed after verification".to_string());
        }
        Ok(bf)
    })();
    let staged_handle = match staged_guard {
        Ok(h) => h,
        Err(why) => {
            let msg = match move_no_replace_win32(&backup_path, &dup_canon) {
                Ok(()) => format!("Staged backup check failed ({why}); original restored"),
                Err(rb_err) => format!(
                    "Staged backup check failed ({why}); non-replacing rollback FAILED ({rb_err}) — staged file preserved at '{}'",
                    backup_path.display()
                ),
            };
            return HardlinkDedupItem {
                path: dup_canon.to_string_lossy().to_string(),
                status: "error".to_string(),
                bytes: 0,
                reason: Some(msg),
            };
        }
    };

    if let Err(e) = create_hardlink_win32(&dup_canon, &survivor.canon) {
        drop(staged_handle);
        let msg = match move_no_replace_win32(&backup_path, &dup_canon) {
            Ok(()) => format!("CreateHardLinkW failed (original restored): {e}"),
            Err(rb_err) => format!(
                "CreateHardLinkW failed ({e}); non-replacing rollback FAILED ({rb_err}) — original preserved at '{}'",
                backup_path.display()
            ),
        };
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "error".to_string(),
            bytes: 0,
            reason: Some(msg),
        };
    }

    let link_verified = (|| {
        let kf = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&survivor.canon)
            .ok()?;
        let df2 = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&dup_canon)
            .ok()?;
        let ki = query_identity_handle(&kf).ok()?;
        let di = query_identity_handle(&df2).ok()?;
        Some(
            ki.volume == survivor.identity.volume
                && ki.index == survivor.identity.index
                && di.volume == survivor.identity.volume
                && di.index == survivor.identity.index
                && di.link_count >= 2,
        )
    })()
    .unwrap_or(false);

    if !link_verified {
        drop(staged_handle);
        // Only remove dup_canon before restoring if it is absent or still our own link;
        // never blindly overwrite an unrelated file created at dup_canon (A02).
        let dest_exists = fs::symlink_metadata(&dup_canon).is_ok();
        let can_remove_dest = dest_exists
            && OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&dup_canon)
                .ok()
                .and_then(|f| query_identity_handle(&f).ok())
                .is_some_and(|di| {
                    di.volume == survivor.identity.volume && di.index == survivor.identity.index
                });
        let rb_res = if !dest_exists {
            move_no_replace_win32(&backup_path, &dup_canon)
        } else if can_remove_dest {
            fs::remove_file(&dup_canon)
                .and_then(|_| move_no_replace_win32(&backup_path, &dup_canon))
        } else {
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination occupied by unexpected file",
            ))
        };
        let msg = match rb_res {
            Ok(()) => "Hardlink verification failed; original restored".to_string(),
            Err(rb_err) => format!(
                "Hardlink verification failed; rollback refused/failed ({rb_err}) — original preserved at '{}'",
                backup_path.display()
            ),
        };
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "error".to_string(),
            bytes: 0,
            reason: Some(msg),
        };
    }

    // Persist audit journal BEFORE deleting the staged backup so a journal failure
    // preserves the backup on disk and reports uncertain/failed state (A02).
    if let Some(dd) = data_dir {
        if let Err(e) = journal::append_record(
            dd,
            &JournalRecord {
                item_id: journal::new_item_id(),
                session_id: session_id.to_string(),
                timestamp: journal::now_rfc3339(),
                action_kind: "hardlink_dedup".to_string(),
                original_path: dup_canon.to_string_lossy().to_string(),
                size: survivor.size,
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: Some(survivor.canon.to_string_lossy().to_string()),
                restored_item_id: None,
            },
        ) {
            drop(staged_handle);
            return HardlinkDedupItem {
                path: dup_canon.to_string_lossy().to_string(),
                status: "error".to_string(),
                bytes: 0,
                reason: Some(format!(
                    "Hardlink created, but audit journal append failed ({e}); staged backup preserved at '{}'",
                    backup_path.display()
                )),
            };
        }
    }

    drop(staged_handle);
    if let Err(e) = fs::remove_file(&backup_path) {
        return HardlinkDedupItem {
            path: dup_canon.to_string_lossy().to_string(),
            status: "error".to_string(),
            bytes: 0,
            reason: Some(format!(
                "Hardlink created and journaled, but failed to remove staged backup '{}': {e}",
                backup_path.display()
            )),
        };
    }

    HardlinkDedupItem {
        path: dup_canon.to_string_lossy().to_string(),
        status: "linked".to_string(),
        bytes: survivor.size,
        reason: None,
    }
}

/// Replaces each eligible exact duplicate in `duplicates` with an NTFS hardlink to `survivor`.
/// When `dry_run` is `true`, performs all safety/hash/volume checks without modifying the filesystem.
pub fn execute_hardlink_dedup(
    survivor: &Path,
    duplicates: &[PathBuf],
    verify_bytes: bool,
    dry_run: bool,
    data_dir: Option<&Path>,
) -> Result<HardlinkDedupReport, String> {
    if !dry_run {
        if let Some(dd) = data_dir {
            verify_audit_writable(dd)?;
        }
    }
    let verified_survivor = verify_survivor(survivor)?;
    let safety_ctx = SafetyContext::for_data_dir(data_dir);
    let session_id = journal::new_session_id();
    let mut items = Vec::with_capacity(duplicates.len());
    let mut linked_count = 0usize;
    let mut saved_bytes = 0u64;

    for dup in duplicates {
        let item = link_one_duplicate(
            &verified_survivor,
            dup,
            verify_bytes,
            dry_run,
            &safety_ctx,
            &session_id,
            data_dir,
        );
        if item.status == "linked" || item.status == "would_link" {
            linked_count += 1;
            saved_bytes = saved_bytes.saturating_add(item.bytes);
        }
        items.push(item);
    }

    let ok = items
        .iter()
        .all(|i| i.status == "linked" || i.status == "would_link");

    Ok(HardlinkDedupReport {
        ok,
        dry_run,
        session_id,
        linked_count,
        saved_bytes,
        items,
    })
}

/// Reverses a hardlink by copying `target`'s contents to a fresh independent file on the same
/// volume, verifying its BLAKE3 hash, and atomically swapping it into place.
/// Sibling hardlinks continue referencing the original file record untouched.
pub fn undo_hardlink_dedup(
    target: &Path,
    data_dir: Option<&Path>,
) -> Result<HardlinkUndoResult, String> {
    let raw_str = target.to_string_lossy();
    if let Some(reason) = check_path_syntactic(&raw_str) {
        return Err(format!("Blocked by safety gate: {}", reason.message));
    }
    let meta = fs::symlink_metadata(target)
        .map_err(|e| format!("Cannot inspect '{}': {}", target.display(), e))?;
    if !is_regular_local_file(&meta) {
        return Err(format!(
            "'{}' must be a regular local non-placeholder file",
            target.display()
        ));
    }
    let canonical = canonicalize_with_winapi(target)
        .map_err(|r| format!("Cannot canonicalize '{}': {}", target.display(), r.message))?;
    let canon_str = canonical.to_string_lossy();
    if let Some(reason) = check_path_syntactic(&canon_str) {
        return Err(format!("Blocked by safety gate: {}", reason.message));
    }
    let safety_ctx = SafetyContext::for_data_dir(data_dir);
    check_deletable_with_context(&canonical, &safety_ctx)
        .map_err(|r| format!("Blocked by safety gate: {}", r.message))?;
    let _vol = require_ntfs_fixed_volume(&canonical)?;

    if let Some(dd) = data_dir {
        verify_audit_writable(dd)?;
    }

    let mut src = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&canonical)
        .map_err(|e| format!("Cannot open '{}': {}", canonical.display(), e))?;
    let before_id = query_identity_handle(&src).map_err(|e| e.to_string())?;
    if before_id.link_count < 2 {
        return Ok(HardlinkUndoResult {
            ok: true,
            path: canonical.to_string_lossy().to_string(),
            unlinked: false,
            message: format!(
                "File is already independent (link_count={})",
                before_id.link_count
            ),
        });
    }
    let src_hash = hash_file_blake3(&mut src).map_err(|e| e.to_string())?;

    let parent = canonical
        .parent()
        .ok_or_else(|| "File has no parent directory".to_string())?;
    let tmp_path = parent.join(format!(
        ".atlas-hl-undo-{}-{}",
        std::process::id(),
        journal::new_item_id()
    ));

    // Stream directly from the already-opened `src` handle (held with FILE_SHARE_READ)
    // so the file cannot be mutated between verification and materialization.
    let copy_res = (|| -> Result<(), String> {
        use std::io::{Seek, SeekFrom};
        src.seek(SeekFrom::Start(0))
            .map_err(|e| format!("Seek failed: {e}"))?;
        let mut out_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| format!("Create temp copy failed: {e}"))?;
        io::copy(&mut src, &mut out_file).map_err(|e| format!("Copy failed: {e}"))?;
        out_file
            .sync_all()
            .map_err(|e| format!("Sync temp copy failed: {e}"))?;
        if let Ok(mtime) = meta.modified() {
            let _ = out_file.set_times(fs::FileTimes::new().set_modified(mtime));
        }
        drop(out_file);
        let mut tf = File::open(&tmp_path).map_err(|e| e.to_string())?;
        let tmp_hash = hash_file_blake3(&mut tf).map_err(|e| e.to_string())?;
        if tmp_hash != src_hash {
            return Err("BLAKE3 mismatch while materializing independent copy".to_string());
        }
        Ok(())
    })();

    drop(src);

    if let Err(e) = copy_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    if let Err(e) = move_replace_win32(&tmp_path, &canonical) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Atomic swap failed: {e}"));
    }

    let after_id = query_identity_handle(&File::open(&canonical).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;

    if let Some(dd) = data_dir {
        journal::append_record(
            dd,
            &JournalRecord {
                item_id: journal::new_item_id(),
                session_id: journal::new_session_id(),
                timestamp: journal::now_rfc3339(),
                action_kind: "hardlink_undo".to_string(),
                original_path: canonical.to_string_lossy().to_string(),
                size: meta.len(),
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: Some(canonical.to_string_lossy().to_string()),
                restored_item_id: None,
            },
        )
        .map_err(|e| {
            format!("Hardlink broken into independent copy, but journal append failed: {e}")
        })?;
    }

    Ok(HardlinkUndoResult {
        ok: true,
        path: canonical.to_string_lossy().to_string(),
        unlinked: true,
        message: format!(
            "Hardlink broken back into independent copy (links: {} -> {})",
            before_id.link_count, after_id.link_count
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "atlas_hl_dedup_{}_{}_{}",
            tag,
            std::process::id(),
            journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hardlink_dedup_dry_run_execute_and_undo() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let dir = temp_dir("roundtrip");
        let data_dir = dir.join("data");
        let keeper = dir.join("keeper.txt");
        let dup = dir.join("duplicate.txt");
        let payload = b"ATLAS lossless NTFS hardlink deduplication payload 12345".repeat(64);
        fs::write(&keeper, &payload).unwrap();
        fs::write(&dup, &payload).unwrap();

        let dry = execute_hardlink_dedup(
            &keeper,
            std::slice::from_ref(&dup),
            true,
            true,
            Some(&data_dir),
        )
        .unwrap();
        assert!(dry.ok && dry.dry_run);
        assert_eq!(dry.linked_count, 1);
        assert_eq!(dry.items[0].status, "would_link");

        let res = execute_hardlink_dedup(
            &keeper,
            std::slice::from_ref(&dup),
            true,
            false,
            Some(&data_dir),
        )
        .unwrap();
        assert!(res.ok && !res.dry_run);
        assert_eq!(res.linked_count, 1);
        assert_eq!(res.saved_bytes, payload.len() as u64);
        assert_eq!(res.items[0].status, "linked");

        let k_id = query_identity_handle(&File::open(&keeper).unwrap()).unwrap();
        let d_id = query_identity_handle(&File::open(&dup).unwrap()).unwrap();
        assert_eq!(k_id.volume, d_id.volume);
        assert_eq!(k_id.index, d_id.index);
        assert_eq!(d_id.link_count, 2);

        // Already hardlinked is blocked
        let again = execute_hardlink_dedup(
            &keeper,
            std::slice::from_ref(&dup),
            false,
            false,
            Some(&data_dir),
        )
        .unwrap();
        assert_eq!(again.linked_count, 0);
        assert_eq!(again.items[0].status, "blocked");

        // Undo breaks hardlink back to independent file
        let undone = undo_hardlink_dedup(&dup, Some(&data_dir)).unwrap();
        assert!(undone.ok && undone.unlinked);
        let k_id2 = query_identity_handle(&File::open(&keeper).unwrap()).unwrap();
        let d_id2 = query_identity_handle(&File::open(&dup).unwrap()).unwrap();
        assert_ne!(k_id2.index, d_id2.index);
        assert_eq!(fs::read(&keeper).unwrap(), payload);
        assert_eq!(fs::read(&dup).unwrap(), payload);

        let j = fs::read_to_string(journal::journal_path(&data_dir)).unwrap();
        assert!(j.contains("hardlink_dedup"));
        assert!(j.contains("hardlink_undo"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hardlink_dedup_blocks_same_size_mismatch() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let dir = temp_dir("mismatch");
        let a = dir.join("a.bin");
        let b = dir.join("b.bin");
        fs::write(&a, b"AAAA1111").unwrap();
        fs::write(&b, b"BBBB1111").unwrap();

        let rep = execute_hardlink_dedup(&a, std::slice::from_ref(&b), true, false, None).unwrap();
        assert!(
            !rep.ok,
            "report.ok must be false when all items are blocked"
        );
        assert_eq!(rep.linked_count, 0);
        assert_eq!(rep.items[0].status, "blocked");
        assert_eq!(fs::read(&b).unwrap(), b"BBBB1111");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_hardlink_dedup_refuses_protected_system_path() {
        let err =
            undo_hardlink_dedup(Path::new(r"C:\Windows\System32\notepad.exe"), None).unwrap_err();
        assert!(
            err.to_ascii_lowercase().contains("blocked"),
            "expected safety gate block, got: {err}"
        );
    }

    #[test]
    fn move_no_replace_preserves_backup_when_destination_occupied() {
        let dir = temp_dir("no_replace_rb");
        let bak = dir.join("staged.bak");
        let dst = dir.join("target.txt");
        fs::write(&bak, b"original backup").unwrap();
        fs::write(&dst, b"newer unrelated file").unwrap();

        let err = move_no_replace_win32(&bak, &dst).unwrap_err();
        assert!(err.raw_os_error().is_some());
        assert_eq!(fs::read(&bak).unwrap(), b"original backup");
        assert_eq!(fs::read(&dst).unwrap(), b"newer unrelated file");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hardlink_dedup_fails_closed_when_journal_unwritable() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let dir = temp_dir("unwritable_journal");
        let bad_data = dir.join("bad_data");
        // Make journal.jsonl a directory so append fails closed.
        fs::create_dir_all(bad_data.join("journal.jsonl")).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        fs::write(&a, b"same content").unwrap();
        fs::write(&b, b"same content").unwrap();

        let err =
            execute_hardlink_dedup(&a, std::slice::from_ref(&b), true, false, Some(&bad_data))
                .unwrap_err();
        assert!(err.contains("journal"));
        let a_id = query_identity_handle(&File::open(&a).unwrap()).unwrap();
        let b_id = query_identity_handle(&File::open(&b).unwrap()).unwrap();
        assert_ne!(
            a_id.index, b_id.index,
            "must not mutate when journal unwritable"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
