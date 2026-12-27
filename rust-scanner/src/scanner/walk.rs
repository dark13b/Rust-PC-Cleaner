use super::classify::{
    classify_special, file_category, is_recycle_bin, is_system_path, pro_tool_name,
};
use super::duplicates::{DupCandidateEntry, DupCandidatesMap};
use super::fs_meta::{
    allocated_file_size, fmt_mb, query_hardlink_and_allocated, read_dir_fast,
    read_dir_fast_with_ids, should_skip_cloud_placeholder, win32_long_path, CLOUD_FLAGS, DAY_SECS,
    FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_REPARSE_POINT,
};
use crate::index::{FolderSizeDelta, VolumeIndex};
use crate::index_delta::JournalPatch;
use crate::mft::{self, MftError, DEFAULT_MAX_USN_DELTAS};
use dashmap::DashMap;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

static WALK_READ_DIR_CALLS: AtomicU64 = AtomicU64::new(0);
static WALK_READ_DIR_NS: AtomicU64 = AtomicU64::new(0);
static WALK_HARDLINK_CALLS: AtomicU64 = AtomicU64::new(0);
static WALK_HARDLINK_NS: AtomicU64 = AtomicU64::new(0);
static WALK_ALLOC_CALLS: AtomicU64 = AtomicU64::new(0);
static WALK_ALLOC_NS: AtomicU64 = AtomicU64::new(0);

pub(super) fn reset_walk_perf_counters() {
    WALK_READ_DIR_CALLS.store(0, Ordering::Relaxed);
    WALK_READ_DIR_NS.store(0, Ordering::Relaxed);
    WALK_HARDLINK_CALLS.store(0, Ordering::Relaxed);
    WALK_HARDLINK_NS.store(0, Ordering::Relaxed);
    WALK_ALLOC_CALLS.store(0, Ordering::Relaxed);
    WALK_ALLOC_NS.store(0, Ordering::Relaxed);
}

pub(super) fn format_walk_perf_counters() -> String {
    let rd_c = WALK_READ_DIR_CALLS.load(Ordering::Relaxed);
    let rd_s = WALK_READ_DIR_NS.load(Ordering::Relaxed) as f64 / 1e9;
    let hl_c = WALK_HARDLINK_CALLS.load(Ordering::Relaxed);
    let hl_s = WALK_HARDLINK_NS.load(Ordering::Relaxed) as f64 / 1e9;
    let al_c = WALK_ALLOC_CALLS.load(Ordering::Relaxed);
    let al_s = WALK_ALLOC_NS.load(Ordering::Relaxed) as f64 / 1e9;
    format!(
        "read_dir=({} calls, {:.2} thread_s) hardlink_query=({} calls, {:.2} thread_s) alloc_only=({} calls, {:.2} thread_s)",
        rd_c, rd_s, hl_c, hl_s, al_c, al_s
    )
}

pub(super) type ForgottenFileEntry = (u64, u64, String, String, u64, bool);
pub(super) type ProAssetBucket = (u64, u64, u64, HashSet<String>, Vec<serde_json::Value>);
pub(super) type ProAssetsMap = DashMap<String, Mutex<ProAssetBucket>>;

const MAX_WALK_DEPTH: usize = 64;
const MAX_BUFFERED_TOP_ITEMS: usize = 2000;
const MAX_DUP_SIZE_BUCKETS: usize = 200_000;
/// Cap per-size-bucket candidates collected during walk/ingest (verification inspects up to 40
/// files per size group, so retaining 64 bounds memory on drives with huge identical-size sets, B19).
const MAX_DUP_CANDIDATES_PER_BUCKET: usize = 64;
/// Files at or above 1 MiB always have hardlink identity checked during directory walks
/// so large hardlinked files are never double-counted; smaller files are checked in known
/// hardlink-heavy trees (WinSxS, System32, pnpm, node_modules, scoop, etc.).
const HARDLINK_CHECK_MIN_BYTES: u64 = 1024 * 1024;

#[inline]
fn is_hardlink_heavy_dir(dir_lower_slash: &str) -> bool {
    dir_lower_slash.contains("\\windows\\winsxs\\")
        || dir_lower_slash.contains("\\windows\\system32\\")
        || dir_lower_slash.contains("\\windows\\syswow64\\")
        || dir_lower_slash.contains("\\windows\\servicing\\")
        || dir_lower_slash.contains("\\pnpm")
        || dir_lower_slash.contains("\\.pnpm")
        || dir_lower_slash.contains("\\node_modules\\")
        || dir_lower_slash.contains("\\scoop\\")
        || dir_lower_slash.contains("\\.cargo\\")
        || dir_lower_slash.contains("\\.git\\objects\\")
        || dir_lower_slash.contains("\\nix\\")
}

#[inline]
fn extract_ext_lower_buf<'a>(name: &str, buf: &'a mut [u8; 68]) -> Option<&'a str> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() || ext.len() > 64 || !ext.is_ascii() {
        return None;
    }
    buf[0] = b'.';
    for (i, b) in ext.bytes().enumerate() {
        buf[1 + i] = b.to_ascii_lowercase();
    }
    std::str::from_utf8(&buf[..1 + ext.len()]).ok()
}

#[inline]
fn extract_ext_lower(name: &str) -> String {
    let mut buf = [0u8; 68];
    if let Some(s) = extract_ext_lower_buf(name, &mut buf) {
        return s.to_string();
    }
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && ext.len() <= 64 => {
            format!(".{}", ext.to_lowercase())
        }
        _ => String::new(),
    }
}

#[cfg(test)]
#[inline]
fn ntfs_vol_serial_for_root(path: &Path) -> Option<u32> {
    let lossy = path.to_string_lossy();
    let lb = lossy.as_bytes();
    if lb.len() >= 2 && lb[0].is_ascii_alphabetic() && lb[1] == b':' {
        let drive = format!("{}:\\", lb[0] as char);
        crate::mft::query_volume_info_local(&drive)
            .ok()
            .filter(|v| v.is_ntfs)
            .map(|v| v.volume_serial)
    } else {
        None
    }
}

#[derive(Default)]
struct LocalStats {
    d_files: u64,
    d_dirs: u64,
    d_bytes: u64,
    recycle_files: u64,
    recycle_bytes: u64,
    cloud_skipped: u64,
    reparse_skipped: u64,
    hardlinks_dedup: u64,
    cat_stats: HashMap<&'static str, (u64, u64)>,
    ext_stats: HashMap<String, (u64, u64)>,
    special_stats: HashMap<&'static str, (u64, u64)>,
    age_buckets: HashMap<&'static str, (u64, u64)>,
    folder_totals: HashMap<String, (u64, u64)>,
    large_files: Vec<FileEntryRec>,
    forgotten_files: Vec<ForgottenFileEntry>,
    temp_stats: (u64, u64),
    dump_stats: (u64, u64),
    installer_stats: (u64, u64),
    incomplete_stats: (u64, u64),
    large_log_stats: (u64, u64),
    old_arch_stats: (u64, u64),
}

impl LocalStats {
    fn flush_into(self, ctx: &WalkCtx) {
        if self.d_files > 0 {
            ctx.d_files.fetch_add(self.d_files, Ordering::Relaxed);
            ctx.total_files.fetch_add(self.d_files, Ordering::Relaxed);
        }
        if self.d_dirs > 0 {
            ctx.d_dirs.fetch_add(self.d_dirs, Ordering::Relaxed);
            ctx.total_dirs.fetch_add(self.d_dirs, Ordering::Relaxed);
        }
        if self.d_bytes > 0 {
            ctx.d_bytes.fetch_add(self.d_bytes, Ordering::Relaxed);
            ctx.total_alloc_bytes
                .fetch_add(self.d_bytes, Ordering::Relaxed);
        }
        if self.recycle_files > 0 {
            ctx.recycle_bin_files
                .fetch_add(self.recycle_files, Ordering::Relaxed);
            ctx.recycle_bin_bytes
                .fetch_add(self.recycle_bytes, Ordering::Relaxed);
        }
        if self.cloud_skipped > 0 {
            ctx.cloud_skipped
                .fetch_add(self.cloud_skipped, Ordering::Relaxed);
        }
        if self.reparse_skipped > 0 {
            ctx.reparse_skipped
                .fetch_add(self.reparse_skipped, Ordering::Relaxed);
        }
        if self.hardlinks_dedup > 0 {
            ctx.hardlinks_deduplicated
                .fetch_add(self.hardlinks_dedup, Ordering::Relaxed);
        }
        for (k, (c, b)) in self.cat_stats {
            ctx.cat_stats
                .entry(k)
                .and_modify(|v| {
                    v.0 += c;
                    v.1 += b;
                })
                .or_insert((c, b));
        }
        for (k, (c, b)) in self.ext_stats {
            ctx.ext_stats
                .entry(k)
                .and_modify(|v| {
                    v.0 += c;
                    v.1 += b;
                })
                .or_insert((c, b));
        }
        for (k, (c, b)) in self.special_stats {
            ctx.special_stats
                .entry(k)
                .and_modify(|v| {
                    v.0 += c;
                    v.1 += b;
                })
                .or_insert((c, b));
        }
        for (k, (c, b)) in self.age_buckets {
            ctx.age_buckets
                .entry(k)
                .and_modify(|v| {
                    v.0 += c;
                    v.1 += b;
                })
                .or_insert((c, b));
        }
        for (k, (b, f)) in self.folder_totals {
            ctx.folder_bytes
                .entry(k.clone())
                .and_modify(|v| *v += b)
                .or_insert(b);
            ctx.folder_files
                .entry(k)
                .and_modify(|v| *v += f)
                .or_insert(f);
        }
        if !self.large_files.is_empty() {
            if let Ok(mut lf) = ctx.large_files.lock() {
                lf.extend(self.large_files);
                if lf.len() >= MAX_BUFFERED_TOP_ITEMS {
                    lf.sort_by_key(|a| std::cmp::Reverse(a.size));
                    lf.truncate(400);
                }
            }
        }
        if !self.forgotten_files.is_empty() {
            if let Ok(mut fg) = ctx.forgotten_files.lock() {
                fg.extend(self.forgotten_files);
                if fg.len() >= MAX_BUFFERED_TOP_ITEMS {
                    fg.sort_by_key(|a| std::cmp::Reverse(a.0));
                    fg.truncate(300);
                }
            }
        }
        if self.temp_stats.0 > 0 {
            ctx.temp_stats
                .0
                .fetch_add(self.temp_stats.0, Ordering::Relaxed);
            ctx.temp_stats
                .1
                .fetch_add(self.temp_stats.1, Ordering::Relaxed);
        }
        if self.dump_stats.0 > 0 {
            ctx.dump_stats
                .0
                .fetch_add(self.dump_stats.0, Ordering::Relaxed);
            ctx.dump_stats
                .1
                .fetch_add(self.dump_stats.1, Ordering::Relaxed);
        }
        if self.installer_stats.0 > 0 {
            ctx.installer_stats
                .0
                .fetch_add(self.installer_stats.0, Ordering::Relaxed);
            ctx.installer_stats
                .1
                .fetch_add(self.installer_stats.1, Ordering::Relaxed);
        }
        if self.incomplete_stats.0 > 0 {
            ctx.incomplete_stats
                .0
                .fetch_add(self.incomplete_stats.0, Ordering::Relaxed);
            ctx.incomplete_stats
                .1
                .fetch_add(self.incomplete_stats.1, Ordering::Relaxed);
        }
        if self.large_log_stats.0 > 0 {
            ctx.large_log_stats
                .0
                .fetch_add(self.large_log_stats.0, Ordering::Relaxed);
            ctx.large_log_stats
                .1
                .fetch_add(self.large_log_stats.1, Ordering::Relaxed);
        }
        if self.old_arch_stats.0 > 0 {
            ctx.old_arch_stats
                .0
                .fetch_add(self.old_arch_stats.0, Ordering::Relaxed);
            ctx.old_arch_stats
                .1
                .fetch_add(self.old_arch_stats.1, Ordering::Relaxed);
        }
    }
}
#[derive(Clone, Debug)]
pub(super) struct FileEntryRec {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) size: u64,
    pub(super) mtime: u64,
    #[allow(dead_code)]
    pub(super) ctime: u64,
    pub(super) ext: String,
    pub(super) cat: &'static str,
}

pub(super) struct WalkCtx<'a> {
    pub(super) now_unix: u64,
    pub(super) d_files: &'a AtomicU64,
    pub(super) d_dirs: &'a AtomicU64,
    pub(super) d_bytes: &'a AtomicU64,
    pub(super) d_inacc: &'a AtomicUsize,
    pub(super) total_files: &'a AtomicU64,
    pub(super) total_dirs: &'a AtomicU64,
    pub(super) total_alloc_bytes: &'a AtomicU64,
    pub(super) cloud_skipped: &'a AtomicU64,
    pub(super) reparse_skipped: &'a AtomicU64,
    pub(super) hardlinks_deduplicated: &'a AtomicU64,
    pub(super) seen_hardlinks: &'a DashMap<(u32, u128), ()>,
    pub(super) recycle_bin_bytes: &'a AtomicU64,
    pub(super) recycle_bin_files: &'a AtomicU64,
    pub(super) inaccessible_count: &'a AtomicUsize,
    pub(super) inaccessible_sample: &'a Mutex<Vec<String>>,
    pub(super) cat_stats: &'a DashMap<&'static str, (u64, u64)>,
    pub(super) ext_stats: &'a DashMap<String, (u64, u64)>,
    pub(super) special_stats: &'a DashMap<&'static str, (u64, u64)>,
    pub(super) folder_bytes: &'a DashMap<String, u64>,
    pub(super) folder_files: &'a DashMap<String, u64>,
    pub(super) folder_children: &'a DashMap<String, Mutex<HashSet<String>>>,
    pub(super) large_files: &'a Mutex<Vec<FileEntryRec>>,
    pub(super) dup_candidates: &'a DupCandidatesMap,
    pub(super) age_buckets: &'a DashMap<&'static str, (u64, u64)>,
    pub(super) forgotten_files: &'a Mutex<Vec<ForgottenFileEntry>>,
    pub(super) pro_assets: &'a ProAssetsMap,
    pub(super) pro_caches: &'a DashMap<String, (String, u64)>,
    pub(super) temp_stats: &'a (AtomicU64, AtomicU64),
    pub(super) dump_stats: &'a (AtomicU64, AtomicU64),
    pub(super) installer_stats: &'a (AtomicU64, AtomicU64),
    pub(super) incomplete_stats: &'a (AtomicU64, AtomicU64),
    pub(super) large_log_stats: &'a (AtomicU64, AtomicU64),
    pub(super) old_arch_stats: &'a (AtomicU64, AtomicU64),
    pub(super) empty_dirs_count: &'a AtomicU64,
    pub(super) cancel: Option<&'a AtomicBool>,
}

impl WalkCtx<'_> {
    #[inline]
    pub(super) fn is_cancelled(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Acquire))
    }
}

// Parallel recursive walker per drive using Win32 FileIdBothDirectoryInfo (or FindFirstFileExW fallback) + rayon
#[cfg(test)]
pub(super) fn walk_dir(
    dir: PathBuf,
    depth: usize,
    active_pro_cache: Option<String>,
    ctx: &WalkCtx,
) {
    let ntfs_serial = ntfs_vol_serial_for_root(&dir);
    let mut initial_ancestors: Vec<String> = Vec::with_capacity(6);
    if depth > 0 {
        // Reconstruct ancestor keys up to depth 5 if invoked starting below depth 0
        let mut chain: Vec<String> = Vec::new();
        let mut cur_opt = dir.parent();
        let mut d = depth;
        while let Some(p) = cur_opt {
            d = d.saturating_sub(1);
            if d <= 5 {
                chain.push(p.to_string_lossy().to_string());
            }
            match p.parent() {
                Some(pp) if pp != p => cur_opt = Some(pp),
                _ => break,
            }
        }
        chain.reverse();
        initial_ancestors.extend(chain);
    }
    walk_dir_inner(
        dir,
        depth,
        active_pro_cache,
        ntfs_serial,
        &initial_ancestors,
        ctx,
    );
}

pub(super) fn walk_dir_with_ntfs_serial(dir: PathBuf, ntfs_serial: Option<u32>, ctx: &WalkCtx) {
    walk_dir_inner(dir, 0, None, ntfs_serial, &[], ctx);
}

fn walk_dir_inner(
    dir: PathBuf,
    depth: usize,
    active_pro_cache: Option<String>,
    ntfs_serial: Option<u32>,
    parent_ancestors_le5: &[String],
    ctx: &WalkCtx,
) {
    if depth >= MAX_WALK_DEPTH || ctx.is_cancelled() {
        return;
    }
    let dir_str = dir.to_string_lossy().to_string();
    let mut dir_lower_slash = String::with_capacity(dir_str.len() + 1);
    if dir_str.is_ascii() {
        for b in dir_str.bytes() {
            dir_lower_slash.push((b as char).to_ascii_lowercase());
        }
    } else {
        dir_lower_slash.push_str(&dir_str.to_lowercase());
    }
    if !dir_lower_slash.ends_with('\\') {
        dir_lower_slash.push('\\');
    }
    let dir_lower_trimmed = dir_lower_slash.trim_end_matches('\\');
    let in_recycle = is_recycle_bin(dir_lower_trimmed);
    let dir_is_sys = is_system_path(&dir_lower_slash);
    let hardlink_tree = is_hardlink_heavy_dir(&dir_lower_slash);

    let perf_trace = crate::scanner::perf_trace_enabled();
    let t_rd = if perf_trace {
        Some(Instant::now())
    } else {
        None
    };
    // Use bulk `FileIdExtdDirectoryInfo` across NTFS volumes (omits 8.3 ShortName lookups so it
    // matches `FindExInfoBasic` speed while eliminating ALL per-file hardlink `CreateFileW` opens
    // and pre-populating `(vol_serial, file_id, mtime_ns)` for `dup_candidates`!).
    let rd_res = if ntfs_serial.is_some() {
        read_dir_fast_with_ids(&dir, depth == 0)
    } else {
        read_dir_fast(&dir)
    };
    if let Some(t) = t_rd {
        WALK_READ_DIR_CALLS.fetch_add(1, Ordering::Relaxed);
        WALK_READ_DIR_NS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
    let (entries, partial_err) = match rd_res {
        Ok(res) => res,
        Err(_) => {
            ctx.d_inacc.fetch_add(1, Ordering::Relaxed);
            ctx.inaccessible_count.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut v) = ctx.inaccessible_sample.lock() {
                if v.len() < 120 {
                    v.push(dir_str);
                }
            }
            return;
        }
    };
    if let Some(err) = partial_err {
        ctx.d_inacc.fetch_add(1, Ordering::Relaxed);
        ctx.inaccessible_count.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut v) = ctx.inaccessible_sample.lock() {
            if v.len() < 120 {
                v.push(format!("{} (partial read: {})", dir_str, err));
            }
        }
    }

    let in_downloads = dir_lower_slash.contains("\\downloads\\");
    let in_temp = dir_lower_slash.contains("\\appdata\\local\\temp\\");
    let skip_dup_dir = in_temp
        || dir_lower_slash.contains("\\node_modules\\")
        || dir_lower_slash.contains("\\.git\\");

    // Check for Unreal `.uproject` sibling directly in the already-fetched directory slice.
    let mut is_unreal_root: Option<bool> = None;

    let mut subdirs: Vec<(PathBuf, Option<String>)> = Vec::new();
    let mut local_bytes: u64 = 0;
    let mut local_files: u64 = 0;
    let mut local_pro_cache_bytes: u64 = 0;
    let entry_count = entries.len();
    let mut local = LocalStats::default();
    let mut child_dirs_for_tree: Vec<String> = Vec::new();

    // Reusable per-directory scratch buffer for lowercase file path classification (0 allocs/file)
    let mut plower_buf = String::with_capacity(dir_lower_slash.len() + 96);
    plower_buf.push_str(&dir_lower_slash);
    let dir_prefix_len = plower_buf.len();
    let mut ext_stack_buf = [0u8; 68];

    for entry in &entries {
        if ctx.is_cancelled() {
            return;
        }
        let attrs = entry.attributes;
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            local.reparse_skipped += 1;
            continue;
        }
        if (attrs & FILE_ATTRIBUTE_DEVICE) != 0 {
            continue;
        }
        if (attrs & CLOUD_FLAGS) != 0 {
            local.cloud_skipped += 1;
            continue;
        }

        if entry.is_dir() {
            local.d_dirs += 1;
            // Join onto `dir` rather than any extended `\\?\` path so rollup keys stay normalized.
            let path = dir.join(&entry.file_name);
            let fname_lossy = entry.file_name.to_string_lossy();
            let next_cache = if active_pro_cache.is_some() {
                active_pro_cache.clone()
            } else if !dir_is_sys && !in_recycle {
                let is_unreal_cache = (fname_lossy.eq_ignore_ascii_case("intermediate")
                    || fname_lossy.eq_ignore_ascii_case("deriveddatacache"))
                    && *is_unreal_root.get_or_insert_with(|| {
                        entries.iter().take(256).any(|sib| {
                            !sib.is_dir()
                                && sib
                                    .file_name
                                    .to_string_lossy()
                                    .to_ascii_lowercase()
                                    .ends_with(".uproject")
                        })
                    });
                let is_adobe_media_cache = (fname_lossy.eq_ignore_ascii_case("mediacache")
                    || fname_lossy.eq_ignore_ascii_case("media cache files"))
                    && (dir_lower_slash.contains("\\adobe\\")
                        || dir_lower_slash.contains("\\premiere")
                        || dir_lower_slash.contains("\\after effects"));
                if is_unreal_cache || is_adobe_media_cache {
                    Some(path.to_string_lossy().to_string())
                } else {
                    None
                }
            } else {
                None
            };

            if depth < 5 && !in_recycle {
                child_dirs_for_tree.push(path.to_string_lossy().to_string());
            }
            subdirs.push((path, next_cache));
        } else {
            let logical_sz = entry.size;
            let need_alloc =
                (attrs & 0x800) != 0 || (attrs & 0x200) != 0 || logical_sz >= 5 * 1024 * 1024;
            let check_hardlink = hardlink_tree || logical_sz >= HARDLINK_CHECK_MIN_BYTES;

            let mut path_cache: Option<PathBuf> = None;
            let mut resolved_vol_serial = ntfs_serial.unwrap_or(0);
            let mut resolved_file_id_128 = entry.file_id_128;

            let alloc_sz = if check_hardlink {
                if let (Some(vs), fid) = (ntfs_serial, entry.file_id_128) {
                    if fid != 0 {
                        if ctx.seen_hardlinks.insert((vs, fid), ()).is_some() {
                            local.hardlinks_dedup += 1;
                            continue;
                        }
                        if need_alloc && logical_sz >= 65536 {
                            let p = path_cache.get_or_insert_with(|| dir.join(&entry.file_name));
                            let ta = if perf_trace {
                                Some(Instant::now())
                            } else {
                                None
                            };
                            let a = allocated_file_size(p, logical_sz);
                            if let Some(t) = ta {
                                WALK_ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
                                WALK_ALLOC_NS
                                    .fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                            }
                            a
                        } else {
                            logical_sz
                        }
                    } else {
                        let p = path_cache.get_or_insert_with(|| dir.join(&entry.file_name));
                        let th = if perf_trace {
                            Some(Instant::now())
                        } else {
                            None
                        };
                        let hl_res = query_hardlink_and_allocated(p, need_alloc, logical_sz);
                        if let Some(t) = th {
                            WALK_HARDLINK_CALLS.fetch_add(1, Ordering::Relaxed);
                            WALK_HARDLINK_NS
                                .fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                        }
                        if let Some((vol_serial, file_id_128, n_links, alloc)) = hl_res {
                            resolved_vol_serial = vol_serial;
                            resolved_file_id_128 = file_id_128;
                            if n_links > 1
                                && file_id_128 != 0
                                && ctx
                                    .seen_hardlinks
                                    .insert((vol_serial, file_id_128), ())
                                    .is_some()
                            {
                                local.hardlinks_dedup += 1;
                                continue;
                            }
                            alloc
                        } else if need_alloc {
                            allocated_file_size(p, logical_sz)
                        } else {
                            logical_sz
                        }
                    }
                } else {
                    let p = path_cache.get_or_insert_with(|| dir.join(&entry.file_name));
                    let th = if perf_trace {
                        Some(Instant::now())
                    } else {
                        None
                    };
                    let hl_res = query_hardlink_and_allocated(p, need_alloc, logical_sz);
                    if let Some(t) = th {
                        WALK_HARDLINK_CALLS.fetch_add(1, Ordering::Relaxed);
                        WALK_HARDLINK_NS
                            .fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                    }
                    if let Some((vol_serial, file_id_128, n_links, alloc)) = hl_res {
                        resolved_vol_serial = vol_serial;
                        resolved_file_id_128 = file_id_128;
                        if n_links > 1
                            && file_id_128 != 0
                            && ctx
                                .seen_hardlinks
                                .insert((vol_serial, file_id_128), ())
                                .is_some()
                        {
                            local.hardlinks_dedup += 1;
                            continue;
                        }
                        alloc
                    } else if need_alloc {
                        allocated_file_size(p, logical_sz)
                    } else {
                        logical_sz
                    }
                }
            } else if need_alloc && logical_sz >= 65536 {
                let p = path_cache.get_or_insert_with(|| dir.join(&entry.file_name));
                let ta = if perf_trace {
                    Some(Instant::now())
                } else {
                    None
                };
                let a = allocated_file_size(p, logical_sz);
                if let Some(t) = ta {
                    WALK_ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
                    WALK_ALLOC_NS.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                }
                a
            } else {
                logical_sz
            };

            // Track Recycle Bin separately so deleted files NEVER pollute active files/duplicates!
            if in_recycle {
                local.recycle_bytes += alloc_sz;
                local.recycle_files += 1;
                local.d_bytes += alloc_sz;
                local.d_files += 1;
                continue;
            }

            local.d_bytes += alloc_sz;
            local.d_files += 1;
            local_bytes += alloc_sz;
            local_files += 1;

            if active_pro_cache.is_some() {
                local_pro_cache_bytes += alloc_sz;
            }

            let fname = entry.file_name.to_string_lossy();
            let non_ascii_ext: String;
            let ext_str: &str = if let Some(s) = extract_ext_lower_buf(&fname, &mut ext_stack_buf) {
                s
            } else {
                match fname.rsplit_once('.') {
                    Some((stem, raw_ext))
                        if !stem.is_empty() && !raw_ext.is_empty() && raw_ext.len() <= 64 =>
                    {
                        non_ascii_ext = format!(".{}", raw_ext.to_lowercase());
                        non_ascii_ext.as_str()
                    }
                    _ => "",
                }
            };
            let cat = file_category(ext_str);

            let ce = local.cat_stats.entry(cat).or_insert((0, 0));
            ce.0 += 1;
            ce.1 += alloc_sz;

            if !ext_str.is_empty() {
                if let Some(ee) = local.ext_stats.get_mut(ext_str) {
                    ee.0 += 1;
                    ee.1 += alloc_sz;
                } else {
                    local.ext_stats.insert(ext_str.to_string(), (1, alloc_sz));
                }
            }

            // Build lowercase path in reusable scratch buffer without allocating per file.
            plower_buf.truncate(dir_prefix_len);
            if fname.is_ascii() {
                for b in fname.bytes() {
                    plower_buf.push((b as char).to_ascii_lowercase());
                }
            } else {
                plower_buf.push_str(&fname.to_lowercase());
            }

            if let Some(sb) = classify_special(&plower_buf, ext_str) {
                let se = local.special_stats.entry(sb).or_insert((0, 0));
                se.0 += 1;
                se.1 += alloc_sz;
            }

            let mtime = entry.mtime_unix;
            let ctime = entry.ctime_unix;

            // Lazily materialize full path string only when needed by large/pro/dup/forgotten lists.
            let mut pstr_cache: Option<String> = None;
            let mut make_pstr = || -> String {
                if let Some(ref s) = pstr_cache {
                    return s.clone();
                }
                let s = if let Some(ref pb) = path_cache {
                    pb.to_string_lossy().to_string()
                } else {
                    let mut out = String::with_capacity(dir_str.len() + 1 + fname.len());
                    if dir_str.ends_with('\\') {
                        out.push_str(&dir_str);
                    } else {
                        out.push_str(&dir_str);
                        out.push('\\');
                    }
                    out.push_str(&fname);
                    out
                };
                pstr_cache = Some(s.clone());
                s
            };

            // Top large files (active non-recycle files >= 50 MB), bounded to prevent OOM
            if alloc_sz >= 50 * 1024 * 1024 {
                local.large_files.push(FileEntryRec {
                    path: make_pstr(),
                    name: fname.to_string(),
                    size: alloc_sz,
                    mtime,
                    ctime,
                    ext: ext_str.to_string(),
                    cat,
                });
            }

            if !dir_is_sys {
                // Protected Engineering/Creative Source Assets
                let is_pro = pro_tool_name(ext_str).is_some();
                if is_pro {
                    let pstr = make_pstr();
                    let entry_m = ctx
                        .pro_assets
                        .entry(ext_str.to_string())
                        .or_insert_with(|| Mutex::new((0, 0, 0, HashSet::new(), Vec::new())));
                    if let Ok(mut g) = entry_m.lock() {
                        g.0 += 1;
                        g.1 += alloc_sz;
                        if mtime > g.2 {
                            g.2 = mtime;
                        }
                        if g.3.len() < 100 {
                            g.3.insert(dir_str.clone());
                        }
                        if g.4.len() < 15 {
                            g.4.push(serde_json::json!({
                                "path": pstr,
                                "size_mb": fmt_mb(alloc_sz),
                                "mtime": mtime,
                            }));
                        }
                    };
                }

                // Duplicate candidates keyed by logical size (`logical_sz`, not compressed `alloc_sz`)
                if logical_sz >= 256 * 1024
                    && !skip_dup_dir
                    && (ctx.dup_candidates.len() < MAX_DUP_SIZE_BUCKETS
                        || ctx.dup_candidates.contains_key(&logical_sz))
                {
                    let bucket = ctx
                        .dup_candidates
                        .entry(logical_sz)
                        .or_insert_with(|| Mutex::new(Vec::new()));
                    let mut guard = bucket.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.len() < MAX_DUP_CANDIDATES_PER_BUCKET {
                        let pstr = make_pstr();
                        guard.push(DupCandidateEntry {
                            path: pstr,
                            mtime,
                            ctime,
                            vol_serial: resolved_vol_serial,
                            file_id_128: resolved_file_id_128,
                            mtime_ns: entry.mtime_ns,
                        });
                    }
                }

                // Age buckets
                let age_days = if ctx.now_unix > mtime {
                    ((ctx.now_unix - mtime) as f64) / DAY_SECS
                } else {
                    0.0
                };
                let ab = if age_days < 30.0 {
                    "active_under_30d"
                } else if age_days < 90.0 {
                    "30d_to_90d"
                } else if age_days < 180.0 {
                    "90d_to_180d"
                } else if age_days < 365.0 {
                    "180d_to_1y"
                } else if age_days < 730.0 {
                    "1y_to_2y"
                } else if age_days < 1825.0 {
                    "2y_to_5y"
                } else {
                    "over_5y"
                };
                let ae = local.age_buckets.entry(ab).or_insert((0, 0));
                ae.0 += 1;
                ae.1 += alloc_sz;

                if age_days >= 180.0 && alloc_sz >= 25 * 1024 * 1024 {
                    local.forgotten_files.push((
                        alloc_sz,
                        age_days as u64,
                        make_pstr(),
                        ext_str.to_string(),
                        mtime,
                        is_pro,
                    ));
                }

                // Unnecessary clutter stats
                if matches!(ext_str, ".crdownload" | ".part" | ".opdownload") {
                    local.incomplete_stats.0 += 1;
                    local.incomplete_stats.1 += alloc_sz;
                } else if matches!(ext_str, ".dmp" | ".mdmp") {
                    local.dump_stats.0 += 1;
                    local.dump_stats.1 += alloc_sz;
                } else if ext_str == ".log" && alloc_sz >= 5 * 1024 * 1024 {
                    local.large_log_stats.0 += 1;
                    local.large_log_stats.1 += alloc_sz;
                } else if in_downloads
                    && matches!(ext_str, ".exe" | ".msi" | ".msix")
                    && age_days >= 30.0
                {
                    local.installer_stats.0 += 1;
                    local.installer_stats.1 += alloc_sz;
                } else if in_downloads
                    && matches!(ext_str, ".zip" | ".rar" | ".7z" | ".iso")
                    && age_days >= 90.0
                    && alloc_sz >= 50 * 1024 * 1024
                {
                    local.old_arch_stats.0 += 1;
                    local.old_arch_stats.1 += alloc_sz;
                } else if in_temp {
                    local.temp_stats.0 += 1;
                    local.temp_stats.1 += alloc_sz;
                }
            }
        }
    }

    if !child_dirs_for_tree.is_empty() {
        let entry_ref = ctx
            .folder_children
            .entry(dir_str.clone())
            .or_insert_with(|| Mutex::new(HashSet::new()));
        let mut guard = entry_ref.lock().unwrap_or_else(|e| e.into_inner());
        guard.extend(child_dirs_for_tree);
    }

    if local_pro_cache_bytes > 0 {
        if let Some(ref croot) = active_pro_cache {
            ctx.pro_caches
                .entry(croot.clone())
                .and_modify(|v| v.1 += local_pro_cache_bytes)
                .or_insert_with(|| ("Project Cache/Autosave".to_string(), local_pro_cache_bytes));
        }
    }

    if entry_count == 0 && depth >= 1 && !dir_is_sys && !in_recycle {
        ctx.empty_dirs_count.fetch_add(1, Ordering::Relaxed);
    }

    // Build ancestor slice up to depth <= 5 once per shallow dir, reused by all deep descendants.
    let mut owned_ancestors: Vec<String>;
    let next_ancestors: &[String] = if depth <= 5 {
        owned_ancestors = Vec::with_capacity(parent_ancestors_le5.len() + 1);
        owned_ancestors.extend_from_slice(parent_ancestors_le5);
        owned_ancestors.push(dir_str);
        &owned_ancestors
    } else {
        parent_ancestors_le5
    };

    // Roll up folder sizes to ancestors up to depth 5 without per-dir parent string reallocation
    if local_bytes > 0 || local_files > 0 {
        for anc in next_ancestors {
            let fe = local.folder_totals.entry(anc.clone()).or_insert((0, 0));
            fe.0 += local_bytes;
            fe.1 += local_files;
        }
    }

    local.flush_into(ctx);

    if ctx.is_cancelled() {
        return;
    }

    // Uncapped Rayon work-stealing across all depths when multiple subdirs exist so deep trees
    // (node_modules, WinSxS, AppData, cargo/uv caches) saturate all logical cores!
    if subdirs.len() > 1 {
        subdirs.into_par_iter().for_each(|(sd, nc)| {
            if !ctx.is_cancelled() {
                walk_dir_inner(sd, depth + 1, nc, ntfs_serial, next_ancestors, ctx);
            }
        });
    } else {
        for (sd, nc) in subdirs {
            if ctx.is_cancelled() {
                return;
            }
            walk_dir_inner(sd, depth + 1, nc, ntfs_serial, next_ancestors, ctx);
        }
    }
}

pub(super) fn ingest_volume_index(vol_idx: &VolumeIndex, ctx: &WalkCtx) {
    let root_norm = vol_idx.drive_root.trim_end_matches('\\');
    vol_idx
        .entries
        .par_values()
        .fold(LocalStats::default, |mut local, entry| {
            if ctx.is_cancelled() {
                return local;
            }
            if (entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                local.reparse_skipped += 1;
                return local;
            }
            if (entry.attributes & FILE_ATTRIBUTE_DEVICE) != 0 {
                return local;
            }
            if should_skip_cloud_placeholder(entry.attributes) {
                local.cloud_skipped += 1;
                return local;
            }
            let path = Path::new(&entry.path);
            let plower = entry.path.to_lowercase();
            let in_recycle = entry.in_recycle_bin || is_recycle_bin(&plower);

            // Compute depth relative to drive root
            let rel = entry
                .path
                .strip_prefix(root_norm)
                .unwrap_or(&entry.path)
                .trim_start_matches('\\');
            let depth = if rel.is_empty() {
                0
            } else {
                rel.split('\\').count()
            };

            if entry.is_dir {
                local.d_dirs += 1;
                if depth > 0 && depth <= 5 && !in_recycle {
                    if let Some(parent) = path.parent() {
                        let parent_str = parent.to_string_lossy().to_string();
                        ctx.folder_children
                            .entry(parent_str)
                            .or_insert_with(|| Mutex::new(HashSet::new()))
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(entry.path.clone());
                    }
                }
                return local;
            }

            // Hardlink deduplication: NTFS FRN uniquely identifies the underlying file record.
            if ctx
                .seen_hardlinks
                .insert((vol_idx.volume_serial, u128::from(entry.frn)), ())
                .is_some()
            {
                local.hardlinks_dedup += 1;
                return local;
            }

            let alloc_sz = entry.allocated_size;
            if in_recycle {
                local.recycle_bytes += alloc_sz;
                local.recycle_files += 1;
                local.d_bytes += alloc_sz;
                local.d_files += 1;
                return local;
            }

            local.d_bytes += alloc_sz;
            local.d_files += 1;

            // Roll up folder sizes to ancestors up to depth 5 (in thread-local map, zero DashMap contention!)
            if let Some(mut cur) = path.parent() {
                let mut d = depth.saturating_sub(1);
                loop {
                    if d <= 5 {
                        let key = cur.to_string_lossy().to_string();
                        let fe = local.folder_totals.entry(key).or_insert((0, 0));
                        fe.0 += alloc_sz;
                        fe.1 += 1;
                    }
                    match cur.parent() {
                        Some(p) if p != cur => {
                            cur = p;
                            d = d.saturating_sub(1);
                        }
                        _ => break,
                    }
                }
            }

            let ext = extract_ext_lower(&entry.name);
            let cat = file_category(&ext);

            let ce = local.cat_stats.entry(cat).or_insert((0, 0));
            ce.0 += 1;
            ce.1 += alloc_sz;

            if !ext.is_empty() {
                let ee = local.ext_stats.entry(ext.clone()).or_insert((0, 0));
                ee.0 += 1;
                ee.1 += alloc_sz;
            }

            if let Some(sb) = classify_special(&plower, &ext) {
                let se = local.special_stats.entry(sb).or_insert((0, 0));
                se.0 += 1;
                se.1 += alloc_sz;
            }

            let mtime = entry.mtime;
            let ctime = entry.ctime;
            let is_sys = is_system_path(&plower);

            if alloc_sz >= 50 * 1024 * 1024 {
                local.large_files.push(FileEntryRec {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                    size: alloc_sz,
                    mtime,
                    ctime,
                    ext: ext.clone(),
                    cat,
                });
                if local.large_files.len() >= MAX_BUFFERED_TOP_ITEMS {
                    local.large_files.sort_by_key(|a| std::cmp::Reverse(a.size));
                    local.large_files.truncate(400);
                }
            }

            if !is_sys {
                if pro_tool_name(&ext).is_some() {
                    let parent_dir = path
                        .parent()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let entry_m = ctx
                        .pro_assets
                        .entry(ext.clone())
                        .or_insert_with(|| Mutex::new((0, 0, 0, HashSet::new(), Vec::new())));
                    if let Ok(mut g) = entry_m.lock() {
                        g.0 += 1;
                        g.1 += alloc_sz;
                        if mtime > g.2 {
                            g.2 = mtime;
                        }
                        if g.3.len() < 100 {
                            g.3.insert(parent_dir);
                        }
                        if g.4.len() < 15 {
                            g.4.push(serde_json::json!({
                                "path": entry.path,
                                "size_mb": fmt_mb(alloc_sz),
                                "mtime": mtime,
                            }));
                        }
                    };
                }

                // Key duplicate candidates by logical size consistently with `walk_dir` (A35):
                // for compressed/sparse files, resolve logical size so identical content with
                // different compression states enters the same bucket.
                let dup_logical_sz = if (entry.attributes & (0x800 | 0x200)) != 0 {
                    std::fs::symlink_metadata(win32_long_path(path))
                        .map(|m| m.len())
                        .unwrap_or(alloc_sz)
                } else {
                    alloc_sz
                };
                if dup_logical_sz >= 256 * 1024
                    && !plower.contains("\\node_modules\\")
                    && !plower.contains("\\.git\\")
                    && !plower.contains("\\appdata\\local\\temp\\")
                    && (ctx.dup_candidates.len() < MAX_DUP_SIZE_BUCKETS
                        || ctx.dup_candidates.contains_key(&dup_logical_sz))
                {
                    let bucket = ctx
                        .dup_candidates
                        .entry(dup_logical_sz)
                        .or_insert_with(|| Mutex::new(Vec::new()));
                    let mut guard = bucket.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.len() < MAX_DUP_CANDIDATES_PER_BUCKET {
                        guard.push(DupCandidateEntry {
                            path: entry.path.clone(),
                            mtime,
                            ctime,
                            vol_serial: vol_idx.volume_serial,
                            file_id_128: u128::from(entry.frn),
                            mtime_ns: 0,
                        });
                    }
                }

                let age_days = if ctx.now_unix > mtime {
                    ((ctx.now_unix - mtime) as f64) / DAY_SECS
                } else {
                    0.0
                };
                let ab = if age_days < 30.0 {
                    "active_under_30d"
                } else if age_days < 90.0 {
                    "30d_to_90d"
                } else if age_days < 180.0 {
                    "90d_to_180d"
                } else if age_days < 365.0 {
                    "180d_to_1y"
                } else if age_days < 730.0 {
                    "1y_to_2y"
                } else if age_days < 1825.0 {
                    "2y_to_5y"
                } else {
                    "over_5y"
                };
                let ae = local.age_buckets.entry(ab).or_insert((0, 0));
                ae.0 += 1;
                ae.1 += alloc_sz;

                if age_days >= 180.0 && alloc_sz >= 25 * 1024 * 1024 {
                    let is_prot = pro_tool_name(&ext).is_some();
                    local.forgotten_files.push((
                        alloc_sz,
                        age_days as u64,
                        entry.path.clone(),
                        ext.clone(),
                        mtime,
                        is_prot,
                    ));
                    if local.forgotten_files.len() >= MAX_BUFFERED_TOP_ITEMS {
                        local
                            .forgotten_files
                            .sort_by_key(|a| std::cmp::Reverse(a.0));
                        local.forgotten_files.truncate(300);
                    }
                }

                if matches!(ext.as_str(), ".crdownload" | ".part" | ".opdownload") {
                    local.incomplete_stats.0 += 1;
                    local.incomplete_stats.1 += alloc_sz;
                } else if matches!(ext.as_str(), ".dmp" | ".mdmp") {
                    local.dump_stats.0 += 1;
                    local.dump_stats.1 += alloc_sz;
                } else if ext == ".log" && alloc_sz >= 5 * 1024 * 1024 {
                    local.large_log_stats.0 += 1;
                    local.large_log_stats.1 += alloc_sz;
                } else if plower.contains("\\downloads\\")
                    && matches!(ext.as_str(), ".exe" | ".msi" | ".msix")
                    && age_days >= 30.0
                {
                    local.installer_stats.0 += 1;
                    local.installer_stats.1 += alloc_sz;
                } else if plower.contains("\\downloads\\")
                    && matches!(ext.as_str(), ".zip" | ".rar" | ".7z" | ".iso")
                    && age_days >= 90.0
                    && alloc_sz >= 50 * 1024 * 1024
                {
                    local.old_arch_stats.0 += 1;
                    local.old_arch_stats.1 += alloc_sz;
                } else if plower.contains("\\appdata\\local\\temp\\") {
                    local.temp_stats.0 += 1;
                    local.temp_stats.1 += alloc_sz;
                }
            }
            local
        })
        .for_each(|local| local.flush_into(ctx));
}

/// Attempts an elevated or helper-backed local-NTFS MFT + USN incremental scan for `drive_root`.
/// Falls back cleanly with `Err(MftError)` when non-elevated without helper, non-NTFS, or journal is unavailable.
#[allow(clippy::type_complexity)]
pub fn try_scan_drive_mft_or_usn(
    drive_root: &str,
    data_dir: &Path,
    on_log: &impl Fn(String),
) -> Result<(VolumeIndex, &'static str, u64, u64, Vec<FolderSizeDelta>), MftError> {
    try_scan_drive_mft_or_usn_cancelable(drive_root, data_dir, None, on_log)
}

/// Cancellable, helper-aware MFT + USN scan (B01, B17).
#[allow(clippy::type_complexity)]
pub fn try_scan_drive_mft_or_usn_cancelable(
    drive_root: &str,
    data_dir: &Path,
    cancel: Option<&AtomicBool>,
    on_log: &impl Fn(String),
) -> Result<(VolumeIndex, &'static str, u64, u64, Vec<FolderSizeDelta>), MftError> {
    let check_cancelled = || -> Result<(), MftError> {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            Err(MftError::Io("Scan cancelled by user".to_string()))
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    if !mft::has_mft_access() {
        return Err(MftError::NotElevated);
    }
    let vol = mft::query_volume_info(drive_root)?;
    if !vol.is_ntfs {
        return Err(MftError::NotNtfs(vol.fs_name));
    }
    check_cancelled()?;
    let journal = mft::query_usn_journal(drive_root)?;

    let open_journal_meta = |deltas_empty: bool| -> Result<Option<mft::JournalMetadata>, MftError> {
        if deltas_empty {
            return Ok(None);
        }
        match mft::JournalMetadata::open(drive_root) {
            Ok(m) => Ok(Some(m)),
            Err(MftError::NotElevated) if mft::get_mft_helper_pipe().is_some() => Ok(None),
            Err(e) => Err(e),
        }
    };

    // Try incremental USN delta update against persisted LZ4 index
    let previous = VolumeIndex::load(data_dir, vol.volume_serial, journal.journal_id)
        .ok()
        .flatten()
        .filter(|idx| idx.version == crate::index::INDEX_VERSION);
    if let Some(mut idx) = previous {
        check_cancelled()?;
        match mft::read_usn_deltas(
            drive_root,
            journal.journal_id,
            idx.last_usn,
            DEFAULT_MAX_USN_DELTAS,
        ) {
            Ok((deltas, next_usn)) => {
                check_cancelled()?;
                let metadata = open_journal_meta(deltas.is_empty())?;
                match JournalPatch::prepare(
                    &idx,
                    &deltas,
                    next_usn,
                    |path, delta| {
                        if let Some(ref m) = metadata {
                            m.read(delta)
                        } else if delta.is_dir {
                            Some((0, 0, 0))
                        } else {
                            mft::resolve_file_metadata(Path::new(path), delta.attributes)
                        }
                    },
                    |_| false,
                ) {
                    Ok(patch) => {
                        let folder_deltas = patch.folder_deltas(&idx);
                        patch
                            .apply(&mut idx)
                            .map_err(|gap| MftError::Io(gap.reason().into()))?;
                        if let Err(e) = idx.save(data_dir) {
                            on_log(format!(
                                "[RUST] Warning: failed to persist updated USN index: {e}"
                            ));
                        }
                        on_log(format!(
                            "[RUST] {drive_root} USN incremental update: {} records read",
                            deltas.len()
                        ));
                        let cloud_skipped = deltas
                            .iter()
                            .filter(|d| {
                                !d.is_dir
                                    && !d.is_deleted
                                    && mft::is_cloud_placeholder(d.attributes)
                            })
                            .count() as u64;
                        let reparse_skipped = deltas
                            .iter()
                            .filter(|d| !d.is_deleted && mft::is_reparse_point(d.attributes))
                            .count() as u64;
                        return Ok((
                            idx,
                            "mft_usn_incremental",
                            cloud_skipped,
                            reparse_skipped,
                            folder_deltas,
                        ));
                    }
                    Err(gap) => {
                        on_log(format!(
                            "[RUST] {drive_root} USN {}. Rebuilding the MFT baseline",
                            gap.reason()
                        ));
                    }
                }
            }
            Err(MftError::JournalChanged | MftError::JournalMalformed) => {
                on_log(format!(
                    "[RUST] {} USN journal changed; falling back to full MFT scan",
                    drive_root
                ));
            }
            Err(MftError::DeltasTooLarge(n)) => {
                on_log(format!(
                    "[RUST] {} USN delta count ({}) too large; falling back to full MFT scan",
                    drive_root, n
                ));
            }
            Err(e) => return Err(e),
        }
    }

    check_cancelled()?;
    // Full MFT enumeration + persist LZ4 index
    let scan = mft::enumerate_mft_cancelable(drive_root, cancel)?;
    check_cancelled()?;
    let mut idx = VolumeIndex::from_mft_scan(&scan);
    let (deltas, next_usn) = mft::read_usn_deltas(
        drive_root,
        idx.journal_id,
        idx.last_usn,
        DEFAULT_MAX_USN_DELTAS,
    )?;
    check_cancelled()?;
    let metadata = open_journal_meta(deltas.is_empty())?;
    let patch = JournalPatch::prepare(
        &idx,
        &deltas,
        next_usn,
        |path, delta| {
            if let Some(ref m) = metadata {
                m.read(delta)
            } else if delta.is_dir {
                Some((0, 0, 0))
            } else {
                mft::resolve_file_metadata(Path::new(path), delta.attributes)
            }
        },
        |_| false,
    )
    .map_err(|gap| MftError::Io(gap.reason().into()))?;
    patch
        .apply(&mut idx)
        .map_err(|gap| MftError::Io(gap.reason().into()))?;
    if let Err(e) = idx.save(data_dir) {
        on_log(format!(
            "[RUST] Warning: failed to persist MFT index for {}: {}",
            drive_root, e
        ));
    }
    on_log(format!(
        "[RUST] {} full MFT scan: {} records indexed in {} ms",
        drive_root,
        idx.entries.len(),
        scan.elapsed_ms
    ));
    Ok((
        idx,
        "mft_full",
        scan.cloud_skipped,
        scan.reparse_skipped,
        Vec::new(),
    ))
}
