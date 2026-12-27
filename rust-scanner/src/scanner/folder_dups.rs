use super::duplicates::{full_blake3, full_blake3_bytes_verified};
use super::fs_meta::{
    fmt_mb, precheck_non_reparse_dir, read_dir_fast, read_dir_fast_with_ids,
    should_skip_cloud_placeholder, FILE_ATTRIBUTE_REPARSE_POINT,
};
use super::hash_cache::HashCache;
use dashmap::DashMap;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::RwLock;

static MERKLE_DIRS_VISITED: AtomicU64 = AtomicU64::new(0);
static MERKLE_SKEL_DIRS_VISITED: AtomicU64 = AtomicU64::new(0);
static MERKLE_FILES_HASHED: AtomicU64 = AtomicU64::new(0);
static MERKLE_BYTES_VISITED: AtomicU64 = AtomicU64::new(0);
static MERKLE_CAND_BUCKETS: AtomicU64 = AtomicU64::new(0);
static MERKLE_TOP_ROOTS: AtomicU64 = AtomicU64::new(0);
static MERKLE_SURVIVING_ROOTS: AtomicU64 = AtomicU64::new(0);

pub(super) fn format_merkle_perf_counters() -> String {
    format!(
        "cand_buckets={} top_roots={} skel_dirs={} surviving_roots={} merkle_dirs={} files_hashed={} bytes_gb={:.2}",
        MERKLE_CAND_BUCKETS.load(Ordering::Relaxed),
        MERKLE_TOP_ROOTS.load(Ordering::Relaxed),
        MERKLE_SKEL_DIRS_VISITED.load(Ordering::Relaxed),
        MERKLE_SURVIVING_ROOTS.load(Ordering::Relaxed),
        MERKLE_DIRS_VISITED.load(Ordering::Relaxed),
        MERKLE_FILES_HASHED.load(Ordering::Relaxed),
        MERKLE_BYTES_VISITED.load(Ordering::Relaxed) as f64 / 1_073_741_824.0,
    )
}
// ============================================================================
// WS12 #4 â€” Duplicate & Similar Folders (Merkle Tree from child BLAKE3 hashes)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DuplicateFolderGroup {
    pub merkle_hash: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub total_mb: f64,
    pub recoverable_bytes: u64,
    pub recoverable_mb: f64,
    pub folders: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SimilarFolderPair {
    pub folder_a: String,
    pub folder_b: String,
    pub shared_files: usize,
    pub total_unique_files: usize,
    pub similarity: f64,
    pub shared_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct FolderDuplicateReport {
    pub duplicate_folders: Vec<DuplicateFolderGroup>,
    pub similar_folders: Vec<SimilarFolderPair>,
}

const MAX_MERKLE_DEPTH: usize = 64;

struct DirMerkleNode {
    path: String,
    merkle_hash: String,
    total_files: usize,
    total_bytes: u64,
    file_hashes: HashMap<String, u64>, // BLAKE3 hex -> size
    /// Unique `(volume_serial, file_index)` identities contained in this folder tree.
    /// Used to prevent hardlinked folder clones from being reported as reclaimable duplicates.
    inodes: HashSet<(u32, u64)>,
}

struct DirSkelNode {
    path: String,
    skel_hash: [u8; 32],
    total_files: usize,
    total_bytes: u64,
}

/// Stage 1 metadata-only fail-closed structural skeleton via `read_dir_fast` (ZERO file opens!).
/// Preserves every fail-closed rule of `compute_dir_merkle` AND emits complete child subtrees
/// even when an ancestor directory is incomplete, guaranteeing 100% mathematical superset parity.
fn compute_dir_skeleton(
    dir: &Path,
    depth: usize,
    is_top_call: bool,
    out_nodes: &mut Vec<DirSkelNode>,
    cancel: Option<&AtomicBool>,
) -> Option<DirSkelNode> {
    if depth >= MAX_MERKLE_DEPTH || cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    if is_top_call && !precheck_non_reparse_dir(dir) {
        return None;
    }
    let (entries, partial_err) = read_dir_fast(dir).ok()?;
    MERKLE_SKEL_DIRS_VISITED.fetch_add(1, Ordering::Relaxed);
    let mut direct_files: Vec<(String, u64)> = Vec::new();
    let mut child_dirs: Vec<(String, DirSkelNode)> = Vec::new();
    let mut total_files: usize = 0;
    let mut total_bytes: u64 = 0;
    let mut complete = partial_err.is_none();

    for entry in entries {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return None;
        }
        let attrs = entry.attributes;
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            complete = false;
            continue;
        }
        let name_lower = entry.file_name.to_string_lossy().to_lowercase();
        if entry.is_dir() {
            if matches!(
                name_lower.as_str(),
                ".git" | ".hg" | ".svn" | "node_modules" | "$recycle.bin"
            ) {
                complete = false;
                continue;
            }
            let child_path = dir.join(&entry.file_name);
            if let Some(child) =
                compute_dir_skeleton(&child_path, depth + 1, false, out_nodes, cancel)
            {
                total_files += child.total_files;
                total_bytes = total_bytes.saturating_add(child.total_bytes);
                child_dirs.push((name_lower, child));
            } else {
                complete = false;
            }
        } else {
            // Reject Win32 device pseudo-entries (`FILE_ATTRIBUTE_DEVICE = 0x40`) fail-closed.
            if (attrs & 0x40) != 0 || should_skip_cloud_placeholder(attrs) {
                complete = false;
                continue;
            }
            total_files += 1;
            total_bytes = total_bytes.saturating_add(entry.size);
            direct_files.push((name_lower, entry.size));
        }
    }

    if !complete {
        for (_, child) in child_dirs {
            out_nodes.push(child);
        }
        return None;
    }

    direct_files.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    child_dirs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.skel_hash.cmp(&b.1.skel_hash)));

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"ATLAS_DIR_SKEL_V1");
    for (fname, fsz) in &direct_files {
        hasher.update(b"F:");
        hasher.update(&(fname.len() as u32).to_le_bytes());
        hasher.update(fname.as_bytes());
        hasher.update(&fsz.to_le_bytes());
    }
    for (dname, child) in &child_dirs {
        hasher.update(b"D:");
        hasher.update(&(dname.len() as u32).to_le_bytes());
        hasher.update(dname.as_bytes());
        hasher.update(&child.skel_hash);
    }
    let skel_hash = *hasher.finalize().as_bytes();
    let node = DirSkelNode {
        path: dir.to_string_lossy().to_string(),
        skel_hash,
        total_files,
        total_bytes,
    };
    for (_, child) in child_dirs {
        out_nodes.push(child);
    }
    Some(node)
}

#[inline]
fn ntfs_vol_serial_for_dir(dir: &Path) -> Option<u32> {
    let lossy = dir.to_string_lossy();
    let b = lossy.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let drive = format!("{}:\\", b[0] as char);
        crate::mft::query_volume_info_local(&drive)
            .ok()
            .filter(|v| v.is_ntfs)
            .map(|v| v.volume_serial)
    } else {
        None
    }
}

/// Computes a fail-closed BLAKE3 Merkle tree for `dir`.
/// Returns `None` if ANY entry is unreadable, locked, a reparse point, a cloud placeholder,
/// VCS/package metadata (`.git`, `node_modules`, `$recycle.bin`), or exceeds `MAX_MERKLE_DEPTH`,
/// so two folders with different skipped/unreadable contents can NEVER produce an identical hash.
fn compute_dir_merkle(
    dir: &Path,
    depth: usize,
    out_nodes: &mut Vec<DirMerkleNode>,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
) -> Option<DirMerkleNode> {
    compute_dir_merkle_with_serial(
        dir,
        depth,
        true,
        ntfs_vol_serial_for_dir(dir),
        out_nodes,
        cancel,
        hash_cache,
    )
}

fn compute_dir_merkle_with_serial(
    dir: &Path,
    depth: usize,
    is_top_call: bool,
    ntfs_serial: Option<u32>,
    out_nodes: &mut Vec<DirMerkleNode>,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
) -> Option<DirMerkleNode> {
    if depth >= MAX_MERKLE_DEPTH || cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    if is_top_call && !precheck_non_reparse_dir(dir) {
        return None;
    }
    let (entries, partial_err) = if ntfs_serial.is_some() {
        read_dir_fast_with_ids(dir, false).ok()?
    } else {
        read_dir_fast(dir).ok()?
    };
    MERKLE_DIRS_VISITED.fetch_add(1, Ordering::Relaxed);
    let mut direct_files: Vec<(String, String, u64)> = Vec::new();
    let mut child_dirs: Vec<(String, DirMerkleNode)> = Vec::new();
    let mut file_hashes: HashMap<String, u64> = HashMap::new();
    let mut inodes: HashSet<(u32, u64)> = HashSet::new();
    let mut total_files: usize = 0;
    let mut total_bytes: u64 = 0;
    let mut complete = partial_err.is_none();

    for entry in entries {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return None;
        }
        let attrs = entry.attributes;
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            complete = false;
            continue;
        }
        let path = dir.join(&entry.file_name);
        let name_lower = entry.file_name.to_string_lossy().to_lowercase();

        if entry.is_dir() {
            if matches!(
                name_lower.as_str(),
                ".git" | ".hg" | ".svn" | "node_modules" | "$recycle.bin"
            ) {
                complete = false;
                continue;
            }
            if let Some(child) = compute_dir_merkle_with_serial(
                &path,
                depth + 1,
                false,
                ntfs_serial,
                out_nodes,
                cancel,
                hash_cache,
            ) {
                total_files += child.total_files;
                total_bytes = total_bytes.saturating_add(child.total_bytes);
                for (h, sz) in &child.file_hashes {
                    file_hashes.entry(h.clone()).or_insert(*sz);
                }
                inodes.extend(&child.inodes);
                child_dirs.push((name_lower, child));
            } else {
                complete = false;
            }
        } else {
            if (attrs & 0x40) != 0 || should_skip_cloud_placeholder(attrs) {
                complete = false;
                continue;
            }
            // Fast zero-open `HashCache` hit using live `(vol_serial, file_id, size, mtime_ns)`
            // just returned by `read_dir_fast_with_ids` (`FileIdExtdDirectoryInfo`)!
            let resolved = if let (Some(cache), Some(vs)) = (hash_cache, ntfs_serial) {
                if entry.file_id != 0 {
                    let key = super::hash_cache::HashCacheKey {
                        vol_serial: vs,
                        file_index: entry.file_id,
                        size: entry.size,
                        mtime_ns: entry.mtime_ns,
                    };
                    if let Some(digest) = cache.read().ok().and_then(|c| c.get(&key)) {
                        Some((digest, (vs, entry.file_id), entry.size))
                    } else {
                        full_blake3_bytes_verified(
                            &path,
                            Some((vs, entry.file_id)),
                            cancel,
                            hash_cache,
                        )
                    }
                } else {
                    full_blake3_bytes_verified(&path, None, cancel, hash_cache)
                }
            } else {
                full_blake3_bytes_verified(&path, None, cancel, hash_cache)
            };
            let Some((digest_bytes, (vs, fi), sz)) = resolved else {
                complete = false;
                continue;
            };
            let hash = blake3::Hash::from_bytes(digest_bytes).to_hex().to_string();
            MERKLE_FILES_HASHED.fetch_add(1, Ordering::Relaxed);
            MERKLE_BYTES_VISITED.fetch_add(sz, Ordering::Relaxed);
            inodes.insert((vs, fi));
            total_files += 1;
            total_bytes = total_bytes.saturating_add(sz);
            file_hashes.entry(hash.clone()).or_insert(sz);
            direct_files.push((name_lower, hash, sz));
        }
    }

    // Emit valid child nodes regardless so complete sibling subtrees are still discovered,
    // even if this parent folder itself is incomplete.
    if !complete {
        for (_, child) in child_dirs {
            out_nodes.push(child);
        }
        return None;
    }

    direct_files.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    child_dirs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.merkle_hash.cmp(&b.1.merkle_hash)));

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"ATLAS_DIR_MERKLE_V2");
    for (fname, fhash, fsz) in &direct_files {
        hasher.update(b"F:");
        hasher.update(&(fname.len() as u32).to_le_bytes());
        hasher.update(fname.as_bytes());
        hasher.update(b":");
        hasher.update(fhash.as_bytes());
        hasher.update(&fsz.to_le_bytes());
    }
    for (dname, child) in &child_dirs {
        hasher.update(b"D:");
        hasher.update(&(dname.len() as u32).to_le_bytes());
        hasher.update(dname.as_bytes());
        hasher.update(b":");
        hasher.update(child.merkle_hash.as_bytes());
    }
    let merkle_hash = hasher.finalize().to_hex().to_string();

    let node = DirMerkleNode {
        path: dir.to_string_lossy().to_string(),
        merkle_hash,
        total_files,
        total_bytes,
        file_hashes,
        inodes,
    };

    for (_, child) in child_dirs {
        out_nodes.push(child);
    }

    Some(node)
}

/// Filters a Merkle-matched folder group so hardlink-only clones (folders sharing identical
/// underlying NTFS file inodes with an earlier folder in the group) are collapsed.
fn filter_independent_folder_copies<'a>(group: Vec<&'a DirMerkleNode>) -> Vec<&'a DirMerkleNode> {
    let mut kept: Vec<&'a DirMerkleNode> = Vec::new();
    for node in group {
        let is_hardlink_clone = kept
            .iter()
            .any(|prev| !node.inodes.is_empty() && prev.inodes == node.inodes);
        if !is_hardlink_clone {
            kept.push(node);
        }
    }
    kept
}

fn is_ancestor_or_descendant(a: &str, b: &str) -> bool {
    let al = a.to_lowercase();
    let bl = b.to_lowercase();
    let a_pref = if al.ends_with('\\') {
        al.clone()
    } else {
        format!("{}\\", al)
    };
    let b_pref = if bl.ends_with('\\') {
        bl.clone()
    } else {
        format!("{}\\", bl)
    };
    al == bl || bl.starts_with(&a_pref) || al.starts_with(&b_pref)
}

/// Removes duplicate and descendant paths so Merkle traversal never walks overlapping roots (B02).
/// Preserves descendants whose relative depth from an ancestor root is `>= MAX_MERKLE_DEPTH`
/// so deep candidates are never silently dropped.
fn prune_overlapping_roots(mut dirs: Vec<String>) -> Vec<String> {
    dirs.sort_by(|a, b| {
        a.len()
            .cmp(&b.len())
            .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
    });
    let mut roots: Vec<String> = Vec::with_capacity(dirs.len());
    let mut roots_lower_prefix: Vec<String> = Vec::with_capacity(dirs.len());
    for d in dirs {
        let dl = d.to_lowercase().trim_end_matches('\\').to_string();
        let covered_by_ancestor = roots_lower_prefix.iter().any(|r| {
            if dl == *r {
                return true;
            }
            if let Some(tail) = dl
                .strip_prefix(r.as_str())
                .and_then(|s| s.strip_prefix('\\'))
            {
                let rel_depth = tail.split('\\').filter(|c| !c.is_empty()).count();
                rel_depth < MAX_MERKLE_DEPTH
            } else {
                false
            }
        });
        if covered_by_ancestor {
            continue;
        }
        roots_lower_prefix.push(dl);
        roots.push(d);
    }
    roots
}

/// Given folder `(bytes, file_count)` maps from a full storage scan, groups candidate
/// directories that share identical `(total_bytes, file_count)` and verifies exact identity
/// in parallel using `compute_dir_merkle` (BLAKE3 Merkle tree).
pub fn find_duplicate_folders_from_stats(
    folder_bytes: &DashMap<String, u64>,
    folder_files: &DashMap<String, u64>,
    min_bytes: u64,
    min_files: u64,
    max_candidate_buckets: usize,
) -> Vec<DuplicateFolderGroup> {
    find_duplicate_folders_from_stats_with_options(
        folder_bytes,
        folder_files,
        min_bytes,
        min_files,
        max_candidate_buckets,
        None,
        None,
    )
}

/// Cancellable, hash-cache-backed variant of [`find_duplicate_folders_from_stats`] that
/// eliminates overlapping root traversals (B02, B17).
pub fn find_duplicate_folders_from_stats_with_options(
    folder_bytes: &DashMap<String, u64>,
    folder_files: &DashMap<String, u64>,
    min_bytes: u64,
    min_files: u64,
    max_candidate_buckets: usize,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
) -> Vec<DuplicateFolderGroup> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Vec::new();
    }
    MERKLE_DIRS_VISITED.store(0, Ordering::Relaxed);
    MERKLE_SKEL_DIRS_VISITED.store(0, Ordering::Relaxed);
    MERKLE_FILES_HASHED.store(0, Ordering::Relaxed);
    MERKLE_BYTES_VISITED.store(0, Ordering::Relaxed);
    MERKLE_SURVIVING_ROOTS.store(0, Ordering::Relaxed);
    let mut by_sig: HashMap<(u64, u64), Vec<String>> = HashMap::new();
    for entry in folder_bytes.iter() {
        let path = entry.key();
        let bytes = *entry.value();
        if bytes < min_bytes || path.len() <= 3 {
            continue;
        }
        let files = folder_files.get(path).map(|v| *v).unwrap_or(0);
        if files < min_files {
            continue;
        }
        let lower = path.to_lowercase();
        if lower.contains("\\windows\\")
            || lower.contains("\\program files")
            || lower.contains("\\programdata\\")
            || lower.contains("\\$recycle.bin")
            || lower.contains("\\.git")
            || lower.contains("\\node_modules")
        {
            continue;
        }
        by_sig.entry((bytes, files)).or_default().push(path.clone());
    }

    let mut candidate_buckets: Vec<((u64, u64), Vec<String>)> = by_sig
        .into_iter()
        .filter(|(_, dirs)| dirs.len() >= 2)
        .collect();
    candidate_buckets.sort_by_key(|((bytes, _), dirs)| {
        std::cmp::Reverse(bytes.saturating_mul(dirs.len() as u64 - 1))
    });
    candidate_buckets.truncate(max_candidate_buckets);
    MERKLE_CAND_BUCKETS.store(candidate_buckets.len() as u64, Ordering::Relaxed);

    let candidate_dirs_raw: Vec<String> = candidate_buckets
        .into_iter()
        .flat_map(|(_, dirs)| dirs.into_iter().take(16))
        .collect();
    let candidate_set: HashSet<String> = candidate_dirs_raw
        .iter()
        .map(|d| d.to_lowercase().trim_end_matches('\\').to_string())
        .collect();
    let top_roots = prune_overlapping_roots(candidate_dirs_raw);
    MERKLE_TOP_ROOTS.store(top_roots.len() as u64, Ordering::Relaxed);

    // Stage 1: Fast metadata-only structural skeleton (`read_dir_fast`, 0 file opens!).
    // Prunes any candidate tree whose exact fail-closed `(total_files, total_bytes, skel_hash)`
    // is unique across all candidate nodes — unique trees cannot have a Merkle content duplicate.
    let skel_nodes: Vec<DirSkelNode> = top_roots
        .into_par_iter()
        .flat_map(|dir_str| {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return Vec::new();
            }
            let p = Path::new(&dir_str);
            let mut local_nodes = Vec::new();
            if let Some(root_node) = compute_dir_skeleton(p, 0, true, &mut local_nodes, cancel) {
                local_nodes.push(root_node);
            }
            local_nodes
                .into_iter()
                .filter(|n| {
                    (n.total_files as u64) >= min_files
                        && n.total_bytes >= min_bytes
                        && candidate_set
                            .contains(&n.path.to_lowercase().trim_end_matches('\\').to_string())
                })
                .collect::<Vec<_>>()
        })
        .collect();

    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Vec::new();
    }

    let mut by_skel: HashMap<(usize, u64, [u8; 32]), Vec<String>> = HashMap::new();
    for sn in skel_nodes {
        by_skel
            .entry((sn.total_files, sn.total_bytes, sn.skel_hash))
            .or_default()
            .push(sn.path);
    }

    let surviving_dirs: Vec<String> = by_skel
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .flat_map(|(_, paths)| paths)
        .collect();
    if surviving_dirs.len() < 2 {
        return Vec::new();
    }
    let surviving_set: HashSet<String> = surviving_dirs
        .iter()
        .map(|d| d.to_lowercase().trim_end_matches('\\').to_string())
        .collect();
    let stage2_roots = prune_overlapping_roots(surviving_dirs);
    MERKLE_SURVIVING_ROOTS.store(stage2_roots.len() as u64, Ordering::Relaxed);

    // Stage 2: Full BLAKE3 `ATLAS_DIR_MERKLE_V2` content hash + hardlink inode verification ONLY
    // on structurally identical candidate trees, reusing `hash_cache` from exact duplicate pass.
    let nodes: Vec<DirMerkleNode> = stage2_roots
        .into_par_iter()
        .flat_map(|dir_str| {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return Vec::new();
            }
            let p = Path::new(&dir_str);
            let mut local_nodes = Vec::new();
            if let Some(root_node) = compute_dir_merkle(p, 0, &mut local_nodes, cancel, hash_cache)
            {
                local_nodes.push(root_node);
            }
            local_nodes
                .into_iter()
                .filter(|n| {
                    (n.total_files as u64) >= min_files
                        && n.total_bytes >= min_bytes
                        && surviving_set
                            .contains(&n.path.to_lowercase().trim_end_matches('\\').to_string())
                })
                .collect::<Vec<_>>()
        })
        .collect();

    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Vec::new();
    }

    let mut by_merkle: HashMap<String, Vec<&DirMerkleNode>> = HashMap::new();
    for node in &nodes {
        by_merkle
            .entry(node.merkle_hash.clone())
            .or_default()
            .push(node);
    }

    let mut duplicate_folders: Vec<DuplicateFolderGroup> = Vec::new();
    for (merkle_hash, mut group) in by_merkle {
        group.sort_by(|a, b| a.path.cmp(&b.path));
        let group = filter_independent_folder_copies(group);
        if group.len() < 2 {
            continue;
        }
        let folders: Vec<String> = group.iter().map(|n| n.path.clone()).collect();
        let total_bytes = group[0].total_bytes;
        let file_count = group[0].total_files;
        let recoverable_bytes = total_bytes.saturating_mul((group.len() - 1) as u64);
        duplicate_folders.push(DuplicateFolderGroup {
            merkle_hash,
            file_count,
            total_bytes,
            total_mb: fmt_mb(total_bytes),
            recoverable_bytes,
            recoverable_mb: fmt_mb(recoverable_bytes),
            folders,
        });
    }

    // Prune child duplicate groups whose parents are already reported as identical duplicates
    let exact_roots: Vec<String> = duplicate_folders
        .iter()
        .flat_map(|g| g.folders.iter().map(|f| f.to_lowercase()))
        .collect();
    duplicate_folders.retain(|g| {
        !g.folders.iter().all(|f| {
            let fl = f.to_lowercase();
            exact_roots
                .iter()
                .any(|parent| parent != &fl && fl.starts_with(&format!("{}\\", parent)))
        })
    });
    duplicate_folders.sort_by_key(|a| std::cmp::Reverse(a.recoverable_bytes));
    duplicate_folders
}

/// Builds a Merkle tree of every subdirectory under `root` from child file BLAKE3 hashes.
/// Detects both exact duplicate directories (identical Merkle root) and similar directories
/// (Jaccard overlap of descendant file hashes `>= similarity_threshold`).
pub fn find_duplicate_and_similar_folders(
    root: &Path,
    similarity_threshold: f64,
    min_files: usize,
) -> FolderDuplicateReport {
    let threshold = similarity_threshold.clamp(0.0, 1.0);
    let min_f = min_files.max(1);
    let mut nodes: Vec<DirMerkleNode> = Vec::new();
    let _ = compute_dir_merkle(root, 0, &mut nodes, None, None);

    nodes.retain(|n| n.total_files >= min_f);

    // 1. Exact duplicate folders grouped by Merkle hash
    let mut by_merkle: HashMap<String, Vec<&DirMerkleNode>> = HashMap::new();
    for node in &nodes {
        by_merkle
            .entry(node.merkle_hash.clone())
            .or_default()
            .push(node);
    }

    let mut exact_dup_paths: HashSet<String> = HashSet::new();
    let mut duplicate_folders: Vec<DuplicateFolderGroup> = Vec::new();

    for (merkle_hash, mut group) in by_merkle {
        group.sort_by(|a, b| a.path.cmp(&b.path));
        let group = filter_independent_folder_copies(group);
        if group.len() < 2 {
            continue;
        }
        let folders: Vec<String> = group.iter().map(|n| n.path.clone()).collect();
        for f in &folders {
            exact_dup_paths.insert(f.to_lowercase());
        }
        let total_bytes = group[0].total_bytes;
        let file_count = group[0].total_files;
        let recoverable_bytes = total_bytes.saturating_mul((group.len() - 1) as u64);
        duplicate_folders.push(DuplicateFolderGroup {
            merkle_hash,
            file_count,
            total_bytes,
            total_mb: fmt_mb(total_bytes),
            recoverable_bytes,
            recoverable_mb: fmt_mb(recoverable_bytes),
            folders,
        });
    }

    // Prune child duplicate groups whose parents are already reported as identical duplicates
    let exact_roots: Vec<String> = duplicate_folders
        .iter()
        .flat_map(|g| g.folders.iter().map(|f| f.to_lowercase()))
        .collect();
    duplicate_folders.retain(|g| {
        !g.folders.iter().all(|f| {
            let fl = f.to_lowercase();
            exact_roots
                .iter()
                .any(|parent| parent != &fl && fl.starts_with(&format!("{}\\", parent)))
        })
    });
    duplicate_folders.sort_by_key(|a| std::cmp::Reverse(a.recoverable_bytes));

    // 2. Similar folders (Jaccard similarity >= threshold, non-identical, non-ancestor/descendant)
    let mut similar_folders: Vec<SimilarFolderPair> = Vec::new();
    let candidate_nodes: Vec<&DirMerkleNode> = nodes
        .iter()
        .filter(|n| !n.file_hashes.is_empty())
        .take(500)
        .collect();

    for i in 0..candidate_nodes.len() {
        for j in (i + 1)..candidate_nodes.len() {
            let a = candidate_nodes[i];
            let b = candidate_nodes[j];
            if a.merkle_hash == b.merkle_hash {
                continue;
            }
            if is_ancestor_or_descendant(&a.path, &b.path) {
                continue;
            }
            let mut shared_files = 0usize;
            let mut shared_bytes = 0u64;
            for (h, sz) in &a.file_hashes {
                if b.file_hashes.contains_key(h) {
                    shared_files += 1;
                    shared_bytes = shared_bytes.saturating_add(*sz);
                }
            }
            if shared_files == 0 {
                continue;
            }
            let union_files = a.file_hashes.len() + b.file_hashes.len() - shared_files;
            let similarity = (shared_files as f64) / (union_files as f64);
            if similarity >= threshold {
                similar_folders.push(SimilarFolderPair {
                    folder_a: a.path.clone(),
                    folder_b: b.path.clone(),
                    shared_files,
                    total_unique_files: union_files,
                    similarity: (similarity * 1000.0).round() / 1000.0,
                    shared_bytes,
                });
            }
        }
    }
    similar_folders.sort_by(|a, b| {
        b.similarity
            .partial_cmp(&a.similarity)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.shared_bytes.cmp(&a.shared_bytes))
    });

    FolderDuplicateReport {
        duplicate_folders,
        similar_folders,
    }
}

// ============================================================================
// #156 — Bit-exact BLAKE3 backup tree verifier (`atlas verify-backup`)
// #160 — Fast Merkle + BLAKE3 directory comparison (`atlas diff`)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupSizeMismatch {
    pub rel_path: String,
    pub src_bytes: u64,
    pub dst_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupHashMismatch {
    pub rel_path: String,
    pub size_bytes: u64,
    pub src_blake3: String,
    pub dst_blake3: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupVerifyReport {
    pub src: String,
    pub dst: String,
    pub bit_identical: bool,
    pub src_files: usize,
    pub dst_files: usize,
    pub verified_files: usize,
    pub verified_bytes: u64,
    pub skipped_reparse_points: usize,
    pub missing_in_dst: Vec<String>,
    pub extra_in_dst: Vec<String>,
    pub size_mismatches: Vec<BackupSizeMismatch>,
    pub hash_mismatches: Vec<BackupHashMismatch>,
    pub unreadable_entries: Vec<String>,
}

impl BackupVerifyReport {
    pub fn format_human(&self) -> String {
        let status = if self.bit_identical {
            "PASS (bit-identical)"
        } else {
            "FAIL (differences or unreadable entries detected)"
        };
        let mut lines = vec![
            format!("Backup verification: {status}"),
            format!("Source   : {}", self.src),
            format!("Dest     : {}", self.dst),
            format!(
                "Verified : {} file(s) ({} bytes) | src={} dst={} | skipped_reparse={}",
                self.verified_files,
                self.verified_bytes,
                self.src_files,
                self.dst_files,
                self.skipped_reparse_points
            ),
        ];
        if !self.missing_in_dst.is_empty() {
            lines.push(format!(
                "Missing in dst ({}): {}",
                self.missing_in_dst.len(),
                self.missing_in_dst
                    .iter()
                    .take(20)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.extra_in_dst.is_empty() {
            lines.push(format!(
                "Extra in dst ({}): {}",
                self.extra_in_dst.len(),
                self.extra_in_dst
                    .iter()
                    .take(20)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.size_mismatches.is_empty() {
            lines.push(format!(
                "Size mismatches ({}): {}",
                self.size_mismatches.len(),
                self.size_mismatches
                    .iter()
                    .take(20)
                    .map(|m| format!("{} ({} vs {})", m.rel_path, m.src_bytes, m.dst_bytes))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.hash_mismatches.is_empty() {
            lines.push(format!(
                "Hash mismatches ({}): {}",
                self.hash_mismatches.len(),
                self.hash_mismatches
                    .iter()
                    .take(20)
                    .map(|m| m.rel_path.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.unreadable_entries.is_empty() {
            lines.push(format!(
                "Unreadable entries ({}): {}",
                self.unreadable_entries.len(),
                self.unreadable_entries
                    .iter()
                    .take(20)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        lines.join("\n")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffModifiedEntry {
    pub rel_path: String,
    pub size_a: u64,
    pub size_b: u64,
    pub hash_a: String,
    pub hash_b: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirectoryDiffReport {
    pub dir_a: String,
    pub dir_b: String,
    pub identical_trees: bool,
    pub dir_a_merkle: String,
    pub dir_b_merkle: String,
    pub identical_count: usize,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<DiffModifiedEntry>,
    pub skipped_reparse_points: usize,
    pub unreadable_entries: Vec<String>,
}

impl DirectoryDiffReport {
    pub fn format_human(&self) -> String {
        let verdict = if self.identical_trees {
            "IDENTICAL"
        } else {
            "DIFFERENT"
        };
        let mut lines = vec![
            format!("Directory diff: {verdict}"),
            format!("Dir A    : {} (merkle={})", self.dir_a, self.dir_a_merkle),
            format!("Dir B    : {} (merkle={})", self.dir_b, self.dir_b_merkle),
            format!(
                "Summary  : identical={} added={} removed={} modified={} skipped_reparse={}",
                self.identical_count,
                self.added.len(),
                self.removed.len(),
                self.modified.len(),
                self.skipped_reparse_points
            ),
        ];
        if !self.added.is_empty() {
            lines.push(format!(
                "Added ({}): {}",
                self.added.len(),
                self.added
                    .iter()
                    .take(20)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.removed.is_empty() {
            lines.push(format!(
                "Removed ({}): {}",
                self.removed.len(),
                self.removed
                    .iter()
                    .take(20)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.modified.is_empty() {
            lines.push(format!(
                "Modified ({}): {}",
                self.modified.len(),
                self.modified
                    .iter()
                    .take(20)
                    .map(|m| m.rel_path.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.unreadable_entries.is_empty() {
            lines.push(format!(
                "Unreadable ({}): {}",
                self.unreadable_entries.len(),
                self.unreadable_entries
                    .iter()
                    .take(20)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        lines.join("\n")
    }
}

struct CollectedTree {
    /// Keyed by normalized relative path (`a/b/c.txt`, forward slashes, preserved casing or lower).
    files: HashMap<String, (std::path::PathBuf, u64)>,
    skipped_reparse_points: usize,
    unreadable_entries: Vec<String>,
}

fn validate_walk_root(path: &Path, label: &str) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("Cannot access {label} '{}': {e}", path.display()))?;
    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(format!(
            "{label} '{}' is a symlink or reparse point (refusing to follow)",
            path.display()
        ));
    }
    if !meta.is_dir() {
        return Err(format!("{label} '{}' is not a directory", path.display()));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloudMode {
    Skip,
    FailUnreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryWalkAction {
    Descend,
    HashFile,
    SkipReparse,
    RecordCloudUnreadable,
}

fn classify_walk_entry(
    attrs: u32,
    is_dir: bool,
    is_file: bool,
    cloud_mode: CloudMode,
) -> EntryWalkAction {
    if !is_dir && should_skip_cloud_placeholder(attrs) {
        return match cloud_mode {
            CloudMode::Skip => EntryWalkAction::SkipReparse,
            CloudMode::FailUnreadable => EntryWalkAction::RecordCloudUnreadable,
        };
    }
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return EntryWalkAction::SkipReparse;
    }
    if is_dir {
        EntryWalkAction::Descend
    } else if is_file {
        EntryWalkAction::HashFile
    } else {
        EntryWalkAction::SkipReparse
    }
}

fn collect_relative_files(root: &Path, cloud_mode: CloudMode) -> CollectedTree {
    let mut files = HashMap::new();
    let mut skipped_reparse_points = 0usize;
    let mut unreadable_entries = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new(), 0usize)];

    while let Some((cur, rel_prefix, depth)) = stack.pop() {
        if depth >= MAX_MERKLE_DEPTH {
            unreadable_entries.push(format!(
                "{} (exceeds max depth {})",
                if rel_prefix.is_empty() {
                    cur.to_string_lossy().to_string()
                } else {
                    rel_prefix
                },
                MAX_MERKLE_DEPTH
            ));
            continue;
        }
        let rd = match fs::read_dir(&cur) {
            Ok(rd) => rd,
            Err(e) => {
                unreadable_entries.push(format!(
                    "{}: {e}",
                    if rel_prefix.is_empty() {
                        cur.to_string_lossy().to_string()
                    } else {
                        rel_prefix
                    }
                ));
                continue;
            }
        };
        for entry_res in rd {
            let entry = match entry_res {
                Ok(e) => e,
                Err(e) => {
                    unreadable_entries.push(format!("{}: {e}", cur.display()));
                    continue;
                }
            };
            let name = entry.file_name().to_string_lossy().to_string();
            let rel = if rel_prefix.is_empty() {
                name
            } else {
                format!("{rel_prefix}/{name}")
            };
            let child_path = entry.path();
            let meta = match fs::symlink_metadata(&child_path) {
                Ok(m) => m,
                Err(e) => {
                    unreadable_entries.push(format!("{rel}: {e}"));
                    continue;
                }
            };
            let attrs = meta.file_attributes();
            match classify_walk_entry(attrs, meta.is_dir(), meta.is_file(), cloud_mode) {
                EntryWalkAction::RecordCloudUnreadable => {
                    unreadable_entries.push(format!("{rel} (unhydrated cloud placeholder)"));
                }
                EntryWalkAction::SkipReparse => {
                    skipped_reparse_points += 1;
                }
                EntryWalkAction::Descend => {
                    stack.push((child_path, rel, depth + 1));
                }
                EntryWalkAction::HashFile => {
                    files.insert(rel, (child_path, meta.len()));
                }
            }
        }
    }

    CollectedTree {
        files,
        skipped_reparse_points,
        unreadable_entries,
    }
}

/// Verifies that `dst` is a bit-for-bit BLAKE3 backup copy of `src` without following symlinks/junctions.
pub fn verify_backup_trees(src: &Path, dst: &Path) -> Result<BackupVerifyReport, String> {
    validate_walk_root(src, "Source directory")?;
    validate_walk_root(dst, "Destination directory")?;

    let src_tree = collect_relative_files(src, CloudMode::FailUnreadable);
    let dst_tree = collect_relative_files(dst, CloudMode::FailUnreadable);

    let mut missing_in_dst = Vec::new();
    let mut extra_in_dst = Vec::new();
    let mut size_mismatches = Vec::new();
    let mut unreadable_entries = src_tree.unreadable_entries;
    unreadable_entries.extend(dst_tree.unreadable_entries);

    let mut to_hash: Vec<(String, std::path::PathBuf, std::path::PathBuf, u64)> = Vec::new();

    for (rel, (src_path, src_sz)) in &src_tree.files {
        match dst_tree.files.get(rel) {
            None => missing_in_dst.push(rel.clone()),
            Some((dst_path, dst_sz)) => {
                if src_sz != dst_sz {
                    size_mismatches.push(BackupSizeMismatch {
                        rel_path: rel.clone(),
                        src_bytes: *src_sz,
                        dst_bytes: *dst_sz,
                    });
                } else {
                    to_hash.push((rel.clone(), src_path.clone(), dst_path.clone(), *src_sz));
                }
            }
        }
    }
    for rel in dst_tree.files.keys() {
        if !src_tree.files.contains_key(rel) {
            extra_in_dst.push(rel.clone());
        }
    }

    let hash_outcomes: Vec<(String, u64, Option<String>, Option<String>)> = to_hash
        .into_par_iter()
        .map(|(rel, sp, dp, sz)| {
            let sh = full_blake3(&sp.to_string_lossy());
            let dh = full_blake3(&dp.to_string_lossy());
            (rel, sz, sh, dh)
        })
        .collect();

    let mut verified_files = 0usize;
    let mut verified_bytes = 0u64;
    let mut hash_mismatches = Vec::new();
    for (rel, sz, sh_opt, dh_opt) in hash_outcomes {
        match (sh_opt, dh_opt) {
            (Some(sh), Some(dh)) => {
                verified_files += 1;
                verified_bytes = verified_bytes.saturating_add(sz);
                if sh != dh {
                    hash_mismatches.push(BackupHashMismatch {
                        rel_path: rel,
                        size_bytes: sz,
                        src_blake3: sh,
                        dst_blake3: dh,
                    });
                }
            }
            (None, _) => unreadable_entries.push(format!("src:{rel} (unreadable)")),
            (_, None) => unreadable_entries.push(format!("dst:{rel} (unreadable)")),
        }
    }

    missing_in_dst.sort();
    extra_in_dst.sort();
    size_mismatches.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    hash_mismatches.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    unreadable_entries.sort();

    let bit_identical = missing_in_dst.is_empty()
        && extra_in_dst.is_empty()
        && size_mismatches.is_empty()
        && hash_mismatches.is_empty()
        && unreadable_entries.is_empty();

    Ok(BackupVerifyReport {
        src: src.to_string_lossy().to_string(),
        dst: dst.to_string_lossy().to_string(),
        bit_identical,
        src_files: src_tree.files.len(),
        dst_files: dst_tree.files.len(),
        verified_files,
        verified_bytes,
        skipped_reparse_points: src_tree.skipped_reparse_points + dst_tree.skipped_reparse_points,
        missing_in_dst,
        extra_in_dst,
        size_mismatches,
        hash_mismatches,
        unreadable_entries,
    })
}

fn compute_tree_merkle_root(entries: &HashMap<String, (u64, String)>) -> String {
    let mut keys: Vec<&String> = entries.keys().collect();
    keys.sort();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"ATLAS_TREE_DIFF_MERKLE_V1");
    for k in keys {
        let (sz, h) = &entries[k];
        hasher.update(b"F:");
        hasher.update(&(k.len() as u32).to_le_bytes());
        hasher.update(k.as_bytes());
        hasher.update(&sz.to_le_bytes());
        hasher.update(h.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

/// Compares two directory trees read-only using parallel BLAKE3 hashing and deterministic Merkle roots.
pub fn diff_directories(dir_a: &Path, dir_b: &Path) -> Result<DirectoryDiffReport, String> {
    validate_walk_root(dir_a, "Directory A")?;
    validate_walk_root(dir_b, "Directory B")?;

    let tree_a = collect_relative_files(dir_a, CloudMode::Skip);
    let tree_b = collect_relative_files(dir_b, CloudMode::Skip);

    let mut unreadable_entries = tree_a.unreadable_entries;
    unreadable_entries.extend(tree_b.unreadable_entries);

    let hash_a_vec: Vec<(String, u64, Option<String>)> = tree_a
        .files
        .into_par_iter()
        .map(|(rel, (p, sz))| (rel, sz, full_blake3(&p.to_string_lossy())))
        .collect();
    let hash_b_vec: Vec<(String, u64, Option<String>)> = tree_b
        .files
        .into_par_iter()
        .map(|(rel, (p, sz))| (rel, sz, full_blake3(&p.to_string_lossy())))
        .collect();

    let mut map_a: HashMap<String, (u64, String)> = HashMap::with_capacity(hash_a_vec.len());
    for (rel, sz, h) in hash_a_vec {
        match h {
            Some(digest) => {
                map_a.insert(rel, (sz, digest));
            }
            None => unreadable_entries.push(format!("dir_a:{rel} (unreadable)")),
        }
    }
    let mut map_b: HashMap<String, (u64, String)> = HashMap::with_capacity(hash_b_vec.len());
    for (rel, sz, h) in hash_b_vec {
        match h {
            Some(digest) => {
                map_b.insert(rel, (sz, digest));
            }
            None => unreadable_entries.push(format!("dir_b:{rel} (unreadable)")),
        }
    }

    let dir_a_merkle = compute_tree_merkle_root(&map_a);
    let dir_b_merkle = compute_tree_merkle_root(&map_b);

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    let mut identical_count = 0usize;

    for (rel, (sz_a, h_a)) in &map_a {
        match map_b.get(rel) {
            None => removed.push(rel.clone()),
            Some((sz_b, h_b)) => {
                if sz_a == sz_b && h_a == h_b {
                    identical_count += 1;
                } else {
                    modified.push(DiffModifiedEntry {
                        rel_path: rel.clone(),
                        size_a: *sz_a,
                        size_b: *sz_b,
                        hash_a: h_a.clone(),
                        hash_b: h_b.clone(),
                    });
                }
            }
        }
    }
    for rel in map_b.keys() {
        if !map_a.contains_key(rel) {
            added.push(rel.clone());
        }
    }

    added.sort();
    removed.sort();
    modified.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    unreadable_entries.sort();

    let identical_trees = added.is_empty()
        && removed.is_empty()
        && modified.is_empty()
        && unreadable_entries.is_empty()
        && dir_a_merkle == dir_b_merkle;

    Ok(DirectoryDiffReport {
        dir_a: dir_a.to_string_lossy().to_string(),
        dir_b: dir_b.to_string_lossy().to_string(),
        identical_trees,
        dir_a_merkle,
        dir_b_merkle,
        identical_count,
        added,
        removed,
        modified,
        skipped_reparse_points: tree_a.skipped_reparse_points + tree_b.skipped_reparse_points,
        unreadable_entries,
    })
}

#[cfg(test)]
mod walk_tests {
    use super::*;
    use crate::scanner::fs_meta::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

    #[test]
    fn cloud_placeholder_fails_closed_for_verify_backup_and_skips_for_diff() {
        let onedrive_file = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
        assert_eq!(
            classify_walk_entry(onedrive_file, false, true, CloudMode::FailUnreadable),
            EntryWalkAction::RecordCloudUnreadable
        );
        assert_eq!(
            classify_walk_entry(
                FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
                false,
                true,
                CloudMode::FailUnreadable
            ),
            EntryWalkAction::RecordCloudUnreadable
        );
        assert_eq!(
            classify_walk_entry(onedrive_file, false, true, CloudMode::Skip),
            EntryWalkAction::SkipReparse
        );
        // True directory junctions/symlinks stay skipped in both modes.
        assert_eq!(
            classify_walk_entry(
                FILE_ATTRIBUTE_REPARSE_POINT,
                true,
                false,
                CloudMode::FailUnreadable
            ),
            EntryWalkAction::SkipReparse
        );
        assert_eq!(
            classify_walk_entry(0x20, false, true, CloudMode::FailUnreadable),
            EntryWalkAction::HashFile
        );
    }
}
