use super::classify::file_category;
use super::fs_meta::{
    fmt_mb, iso_from_unix, precheck_regular_local_file, query_hardlink_identity,
    query_identity_128_from_raw_handle, query_live_file_identity_128, win32_long_path,
    LiveFileIdentity, CLOUD_FLAGS, FILE_ATTRIBUTE_REPARSE_POINT,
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

const FILE_FLAG_OPEN_NO_RECALL: u32 = 0x0010_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
const QUICK_SAMPLE_BYTES: usize = 16_384;
const QUICK_THREE_SAMPLE_THRESHOLD: u64 = (QUICK_SAMPLE_BYTES as u64) * 3;
/// L3-cache-resident 1 MiB sequential read buffer (`20 threads * 1 MiB = 20 MiB`, fits inside L3).
const STREAM_BUF_LEN: usize = 1024 * 1024;
/// 4 MiB task-local chunk buffer used ONLY when a small batch of giant files (`>= 256 MiB`)
/// leaves idle cores (allocated task-locally, never via TLS `RefCell`, preventing reentrancy panics, B09).
const RAYON_GIANT_THRESHOLD_BYTES: u64 = 256 * 1024 * 1024;
const RAYON_BUF_LEN: usize = 4 * 1024 * 1024;

thread_local! {
    static QUICK_HASH_BUF: RefCell<Vec<u8>> =
        RefCell::new(vec![0u8; QUICK_THREE_SAMPLE_THRESHOLD as usize]);
    static FULL_HASH_BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; STREAM_BUF_LEN]);
}

static DUP_CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static DUP_DISK_READS: AtomicU64 = AtomicU64::new(0);
static DUP_DISK_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub(super) struct DupCandidateEntry {
    pub(super) path: String,
    pub(super) mtime: u64,
    pub(super) ctime: u64,
    #[allow(dead_code)]
    pub(super) vol_serial: u32,
    #[allow(dead_code)]
    pub(super) file_id_128: u128,
    #[allow(dead_code)]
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
            file_id_128: 0,
            mtime_ns: 0,
        }
    }
}

pub(super) type DupCandidatesMap = DashMap<u64, Mutex<Vec<DupCandidateEntry>>>;

/// Opens a regular, local, non-device, non-reparse, non-cloud-placeholder file in a single Win32
/// handle open with `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL` after running
/// `precheck_regular_local_file`. Returns `(File, LiveFileIdentity)`.
pub(super) fn open_verified_local_file(
    path: &Path,
    extra_flags: u32,
) -> Option<(File, LiveFileIdentity)> {
    let _ = precheck_regular_local_file(path)?;
    let long_p = win32_long_path(path);
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL | extra_flags)
        .open(&long_p)
        .ok()?;
    let id = query_identity_128_from_raw_handle(f.as_raw_handle())?;
    Some((f, id))
}

#[inline]
fn cache_key_for_live_identity(id: &LiveFileIdentity) -> Option<HashCacheKey> {
    if !id.has_extd_id || !id.has_basic_info {
        return None;
    }
    HashCacheKey::from_id128(id.vol_serial, id.file_id_128, id.logical_size, id.mtime_ns)
}

#[inline]
fn is_stable_after_read(f: &File, expected: &LiveFileIdentity) -> bool {
    query_identity_128_from_raw_handle(f.as_raw_handle()).is_some_and(|post| {
        post.vol_serial == expected.vol_serial
            && post.file_id_128 == expected.file_id_128
            && post.logical_size == expected.logical_size
            && post.mtime_ns == expected.mtime_ns
    })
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

/// Streams full-file BLAKE3 while strictly enforcing `total_bytes_read == expected.logical_size`
/// AND post-read handle identity/size/mtime stability (`B04`), and using a task-local buffer for
/// `update_rayon` (`B09`) so truncated/concurrently modified files can NEVER poison digests/caches.
pub(super) fn stream_blake3_from_open_file(
    f: &mut File,
    expected: &LiveFileIdentity,
    use_inner_rayon: bool,
    cancel: Option<&AtomicBool>,
) -> Option<[u8; 32]> {
    let expected_size = expected.logical_size;
    let mut hasher = blake3::Hasher::new();
    let mut total_read: u64 = 0;

    let ok = if use_inner_rayon && expected_size >= RAYON_GIANT_THRESHOLD_BYTES {
        let mut buf = vec![0u8; RAYON_BUF_LEN];
        loop {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return None;
            }
            let filled = read_exact_or_eof(f, &mut buf)?;
            if filled == 0 {
                break total_read == expected_size;
            }
            total_read = total_read.saturating_add(filled as u64);
            if total_read > expected_size {
                break false;
            }
            if filled >= 256 * 1024 {
                hasher.update_rayon(&buf[..filled]);
            } else {
                hasher.update(&buf[..filled]);
            }
        }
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
                    return total_read == expected_size;
                }
                total_read = total_read.saturating_add(n as u64);
                if total_read > expected_size {
                    return false;
                }
                hasher.update(&buf[..n]);
            }
        })
    };

    if !ok || !is_stable_after_read(f, expected) {
        return None;
    }
    Some(*hasher.finalize().as_bytes())
}

/// Computes `(quick_digest, optional_small_full_digest)` from an open file while rejecting short
/// sample reads, concurrent truncation/append, and mid-read metadata mutation (`B04`).
fn probe_quick_from_open_file(
    f: &mut File,
    expected: &LiveFileIdentity,
) -> Option<([u8; 32], Option<[u8; 32]>)> {
    let live_sz = expected.logical_size;
    let out = if live_sz <= QUICK_THREE_SAMPLE_THRESHOLD {
        QUICK_HASH_BUF.with(|cell| -> Option<([u8; 32], Option<[u8; 32]>)> {
            let mut buf = cell.borrow_mut();
            let target_len = live_sz as usize;
            let n = read_exact_or_eof(f, &mut buf[..target_len])?;
            if n != target_len {
                return None;
            }
            let mut extra = [0u8; 1];
            if f.read(&mut extra).ok()? != 0 {
                return None;
            }
            let data = &buf[..n];
            let fd = *blake3::hash(data).as_bytes();
            let qd = compute_quick_digest_from_samples(live_sz, data, None, None);
            Some((qd, Some(fd)))
        })?
    } else {
        let qd = QUICK_HASH_BUF.with(|cell| -> Option<[u8; 32]> {
            let mut buf = cell.borrow_mut();
            let (head_slice, rest) = buf.split_at_mut(QUICK_SAMPLE_BYTES);
            let (mid_slice, tail_slice) = rest.split_at_mut(QUICK_SAMPLE_BYTES);
            let n1 = read_exact_or_eof(f, head_slice)?;
            if n1 != QUICK_SAMPLE_BYTES {
                return None;
            }
            let mid_off = ((live_sz / 2).saturating_sub((QUICK_SAMPLE_BYTES / 2) as u64)) & !4095;
            f.seek(SeekFrom::Start(mid_off)).ok()?;
            let n_mid = read_exact_or_eof(f, mid_slice)?;
            if n_mid != QUICK_SAMPLE_BYTES {
                return None;
            }
            f.seek(SeekFrom::Start(live_sz - QUICK_SAMPLE_BYTES as u64))
                .ok()?;
            let n2 = read_exact_or_eof(f, tail_slice)?;
            if n2 != QUICK_SAMPLE_BYTES {
                return None;
            }
            Some(compute_quick_digest_from_samples(
                live_sz,
                head_slice,
                Some(mid_slice),
                Some(tail_slice),
            ))
        })?;
        (qd, None)
    };

    if !is_stable_after_read(f, expected) {
        return None;
    }
    Some(out)
}

pub(super) fn full_blake3(path: &str) -> Option<String> {
    full_blake3_cancelable(path, None)
}

pub(super) fn full_blake3_cancelable(path: &str, cancel: Option<&AtomicBool>) -> Option<String> {
    full_blake3_cancelable_cached(path, cancel, None)
}

/// Verified full BLAKE3 helper returning `(digest_32, (vol_serial, file_id_128), logical_size, has_extd_id, n_links)`.
/// Always binds warm `HashCache` hits to a live zero-data metadata handle (`query_live_file_identity_128`, B03/B06).
pub(super) fn full_blake3_bytes_verified(
    path: &Path,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
) -> Option<([u8; 32], LiveFileIdentity)> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return None;
    }
    if let Some(cache) = hash_cache {
        let live = query_live_file_identity_128(path)?;
        if let Some(key) = cache_key_for_live_identity(&live) {
            if let Some(digest) = cache.read().ok().and_then(|c| c.get(&key)) {
                DUP_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
                return Some((digest, live));
            }
        }
    }

    let (mut f, open_id) = open_verified_local_file(path, FILE_FLAG_SEQUENTIAL_SCAN)?;
    let key_opt = cache_key_for_live_identity(&open_id);
    if let (Some(cache), Some(key)) = (hash_cache, key_opt) {
        if let Some(digest) = cache.read().ok().and_then(|c| c.get(&key)) {
            DUP_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
            return Some((digest, open_id));
        }
    }

    DUP_DISK_READS.fetch_add(1, Ordering::Relaxed);
    DUP_DISK_BYTES.fetch_add(open_id.logical_size, Ordering::Relaxed);
    let digest = stream_blake3_from_open_file(&mut f, &open_id, false, cancel)?;
    if let (Some(cache), Some(key)) = (hash_cache, key_opt) {
        if let Ok(mut c) = cache.write() {
            c.insert(key, digest);
        }
    }
    Some((digest, open_id))
}

pub(super) fn full_blake3_cancelable_cached(
    path: &str,
    cancel: Option<&AtomicBool>,
    hash_cache: Option<&RwLock<HashCache>>,
) -> Option<String> {
    let (digest, _) = full_blake3_bytes_verified(Path::new(path), cancel, hash_cache)?;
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
    let quick_cache = data_dir.map(|d| RwLock::new(HashCache::load_quick(d)));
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
                    let _ = qc.save_quick(d);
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
    // Deterministic bucket ordering with secondary tie-breaker on logical size.
    size_groups.sort_by(|a, b| {
        let rec_a = a.0.saturating_mul((a.1.len() as u64).saturating_sub(1));
        let rec_b = b.0.saturating_mul((b.1.len() as u64).saturating_sub(1));
        rec_b.cmp(&rec_a).then_with(|| b.0.cmp(&a.0))
    });
    size_groups.truncate(3000);

    // Strictly preserve `.take(40)` ordering per bucket before parallel live-identity check.
    struct RawSlot {
        gid: usize,
        entry: DupCandidateEntry,
    }
    let mut raw_slots: Vec<RawSlot> = Vec::with_capacity(size_groups.len() * 8);
    for (gid, (_sz, files)) in size_groups.into_iter().enumerate() {
        for entry in files.into_iter().take(40) {
            raw_slots.push(RawSlot { gid, entry });
        }
    }
    let total_groups_capped = raw_slots.last().map(|s| s.gid + 1).unwrap_or(0);

    // Step 1: Parallel live zero-data metadata-handle verification (`query_live_file_identity_128`, B03/B06/B07).
    // Binds every candidate (including warm cache hits) to a live handle-verified 128-bit FileId + size + mtime.
    #[derive(Clone)]
    struct ValidCandidate {
        gid: usize,
        path: String,
        mtime: u64,
        ctime: u64,
        live_id: LiveFileIdentity,
        cache_key: Option<HashCacheKey>,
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
            let live_id = query_live_file_identity_128(p)?;
            let cache_key = cache_key_for_live_identity(&live_id);
            Some(ValidCandidate {
                gid: slot.gid,
                path: slot.entry.path,
                mtime: slot.entry.mtime,
                ctime: slot.entry.ctime,
                live_id,
                cache_key,
                full_digest: None,
                quick_digest: None,
            })
        })
        .collect();

    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }

    // Step 2: Deterministic per-bucket 128-bit hardlink collapse in `.take(40)` order + cache lookups.
    let mut per_group: Vec<Vec<ValidCandidate>> = vec![Vec::new(); total_groups_capped];
    for cand in prechecked.into_iter().flatten() {
        per_group[cand.gid].push(cand);
    }

    let mut survivors: Vec<ValidCandidate> = Vec::new();
    let mut size_subbuckets: Vec<Vec<usize>> = Vec::new();

    {
        let hc_guard = hash_cache.and_then(|c| c.read().ok());
        let qc_guard = quick_hash_cache.and_then(|c| c.read().ok());

        for group_cands in per_group {
            if group_cands.len() < 2 {
                continue;
            }
            let mut seen_inodes: HashSet<(u32, u128)> = HashSet::with_capacity(group_cands.len());
            let mut by_live_sz: HashMap<u64, Vec<ValidCandidate>> = HashMap::new();
            for mut cand in group_cands {
                let can_dedup_inode = cand.live_id.file_id_128 != 0
                    && (cand.live_id.has_extd_id || cand.live_id.n_links > 1);
                if can_dedup_inode
                    && !seen_inodes.insert((cand.live_id.vol_serial, cand.live_id.file_id_128))
                {
                    continue;
                }
                if let (Some(ref hc), Some(key)) = (&hc_guard, cand.cache_key) {
                    if let Some(fd) = hc.get(&key) {
                        cand.full_digest = Some(fd);
                        DUP_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
                    }
                }
                // B08: Only populate `quick_digest` from `ATHQ` when `full_digest` is absent so
                // mixed-cache buckets compute fresh live quick digests on `full_digest` members.
                if cand.full_digest.is_none() {
                    if let (Some(ref qc), Some(key)) = (&qc_guard, cand.cache_key) {
                        if let Some(qd) = qc.get(&key) {
                            cand.quick_digest = Some(qd);
                        }
                    }
                }
                by_live_sz
                    .entry(cand.live_id.logical_size)
                    .or_default()
                    .push(cand);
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

    // Step 3: Flattened parallel 3x16 KiB quick pre-hash for subbuckets where at least one member
    // lacks `full_digest` and the member itself lacks `quick_digest`.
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
        live_id: LiveFileIdentity,
        cache_key: Option<HashCacheKey>,
        quick_digest: [u8; 32],
        small_full_digest: Option<[u8; 32]>,
    }

    let quick_results: Vec<(usize, Option<QuickResult>)> = need_quick_indices
        .into_par_iter()
        .map(|idx| {
            if is_cancelled() {
                return (idx, None);
            }
            let cand = &survivors[idx];
            let Some((mut f, open_id)) = open_verified_local_file(Path::new(&cand.path), 0) else {
                return (idx, None);
            };
            let Some((quick_d, small_full)) = probe_quick_from_open_file(&mut f, &open_id) else {
                return (idx, None);
            };
            let updated_key = cache_key_for_live_identity(&open_id);
            (
                idx,
                Some(QuickResult {
                    idx,
                    live_id: open_id,
                    cache_key: updated_key,
                    quick_digest: quick_d,
                    small_full_digest: small_full,
                }),
            )
        })
        .collect();
    let quick_wall_s = t_quick0.elapsed().as_secs_f64();

    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }

    let mut new_quick_cache_entries: Vec<(HashCacheKey, [u8; 32])> =
        Vec::with_capacity(quick_results.len());
    let mut new_full_cache_entries: Vec<(HashCacheKey, [u8; 32])> = Vec::new();
    let mut invalidated_indices: HashSet<usize> = HashSet::new();

    for (req_idx, res_opt) in quick_results {
        match res_opt {
            Some(qr) => {
                // B02: If the file's live identity/size/mtime changed between Step 1 and Step 3,
                // invalidate any previously attached cached `full_digest` immediately!
                if survivors[qr.idx].live_id != qr.live_id
                    || survivors[qr.idx].cache_key != qr.cache_key
                {
                    survivors[qr.idx].full_digest = None;
                }
                survivors[qr.idx].live_id = qr.live_id;
                survivors[qr.idx].cache_key = qr.cache_key;
                survivors[qr.idx].quick_digest = Some(qr.quick_digest);
                if let Some(key) = qr.cache_key {
                    new_quick_cache_entries.push((key, qr.quick_digest));
                }
                if let Some(fd) = qr.small_full_digest {
                    survivors[qr.idx].full_digest = Some(fd);
                    if let Some(key) = qr.cache_key {
                        new_full_cache_entries.push((key, fd));
                    }
                }
            }
            None => {
                // B02/B08: Failed/unreadable/unstable Step-3 read invalidates any stale `full_digest`.
                survivors[req_idx].full_digest = None;
                survivors[req_idx].quick_digest = None;
                invalidated_indices.insert(req_idx);
            }
        }
    }

    if let Some(qcache) = quick_hash_cache {
        if !new_quick_cache_entries.is_empty() {
            if let Ok(mut qc) = qcache.write() {
                qc.insert_batch(new_quick_cache_entries);
            }
        }
    }

    // Step 4: Form candidate duplicate clusters.
    // Note (B08): Even in a mixed-cache bucket `[A(cached), B(cached), C(uncached)]`, if `A` and `B`
    // remained readable/unchanged in Step 3, they share identical `quick_digest` and stay paired in
    // `qcluster`; if `A` and `B` were exclusively read-locked (failing Step 3) they were invalidated
    // fail-closed above so unreadable files are never reported as verified live duplicates.
    let mut full_ready_clusters: Vec<Vec<usize>> = Vec::new();
    let mut need_full_indices: Vec<usize> = Vec::new();
    let mut pending_quick_clusters: Vec<Vec<usize>> = Vec::new();

    for indices in size_subbuckets {
        let all_have_full = indices
            .iter()
            .all(|&i| !invalidated_indices.contains(&i) && survivors[i].full_digest.is_some());
        if all_have_full {
            full_ready_clusters.push(indices);
            continue;
        }
        let mut qmap: HashMap<([u8; 32], u64), Vec<usize>> = HashMap::new();
        for i in indices {
            if invalidated_indices.contains(&i) {
                continue;
            }
            if let Some(qd) = survivors[i].quick_digest {
                qmap.entry((qd, survivors[i].live_id.logical_size))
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
    need_full_indices
        .sort_unstable_by_key(|&i| std::cmp::Reverse(survivors[i].live_id.logical_size));
    let t_full0 = Instant::now();
    let full_files_disk = need_full_indices.len();
    let allow_inner_rayon = full_files_disk < rayon::current_num_threads();

    type FullHashBatchResult = (
        usize,
        Option<(LiveFileIdentity, Option<HashCacheKey>, [u8; 32])>,
    );
    let full_results: Vec<FullHashBatchResult> = need_full_indices
        .into_par_iter()
        .map(|idx| {
            if is_cancelled() {
                return (idx, None);
            }
            let cand = &survivors[idx];
            let Some((mut f, open_id)) =
                open_verified_local_file(Path::new(&cand.path), FILE_FLAG_SEQUENTIAL_SCAN)
            else {
                return (idx, None);
            };
            DUP_DISK_READS.fetch_add(1, Ordering::Relaxed);
            DUP_DISK_BYTES.fetch_add(open_id.logical_size, Ordering::Relaxed);
            let Some(digest) =
                stream_blake3_from_open_file(&mut f, &open_id, allow_inner_rayon, cancel)
            else {
                return (idx, None);
            };
            let key_opt = cache_key_for_live_identity(&open_id);
            (idx, Some((open_id, key_opt, digest)))
        })
        .collect();
    let full_wall_s = t_full0.elapsed().as_secs_f64();

    if is_cancelled() {
        return (Vec::new(), 0, 0);
    }

    for (idx, res_opt) in full_results {
        match res_opt {
            Some((open_id, key_opt, digest)) => {
                survivors[idx].live_id = open_id;
                survivors[idx].cache_key = key_opt;
                survivors[idx].full_digest = Some(digest);
                if let Some(key) = key_opt {
                    new_full_cache_entries.push((key, digest));
                }
            }
            None => {
                survivors[idx].full_digest = None;
                invalidated_indices.insert(idx);
            }
        }
    }

    if let Some(hcache) = hash_cache {
        if !new_full_cache_entries.is_empty() {
            if let Ok(mut hc) = hcache.write() {
                hc.insert_batch(new_full_cache_entries);
            }
        }
    }

    full_ready_clusters.extend(pending_quick_clusters);

    // Step 6: Group each cluster by verified 32-byte BLAKE3 digest, perform final post-open
    // 128-bit inode deduplication (B02), and format JSON output.
    let mut verified_dups: Vec<serde_json::Value> = Vec::new();
    for cluster in full_ready_clusters {
        let mut fmap: HashMap<([u8; 32], u64), Vec<&ValidCandidate>> = HashMap::new();
        for idx in cluster {
            if invalidated_indices.contains(&idx) {
                continue;
            }
            let c = &survivors[idx];
            if let Some(fd) = c.full_digest {
                fmap.entry((fd, c.live_id.logical_size))
                    .or_default()
                    .push(c);
            }
        }
        for ((fd_bytes, logical_sz), mut raw_fitems) in fmap {
            if raw_fitems.len() < 2 {
                continue;
            }
            raw_fitems.sort_by(|a, b| {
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
                    .then_with(|| a.path.cmp(&b.path))
            });

            // Final 128-bit inode deduplication in case a path was hardlink-swapped mid-scan (B02).
            let mut final_inodes: HashSet<(u32, u128)> = HashSet::with_capacity(raw_fitems.len());
            let mut fitems: Vec<&ValidCandidate> = Vec::with_capacity(raw_fitems.len());
            for it in raw_fitems {
                let can_dedup = it.live_id.file_id_128 != 0
                    && (it.live_id.has_extd_id || it.live_id.n_links > 1);
                if can_dedup
                    && !final_inodes.insert((it.live_id.vol_serial, it.live_id.file_id_128))
                {
                    continue;
                }
                fitems.push(it);
            }
            if fitems.len() < 2 {
                continue;
            }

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
            .then_with(|| {
                a["recommended_keep"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["recommended_keep"].as_str().unwrap_or(""))
            })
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
                if (attrs & CLOUD_FLAGS) != 0 {
                    continue;
                }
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
