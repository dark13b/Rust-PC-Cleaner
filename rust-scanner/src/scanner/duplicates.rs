use super::classify::file_category;
use super::fs_meta::{
    fmt_mb, iso_from_unix, precheck_regular_local_file, query_hardlink_identity,
    query_identity_and_meta_from_raw_handle, win32_long_path, CLOUD_FLAGS,
    FILE_ATTRIBUTE_REPARSE_POINT,
};
use super::hash_cache::{HashCache, HashCacheKey};
use dashmap::DashMap;
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
const QUICK_SAMPLE_BYTES: usize = 16_384;
const QUICK_THREE_SAMPLE_THRESHOLD: u64 = (QUICK_SAMPLE_BYTES as u64) * 3;
/// L3-cache-resident 1 MiB sequential read buffer (`20 threads * 1 MiB = 20 MiB`, fits inside L3).
const STREAM_BUF_LEN: usize = 1024 * 1024;
/// 4 MiB chunk buffer used ONLY when a small batch of giant files (`>= 256 MiB`) leaves idle cores.
const RAYON_GIANT_THRESHOLD_BYTES: u64 = 256 * 1024 * 1024;
const RAYON_BUF_LEN: usize = 4 * 1024 * 1024;

thread_local! {
    static QUICK_HASH_BUF: RefCell<Vec<u8>> =
        RefCell::new(vec![0u8; QUICK_THREE_SAMPLE_THRESHOLD as usize]);
    static FULL_HASH_BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; STREAM_BUF_LEN]);
    static LARGE_RAYON_BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; RAYON_BUF_LEN]);
}

static DUP_CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static DUP_DISK_READS: AtomicU64 = AtomicU64::new(0);
static DUP_DISK_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub(super) struct DupCandidateEntry {
    pub(super) path: String,
    pub(super) mtime: u64,
    pub(super) ctime: u64,
    pub(super) vol_serial: u32,
    pub(super) file_id: u64,
    pub(super) mtime_ns: u128,
}

impl DupCandidateEntry {
    #[cfg(test)]
    pub(super) fn from_path_times(path: String, mtime: u64, ctime: u64) -> Self {
        Self {
            path,
            mtime,
            ctime,
            vol_serial: 0,
            file_id: 0,
            mtime_ns: 0,
        }
    }
}

pub(super) type DupCandidatesMap = DashMap<u64, Mutex<Vec<DupCandidateEntry>>>;

/// Opens a regular, local, non-reparse, non-cloud-placeholder file in a single Win32 handle open
/// AFTER performing a non-opening `GetFileAttributesExW` check (strictly honoring Microsoft's
/// `FILE_ATTRIBUTE_RECALL_ON_OPEN` visibility contract so cloud stubs are NEVER opened).
/// Returns `(File, vol_serial, file_index, n_links, logical_size, mtime_ns)`.
pub(super) fn open_verified_local_file(
    path: &Path,
    extra_flags: u32,
) -> Option<(File, u32, u64, u32, u64, u128)> {
    let _ = precheck_regular_local_file(path)?;
    let long_p = win32_long_path(path);
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | extra_flags)
        .open(&long_p)
        .ok()?;
    let (vs, fi, n_links, logical_size, mtime_ns) =
        query_identity_and_meta_from_raw_handle(f.as_raw_handle())?;
    Some((f, vs, fi, n_links, logical_size, mtime_ns))
}

#[inline]
fn compute_quick_digest_from_samples(
    logical_size: u64,
    head: &[u8],
    mid: Option<&[u8]>,
    tail: Option<&[u8]>,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"ATLAS_QH16K3_V1");
    hasher.update(&logical_size.to_le_bytes());
    hasher.update(head);
    if let Some(m) = mid {
        hasher.update(m);
    }
    if let Some(t) = tail {
        hasher.update(t);
    }
    *hasher.finalize().as_bytes()
}

fn read_exact_or_eof(f: &mut File, buf: &mut [u8]) -> Option<usize> {
    let mut total = 0usize;
    while total < buf.len() {
        let n = f.read(&mut buf[total..]).ok()?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Some(total)
}

pub(super) fn stream_blake3_from_open_file(
    f: &mut File,
    logical_size: u64,
    use_inner_rayon: bool,
    cancel: Option<&AtomicBool>,
) -> Option<[u8; 32]> {
    let mut hasher = blake3::Hasher::new();
    let ok = if use_inner_rayon && logical_size >= RAYON_GIANT_THRESHOLD_BYTES {
        LARGE_RAYON_BUF.with(|cell| {
            let mut buf = cell.borrow_mut();
            loop {
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    return false;
                }
                let Some(filled) = read_exact_or_eof(f, &mut buf) else {
                    return false;
                };
                if filled == 0 {
                    return true;
                }
                if filled >= 256 * 1024 {
                    hasher.update_rayon(&buf[..filled]);
                } else {
                    hasher.update(&buf[..filled]);
                }
            }
        })
    } else {
        FULL_HASH_BUF.with(|cell| {
            let mut buf = cell.borrow_mut();
            loop {
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    return false;
                }
                let Ok(n) = f.read(&mut buf) else {
                    return false;
                };
                if n == 0 {
                    return true;
                }
                hasher.update(&buf[..n]);
            }
        })
    };
    if ok {
        Some(*hasher.finalize().as_bytes())
    } else {
        None
    }
}

pub(super) fn full_blake3(path: &str) -> Option<String> {
    full_blake3_cancelable(path, None)
}

pub(super) fn full_blake3_cancelable(path: &str, cancel: Option<&AtomicBool>) -> Option<String> {
    full_blake3_cancelable_cached(path, cancel, None)
}

/// Verified single-open full BLAKE3 helper returning `(digest_32, (vol_serial, file_id), logical_size)`.
/// If `identity_hint` (`(vol_serial, file_id)`) is supplied with non-zero values and `hash_cache`
/// hits on the live `(size, mtime_ns)` returned by `GetFileAttributesExW`, avoids opening the file
/// completely while still verifying live existence and non-cloud/non-reparse attributes.
pub(super) fn full_blake3_bytes_verified(
    path: &Path,
    identity_hint: Option<(u32, u64)>,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
) -> Option<([u8; 32], (u32, u64), u64)> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    let (pre_size, pre_mtime_ns, _attrs) = precheck_regular_local_file(path)?;
    if let (Some(cache), Some((vs, fi))) = (hash_cache, identity_hint) {
        if vs != 0 && fi != 0 {
            let key = HashCacheKey {
                vol_serial: vs,
                file_index: fi,
                size: pre_size,
                mtime_ns: pre_mtime_ns,
            };
            if let Some(digest) = cache.read().ok().and_then(|c| c.get(&key)) {
                DUP_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
                return Some((digest, (vs, fi), pre_size));
            }
        }
    }

    let (mut f, vs, fi, _n_links, logical_size, mtime_ns) =
        open_verified_local_file(path, FILE_FLAG_SEQUENTIAL_SCAN)?;
    let key = HashCacheKey {
        vol_serial: vs,
        file_index: fi,
        size: logical_size,
        mtime_ns,
    };
    if let Some(cache) = hash_cache {
        if let Some(digest) = cache.read().ok().and_then(|c| c.get(&key)) {
            DUP_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
            return Some((digest, (vs, fi), logical_size));
        }
    }

    DUP_DISK_READS.fetch_add(1, Ordering::Relaxed);
    DUP_DISK_BYTES.fetch_add(logical_size, Ordering::Relaxed);
    let digest = stream_blake3_from_open_file(&mut f, logical_size, false, cancel)?;
    if let Some(cache) = hash_cache {
        if let Ok(mut c) = cache.write() {
            c.insert(key, digest);
        }
    }
    Some((digest, (vs, fi), logical_size))
}

pub(super) fn full_blake3_cancelable_cached(
    path: &str,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
) -> Option<String> {
    let (digest, _, _) = full_blake3_bytes_verified(Path::new(path), None, cancel, hash_cache)?;
    Some(blake3::Hash::from_bytes(digest).to_hex().to_string())
}

#[cfg(test)]
pub(super) fn verify_exact_duplicates(
    dup_candidates: DupCandidatesMap,
    cancel: Option<&AtomicBool>,
    on_log: &impl Fn(String),
) -> (Vec<serde_json::Value>, u64, u64) {
    verify_exact_duplicates_with_cache(dup_candidates, cancel, None, on_log)
}

#[cfg(test)]
pub(super) fn verify_exact_duplicates_with_cache(
    dup_candidates: DupCandidatesMap,
    cancel: Option<&AtomicBool>,
    data_dir: Option<&Path>,
    on_log: &impl Fn(String),
) -> (Vec<serde_json::Value>, u64, u64) {
    let hash_cache = data_dir.map(|d| RwLock::new(HashCache::load(d)));
    let quick_cache = data_dir
        .map(|d| RwLock::new(HashCache::load_named(d, super::hash_cache::QUICK_CACHE_FILENAME)));
    let res = verify_exact_duplicates_with_shared_caches(
        dup_candidates,
        cancel,
        hash_cache.as_ref(),
        quick_cache.as_ref(),
        on_log,
    );
    let is_cancelled = cancel.is_some_and(|c| c.load(Ordering::Acquire));
    if !is_cancelled {
        if let Some(d) = data_dir {
            if let Some(cache) = hash_cache {
                if let Ok(mut c) = cache.into_inner() {
                    let _ = c.save(d);
                }
            }
            if let Some(qcache) = quick_cache {
                if let Ok(mut qc) = qcache.into_inner() {
                    let _ = qc.save_named(d, super::hash_cache::QUICK_CACHE_FILENAME);
                }
            }
        }
    }
    res
}

#[allow(dead_code)]
pub(super) fn verify_exact_duplicates_with_shared_cache(
    dup_candidates: DupCandidatesMap,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
    on_log: &impl Fn(String),
) -> (Vec<serde_json::Value>, u64, u64) {
    verify_exact_duplicates_with_shared_caches(dup_candidates, cancel, hash_cache, None, on_log)
}

pub(super) fn verify_exact_duplicates_with_shared_caches(
    dup_candidates: DupCandidatesMap,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
    quick_hash_cache: Option<&RwLock<HashCache>>,
    on_log: &impl Fn(String),
) -> (Vec<serde_json::Value>, u64, u64) {
    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Acquire));
    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }

    on_log("[RUST] Verifying exact duplicates in parallel via BLAKE3...".to_string());
    let perf_trace = crate::scanner::perf_trace_enabled();
    let t_dup0 = Instant::now();
    DUP_CACHE_HITS.store(0, Ordering::Relaxed);
    DUP_DISK_READS.store(0, Ordering::Relaxed);
    DUP_DISK_BYTES.store(0, Ordering::Relaxed);

    let total_buckets = dup_candidates.len();
    let mut size_groups: Vec<(u64, Vec<DupCandidateEntry>)> = dup_candidates
        .into_iter()
        .filter_map(|(sz, m)| {
            let v = m.into_inner().ok()?;
            if v.len() >= 2 {
                Some((sz, v))
            } else {
                None
            }
        })
        .collect();
    let multi_buckets = size_groups.len();
    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }
    size_groups.sort_by_key(|a| {
        std::cmp::Reverse(a.0.saturating_mul((a.1.len() as u64).saturating_sub(1)))
    });
    size_groups.truncate(3000);

    // Strictly preserve `.take(40)` ordering per bucket before parallel precheck & hardlink dedup.
    struct RawSlot {
        gid: usize,
        hint_size: u64,
        entry: DupCandidateEntry,
    }
    let mut raw_slots: Vec<RawSlot> = Vec::with_capacity(size_groups.len() * 8);
    for (gid, (sz, files)) in size_groups.into_iter().enumerate() {
        for entry in files.into_iter().take(40) {
            raw_slots.push(RawSlot {
                gid,
                hint_size: sz,
                entry,
            });
        }
    }
    let total_groups_capped = raw_slots.last().map(|s| s.gid + 1).unwrap_or(0);

    // Step 1: Parallel live precheck (`GetFileAttributesExW`). Resolves `(vs, fi)` via handle ONLY
    // when walk_dir didn't supply a bulk NTFS FileId or the file mutated since walk_dir.
    #[derive(Clone)]
    struct ValidCandidate {
        gid: usize,
        path: String,
        mtime: u64,
        ctime: u64,
        live_size: u64,
        cache_key: HashCacheKey,
        full_digest: Option<[u8; 32]>,
        quick_digest: Option<[u8; 32]>,
    }

    let prechecked: Vec<Option<ValidCandidate>> = raw_slots
        .into_par_iter()
        .map(|slot| {
            if is_cancelled() {
                return None;
            }
            let p = Path::new(&slot.entry.path);
            let (pre_sz, pre_mtime_ns, _attrs) = precheck_regular_local_file(p)?;
            let (vs, fi, live_sz, live_mtime_ns) = if slot.entry.vol_serial != 0
                && slot.entry.file_id != 0
                && pre_sz == slot.hint_size
                && pre_mtime_ns == slot.entry.mtime_ns
            {
                (
                    slot.entry.vol_serial,
                    slot.entry.file_id,
                    pre_sz,
                    pre_mtime_ns,
                )
            } else {
                let (_f, vs, fi, _n_links, lsz, mns) = open_verified_local_file(p, 0)?;
                (vs, fi, lsz, mns)
            };
            let cache_key = HashCacheKey {
                vol_serial: vs,
                file_index: fi,
                size: live_sz,
                mtime_ns: live_mtime_ns,
            };
            Some(ValidCandidate {
                gid: slot.gid,
                path: slot.entry.path,
                mtime: slot.entry.mtime,
                ctime: slot.entry.ctime,
                live_size: live_sz,
                cache_key,
                full_digest: None,
                quick_digest: None,
            })
        })
        .collect();

    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }

    // Step 2: Deterministic per-bucket hardlink collapse in `.take(40)` order + cache lookups.
    let mut per_group: Vec<Vec<ValidCandidate>> = vec![Vec::new(); total_groups_capped];
    for cand in prechecked.into_iter().flatten() {
        per_group[cand.gid].push(cand);
    }

    let mut survivors: Vec<ValidCandidate> = Vec::new();
    let mut size_subbuckets: Vec<Vec<usize>> = Vec::new(); // indices into `survivors`

    {
        let hc_guard = hash_cache.and_then(|c| c.read().ok());
        let qc_guard = quick_hash_cache.and_then(|c| c.read().ok());

        for group_cands in per_group {
            if group_cands.len() < 2 {
                continue;
            }
            let mut seen_inodes: HashSet<(u32, u64)> = HashSet::with_capacity(group_cands.len());
            let mut by_live_sz: HashMap<u64, Vec<ValidCandidate>> = HashMap::new();
            for mut cand in group_cands {
                if !seen_inodes.insert((cand.cache_key.vol_serial, cand.cache_key.file_index)) {
                    continue;
                }
                if let Some(ref hc) = hc_guard {
                    if let Some(fd) = hc.get(&cand.cache_key) {
                        cand.full_digest = Some(fd);
                        DUP_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if let Some(ref qc) = qc_guard {
                    if let Some(qd) = qc.get(&cand.cache_key) {
                        cand.quick_digest = Some(qd);
                    }
                }
                by_live_sz.entry(cand.live_size).or_default().push(cand);
            }
            for (_lsz, sub) in by_live_sz {
                if sub.len() < 2 {
                    continue;
                }
                let start = survivors.len();
                survivors.extend(sub);
                let end = survivors.len();
                size_subbuckets.push((start..end).collect());
            }
        }
    }

    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }

    // Step 3: Flattened parallel 4 KiB head + 4 KiB tail quick pre-hash ONLY for subbuckets where
    // at least one file lacks `full_digest` and the file itself lacks `quick_digest`.
    let mut need_quick_indices: Vec<usize> = Vec::new();
    for indices in &size_subbuckets {
        let all_have_full = indices.iter().all(|&i| survivors[i].full_digest.is_some());
        if all_have_full {
            continue;
        }
        for &i in indices {
            if survivors[i].quick_digest.is_none() {
                need_quick_indices.push(i);
            }
        }
    }

    let t_quick0 = Instant::now();
    let quick_files_disk = need_quick_indices.len();
    struct QuickResult {
        idx: usize,
        live_size: u64,
        cache_key: HashCacheKey,
        quick_digest: [u8; 32],
        small_full_digest: Option<[u8; 32]>,
    }

    let quick_results: Vec<Option<QuickResult>> = need_quick_indices
        .into_par_iter()
        .map(|idx| {
            if is_cancelled() {
                return None;
            }
            let cand = &survivors[idx];
            let (mut f, vs, fi, _n_links, live_sz, mtime_ns) =
                open_verified_local_file(Path::new(&cand.path), 0)?;
            let updated_key = HashCacheKey {
                vol_serial: vs,
                file_index: fi,
                size: live_sz,
                mtime_ns,
            };
            if live_sz <= QUICK_THREE_SAMPLE_THRESHOLD {
                // One single sequential read into thread-local buffer (0 stack bloat on 1 MiB
                // Windows Rayon worker stacks!) computes BOTH full and quick BLAKE3 digests.
                let (full_d, quick_d) = QUICK_HASH_BUF.with(|cell| -> Option<([u8; 32], [u8; 32])> {
                    let mut buf = cell.borrow_mut();
                    let target_len = live_sz as usize;
                    let n = read_exact_or_eof(&mut f, &mut buf[..target_len])?;
                    if n != target_len {
                        return None;
                    }
                    let data = &buf[..n];
                    let fd = *blake3::hash(data).as_bytes();
                    let qd = compute_quick_digest_from_samples(live_sz, data, None, None);
                    Some((fd, qd))
                })?;
                Some(QuickResult {
                    idx,
                    live_size: live_sz,
                    cache_key: updated_key,
                    quick_digest: quick_d,
                    small_full_digest: Some(full_d),
                })
            } else {
                let quick_d = QUICK_HASH_BUF.with(|cell| -> Option<[u8; 32]> {
                    let mut buf = cell.borrow_mut();
                    let (head_slice, rest) = buf.split_at_mut(QUICK_SAMPLE_BYTES);
                    let (mid_slice, tail_slice) = rest.split_at_mut(QUICK_SAMPLE_BYTES);
                    let n1 = read_exact_or_eof(&mut f, head_slice)?;
                    let mid_off =
                        ((live_sz / 2).saturating_sub((QUICK_SAMPLE_BYTES / 2) as u64)) & !4095;
                    f.seek(SeekFrom::Start(mid_off)).ok()?;
                    let n_mid = read_exact_or_eof(&mut f, mid_slice)?;
                    f.seek(SeekFrom::Start(live_sz - QUICK_SAMPLE_BYTES as u64))
                        .ok()?;
                    let n2 = read_exact_or_eof(&mut f, tail_slice)?;
                    Some(compute_quick_digest_from_samples(
                        live_sz,
                        &head_slice[..n1],
                        Some(&mid_slice[..n_mid]),
                        Some(&tail_slice[..n2]),
                    ))
                })?;
                Some(QuickResult {
                    idx,
                    live_size: live_sz,
                    cache_key: updated_key,
                    quick_digest: quick_d,
                    small_full_digest: None,
                })
            }
        })
        .collect();
    let quick_wall_s = t_quick0.elapsed().as_secs_f64();

    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }

    let mut new_quick_cache_entries: Vec<(HashCacheKey, [u8; 32])> =
        Vec::with_capacity(quick_results.len());
    let mut new_full_cache_entries: Vec<(HashCacheKey, [u8; 32])> = Vec::new();
    let mut invalidated_quick: HashSet<usize> = HashSet::new();

    for res_opt in quick_results {
        match res_opt {
            Some(qr) => {
                survivors[qr.idx].live_size = qr.live_size;
                survivors[qr.idx].cache_key = qr.cache_key;
                survivors[qr.idx].quick_digest = Some(qr.quick_digest);
                new_quick_cache_entries.push((qr.cache_key, qr.quick_digest));
                if let Some(fd) = qr.small_full_digest {
                    if survivors[qr.idx].full_digest.is_none() {
                        survivors[qr.idx].full_digest = Some(fd);
                        new_full_cache_entries.push((qr.cache_key, fd));
                    }
                }
            }
            None => {}
        }
    }
    // Mark any indices that were requested for quick-hash but vanished/failed open.
    for (i, c) in survivors.iter().enumerate() {
        if c.quick_digest.is_none() && c.full_digest.is_none() {
            invalidated_quick.insert(i);
        }
    }

    if let Some(qcache) = quick_hash_cache {
        if !new_quick_cache_entries.is_empty() {
            if let Ok(mut qc) = qcache.write() {
                qc.insert_batch(new_quick_cache_entries);
            }
        }
    }

    // Step 4: Form candidate duplicate clusters (either directly by `full_digest` when all in
    // subbucket hit `HashCache`, or by `(quick_digest, live_size)` -> LPT `full_blake3`).
    let mut full_ready_clusters: Vec<Vec<usize>> = Vec::new();
    let mut need_full_indices: Vec<usize> = Vec::new();
    let mut pending_quick_clusters: Vec<Vec<usize>> = Vec::new();

    for indices in size_subbuckets {
        let all_have_full = indices.iter().all(|&i| survivors[i].full_digest.is_some());
        if all_have_full {
            full_ready_clusters.push(indices);
            continue;
        }
        let mut qmap: HashMap<([u8; 32], u64), Vec<usize>> = HashMap::new();
        for i in indices {
            if invalidated_quick.contains(&i) {
                continue;
            }
            if let Some(qd) = survivors[i].quick_digest {
                qmap.entry((qd, survivors[i].live_size))
                    .or_default()
                    .push(i);
            }
        }
        for (_qk, qcluster) in qmap {
            if qcluster.len() < 2 {
                continue;
            }
            for &i in &qcluster {
                if survivors[i].full_digest.is_none() {
                    need_full_indices.push(i);
                }
            }
            pending_quick_clusters.push(qcluster);
        }
    }

    // Step 5: Global LPT (Largest-Processing-Time first) full-file BLAKE3 across all cores!
    // Enable inner `update_rayon` ONLY when total files in batch is small (`< num_threads`),
    // preventing 20-way nested Rayon contention and L3 cache thrashing on large batches.
    need_full_indices.sort_unstable_by_key(|&i| std::cmp::Reverse(survivors[i].live_size));
    let t_full0 = Instant::now();
    let full_files_disk = need_full_indices.len();
    let allow_inner_rayon = full_files_disk < rayon::current_num_threads();

    let full_results: Vec<Option<(usize, u64, HashCacheKey, [u8; 32])>> = need_full_indices
        .into_par_iter()
        .map(|idx| {
            if is_cancelled() {
                return None;
            }
            let cand = &survivors[idx];
            let (mut f, vs, fi, _n_links, live_sz, mtime_ns) =
                open_verified_local_file(Path::new(&cand.path), FILE_FLAG_SEQUENTIAL_SCAN)?;
            DUP_DISK_READS.fetch_add(1, Ordering::Relaxed);
            DUP_DISK_BYTES.fetch_add(live_sz, Ordering::Relaxed);
            let digest =
                stream_blake3_from_open_file(&mut f, live_sz, allow_inner_rayon, cancel)?;
            let key = HashCacheKey {
                vol_serial: vs,
                file_index: fi,
                size: live_sz,
                mtime_ns,
            };
            Some((idx, live_sz, key, digest))
        })
        .collect();
    let full_wall_s = t_full0.elapsed().as_secs_f64();

    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }

    for (idx, live_sz, key, digest) in full_results.into_iter().flatten() {
        survivors[idx].live_size = live_sz;
        survivors[idx].cache_key = key;
        survivors[idx].full_digest = Some(digest);
        new_full_cache_entries.push((key, digest));
    }

    if let Some(hcache) = hash_cache {
        if !new_full_cache_entries.is_empty() {
            if let Ok(mut hc) = hcache.write() {
                hc.insert_batch(new_full_cache_entries);
            }
        }
    }

    full_ready_clusters.extend(pending_quick_clusters);

    // Step 6: Group each cluster by verified 32-byte BLAKE3 digest & format JSON output.
    let mut verified_dups: Vec<serde_json::Value> = Vec::new();
    for cluster in full_ready_clusters {
        let mut fmap: HashMap<([u8; 32], u64), Vec<&ValidCandidate>> = HashMap::new();
        for idx in cluster {
            let c = &survivors[idx];
            if let Some(fd) = c.full_digest {
                fmap.entry((fd, c.live_size)).or_default().push(c);
            }
        }
        for ((fd_bytes, logical_sz), mut fitems) in fmap {
            if fitems.len() < 2 {
                continue;
            }
            fitems.sort_by(|a, b| {
                let score = |p: &str| {
                    let pl = p.to_lowercase();
                    let mut pen = 0usize;
                    if pl.contains("\\downloads\\") {
                        pen += 50;
                    }
                    if pl.contains("\\backup") || pl.contains("copy") {
                        pen += 40;
                    }
                    (pen, pl.len())
                };
                score(&a.path)
                    .cmp(&score(&b.path))
                    .then(b.mtime.cmp(&a.mtime))
            });
            let fh = blake3::Hash::from_bytes(fd_bytes).to_hex().to_string();
            let keep_path = fitems[0].path.clone();
            let ext = Path::new(&keep_path)
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                .unwrap_or_default();
            let rec_bytes = logical_sz.saturating_mul((fitems.len() as u64).saturating_sub(1));
            let files_json: Vec<serde_json::Value> = fitems
                .iter()
                .map(|it| {
                    serde_json::json!({
                        "name": Path::new(&it.path).file_name().unwrap_or_default().to_string_lossy(),
                        "path": it.path,
                        "mtime": iso_from_unix(it.mtime),
                        "ctime": iso_from_unix(it.ctime),
                        "is_recommended_keep": it.path == keep_path,
                        "exists_verified": true,
                    })
                })
                .collect();

            verified_dups.push(serde_json::json!({
                "hash_sha256": &fh[..16],
                "content_digest": {"algorithm": "blake3", "version": 1, "hex": fh},
                "file_size_bytes": logical_sz,
                "file_size_mb": fmt_mb(logical_sz),
                "copies": fitems.len(),
                "recoverable_bytes": rec_bytes,
                "recoverable_mb": fmt_mb(rec_bytes),
                "category": file_category(&ext),
                "verification_method": "Exact BLAKE3 cryptographic content hash (Rust)",
                "recommended_keep": keep_path,
                "reason": "Primary non-Download/non-Backup directory with cleanest path",
                "files": files_json,
            }));
        }
    }

    verified_dups.sort_by(|a, b| {
        b["recoverable_bytes"]
            .as_u64()
            .unwrap_or(0)
            .cmp(&a["recoverable_bytes"].as_u64().unwrap_or(0))
    });
    let total_dup_rec: u64 = verified_dups
        .iter()
        .map(|g| g["recoverable_bytes"].as_u64().unwrap_or(0))
        .fold(0u64, u64::saturating_add);
    let total_dup_files: u64 = verified_dups
        .iter()
        .map(|g| g["copies"].as_u64().unwrap_or(1).saturating_sub(1))
        .fold(0u64, u64::saturating_add);

    if perf_trace {
        on_log(format!(
            "[PERF] verify_exact_duplicates: wall={:.3}s buckets_total={} buckets_ge2={} survivors={} quick_disk={} quick_wall={:.3}s full_disk={} cache_hits={} disk_reads={} disk_gb={:.2} full_wall={:.3}s",
            t_dup0.elapsed().as_secs_f64(),
            total_buckets,
            multi_buckets,
            survivors.len(),
            quick_files_disk,
            quick_wall_s,
            full_files_disk,
            DUP_CACHE_HITS.load(Ordering::Relaxed),
            DUP_DISK_READS.load(Ordering::Relaxed),
            DUP_DISK_BYTES.load(Ordering::Relaxed) as f64 / 1_073_741_824.0,
            full_wall_s,
        ));
    }

    (verified_dups, total_dup_rec, total_dup_files)
}

/// Scans a single directory tree with the same `GetFileInformationByHandle` hardlink deduplication
/// and BLAKE3 duplicate verification used by `run_storage_scan_with_summary`.
/// Returns `(verified_duplicate_groups, hardlinks_deduplicated, unique_total_bytes)`.
pub fn scan_dir_hardlinks_and_duplicates(
    root: &Path,
    min_size_bytes: u64,
) -> (Vec<Vec<PathBuf>>, u64, u64) {
    scan_with_identity(root, min_size_bytes, query_hardlink_identity)
}

pub(super) fn scan_with_identity(
    root: &Path,
    min_size_bytes: u64,
    identity: impl Fn(&Path) -> Option<(u32, u64, u32)>,
) -> (Vec<Vec<PathBuf>>, u64, u64) {
    let mut seen_hardlinks: HashSet<(u32, u64)> = HashSet::new();
    let mut hardlinks_deduplicated: u64 = 0;
    let mut unique_total_bytes: u64 = 0;
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let long_dir = win32_long_path(&dir);
        let Ok(rd) = fs::read_dir(&long_dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let attrs = meta.file_attributes();
            if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                continue;
            }
            let path = dir.join(entry.file_name());
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if (attrs & CLOUD_FLAGS) != 0 {
                    continue;
                }
                if let Some((vol_serial, file_index, n_links)) = identity(&path) {
                    if n_links > 1 && !seen_hardlinks.insert((vol_serial, file_index)) {
                        hardlinks_deduplicated += 1;
                        continue;
                    }
                }
                let sz = meta.len();
                unique_total_bytes = unique_total_bytes.saturating_add(sz);
                if sz >= min_size_bytes {
                    by_size.entry(sz).or_default().push(path);
                }
            }
        }
    }

    let mut dup_groups: Vec<Vec<PathBuf>> = Vec::new();
    for (_sz, paths) in by_size {
        if paths.len() < 2 {
            continue;
        }
        let mut by_hash: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for p in paths {
            if let Some(h) = full_blake3(&p.to_string_lossy()) {
                by_hash.entry(h).or_default().push(p);
            }
        }
        for (_h, group) in by_hash {
            if group.len() >= 2 {
                dup_groups.push(group);
            }
        }
    }

    (dup_groups, hardlinks_deduplicated, unique_total_bytes)
}
