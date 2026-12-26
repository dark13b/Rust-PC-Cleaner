use super::plan_types::PlannedItem;
use crate::safety::{check_drive_is_fixed, extract_volume_root, normalize_path_lower};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

pub(super) const DUPLICATE_ACTION: &str = "recycle_duplicate";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct FileIdentity {
    volume: u32,
    index: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct DuplicateProof {
    group: String,
    scan_revision: Option<String>,
    digest: String,
    selected: FileIdentity,
    survivor: FileIdentity,
    survivor_path: PathBuf,
}

pub(super) struct RecycleLock(HANDLE);

impl RecycleLock {
    pub(super) fn acquire() -> Result<Self, String> {
        let global_name: Vec<u16> = "Global\\ATLAS_Recycle_Execution_v1\0"
            .encode_utf16()
            .collect();
        let mut handle = unsafe { CreateMutexW(std::ptr::null(), 0, global_name.as_ptr()) };
        if handle.is_null() {
            let local_name: Vec<u16> = "Local\\ATLAS_Recycle_Execution_v1\0"
                .encode_utf16()
                .collect();
            handle = unsafe { CreateMutexW(std::ptr::null(), 0, local_name.as_ptr()) };
        }
        if handle.is_null() {
            return Err(format!(
                "Cannot coordinate recycle operations: {}",
                io::Error::last_os_error()
            ));
        }
        // A process that crashed releases the mutex. The live proof is checked again on acquisition.
        match unsafe { WaitForSingleObject(handle, 10_000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            _ => {
                unsafe { CloseHandle(handle) };
                Err("Another recycle operation is running. Retry after it finishes.".to_string())
            }
        }
    }
}

impl Drop for RecycleLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

struct CheckedFile {
    handle: File,
    identity: FileIdentity,
    digest: String,
}

fn identity(handle: &File) -> io::Result<FileIdentity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if index == 0 {
        return Err(io::Error::other(
            "filesystem did not report a stable file identity",
        ));
    }
    Ok(FileIdentity {
        volume: info.dwVolumeSerialNumber,
        index,
    })
}

fn regular_local_file(meta: &fs::Metadata) -> bool {
    let attrs = meta.file_attributes();
    meta.is_file()
        && attrs & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && !crate::scanner::should_skip_cloud_placeholder(attrs)
}

fn require_fixed_volume(path: &Path) -> io::Result<()> {
    let normalized = normalize_path_lower(&path.to_string_lossy());
    if !path.is_absolute()
        || !extract_volume_root(&normalized).is_some_and(|root| check_drive_is_fixed(&root).is_ok())
    {
        return Err(io::Error::other(
            "duplicate copy must be on a fixed local volume",
        ));
    }
    Ok(())
}

fn open_checked(path: &Path, share: u32) -> Result<CheckedFile, String> {
    let check = || -> io::Result<CheckedFile> {
        require_fixed_volume(path)?;
        if !regular_local_file(&fs::symlink_metadata(path)?) {
            return Err(io::Error::other("expected an ordinary local file"));
        }
        let canonical = fs::canonicalize(path)?;
        require_fixed_volume(&canonical)?;
        let mut handle = OpenOptions::new()
            .read(true)
            .share_mode(share)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&canonical)?;
        let metadata = handle.metadata()?;
        if !regular_local_file(&metadata) {
            return Err(io::Error::other("file changed before verification"));
        }
        // The scan hashes the default stream. Named streams can hold different data.
        ensure_no_named_streams(&canonical)?;
        let identity = identity(&handle)?;
        let mut hasher = blake3::Hasher::new();
        // Read the complete locked stream on every check, with fewer Windows reads.
        let capacity = metadata.len().clamp(8192, 1024 * 1024) as usize;
        let mut reader = io::BufReader::with_capacity(capacity, &mut handle);
        io::copy(&mut reader, &mut hasher)?;
        Ok(CheckedFile {
            handle,
            identity,
            digest: hasher.finalize().to_hex().to_string(),
        })
    };
    check().map_err(|err| format!("Cannot verify duplicate file '{}': {}", path.display(), err))
}

fn ensure_no_named_streams(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_HANDLE_EOF, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard,
        WIN32_FIND_STREAM_DATA,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut stream = WIN32_FIND_STREAM_DATA::default();
    let buffer = (&mut stream as *mut WIN32_FIND_STREAM_DATA).cast();
    let finder = unsafe { FindFirstStreamW(wide.as_ptr(), FindStreamInfoStandard, buffer, 0) };
    if finder == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let name = stream
        .cStreamName
        .split(|unit| *unit == 0)
        .next()
        .unwrap_or(&[]);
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

fn members(group: &Value) -> impl Iterator<Item = &str> {
    group["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["path"].as_str())
}

fn matches_scan_digest(group: &Value, digest: &str) -> bool {
    if let Some(versioned) = group.get("content_digest") {
        versioned["algorithm"] == "blake3"
            && versioned["version"] == 1
            && versioned["hex"] == digest
    } else {
        group["hash_sha256"]
            .as_str()
            .is_some_and(|legacy| legacy.len() == 16 && digest.starts_with(legacy))
    }
}

pub(super) struct RecycleScope {
    paths: Vec<String>,
    identities: HashSet<FileIdentity>,
}

impl RecycleScope {
    pub(super) fn new(items: &[PlannedItem]) -> Self {
        let mut paths = Vec::new();
        let mut identities = HashSet::new();
        for item in items
            .iter()
            .filter(|item| item.exists_live && item.blocked_reason.is_none())
        {
            if item.kind == "info" {
                continue;
            }
            let path = if item.kind == "git_worktree_remove" {
                item.target
                    .split_once("||")
                    .map_or(item.target.as_str(), |(_, path)| path)
            } else {
                item.target.as_str()
            };
            paths.push(normalize_path_lower(path));
            if let Ok(canonical) = fs::canonicalize(path) {
                paths.push(normalize_path_lower(&canonical.to_string_lossy()));
            }
            if let Some((volume, index, _)) =
                crate::scanner::query_hardlink_identity(Path::new(path))
            {
                identities.insert(FileIdentity { volume, index });
            }
        }
        Self { paths, identities }
    }

    fn contains(&self, path: &Path, identity: FileIdentity) -> bool {
        if self.identities.contains(&identity) {
            return true;
        }
        let Ok(canonical) = fs::canonicalize(path) else {
            return true;
        };
        let candidate = normalize_path_lower(&canonical.to_string_lossy());
        self.paths.iter().any(|target| {
            candidate == *target
                || candidate
                    .strip_prefix(target)
                    .is_some_and(|suffix| suffix.starts_with('\\'))
        })
    }
}

fn canonical_key(path: &str) -> String {
    crate::safety::canonicalize_with_winapi(Path::new(path))
        .map(|p| normalize_path_lower(&p.to_string_lossy()))
        .unwrap_or_else(|_| normalize_path_lower(path))
}

/// Attach live duplicate evidence before publishing the plan. Generic recycle selections
/// also use this check when a selected path is a known duplicate member.
pub(super) fn attach_proofs(
    items: &mut [PlannedItem],
    report: &Value,
    group_hash: Option<&str>,
    duplicate_only: bool,
) {
    let scope = RecycleScope::new(items);
    let requested: HashSet<_> = items
        .iter()
        .flat_map(|it| [normalize_path_lower(&it.target), canonical_key(&it.target)])
        .collect();
    let mut groups_by_path = HashMap::new();
    for group in report["verified_groups"].as_array().into_iter().flatten() {
        for path in members(group) {
            let key = canonical_key(path);
            let raw_key = normalize_path_lower(path);
            if requested.contains(&key) || requested.contains(&raw_key) {
                groups_by_path
                    .entry(key.clone())
                    .or_insert_with(Vec::new)
                    .push(group);
                if raw_key != key {
                    groups_by_path
                        .entry(raw_key)
                        .or_insert_with(Vec::new)
                        .push(group);
                }
            }
        }
    }
    let advisory_folders: HashSet<_> = report["duplicate_folders"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| g["folders"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .flat_map(|p| [normalize_path_lower(p), canonical_key(p)])
        .collect();
    // A keeper can be shared by several selected items in one group. Hash it at most once
    // per preview. The execution check always reopens and hashes the files again.
    let mut keepers = HashMap::new();
    for item in items.iter_mut().filter(|it| it.blocked_reason.is_none()) {
        let key = canonical_key(&item.target);
        let raw_key = normalize_path_lower(&item.target);
        let groups = groups_by_path
            .get(&key)
            .or_else(|| groups_by_path.get(&raw_key))
            .map_or(&[][..], Vec::as_slice);
        let Some(&group) = groups.first() else {
            if advisory_folders.contains(&key) || advisory_folders.contains(&raw_key) {
                item.blocked_reason = Some(
                    "Folder matches are advisory until the entire trees can be verified."
                        .to_string(),
                );
            } else if duplicate_only || group_hash.is_some() {
                item.blocked_reason =
                    Some("Path is not a member of a current exact duplicate group.".to_string());
            }
            continue;
        };
        if item.kind == "recycle_file" {
            item.kind = DUPLICATE_ACTION.to_string();
        }
        let proof = (|| {
            let group_id = group["hash_sha256"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("Duplicate group has no identifier.")?;
            if groups.len() != 1 || group_hash.is_some_and(|hash| hash != group_id) {
                return Err(
                    "Path does not belong unambiguously to the requested duplicate group."
                        .to_string(),
                );
            }
            if report["verified_groups"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|entry| entry["hash_sha256"] == group_id)
                .count()
                != 1
            {
                return Err("Duplicate group identifier is ambiguous. Run a new scan.".to_string());
            }
            let selected = open_checked(Path::new(&item.target), FILE_SHARE_READ)?;
            if !matches_scan_digest(group, &selected.digest) {
                return Err(
                    "Selected file contents differ from the duplicate scan. Run a new scan."
                        .to_string(),
                );
            }
            let candidates =
                members(group).filter(|path| !requested.contains(&normalize_path_lower(path)));
            let (survivor_path, survivor) = candidates.filter_map(|path| {
                let entry = keepers.entry(path).or_insert_with(|| {
                    open_checked(Path::new(path), FILE_SHARE_READ).ok()
                        .map(|file| (file.identity, file.digest))
                });
                entry.clone().map(|proof| (PathBuf::from(path), proof))
            }).find(|(path, (id, digest))| {
                *id != selected.identity && *digest == selected.digest && !scope.contains(path, *id)
            }).ok_or("Blocked: cannot delete the last remaining copy without a live independent survivor.")?;
            Ok(DuplicateProof {
                group: group_id.to_string(),
                scan_revision: report["generated_at"].as_str().map(str::to_string),
                digest: selected.digest,
                selected: selected.identity,
                survivor: survivor.0,
                survivor_path,
            })
        })();
        match proof {
            Ok(proof) => item.duplicate_proof = Some(proof),
            Err(reason) => item.blocked_reason = Some(reason),
        }
    }
}

impl DuplicateProof {
    pub(super) fn verify_live(
        &self,
        original_target: &str,
        canonical_target: &Path,
        report: &Value,
        scope: &RecycleScope,
    ) -> Result<(File, File), String> {
        let scan_revision = report["generated_at"].as_str();
        let group = report["verified_groups"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|group| group["hash_sha256"] == self.group);
        let target_key = normalize_path_lower(original_target);
        let canon_target_key = normalize_path_lower(&canonical_target.to_string_lossy());
        let survivor_key = normalize_path_lower(&self.survivor_path.to_string_lossy());
        let canon_survivor_key = canonical_key(&self.survivor_path.to_string_lossy());
        if scan_revision != self.scan_revision.as_deref()
            || !group.is_some_and(|group| {
                members(group).any(|path| {
                    let k = normalize_path_lower(path);
                    let ck = canonical_key(path);
                    k == target_key || k == canon_target_key || ck == canon_target_key
                }) && members(group).any(|path| {
                    let k = normalize_path_lower(path);
                    let ck = canonical_key(path);
                    k == survivor_key || k == canon_survivor_key || ck == canon_survivor_key
                }) && matches_scan_digest(group, &self.digest)
            })
        {
            return Err("Duplicate scan evidence changed. Create a new preview.".to_string());
        }
        let survivor = open_checked(&self.survivor_path, FILE_SHARE_READ)?;
        let selected = open_checked(canonical_target, FILE_SHARE_READ | FILE_SHARE_DELETE)?;
        if survivor.identity != self.survivor
            || selected.identity != self.selected
            || selected.identity == survivor.identity
            || selected.digest != self.digest
            || survivor.digest != self.digest
            || scope.contains(&self.survivor_path, survivor.identity)
        {
            return Err("Duplicate contents, file identity or independent survivor changed. Create a new preview.".to_string());
        }
        Ok((selected.handle, survivor.handle))
    }

    /// Paranoia-mode live verification: runs full BLAKE3 verification and, when
    /// `verify_bytes` is `true`, performs a streaming byte-for-byte comparison
    /// across both locked handles from offset 0 before approving execution.
    #[allow(dead_code)]
    pub(super) fn verify_live_paranoia(
        &self,
        original_target: &str,
        canonical_target: &Path,
        report: &Value,
        scope: &RecycleScope,
        verify_bytes: bool,
    ) -> Result<(File, File), String> {
        let (mut selected, mut survivor) =
            self.verify_live(original_target, canonical_target, report, scope)?;
        if verify_bytes {
            let equal = compare_files_byte_for_byte(&mut selected, &mut survivor)
                .map_err(|e| format!("Paranoia byte-for-byte verification error: {e}"))?;
            if !equal {
                return Err(
                    "Paranoia mode blocked deletion: byte-for-byte comparison detected a mismatch."
                        .to_string(),
                );
            }
        }
        Ok((selected, survivor))
    }
}

/// Streaming byte-for-byte comparison between two open file handles (rewinds both to offset 0).
pub fn compare_files_byte_for_byte(a: &mut File, b: &mut File) -> io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    const CHUNK: usize = 64 * 1024;
    a.seek(SeekFrom::Start(0))?;
    b.seek(SeekFrom::Start(0))?;
    let mut ba = vec![0u8; CHUNK];
    let mut bb = vec![0u8; CHUNK];
    loop {
        let na = a.read(&mut ba)?;
        let nb = b.read(&mut bb)?;
        if na != nb {
            // Handle partial reads asymmetrically if one stream returns shorter chunks.
            let mut rem_a = &ba[..na];
            let mut rem_b = &bb[..nb];
            if na == 0 || nb == 0 {
                return Ok(false);
            }
            let min_n = na.min(nb);
            if rem_a[..min_n] != rem_b[..min_n] {
                return Ok(false);
            }
            if na > nb {
                rem_a = &rem_a[min_n..];
                let mut offset = 0usize;
                while offset < rem_a.len() {
                    let n = b.read(&mut bb[..rem_a.len() - offset])?;
                    if n == 0 || bb[..n] != rem_a[offset..offset + n] {
                        return Ok(false);
                    }
                    offset += n;
                }
            } else {
                rem_b = &rem_b[min_n..];
                let mut offset = 0usize;
                while offset < rem_b.len() {
                    let n = a.read(&mut ba[..rem_b.len() - offset])?;
                    if n == 0 || ba[..n] != rem_b[offset..offset + n] {
                        return Ok(false);
                    }
                    offset += n;
                }
            }
            continue;
        }
        if na == 0 {
            return Ok(true);
        }
        if ba[..na] != bb[..nb] {
            return Ok(false);
        }
    }
}

/// Report returned by `verify_duplicate_group_paranoia`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GroupParanoiaReport {
    pub ok: bool,
    pub all_identical: bool,
    pub digest_blake3: String,
    pub byte_size: u64,
    pub compared_count: usize,
    pub mismatches: Vec<String>,
}

/// Contract-aligned paranoia verification over a group of duplicate candidate paths:
/// enforces ADS/reparse/local-fixed-volume checks, computes full BLAKE3 digests,
/// and performs streaming 64 KiB byte-for-byte comparison against the first file.
pub fn verify_duplicate_group_paranoia(paths: &[PathBuf]) -> Result<GroupParanoiaReport, String> {
    if paths.len() < 2 {
        return Err("Provide at least two file paths to verify byte-for-byte".to_string());
    }
    let mut reference = open_checked(&paths[0], FILE_SHARE_READ)?;
    let byte_size = reference
        .handle
        .metadata()
        .map_err(|e| format!("Cannot read metadata for '{}': {e}", paths[0].display()))?
        .len();
    let digest_blake3 = reference.digest.clone();
    let mut mismatches = Vec::new();
    let mut compared_count = 1usize;

    for candidate in &paths[1..] {
        compared_count += 1;
        let mut other = match open_checked(candidate, FILE_SHARE_READ) {
            Ok(f) => f,
            Err(err) => {
                mismatches.push(format!("{}: {err}", candidate.display()));
                continue;
            }
        };
        let other_size = other.handle.metadata().map(|m| m.len()).unwrap_or(0);
        if other_size != byte_size || other.digest != digest_blake3 {
            mismatches.push(candidate.to_string_lossy().to_string());
            continue;
        }
        match compare_files_byte_for_byte(&mut reference.handle, &mut other.handle) {
            Ok(true) => {}
            Ok(false) => mismatches.push(candidate.to_string_lossy().to_string()),
            Err(e) => mismatches.push(format!("{}: {e}", candidate.display())),
        }
    }

    Ok(GroupParanoiaReport {
        ok: true,
        all_identical: mismatches.is_empty(),
        digest_blake3,
        byte_size,
        compared_count,
        mismatches,
    })
}

/// Convenience helper for API/caller paranoia verification of two file paths on disk:
/// checks matching length, full BLAKE3 hash, and (if `verify_bytes`) streaming byte-for-byte equality.
pub fn verify_pair_paranoia(a: &Path, b: &Path, verify_bytes: bool) -> Result<bool, String> {
    let mut fa = open_checked(a, FILE_SHARE_READ)?;
    let mut fb = open_checked(b, FILE_SHARE_READ)?;
    if fa.digest != fb.digest {
        return Ok(false);
    }
    if verify_bytes {
        compare_files_byte_for_byte(&mut fa.handle, &mut fb.handle)
            .map_err(|e| format!("Byte-for-byte comparison failed: {e}"))
    } else {
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::build_section_plan_with_store;
    use serde_json::json;

    #[test]
    fn non_local_survivors_are_ineligible() {
        for path in [r"\\fixture-host\folder\keeper.bin", r"relative\keeper.bin"] {
            assert!(require_fixed_volume(Path::new(path)).is_err());
        }
    }

    struct Fixture {
        root: PathBuf,
        data: PathBuf,
        copy: PathBuf,
        keeper: PathBuf,
        report: Value,
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(crate::journal::new_session_id());
            let data = root.join("data");
            let copy = root.join("copy.tmp");
            let keeper = root.join("keep_dir").join("original.tmp");
            fs::create_dir_all(&data).unwrap();
            fs::create_dir_all(keeper.parent().unwrap()).unwrap();
            fs::write(&copy, b"original").unwrap();
            fs::write(&keeper, b"original").unwrap();
            let hash = blake3::hash(b"original").to_hex().to_string();
            let report = json!({"generated_at": "fixture-1", "verified_groups": [{
                "hash_sha256": &hash[..16],
                "content_digest": {"algorithm": "blake3", "version": 1, "hex": hash},
                "files": [{"path": copy, "is_recommended_keep": false}, {"path": keeper, "is_recommended_keep": true}],
            }]});
            fs::write(data.join("duplicates.json"), report.to_string()).unwrap();
            Self {
                root,
                data,
                copy,
                keeper,
                report,
            }
        }

        fn selected(&self) -> [String; 1] {
            [self.copy.to_string_lossy().into_owned()]
        }

        // These fixtures supply eligible items before calling the duplicate policy so the
        // tests can run without Windows Shell, and never attempt a recycle effect.
        fn proof_items(&self, paths: &[String], duplicate_only: bool) -> Vec<PlannedItem> {
            let (plan, _) = crate::action::build_recycle_plan_for_paths(paths);
            let mut items = plan.items;
            for item in &mut items {
                assert!(item.exists_live);
                item.blocked_reason = None;
            }
            attach_proofs(&mut items, &self.report, None, duplicate_only);
            items
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn section_plans_block_absent_and_changed_keepers() {
        let fixture = Fixture::new();
        for changed in [true, false] {
            if changed {
                fs::write(&fixture.keeper, b"changed!").unwrap();
            } else {
                fs::remove_file(&fixture.keeper).unwrap();
            }
            let (plan, response) = build_section_plan_with_store(&fixture.data, "duplicates", "");
            assert_eq!(response["executable_count"], 0);
            assert!(plan.items[0].blocked_reason.is_some());
            let items = fixture.proof_items(&fixture.selected(), true);
            assert!(items[0]
                .blocked_reason
                .as_deref()
                .unwrap()
                .contains("survivor"));
        }
    }

    #[test]
    fn buffered_verification_reads_the_tail_after_multiple_full_buffers() {
        let fixture = Fixture::new();
        let mut bytes = vec![0x61; 2 * 1024 * 1024 + 1];
        fs::write(&fixture.copy, &bytes).unwrap();
        fs::write(&fixture.keeper, &bytes).unwrap();
        assert!(verify_pair_paranoia(&fixture.copy, &fixture.keeper, false).unwrap());
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&fixture.keeper, &bytes).unwrap();
        assert!(!verify_pair_paranoia(&fixture.copy, &fixture.keeper, false).unwrap());
    }

    #[test]
    fn duplicate_execution_blocks_same_size_change_after_preview() {
        let fixture = Fixture::new();
        let items = fixture.proof_items(&fixture.selected(), true);
        let item = &items[0];
        assert!(item.duplicate_proof.is_some(), "{:?}", item.blocked_reason);
        let scope = RecycleScope::new(&items);
        let proof = item.duplicate_proof.as_ref().unwrap();
        let handles = proof
            .verify_live(&item.target, &fixture.copy, &fixture.report, &scope)
            .expect("unchanged files should pass the execution guard");
        assert!(
            fs::write(&fixture.keeper, b"changed!").is_err(),
            "guard must deny concurrent writes"
        );
        drop(handles);
        fs::write(&fixture.keeper, b"changed!").unwrap();
        let error = proof
            .verify_live(&item.target, &fixture.copy, &fixture.report, &scope)
            .unwrap_err();
        assert!(error.contains("survivor"));
        assert_eq!(fs::read(&fixture.copy).unwrap(), b"original");
    }

    #[test]
    fn duplicate_plan_refuses_hardlink_survivor_and_selected_ancestor() {
        let fixture = Fixture::new();
        let mut selected = fixture.selected().to_vec();
        selected.push(
            fixture
                .keeper
                .parent()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        );
        let items = fixture.proof_items(&selected, false);
        assert!(items[0].blocked_reason.is_some());
        assert_eq!(items[1].kind, "recycle_dir");
        assert!(items[1].blocked_reason.is_none());

        let original_id = open_checked(&fixture.copy, FILE_SHARE_READ)
            .unwrap()
            .identity;
        let file_alias = RecycleScope {
            paths: Vec::new(),
            identities: HashSet::from([original_id]),
        };
        assert!(file_alias.contains(&fixture.copy, original_id));

        fs::remove_file(&fixture.keeper).unwrap();
        match fs::hard_link(&fixture.copy, &fixture.keeper) {
            Ok(()) => {
                let items = fixture.proof_items(&fixture.selected(), true);
                assert!(items[0].blocked_reason.is_some());
            }
            // The sandbox may deny hardlink creation. The identity check above still runs.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
            Err(error) => panic!("cannot create hardlink fixture: {error}"),
        }
    }

    #[test]
    fn a_second_preview_cannot_recycle_the_survivor_after_the_first_effect() {
        let fixture = Fixture::new();
        let first = fixture.proof_items(&fixture.selected(), true);
        let second = fixture.proof_items(&[fixture.keeper.to_string_lossy().into_owned()], true);
        let item = &second[0];
        let proof = item.duplicate_proof.as_ref().unwrap();
        assert!(first[0].duplicate_proof.is_some());
        fs::remove_file(&fixture.copy).unwrap(); // Simulate the first approved effect on a fixture.
        let scope = RecycleScope::new(&second);
        assert!(proof
            .verify_live(&item.target, &fixture.keeper, &fixture.report, &scope)
            .is_err());
        assert_eq!(fs::read(&fixture.keeper).unwrap(), b"original");
    }

    #[test]
    fn duplicate_folders_are_advisory_and_unrelated_files_still_preview() {
        let mut fixture = Fixture::new();
        let folder = fixture.keeper.parent().unwrap();
        let other = fixture.root.join("other.tmp");
        fs::write(&other, b"distinct").unwrap();
        fixture.report["duplicate_folders"] = json!([{"folders":[folder]}]);
        let selected = [
            folder.to_string_lossy().into_owned(),
            other.to_string_lossy().into_owned(),
        ];
        let items = fixture.proof_items(&selected, false);
        assert!(items[0]
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("advisory"));
        assert_eq!(items[1].kind, "recycle_file");
        assert!(items[1].blocked_reason.is_none());
    }

    #[test]
    fn paranoia_byte_for_byte_verification_passes_identical_and_rejects_diff() {
        let fixture = Fixture::new();
        assert!(verify_pair_paranoia(&fixture.copy, &fixture.keeper, true).unwrap());
        assert!(verify_pair_paranoia(&fixture.copy, &fixture.keeper, false).unwrap());

        let items = fixture.proof_items(&fixture.selected(), true);
        let scope = RecycleScope::new(&items);
        let proof = items[0].duplicate_proof.as_ref().unwrap();
        assert!(proof
            .verify_live_paranoia(
                &items[0].target,
                &fixture.copy,
                &fixture.report,
                &scope,
                true
            )
            .is_ok());

        let diff = fixture.root.join("diff.tmp");
        fs::write(&diff, b"originaX").unwrap();
        assert!(!verify_pair_paranoia(&fixture.copy, &diff, true).unwrap());
        assert!(!verify_pair_paranoia(&fixture.copy, &diff, false).unwrap());

        let grp_ok =
            verify_duplicate_group_paranoia(&[fixture.copy.clone(), fixture.keeper.clone()])
                .unwrap();
        assert!(grp_ok.ok && grp_ok.all_identical);
        assert_eq!(grp_ok.compared_count, 2);
        assert!(grp_ok.mismatches.is_empty());

        let grp_bad = verify_duplicate_group_paranoia(&[
            fixture.copy.clone(),
            fixture.keeper.clone(),
            diff.clone(),
        ])
        .unwrap();
        assert!(grp_bad.ok && !grp_bad.all_identical);
        assert_eq!(grp_bad.mismatches.len(), 1);
    }
}
