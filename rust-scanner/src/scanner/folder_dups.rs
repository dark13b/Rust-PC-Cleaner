use super::duplicates::full_blake3;
use super::fs_meta::{
    fmt_mb, query_hardlink_identity, should_skip_cloud_placeholder, FILE_ATTRIBUTE_REPARSE_POINT,
};
use dashmap::DashMap;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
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

/// Computes a fail-closed BLAKE3 Merkle tree for `dir`.
/// Returns `None` if ANY entry is unreadable, locked, a reparse point, a cloud placeholder,
/// VCS/package metadata (`.git`, `node_modules`, `$recycle.bin`), or exceeds `MAX_MERKLE_DEPTH`,
/// so two folders with different skipped/unreadable contents can NEVER produce an identical hash.
fn compute_dir_merkle(
    dir: &Path,
    depth: usize,
    out_nodes: &mut Vec<DirMerkleNode>,
) -> Option<DirMerkleNode> {
    if depth >= MAX_MERKLE_DEPTH {
        return None;
    }
    let dir_meta = fs::symlink_metadata(dir).ok()?;
    if !dir_meta.is_dir() || (dir_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return None;
    }
    let rd = fs::read_dir(dir).ok()?;
    let mut direct_files: Vec<(String, String, u64)> = Vec::new();
    let mut child_dirs: Vec<(String, DirMerkleNode)> = Vec::new();
    let mut file_hashes: HashMap<String, u64> = HashMap::new();
    let mut inodes: HashSet<(u32, u64)> = HashSet::new();
    let mut total_files: usize = 0;
    let mut total_bytes: u64 = 0;
    let mut complete = true;

    for entry_res in rd {
        let Ok(entry) = entry_res else {
            complete = false;
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            complete = false;
            continue;
        };
        let attrs = meta.file_attributes();
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            complete = false;
            continue;
        }
        let path = entry.path();
        let name_lower = entry.file_name().to_string_lossy().to_lowercase();

        if meta.is_dir() {
            if matches!(
                name_lower.as_str(),
                ".git" | ".hg" | ".svn" | "node_modules" | "$recycle.bin"
            ) {
                complete = false;
                continue;
            }
            if let Some(child) = compute_dir_merkle(&path, depth + 1, out_nodes) {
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
        } else if meta.is_file() {
            if should_skip_cloud_placeholder(attrs) {
                complete = false;
                continue;
            }
            let Some((vs, fi, _)) = query_hardlink_identity(&path) else {
                complete = false;
                continue;
            };
            let Some(hash) = full_blake3(&path.to_string_lossy()) else {
                complete = false;
                continue;
            };
            let sz = meta.len();
            inodes.insert((vs, fi));
            total_files += 1;
            total_bytes = total_bytes.saturating_add(sz);
            file_hashes.entry(hash.clone()).or_insert(sz);
            direct_files.push((name_lower, hash, sz));
        } else {
            complete = false;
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

    let candidate_dirs: Vec<String> = candidate_buckets
        .into_iter()
        .flat_map(|(_, dirs)| dirs.into_iter().take(16))
        .collect();

    let nodes: Vec<DirMerkleNode> = candidate_dirs
        .into_par_iter()
        .filter_map(|dir_str| {
            let p = Path::new(&dir_str);
            if !p.is_dir() {
                return None;
            }
            let mut ignored_children = Vec::new();
            compute_dir_merkle(p, 0, &mut ignored_children)
        })
        .filter(|n| (n.total_files as u64) >= min_files && n.total_bytes >= min_bytes)
        .collect();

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
    let _ = compute_dir_merkle(root, 0, &mut nodes);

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
