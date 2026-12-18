use super::classify::{
    classify_special, file_category, is_recycle_bin, is_system_path, pro_tool_name,
};
use super::duplicates::DupCandidatesMap;
use super::fs_meta::{
    allocated_file_size, fmt_mb, query_hardlink_identity, should_skip_cloud_placeholder,
    sys_time_to_unix, win32_long_path, CLOUD_FLAGS, DAY_SECS, FILE_ATTRIBUTE_REPARSE_POINT,
};
use crate::index::{FolderSizeDelta, VolumeIndex};
use crate::index_delta::JournalPatch;
use crate::mft::{self, MftError, DEFAULT_MAX_USN_DELTAS};
use dashmap::DashMap;
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

pub(super) type ForgottenFileEntry = (u64, u64, String, String, u64, bool);
pub(super) type ProAssetBucket = (u64, u64, u64, HashSet<String>, Vec<serde_json::Value>);
pub(super) type ProAssetsMap = DashMap<String, Mutex<ProAssetBucket>>;

const MAX_WALK_DEPTH: usize = 64;
const MAX_BUFFERED_TOP_ITEMS: usize = 2000;
const MAX_DUP_SIZE_BUCKETS: usize = 200_000;

fn has_uproject_sibling(dir: &Path) -> bool {
    let long_dir = win32_long_path(dir);
    let Ok(rd) = fs::read_dir(&long_dir) else {
        return false;
    };
    for entry in rd.flatten().take(256) {
        if entry
            .path()
            .extension()
            .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("uproject"))
        {
            return true;
        }
    }
    false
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
    pub(super) seen_hardlinks: &'a DashMap<(u32, u64), ()>,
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

// Parallel recursive walker per drive using rayon::scope
pub(super) fn walk_dir(
    dir: PathBuf,
    depth: usize,
    active_pro_cache: Option<String>,
    ctx: &WalkCtx,
) {
    if depth >= MAX_WALK_DEPTH || ctx.is_cancelled() {
        return;
    }
    let read_dir_path = win32_long_path(&dir);
    let entries = match fs::read_dir(&read_dir_path) {
        Ok(rd) => rd,
        Err(_) => {
            ctx.d_inacc.fetch_add(1, Ordering::Relaxed);
            ctx.inaccessible_count.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut v) = ctx.inaccessible_sample.lock() {
                if v.len() < 120 {
                    v.push(dir.to_string_lossy().to_string());
                }
            }
            return;
        }
    };

    let dir_str = dir.to_string_lossy().to_string();
    let dir_lower = dir_str.to_lowercase();
    let in_recycle = is_recycle_bin(&dir_lower);
    let mut is_unreal_root: Option<bool> = None;

    let mut subdirs: Vec<(PathBuf, Option<String>)> = Vec::new();
    let mut local_bytes: u64 = 0;
    let mut local_files: u64 = 0;
    let mut entry_count: usize = 0;

    for entry_res in entries {
        if ctx.is_cancelled() {
            return;
        }
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };
        entry_count += 1;
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let attrs = meta.file_attributes();
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            ctx.reparse_skipped.fetch_add(1, Ordering::Relaxed);
            continue;
        }

        // Join onto `dir` rather than `entry.path()` so extended `\\?\` prefixes used for
        // long-path `read_dir` never leak into rollup keys or reported paths.
        let path = dir.join(entry.file_name());
        if meta.is_dir() {
            ctx.d_dirs.fetch_add(1, Ordering::Relaxed);
            ctx.total_dirs.fetch_add(1, Ordering::Relaxed);
            let fname_l = entry.file_name().to_string_lossy().to_lowercase();
            let next_cache = if active_pro_cache.is_some() {
                active_pro_cache.clone()
            } else if !is_system_path(&dir_lower) && !in_recycle {
                let is_unreal_cache =
                    matches!(fname_l.as_str(), "intermediate" | "deriveddatacache")
                        && *is_unreal_root.get_or_insert_with(|| has_uproject_sibling(&dir));
                let is_adobe_media_cache =
                    matches!(fname_l.as_str(), "mediacache" | "media cache files")
                        && (dir_lower.contains("\\adobe\\")
                            || dir_lower.contains("\\premiere")
                            || dir_lower.contains("\\after effects"));
                if is_unreal_cache || is_adobe_media_cache {
                    Some(path.to_string_lossy().to_string())
                } else {
                    None
                }
            } else {
                None
            };

            if depth < 5 && !in_recycle {
                ctx.folder_children
                    .entry(dir_str.clone())
                    .or_insert_with(|| Mutex::new(HashSet::new()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(path.to_string_lossy().to_string());
            }
            subdirs.push((path, next_cache));
        } else if meta.is_file() {
            if (attrs & CLOUD_FLAGS) != 0 {
                ctx.cloud_skipped.fetch_add(1, Ordering::Relaxed);
                continue;
            }

            // Hardlink deduplication via GetFileInformationByHandle:
            // Collapse paths sharing (volume_serial, file_index) into one entry so we
            // never double-count storage bytes or report hardlinks as duplicates.
            if let Some((vol_serial, file_index, n_links)) = query_hardlink_identity(&path) {
                if n_links > 1
                    && ctx
                        .seen_hardlinks
                        .insert((vol_serial, file_index), ())
                        .is_some()
                {
                    ctx.hardlinks_deduplicated.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            }

            let logical_sz = meta.len();
            let alloc_sz =
                if (attrs & 0x800) != 0 || (attrs & 0x200) != 0 || logical_sz >= 5 * 1024 * 1024 {
                    allocated_file_size(&path, logical_sz)
                } else {
                    logical_sz
                };

            // Track Recycle Bin separately so deleted files NEVER pollute active files/duplicates!
            if in_recycle {
                ctx.recycle_bin_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                ctx.recycle_bin_files.fetch_add(1, Ordering::Relaxed);
                ctx.d_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                ctx.d_files.fetch_add(1, Ordering::Relaxed);
                ctx.total_files.fetch_add(1, Ordering::Relaxed);
                ctx.total_alloc_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
                continue;
            }

            ctx.d_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
            ctx.d_files.fetch_add(1, Ordering::Relaxed);
            ctx.total_files.fetch_add(1, Ordering::Relaxed);
            ctx.total_alloc_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
            local_bytes += alloc_sz;
            local_files += 1;

            if let Some(ref croot) = active_pro_cache {
                ctx.pro_caches
                    .entry(croot.clone())
                    .and_modify(|v| v.1 += alloc_sz)
                    .or_insert_with(|| ("Project Cache/Autosave".to_string(), alloc_sz));
            }

            let pstr = path.to_string_lossy().to_string();
            let plower = pstr.to_lowercase();
            let fname = entry.file_name().to_string_lossy().to_string();
            let ext = path
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                .unwrap_or_default();
            let cat = file_category(&ext);

            ctx.cat_stats
                .entry(cat)
                .and_modify(|v| {
                    v.0 += 1;
                    v.1 += alloc_sz;
                })
                .or_insert((1, alloc_sz));

            if !ext.is_empty() {
                ctx.ext_stats
                    .entry(ext.clone())
                    .and_modify(|v| {
                        v.0 += 1;
                        v.1 += alloc_sz;
                    })
                    .or_insert((1, alloc_sz));
            }

            if let Some(sb) = classify_special(&plower, &ext) {
                ctx.special_stats
                    .entry(sb)
                    .and_modify(|v| {
                        v.0 += 1;
                        v.1 += alloc_sz;
                    })
                    .or_insert((1, alloc_sz));
            }

            let mtime = sys_time_to_unix(meta.modified());
            let ctime = sys_time_to_unix(meta.created());
            let is_sys = is_system_path(&plower);

            // Top large files (active non-recycle files >= 50 MB), bounded to prevent OOM
            if alloc_sz >= 50 * 1024 * 1024 {
                if let Ok(mut lf) = ctx.large_files.lock() {
                    lf.push(FileEntryRec {
                        path: pstr.clone(),
                        name: fname.clone(),
                        size: alloc_sz,
                        mtime,
                        ctime,
                        ext: ext.clone(),
                        cat,
                    });
                    if lf.len() >= MAX_BUFFERED_TOP_ITEMS {
                        lf.sort_by_key(|a| std::cmp::Reverse(a.size));
                        lf.truncate(400);
                    }
                }
            }

            if !is_sys {
                // Protected Engineering/Creative Source Assets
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
                                "path": pstr,
                                "size_mb": fmt_mb(alloc_sz),
                                "mtime": mtime,
                            }));
                        }
                    };
                }

                // Duplicate candidates keyed by logical size (`logical_sz`, not compressed `alloc_sz`)
                if logical_sz >= 256 * 1024
                    && !plower.contains("\\node_modules\\")
                    && !plower.contains("\\.git\\")
                    && !plower.contains("\\appdata\\local\\temp\\")
                    && (ctx.dup_candidates.len() < MAX_DUP_SIZE_BUCKETS
                        || ctx.dup_candidates.contains_key(&logical_sz))
                {
                    ctx.dup_candidates
                        .entry(logical_sz)
                        .or_insert_with(|| Mutex::new(Vec::new()))
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((pstr.clone(), mtime, ctime));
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
                ctx.age_buckets
                    .entry(ab)
                    .and_modify(|v| {
                        v.0 += 1;
                        v.1 += alloc_sz;
                    })
                    .or_insert((1, alloc_sz));

                if age_days >= 180.0 && alloc_sz >= 25 * 1024 * 1024 {
                    let is_prot = pro_tool_name(&ext).is_some();
                    if let Ok(mut fg) = ctx.forgotten_files.lock() {
                        fg.push((
                            alloc_sz,
                            age_days as u64,
                            pstr.clone(),
                            ext.clone(),
                            mtime,
                            is_prot,
                        ));
                        if fg.len() >= MAX_BUFFERED_TOP_ITEMS {
                            fg.sort_by_key(|a| std::cmp::Reverse(a.0));
                            fg.truncate(300);
                        }
                    }
                }

                // Unnecessary clutter stats
                if matches!(ext.as_str(), ".crdownload" | ".part" | ".opdownload") {
                    ctx.incomplete_stats.0.fetch_add(1, Ordering::Relaxed);
                    ctx.incomplete_stats
                        .1
                        .fetch_add(alloc_sz, Ordering::Relaxed);
                } else if matches!(ext.as_str(), ".dmp" | ".mdmp") {
                    ctx.dump_stats.0.fetch_add(1, Ordering::Relaxed);
                    ctx.dump_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                } else if ext == ".log" && alloc_sz >= 5 * 1024 * 1024 {
                    ctx.large_log_stats.0.fetch_add(1, Ordering::Relaxed);
                    ctx.large_log_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                } else if plower.contains("\\downloads\\")
                    && matches!(ext.as_str(), ".exe" | ".msi" | ".msix")
                    && age_days >= 30.0
                {
                    ctx.installer_stats.0.fetch_add(1, Ordering::Relaxed);
                    ctx.installer_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                } else if plower.contains("\\downloads\\")
                    && matches!(ext.as_str(), ".zip" | ".rar" | ".7z" | ".iso")
                    && age_days >= 90.0
                    && alloc_sz >= 50 * 1024 * 1024
                {
                    ctx.old_arch_stats.0.fetch_add(1, Ordering::Relaxed);
                    ctx.old_arch_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                } else if plower.contains("\\appdata\\local\\temp\\") {
                    ctx.temp_stats.0.fetch_add(1, Ordering::Relaxed);
                    ctx.temp_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
                }
            }
        }
    }

    if entry_count == 0 && depth >= 1 && !is_system_path(&dir_lower) && !in_recycle {
        ctx.empty_dirs_count.fetch_add(1, Ordering::Relaxed);
    }

    // Roll up folder sizes to ancestors up to depth 5
    if local_bytes > 0 || local_files > 0 {
        let mut cur = dir.as_path();
        let mut d = depth;
        loop {
            if d <= 5 {
                let key = cur.to_string_lossy().to_string();
                ctx.folder_bytes
                    .entry(key.clone())
                    .and_modify(|v| *v += local_bytes)
                    .or_insert(local_bytes);
                ctx.folder_files
                    .entry(key)
                    .and_modify(|v| *v += local_files)
                    .or_insert(local_files);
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

    if ctx.is_cancelled() {
        return;
    }

    // Recurse in parallel at shallow depths for peak NVMe throughput
    if depth < 3 {
        subdirs.into_par_iter().for_each(|(sd, nc)| {
            if !ctx.is_cancelled() {
                walk_dir(sd, depth + 1, nc, ctx);
            }
        });
    } else {
        for (sd, nc) in subdirs {
            if ctx.is_cancelled() {
                return;
            }
            walk_dir(sd, depth + 1, nc, ctx);
        }
    }
}

pub(super) fn ingest_volume_index(vol_idx: &VolumeIndex, ctx: &WalkCtx) {
    let root_norm = vol_idx.drive_root.trim_end_matches('\\');
    vol_idx.entries.par_values().for_each(|entry| {
        if ctx.is_cancelled() {
            return;
        }
        if (entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            ctx.reparse_skipped.fetch_add(1, Ordering::Relaxed);
            return;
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
            ctx.d_dirs.fetch_add(1, Ordering::Relaxed);
            ctx.total_dirs.fetch_add(1, Ordering::Relaxed);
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
            return;
        }

        if should_skip_cloud_placeholder(entry.attributes) {
            ctx.cloud_skipped.fetch_add(1, Ordering::Relaxed);
            return;
        }

        // Hardlink deduplication: NTFS FRN uniquely identifies the underlying file record.
        if ctx
            .seen_hardlinks
            .insert((vol_idx.volume_serial, entry.frn), ())
            .is_some()
        {
            ctx.hardlinks_deduplicated.fetch_add(1, Ordering::Relaxed);
            return;
        }

        let alloc_sz = entry.allocated_size;
        if in_recycle {
            ctx.recycle_bin_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
            ctx.recycle_bin_files.fetch_add(1, Ordering::Relaxed);
            ctx.d_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
            ctx.d_files.fetch_add(1, Ordering::Relaxed);
            ctx.total_files.fetch_add(1, Ordering::Relaxed);
            ctx.total_alloc_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
            return;
        }

        ctx.d_bytes.fetch_add(alloc_sz, Ordering::Relaxed);
        ctx.d_files.fetch_add(1, Ordering::Relaxed);
        ctx.total_files.fetch_add(1, Ordering::Relaxed);
        ctx.total_alloc_bytes.fetch_add(alloc_sz, Ordering::Relaxed);

        // Roll up folder sizes to ancestors up to depth 5
        if let Some(mut cur) = path.parent() {
            let mut d = depth.saturating_sub(1);
            loop {
                if d <= 5 {
                    let key = cur.to_string_lossy().to_string();
                    ctx.folder_bytes
                        .entry(key.clone())
                        .and_modify(|v| *v += alloc_sz)
                        .or_insert(alloc_sz);
                    ctx.folder_files
                        .entry(key)
                        .and_modify(|v| *v += 1)
                        .or_insert(1);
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

        let ext = path
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        let cat = file_category(&ext);

        ctx.cat_stats
            .entry(cat)
            .and_modify(|v| {
                v.0 += 1;
                v.1 += alloc_sz;
            })
            .or_insert((1, alloc_sz));

        if !ext.is_empty() {
            ctx.ext_stats
                .entry(ext.clone())
                .and_modify(|v| {
                    v.0 += 1;
                    v.1 += alloc_sz;
                })
                .or_insert((1, alloc_sz));
        }

        if let Some(sb) = classify_special(&plower, &ext) {
            ctx.special_stats
                .entry(sb)
                .and_modify(|v| {
                    v.0 += 1;
                    v.1 += alloc_sz;
                })
                .or_insert((1, alloc_sz));
        }

        let mtime = entry.mtime;
        let ctime = entry.ctime;
        let is_sys = is_system_path(&plower);

        if alloc_sz >= 50 * 1024 * 1024 {
            if let Ok(mut lf) = ctx.large_files.lock() {
                lf.push(FileEntryRec {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                    size: alloc_sz,
                    mtime,
                    ctime,
                    ext: ext.clone(),
                    cat,
                });
                if lf.len() >= MAX_BUFFERED_TOP_ITEMS {
                    lf.sort_by_key(|a| std::cmp::Reverse(a.size));
                    lf.truncate(400);
                }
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

            if alloc_sz >= 256 * 1024
                && !plower.contains("\\node_modules\\")
                && !plower.contains("\\.git\\")
                && !plower.contains("\\appdata\\local\\temp\\")
                && (ctx.dup_candidates.len() < MAX_DUP_SIZE_BUCKETS
                    || ctx.dup_candidates.contains_key(&alloc_sz))
            {
                ctx.dup_candidates
                    .entry(alloc_sz)
                    .or_insert_with(|| Mutex::new(Vec::new()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((entry.path.clone(), mtime, ctime));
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
            ctx.age_buckets
                .entry(ab)
                .and_modify(|v| {
                    v.0 += 1;
                    v.1 += alloc_sz;
                })
                .or_insert((1, alloc_sz));

            if age_days >= 180.0 && alloc_sz >= 25 * 1024 * 1024 {
                let is_prot = pro_tool_name(&ext).is_some();
                if let Ok(mut fg) = ctx.forgotten_files.lock() {
                    fg.push((
                        alloc_sz,
                        age_days as u64,
                        entry.path.clone(),
                        ext.clone(),
                        mtime,
                        is_prot,
                    ));
                    if fg.len() >= MAX_BUFFERED_TOP_ITEMS {
                        fg.sort_by_key(|a| std::cmp::Reverse(a.0));
                        fg.truncate(300);
                    }
                }
            }

            if matches!(ext.as_str(), ".crdownload" | ".part" | ".opdownload") {
                ctx.incomplete_stats.0.fetch_add(1, Ordering::Relaxed);
                ctx.incomplete_stats
                    .1
                    .fetch_add(alloc_sz, Ordering::Relaxed);
            } else if matches!(ext.as_str(), ".dmp" | ".mdmp") {
                ctx.dump_stats.0.fetch_add(1, Ordering::Relaxed);
                ctx.dump_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
            } else if ext == ".log" && alloc_sz >= 5 * 1024 * 1024 {
                ctx.large_log_stats.0.fetch_add(1, Ordering::Relaxed);
                ctx.large_log_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
            } else if plower.contains("\\downloads\\")
                && matches!(ext.as_str(), ".exe" | ".msi" | ".msix")
                && age_days >= 30.0
            {
                ctx.installer_stats.0.fetch_add(1, Ordering::Relaxed);
                ctx.installer_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
            } else if plower.contains("\\downloads\\")
                && matches!(ext.as_str(), ".zip" | ".rar" | ".7z" | ".iso")
                && age_days >= 90.0
                && alloc_sz >= 50 * 1024 * 1024
            {
                ctx.old_arch_stats.0.fetch_add(1, Ordering::Relaxed);
                ctx.old_arch_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
            } else if plower.contains("\\appdata\\local\\temp\\") {
                ctx.temp_stats.0.fetch_add(1, Ordering::Relaxed);
                ctx.temp_stats.1.fetch_add(alloc_sz, Ordering::Relaxed);
            }
        }
    });
}

/// Attempts an elevated local-NTFS MFT + USN incremental scan for `drive_root`.
/// Falls back cleanly with `Err(MftError)` when non-elevated, non-NTFS, or journal is unavailable.
#[allow(clippy::type_complexity)]
pub fn try_scan_drive_mft_or_usn(
    drive_root: &str,
    data_dir: &Path,
    on_log: &impl Fn(String),
) -> Result<(VolumeIndex, &'static str, u64, u64, Vec<FolderSizeDelta>), MftError> {
    if !mft::is_elevated() {
        return Err(MftError::NotElevated);
    }
    let vol = mft::query_volume_info(drive_root)?;
    if !vol.is_ntfs {
        return Err(MftError::NotNtfs(vol.fs_name));
    }
    let journal = mft::query_usn_journal(drive_root)?;

    // Try incremental USN delta update against persisted LZ4 index
    let previous = VolumeIndex::load(data_dir, vol.volume_serial, journal.journal_id)
        .ok()
        .flatten()
        .filter(|idx| idx.version == crate::index::INDEX_VERSION);
    if let Some(mut idx) = previous {
        match mft::read_usn_deltas(
            drive_root,
            journal.journal_id,
            idx.last_usn,
            DEFAULT_MAX_USN_DELTAS,
        ) {
            Ok((deltas, next_usn)) => {
                let metadata = mft::JournalMetadata::open(drive_root)?;
                match JournalPatch::prepare(
                    &idx,
                    &deltas,
                    next_usn,
                    |_, delta| metadata.read(delta),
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

    // Full MFT enumeration + persist LZ4 index
    let scan = mft::enumerate_mft(drive_root)?;
    let mut idx = VolumeIndex::from_mft_scan(&scan);
    let (deltas, next_usn) = mft::read_usn_deltas(
        drive_root,
        idx.journal_id,
        idx.last_usn,
        DEFAULT_MAX_USN_DELTAS,
    )?;
    let metadata = mft::JournalMetadata::open(drive_root)?;
    let patch = JournalPatch::prepare(
        &idx,
        &deltas,
        next_usn,
        |_, delta| metadata.read(delta),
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
