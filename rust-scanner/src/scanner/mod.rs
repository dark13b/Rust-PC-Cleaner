pub mod archive_peek;
mod bench;
mod classify;
pub mod cloud_audit;
mod duplicates;
mod folder_dups;
pub mod forensics;
pub mod fs_meta;
pub mod hash_cache;
pub mod readonly_volume;
pub mod reparse_topology;
mod walk;

#[cfg(test)]
mod tests;

pub use bench::{benchmark_drive, BenchmarkBackendStats, BenchmarkReport};
pub use duplicates::scan_dir_hardlinks_and_duplicates;
pub use folder_dups::{
    diff_directories, find_duplicate_and_similar_folders, find_duplicate_folders_from_stats,
    find_duplicate_folders_from_stats_with_options, verify_backup_trees, BackupHashMismatch,
    BackupSizeMismatch, BackupVerifyReport, DiffModifiedEntry, DirectoryDiffReport,
    DuplicateFolderGroup, FolderDuplicateReport, SimilarFolderPair,
};
pub use fs_meta::{
    fmt_gb, fmt_mb, format_inaccessible_notice, get_fixed_drives, inspect_file_for_scan,
    query_hardlink_identity, should_skip_cloud_placeholder, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT,
};
pub use walk::{try_scan_drive_mft_or_usn, try_scan_drive_mft_or_usn_cancelable};

use classify::pro_tool_name;
#[cfg(test)]
use duplicates::verify_exact_duplicates;
use duplicates::{verify_exact_duplicates_with_shared_caches, DupCandidatesMap};
use fs_meta::{iso_from_unix, path_exists_fast};
use walk::{
    format_walk_perf_counters, ingest_volume_index, reset_walk_perf_counters,
    walk_dir_with_ntfs_serial, FileEntryRec, ForgottenFileEntry, ProAssetsMap, WalkCtx,
};

#[cfg(test)]
use walk::walk_dir;

pub(crate) fn perf_trace_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ATLAS_PERF_TRACE").is_some())
}

use crate::paths::atomic_write_json;
use chrono::Utc;
use dashmap::DashMap;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
#[derive(Serialize)]
struct TreeNode {
    name: String,
    path: String,
    bytes: u64,
    gb: f64,
    files: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<TreeNode>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ScanSummary {
    pub generated_at: String,
    pub data_dir: String,
    pub drives_scanned: usize,
    pub total_files: u64,
    pub total_dirs: u64,
    pub total_size_bytes: u64,
    pub total_size_gb: f64,
    pub total_capacity_gb: f64,
    pub total_used_gb: f64,
    pub total_free_gb: f64,
    pub duplicate_groups_count: usize,
    pub duplicate_redundant_files: u64,
    pub duplicate_reclaimable_bytes: u64,
    pub duplicate_reclaimable_gb: f64,
    pub protected_pro_assets_count: u64,
    pub protected_pro_assets_gb: f64,
    pub recycle_bin_excluded_files: u64,
    #[serde(default)]
    pub inaccessible_folders: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inaccessible_notice: Option<String>,
    pub elapsed_seconds: f64,
}

impl ScanSummary {
    pub fn to_json_string(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize scan summary: {}", e))
    }

    pub fn format_summary_table(&self) -> String {
        let sep = "+----------------------------------+----------------------------------+";
        let rows = [
            ("Drives Scanned", format!("{}", self.drives_scanned)),
            (
                "Total Files / Dirs",
                format!("{} files ({} dirs)", self.total_files, self.total_dirs),
            ),
            (
                "Total Size Scanned",
                format!("{:.3} GB", self.total_size_gb),
            ),
            (
                "Drive Capacity (Used / Free)",
                format!(
                    "{:.2} GB / {:.2} GB (of {:.2} GB)",
                    self.total_used_gb, self.total_free_gb, self.total_capacity_gb
                ),
            ),
            (
                "Verified Duplicates",
                format!(
                    "{} files in {} groups",
                    self.duplicate_redundant_files, self.duplicate_groups_count
                ),
            ),
            (
                "Duplicate Reclaimable",
                format!("{:.3} GB", self.duplicate_reclaimable_gb),
            ),
            (
                "Protected Pro Assets",
                format!(
                    "{} files ({:.3} GB)",
                    self.protected_pro_assets_count, self.protected_pro_assets_gb
                ),
            ),
            (
                "Recycle Bin Excluded",
                format!("{} files", self.recycle_bin_excluded_files),
            ),
            (
                "Inaccessible Folders",
                self.inaccessible_notice
                    .clone()
                    .unwrap_or_else(|| format!("{}", self.inaccessible_folders)),
            ),
            ("Elapsed Time", format!("{:.1} s", self.elapsed_seconds)),
            ("Data Directory", self.data_dir.clone()),
        ];

        let mut out = String::new();
        out.push_str(sep);
        out.push('\n');
        out.push_str("| ATLAS Storage Scan Summary       | Value                            |\n");
        out.push_str(sep);
        out.push('\n');
        for (k, v) in rows {
            out.push_str(&format!("| {:<32} | {:<32} |\n", k, v));
        }
        out.push_str(sep);
        out
    }
}

pub fn run_storage_scan(data_dir: &Path, on_log: impl Fn(String)) -> Result<(), String> {
    run_storage_scan_with_cancel(data_dir, None, on_log)
}

pub fn run_storage_scan_with_cancel(
    data_dir: &Path,
    cancel: Option<Arc<AtomicBool>>,
    on_log: impl Fn(String),
) -> Result<(), String> {
    run_storage_scan_with_summary_and_cancel(data_dir, cancel, on_log).map(|_| ())
}

pub fn run_storage_scan_with_summary(
    data_dir: &Path,
    on_log: impl Fn(String),
) -> Result<ScanSummary, String> {
    run_storage_scan_with_summary_and_cancel(data_dir, None, on_log)
}

pub fn run_storage_scan_with_summary_and_cancel(
    data_dir: &Path,
    cancel: Option<Arc<AtomicBool>>,
    on_log: impl Fn(String),
) -> Result<ScanSummary, String> {
    let check_cancelled = || -> Result<(), String> {
        if cancel.as_deref().is_some_and(|c| c.load(Ordering::Acquire)) {
            Err("Scan cancelled by user".to_string())
        } else {
            Ok(())
        }
    };
    check_cancelled()?;

    let t0 = Instant::now();
    reset_walk_perf_counters();
    fs::create_dir_all(data_dir).map_err(|e| format!("Failed to create data dir: {}", e))?;

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let drives = get_fixed_drives();
    on_log(format!(
        "[RUST] ATLAS Scanner starting across {} fixed drives using {} CPU threads...",
        drives.len(),
        rayon::current_num_threads()
    ));

    let total_files = AtomicU64::new(0);
    let total_dirs = AtomicU64::new(0);
    let total_alloc_bytes = AtomicU64::new(0);
    let cloud_skipped = AtomicU64::new(0);
    let reparse_skipped = AtomicU64::new(0);
    let hardlinks_deduplicated = AtomicU64::new(0);
    let seen_hardlinks: DashMap<(u32, u128), ()> =
        DashMap::with_capacity_and_shard_amount(1_500_000, 256);
    let recycle_bin_bytes = AtomicU64::new(0);
    let recycle_bin_files = AtomicU64::new(0);
    let inaccessible_count = AtomicUsize::new(0);

    let inaccessible_sample: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let cat_stats: DashMap<&'static str, (u64, u64)> = DashMap::with_capacity(32);
    let ext_stats: DashMap<String, (u64, u64)> = DashMap::with_capacity_and_shard_amount(4096, 64);
    let special_stats: DashMap<&'static str, (u64, u64)> = DashMap::with_capacity(32);
    let folder_bytes: DashMap<String, u64> = DashMap::with_capacity_and_shard_amount(65_536, 128);
    let folder_files: DashMap<String, u64> = DashMap::with_capacity_and_shard_amount(65_536, 128);
    let folder_children: DashMap<String, Mutex<HashSet<String>>> =
        DashMap::with_capacity_and_shard_amount(16_384, 64);

    // Active (non-deleted, non-system) collections
    let large_files: Mutex<Vec<FileEntryRec>> = Mutex::new(Vec::new());
    let dup_candidates: DupCandidatesMap = DashMap::with_capacity_and_shard_amount(96_000, 128);
    let age_buckets: DashMap<&'static str, (u64, u64)> = DashMap::new();
    let forgotten_files: Mutex<Vec<ForgottenFileEntry>> = Mutex::new(Vec::new());
    let pro_assets: ProAssetsMap = DashMap::new();
    let pro_caches: DashMap<String, (String, u64)> = DashMap::new();

    // Unnecessary buckets (excluding $Recycle.Bin)
    let temp_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let dump_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let installer_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let incomplete_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let large_log_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let old_arch_stats = (AtomicU64::new(0), AtomicU64::new(0));
    let empty_dirs_count = AtomicU64::new(0);

    let scan_one_drive = |root: &String,
                          d_total: &u64,
                          d_used: &u64,
                          d_free: &u64,
                          emit_log: &dyn Fn(String)|
     -> Result<serde_json::Value, String> {
        if cancel.as_deref().is_some_and(|c| c.load(Ordering::Acquire)) {
            return Err("Scan cancelled by user".to_string());
        }
        let d_files = AtomicU64::new(0);
        let d_dirs = AtomicU64::new(0);
        let d_bytes = AtomicU64::new(0);
        let d_inacc = AtomicUsize::new(0);

        let ctx = WalkCtx {
            now_unix,
            d_files: &d_files,
            d_dirs: &d_dirs,
            d_bytes: &d_bytes,
            d_inacc: &d_inacc,
            total_files: &total_files,
            total_dirs: &total_dirs,
            total_alloc_bytes: &total_alloc_bytes,
            cloud_skipped: &cloud_skipped,
            reparse_skipped: &reparse_skipped,
            hardlinks_deduplicated: &hardlinks_deduplicated,
            seen_hardlinks: &seen_hardlinks,
            recycle_bin_bytes: &recycle_bin_bytes,
            recycle_bin_files: &recycle_bin_files,
            inaccessible_count: &inaccessible_count,
            inaccessible_sample: &inaccessible_sample,
            cat_stats: &cat_stats,
            ext_stats: &ext_stats,
            special_stats: &special_stats,
            folder_bytes: &folder_bytes,
            folder_files: &folder_files,
            folder_children: &folder_children,
            large_files: &large_files,
            dup_candidates: &dup_candidates,
            age_buckets: &age_buckets,
            forgotten_files: &forgotten_files,
            pro_assets: &pro_assets,
            pro_caches: &pro_caches,
            temp_stats: &temp_stats,
            dump_stats: &dump_stats,
            installer_stats: &installer_stats,
            incomplete_stats: &incomplete_stats,
            large_log_stats: &large_log_stats,
            old_arch_stats: &old_arch_stats,
            empty_dirs_count: &empty_dirs_count,
            cancel: cancel.as_deref(),
        };

        let vol_info_opt = crate::mft::query_volume_info_local(root).ok();
        let ntfs_serial = vol_info_opt
            .as_ref()
            .filter(|v| v.is_ntfs)
            .map(|v| v.volume_serial);
        let fstype = vol_info_opt
            .map(|v| v.fs_name)
            .unwrap_or_else(|| "Unknown".to_string());

        let log_bridge = |msg: String| emit_log(msg);
        let used_backend: &'static str = match try_scan_drive_mft_or_usn_cancelable(
            root,
            data_dir,
            cancel.as_deref(),
            &log_bridge,
        ) {
            Ok((vol_idx, backend_label, mft_cloud, mft_reparse, _deltas)) => {
                cloud_skipped.fetch_add(mft_cloud, Ordering::Relaxed);
                reparse_skipped.fetch_add(mft_reparse, Ordering::Relaxed);
                ingest_volume_index(&vol_idx, &ctx);
                backend_label
            }
            Err(reason) => {
                if cancel.as_deref().is_some_and(|c| c.load(Ordering::Acquire)) {
                    return Err("Scan cancelled by user".to_string());
                }
                emit_log(format!(
                    "[RUST] {} using rayon walker fallback ({})",
                    root, reason
                ));
                walk_dir_with_ntfs_serial(PathBuf::from(root), ntfs_serial, &ctx);
                "rayon_walk"
            }
        };
        if cancel.as_deref().is_some_and(|c| c.load(Ordering::Acquire)) {
            return Err("Scan cancelled by user".to_string());
        }

        let df = d_files.load(Ordering::Relaxed);
        let db = d_bytes.load(Ordering::Relaxed);
        let di = d_inacc.load(Ordering::Relaxed);
        let used_pct = if *d_total > 0 {
            ((*d_used as f64) / (*d_total as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        emit_log(format!(
            "[RUST] Scanned {} [{} / {}]: {} files, {:.2} GB allocated ({} inaccessible dirs)",
            root,
            fstype,
            used_backend,
            df,
            fmt_gb(db),
            di
        ));

        Ok(serde_json::json!({
            "drive": root.trim_end_matches('\\'),
            "mountpoint": root,
            "fstype": fstype,
            "backend": used_backend,
            "total_bytes": d_total,
            "used_bytes": d_used,
            "free_bytes": d_free,
            "used_percent": used_pct,
            "total_gb": fmt_gb(*d_total),
            "used_gb": fmt_gb(*d_used),
            "free_gb": fmt_gb(*d_free),
            "scanned_bytes": db,
            "scanned_gb": fmt_gb(db),
            "files_count": df,
            "dirs_count": d_dirs.load(Ordering::Relaxed),
            "inaccessible_dirs_count": di,
            "inaccessible_folders": di,
            "inaccessible_notice": format_inaccessible_notice(di),
        }))
    };

    let drive_summaries: Vec<serde_json::Value> = if drives.len() <= 1 {
        let mut summaries = Vec::with_capacity(drives.len());
        for (root, d_total, d_used, d_free) in &drives {
            summaries.push(scan_one_drive(root, d_total, d_used, d_free, &on_log)?);
        }
        summaries
    } else {
        // Scan multiple fixed drives concurrently while streaming progress logs live (B16)
        // and preserving deterministic drive order.
        let (log_tx, log_rx) = std::sync::mpsc::channel::<String>();
        let drives_ref = &drives;
        let scan_one_ref = &scan_one_drive;
        let results: Vec<Result<serde_json::Value, String>> = std::thread::scope(|s| {
            let worker = s.spawn(move || {
                let tx = log_tx;
                drives_ref
                    .par_iter()
                    .map(|(root, d_total, d_used, d_free)| {
                        let tx_drive = tx.clone();
                        let emit = |msg: String| {
                            let _ = tx_drive.send(msg);
                        };
                        scan_one_ref(root, d_total, d_used, d_free, &emit)
                    })
                    .collect::<Vec<_>>()
            });
            while let Ok(line) = log_rx.recv() {
                on_log(line);
            }
            worker
                .join()
                .unwrap_or_else(|_| vec![Err("Parallel drive scan thread panicked".to_string())])
        });
        let mut summaries = Vec::with_capacity(drives.len());
        for res in results {
            summaries.push(res?);
        }
        summaries
    };

    // Add Recycle Bin explicitly to special buckets
    let rb_f = recycle_bin_files.load(Ordering::Relaxed);
    let rb_b = recycle_bin_bytes.load(Ordering::Relaxed);
    if rb_b > 0 {
        special_stats.insert("Recycle Bin", (rb_f, rb_b));
    }
    let perf_trace = perf_trace_enabled();
    let walk_elapsed = t0.elapsed().as_secs_f64();
    if perf_trace {
        on_log(format!(
            "[PERF] drive_walk: wall={:.3}s folder_bytes_keys={} dup_size_buckets={} {}",
            walk_elapsed,
            folder_bytes.len(),
            dup_candidates.len(),
            format_walk_perf_counters()
        ));
    }

    check_cancelled()?;
    let t_hc_load = Instant::now();
    let shared_hash_cache = RwLock::new(hash_cache::HashCache::load(data_dir));
    let shared_quick_cache = RwLock::new(hash_cache::HashCache::load_quick(data_dir));
    let hc_load_s = t_hc_load.elapsed().as_secs_f64();

    // Build deep interactive folder hierarchy (depth 4, top 25 children per node)
    fn build_tree(
        path: &str,
        depth: usize,
        fb: &DashMap<String, u64>,
        ff: &DashMap<String, u64>,
        fc: &DashMap<String, Mutex<HashSet<String>>>,
    ) -> TreeNode {
        let bytes = fb.get(path).map(|v| *v).unwrap_or(0);
        let files = ff.get(path).map(|v| *v).unwrap_or(0);
        let name = Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string());
        let mut children = Vec::new();
        if depth < 4 {
            if let Some(set_m) = fc.get(path) {
                let mut kids: Vec<String> = set_m
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .cloned()
                    .collect();
                kids.sort_by(|a, b| {
                    fb.get(b)
                        .map(|v| *v)
                        .unwrap_or(0)
                        .cmp(&fb.get(a).map(|v| *v).unwrap_or(0))
                });
                for k in kids.into_iter().take(25) {
                    let kb = fb.get(&k).map(|v| *v).unwrap_or(0);
                    if kb >= 25 * 1024 * 1024 && path_exists_fast(Path::new(&k)) {
                        children.push(build_tree(&k, depth + 1, fb, ff, fc));
                    }
                }
            }
        }
        TreeNode {
            name,
            path: path.to_string(),
            bytes,
            gb: fmt_gb(bytes),
            files,
            children,
        }
    }

    // Overlap `tree_post` (hierarchy + top-200 files + top-100 dirs + in-memory snapshot entries)
    // concurrently with `verify_exact_duplicates` while relaying progress logs via channel.
    // B01: Never persist snapshots before cancellation/duplicate checks succeed, and propagate
    // any worker panic as `Err` instead of silently writing empty duplicate datasets!
    let cancel_ref = cancel.as_deref();
    let hc_ref = &shared_hash_cache;
    let qc_ref = &shared_quick_cache;
    let (dup_log_tx, dup_log_rx) = std::sync::mpsc::channel::<String>();
    let (
        (verified_dups, total_dup_rec, total_dup_files, exact_s),
        (hierarchy, largest_files_json, top_dirs, snapshot_entries, post1_s),
    ) = std::thread::scope(|s| -> Result<_, String> {
        let dup_handle = s.spawn(move || {
            let _tx_drop_guard = &dup_log_tx;
            let t_exact = Instant::now();
            let emit = |msg: String| {
                let _ = dup_log_tx.send(msg);
            };
            let (vd, dr, df) = verify_exact_duplicates_with_shared_caches(
                dup_candidates,
                cancel_ref,
                Some(hc_ref),
                Some(qc_ref),
                &emit,
            );
            (vd, dr, df, t_exact.elapsed().as_secs_f64())
        });

        let tree_handle = s.spawn(|| {
            let t_post1 = Instant::now();
            let hierarchy: Vec<TreeNode> = drives
                .iter()
                .map(|(root, _, _, _)| {
                    build_tree(root, 0, &folder_bytes, &folder_files, &folder_children)
                })
                .collect();

            let mut lf_vec = large_files.into_inner().unwrap_or_else(|e| e.into_inner());
            lf_vec.retain(|f| path_exists_fast(Path::new(&f.path)));
            lf_vec.sort_by_key(|a| std::cmp::Reverse(a.size));
            lf_vec.truncate(200);
            let largest_files_json: Vec<serde_json::Value> = lf_vec
                .into_iter()
                .map(|f| {
                    serde_json::json!({
                        "path": f.path,
                        "name": f.name,
                        "bytes": f.size,
                        "gb": fmt_gb(f.size),
                        "mb": fmt_mb(f.size),
                        "ext": f.ext,
                        "category": f.cat,
                        "mtime": iso_from_unix(f.mtime),
                        "exists_verified": true,
                    })
                })
                .collect();

            let mut top_dirs: Vec<serde_json::Value> = folder_bytes
                .iter()
                .filter(|e| {
                    *e.value() >= 200 * 1024 * 1024
                        && e.key().len() > 3
                        && path_exists_fast(Path::new(e.key()))
                })
                .map(|e| {
                    let p = e.key().clone();
                    let b = *e.value();
                    let fc_n = folder_files.get(&p).map(|v| *v).unwrap_or(0);
                    serde_json::json!({"path": p, "bytes": b, "gb": fmt_gb(b), "files": fc_n})
                })
                .collect();
            top_dirs.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));
            top_dirs.truncate(100);

            let snapshot_entries: Vec<(String, u64, u64)> =
                if cancel_ref.is_some_and(|c| c.load(Ordering::Acquire)) {
                    Vec::new()
                } else {
                    folder_bytes
                        .iter()
                        .map(|e| {
                            let p = e.key().clone();
                            let b = *e.value();
                            let f = folder_files.get(&p).map(|v| *v).unwrap_or(0);
                            (p, b, f)
                        })
                        .collect()
                };

            (
                hierarchy,
                largest_files_json,
                top_dirs,
                snapshot_entries,
                t_post1.elapsed().as_secs_f64(),
            )
        });

        while let Ok(line) = dup_log_rx.recv() {
            on_log(line);
        }
        let dup_join = dup_handle.join();
        let tree_join = tree_handle.join();
        let d_out =
            dup_join.map_err(|_| "Duplicate verification worker thread panicked".to_string())?;
        let t_out =
            tree_join.map_err(|_| "Storage tree builder worker thread panicked".to_string())?;
        Ok((d_out, t_out))
    })?;
    check_cancelled()?;

    let mut by_cat: Vec<serde_json::Value> = cat_stats
        .into_iter()
        .map(|(k, (c, b))| serde_json::json!({"category": k, "count": c, "bytes": b, "gb": fmt_gb(b)}))
        .collect();
    by_cat.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));

    let mut top_exts: Vec<serde_json::Value> = ext_stats
        .into_iter()
        .map(|(k, (c, b))| serde_json::json!({"ext": k, "count": c, "bytes": b, "gb": fmt_gb(b)}))
        .collect();
    top_exts.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));
    top_exts.truncate(35);

    let mut specials: Vec<serde_json::Value> = special_stats
        .into_iter()
        .map(|(k, (c, b))| serde_json::json!({"bucket": k, "count": c, "bytes": b, "gb": fmt_gb(b), "examples": []}))
        .collect();
    specials.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));

    let now_iso = Utc::now().to_rfc3339();
    let inventory_elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;

    let total_cap: u64 = drives.iter().map(|d| d.1).sum();
    let total_used: u64 = drives.iter().map(|d| d.2).sum();
    let total_free: u64 = drives.iter().map(|d| d.3).sum();

    let inacc_total = inaccessible_count.load(Ordering::Relaxed);
    let inacc_notice = format_inaccessible_notice(inacc_total);
    if let Some(ref notice) = inacc_notice {
        on_log(format!("[RUST] Visibility notice: {}", notice));
    }

    check_cancelled()?;
    // WS12 #4 / #25: Populate Merkle BLAKE3 duplicate_folders from candidate (bytes, file_count)
    // buckets using the shared hash cache and cancellation token (B02, B17).
    on_log("[RUST] Verifying duplicate folders via Merkle BLAKE3...".to_string());
    let t_fdups = Instant::now();
    let dup_folder_groups = find_duplicate_folders_from_stats_with_options(
        &folder_bytes,
        &folder_files,
        1_048_576,
        2,
        200,
        cancel.as_deref(),
        Some(&shared_hash_cache),
    );
    let fdups_s = t_fdups.elapsed().as_secs_f64();
    if perf_trace {
        on_log(format!(
            "[PERF] find_duplicate_folders: wall={:.3}s groups={} {}",
            fdups_s,
            dup_folder_groups.len(),
            folder_dups::format_merkle_perf_counters()
        ));
    }
    check_cancelled()?;

    let t_hc_save = Instant::now();
    if let Ok(mut cache) = shared_hash_cache.into_inner() {
        if let Err(e) = cache.save(data_dir) {
            on_log(format!("[RUST] Warning: failed to persist hash cache: {e}"));
        }
    }
    if let Ok(mut qcache) = shared_quick_cache.into_inner() {
        if let Err(e) = qcache.save_quick(data_dir) {
            on_log(format!(
                "[RUST] Warning: failed to persist quick hash cache: {e}"
            ));
        }
    }
    let hc_save_s = t_hc_save.elapsed().as_secs_f64();
    let t_post2 = Instant::now();

    let dup_folder_groups_count = dup_folder_groups.len();
    let dup_folder_rec_bytes: u64 = dup_folder_groups.iter().map(|g| g.recoverable_bytes).sum();

    const MAX_RETAINED_DUP_GROUPS: usize = 2000;
    let verified_dup_groups_count = verified_dups.len();
    let groups_truncated = verified_dup_groups_count > MAX_RETAINED_DUP_GROUPS;
    let retained_dup_groups: Vec<_> = verified_dups
        .into_iter()
        .take(MAX_RETAINED_DUP_GROUPS)
        .collect();
    let retained_groups_count = retained_dup_groups.len();
    let dups_out = serde_json::json!({
        "generated_at": now_iso,
        "scanner_engine": "Rust BLAKE3 Parallel Verifier",
        "summary": {
            "verified_groups_count": verified_dup_groups_count,
            "retained_groups_count": retained_groups_count,
            "groups_truncated": groups_truncated,
            "verified_redundant_files": total_dup_files,
            "total_recoverable_bytes": total_dup_rec,
            "total_recoverable_gb": fmt_gb(total_dup_rec),
            "near_duplicate_groups_count": 0,
            "duplicate_folder_groups_count": dup_folder_groups_count,
            "duplicate_folders_recoverable_bytes": dup_folder_rec_bytes,
            "duplicate_folders_recoverable_gb": fmt_gb(dup_folder_rec_bytes),
            "similar_folder_pairs_count": 0,
        },
        "verified_groups": retained_dup_groups,
        "near_duplicates": [],
        "duplicate_folders": dup_folder_groups.into_iter().take(100).collect::<Vec<_>>(),
        "similar_folders": [],
    });

    // Forgotten files (verified existing)
    let mut fg_vec = forgotten_files
        .into_inner()
        .unwrap_or_else(|e| e.into_inner());
    fg_vec.retain(|f| path_exists_fast(Path::new(&f.2)));
    fg_vec.sort_by_key(|a| std::cmp::Reverse(a.0));
    fg_vec.truncate(150);
    let mut ab_map = serde_json::Map::new();
    for k in [
        "active_under_30d",
        "30d_to_90d",
        "90d_to_180d",
        "180d_to_1y",
        "1y_to_2y",
        "2y_to_5y",
        "over_5y",
    ] {
        let (c, b) = age_buckets.get(k).map(|v| *v).unwrap_or((0, 0));
        ab_map.insert(
            k.to_string(),
            serde_json::json!({"count": c, "bytes": b, "gb": fmt_gb(b)}),
        );
    }
    let forgotten_out = serde_json::json!({
        "generated_at": now_iso,
        "age_buckets": ab_map,
        "large_forgotten_files": fg_vec.into_iter().map(|(sz, ad, p, ext, mt, prot)| {
            serde_json::json!({
                "path": p,
                "name": Path::new(&p).file_name().unwrap_or_default().to_string_lossy(),
                "bytes": sz,
                "mb": fmt_mb(sz),
                "age_days": ad,
                "ext": ext,
                "mtime": iso_from_unix(mt),
                "classification": if prot { "Protected (Engineering/Creative Asset)" } else if ad >= 365 { "Archive Recommended" } else { "Review Required" },
                "exists_verified": true,
            })
        }).collect::<Vec<_>>(),
    });

    // Professional assets
    let mut assets_list = Vec::new();
    let mut total_pro_files = 0u64;
    let mut total_pro_bytes = 0u64;
    for item in pro_assets.into_iter() {
        let (ext, m) = item;
        let (cnt, bytes, latest, folders, samples) =
            m.into_inner().unwrap_or_else(|e| e.into_inner());
        total_pro_files += cnt;
        total_pro_bytes += bytes;
        assets_list.push(serde_json::json!({
            "ext": ext,
            "tool": pro_tool_name(&ext).unwrap_or("Professional Asset"),
            "count": cnt,
            "bytes": bytes,
            "gb": fmt_gb(bytes),
            "folder_count": folders.len(),
            "top_folders": folders.into_iter().take(12).collect::<Vec<_>>(),
            "latest_mtime": iso_from_unix(latest),
            "samples": samples,
        }));
    }
    assets_list.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));

    let mut pc_list: Vec<serde_json::Value> = pro_caches
        .into_iter()
        .filter(|(p, (_, b))| *b >= 5 * 1024 * 1024 && path_exists_fast(Path::new(p)))
        .map(|(p, (k, b))| serde_json::json!({"path": p, "kind": k, "bytes": b, "size_mb": fmt_mb(b)}))
        .collect();
    pc_list.sort_by(|a, b| b["bytes"].as_u64().cmp(&a["bytes"].as_u64()));
    let pc_total_bytes: u64 = pc_list
        .iter()
        .map(|x| x["bytes"].as_u64().unwrap_or(0))
        .sum();

    let projects_out = serde_json::json!({
        "generated_at": now_iso,
        "summary": {
            "total_asset_types": assets_list.len(),
            "total_protected_files": total_pro_files,
            "total_protected_gb": fmt_gb(total_pro_bytes),
            "project_cache_dirs_count": pc_list.len(),
            "project_cache_gb": fmt_gb(pc_total_bytes),
        },
        "assets_by_type": assets_list,
        "project_caches": pc_list.into_iter().take(80).collect::<Vec<_>>(),
    });

    let unnec_out = serde_json::json!({
        "generated_at": now_iso,
        "categories": {
            "temp_files": {"count": temp_stats.0.load(Ordering::Relaxed), "bytes": temp_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(temp_stats.1.load(Ordering::Relaxed))},
            "obsolete_installers": {"count": installer_stats.0.load(Ordering::Relaxed), "bytes": installer_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(installer_stats.1.load(Ordering::Relaxed))},
            "incomplete_downloads": {"count": incomplete_stats.0.load(Ordering::Relaxed), "bytes": incomplete_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(incomplete_stats.1.load(Ordering::Relaxed))},
            "crash_dumps": {"count": dump_stats.0.load(Ordering::Relaxed), "bytes": dump_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(dump_stats.1.load(Ordering::Relaxed))},
            "large_logs": {"count": large_log_stats.0.load(Ordering::Relaxed), "bytes": large_log_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(large_log_stats.1.load(Ordering::Relaxed))},
            "old_archives_downloads": {"count": old_arch_stats.0.load(Ordering::Relaxed), "bytes": old_arch_stats.1.load(Ordering::Relaxed), "gb": fmt_gb(old_arch_stats.1.load(Ordering::Relaxed))},
            "empty_dirs": {"count": empty_dirs_count.load(Ordering::Relaxed)},
        },
        "dev_dirs": [],
    });

    check_cancelled()?;
    // Measure end-to-end duration after all postprocessing completes (B18) so storage.json,
    // ScanSummary, and the completion log all report the exact same duration.
    let final_elapsed = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let storage_out = serde_json::json!({
        "generated_at": now_iso,
        "scanner_engine": "ATLAS Rust Scanner v1.3 (Raw $MFT+USN + Fast Win32 FindEx + BLAKE3)",
        "scan_duration_seconds": final_elapsed,
        "inventory_duration_seconds": inventory_elapsed,
        "summary": {
            "drives_scanned": drives.len(),
            "total_capacity_gb": fmt_gb(total_cap),
            "total_used_gb": fmt_gb(total_used),
            "total_free_gb": fmt_gb(total_free),
            "total_scanned_gb": fmt_gb(total_alloc_bytes.load(Ordering::Relaxed)),
            "total_files_inspected": total_files.load(Ordering::Relaxed),
            "total_dirs_inspected": total_dirs.load(Ordering::Relaxed),
            "cloud_only_files_skipped": cloud_skipped.load(Ordering::Relaxed),
            "reparse_points_skipped": reparse_skipped.load(Ordering::Relaxed),
            "hardlinks_deduplicated": hardlinks_deduplicated.load(Ordering::Relaxed),
            "recycle_bin_excluded_files": rb_f,
            "inaccessible_dirs_count": inacc_total,
            "inaccessible_folders": inacc_total,
            "inaccessible_notice": inacc_notice,
        },
        "drives": drive_summaries,
        "by_category": by_cat,
        "top_extensions": top_exts,
        "special_buckets": specials,
        "largest_files": largest_files_json,
        "largest_dirs": top_dirs,
        "hierarchy": hierarchy,
        "inaccessible_dirs_sample": inaccessible_sample.into_inner().unwrap_or_else(|e| e.into_inner()),
    });

    let post2_s = t_post2.elapsed().as_secs_f64();
    check_cancelled()?;
    // WS10 + B01: Persist & prune compact folder-size snapshot ONLY after all duplicate phases and
    // final cancellation check succeed so aborted scans never pollute snapshot history.
    match crate::snapshots::save_snapshot_from_entries(data_dir, snapshot_entries, Utc::now()) {
        Ok((snap, pruned)) => {
            on_log(format!(
                "[RUST] Saved compact storage snapshot {} ({} folders, {} old pruned).",
                snap.id, snap.folder_count, pruned
            ));
        }
        Err(e) => {
            on_log(format!(
                "[RUST] Warning: failed to save storage snapshot: {}",
                e
            ));
        }
    }
    let t_json = Instant::now();
    atomic_write_json(&data_dir.join("storage.json"), &storage_out)
        .map_err(|e| format!("Failed to write storage.json: {}", e))?;
    atomic_write_json(&data_dir.join("duplicates.json"), &dups_out)
        .map_err(|e| format!("Failed to write duplicates.json: {}", e))?;
    atomic_write_json(&data_dir.join("forgotten_files.json"), &forgotten_out)
        .map_err(|e| format!("Failed to write forgotten_files.json: {}", e))?;
    atomic_write_json(&data_dir.join("projects.json"), &projects_out)
        .map_err(|e| format!("Failed to write projects.json: {}", e))?;
    atomic_write_json(&data_dir.join("unnecessary_files.json"), &unnec_out)
        .map_err(|e| format!("Failed to write unnecessary_files.json: {}", e))?;
    let json_s = t_json.elapsed().as_secs_f64();
    if perf_trace {
        on_log(format!(
            "[PERF] storage_subphases: walk={:.3}s hc_load={:.3}s exact_dups={:.3}s tree_post_overlapped={:.3}s folder_dups={:.3}s hc_save={:.3}s post2={:.3}s json_write={:.3}s",
            walk_elapsed, hc_load_s, exact_s, post1_s, fdups_s, hc_save_s, post2_s, json_s
        ));
    }

    let total_files_count = total_files.load(Ordering::Relaxed);
    let total_dirs_count = total_dirs.load(Ordering::Relaxed);
    let total_alloc_sz = total_alloc_bytes.load(Ordering::Relaxed);

    on_log(format!(
        "[RUST] DONE in {:.1}s! {} files scanned, {:.2} GB allocated, {} verified BLAKE3 dup files ({:.2} GB recoverable), {} Recycle Bin deleted files excluded!",
        final_elapsed,
        total_files_count,
        fmt_gb(total_alloc_sz),
        total_dup_files,
        fmt_gb(total_dup_rec),
        rb_f
    ));
    Ok(ScanSummary {
        generated_at: now_iso,
        data_dir: data_dir.to_string_lossy().to_string(),
        drives_scanned: drives.len(),
        total_files: total_files_count,
        total_dirs: total_dirs_count,
        total_size_bytes: total_alloc_sz,
        total_size_gb: fmt_gb(total_alloc_sz),
        total_capacity_gb: fmt_gb(total_cap),
        total_used_gb: fmt_gb(total_used),
        total_free_gb: fmt_gb(total_free),
        duplicate_groups_count: verified_dup_groups_count,
        duplicate_redundant_files: total_dup_files,
        duplicate_reclaimable_bytes: total_dup_rec,
        duplicate_reclaimable_gb: fmt_gb(total_dup_rec),
        protected_pro_assets_count: total_pro_files,
        protected_pro_assets_gb: fmt_gb(total_pro_bytes),
        recycle_bin_excluded_files: rb_f,
        inaccessible_folders: inacc_total,
        inaccessible_notice: inacc_notice,
        elapsed_seconds: final_elapsed,
    })
}
