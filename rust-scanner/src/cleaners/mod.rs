pub mod ai_models;
pub mod audio_dups;
pub mod compress;
pub mod dev_env;
pub mod hygiene;
pub mod packages;
pub mod perceptual;
pub mod phase5_storage;
pub mod privacy_blueprints;
pub mod pro_apps;
pub mod rule_signing;
pub mod rules_engine;
pub mod sqlite_vacuum;
pub mod steam;
pub mod winapp2_import;
pub mod windows;

use crate::action::{generate_plan_id, PlannedItem, StoredPlan, PLAN_TTL};
use crate::safety::{check_deletable_with_context, SafetyContext};
use ::windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Shared scan options for all WS8 cleaners (WS12 #7: age filter everywhere).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CleanerOptions {
    /// Only include items untouched/unmodified for at least `min_age_days` days.
    /// When `None`, each cleaner applies its own sensible default.
    pub min_age_days: Option<u64>,
    /// Optional explicit scan roots (used for targeted scans and temp-dir tests).
    #[serde(default)]
    pub scan_roots: Vec<PathBuf>,
}

/// Unified cleanable or info-only item produced by every WS8 cleaner.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CleanerItem {
    pub id: String,
    pub cleaner: String,
    pub subcategory: String,
    pub label: String,
    pub path: String,
    pub size_bytes: u64,
    pub size_mb: f64,
    pub age_days: Option<u64>,
    pub last_used: Option<String>,
    /// `"safe" | "moderate" | "advanced"` (WS5 risk tiers).
    pub risk: String,
    /// Only `"safe"` non-admin, non-info items may be preselected.
    pub preselected: bool,
    /// `"recycle_file" | "recycle_dir" | "compress_folder" | "info"`
    pub action_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command_preview: Option<String>,
    pub requires_admin: bool,
    pub info_only: bool,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    pub is_dir: bool,
}

/// Structured scan report returned by each cleaner category.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CleanerScanReport {
    pub cleaner: String,
    pub min_age_days: u64,
    pub scanned_roots: Vec<String>,
    pub total_cleanable_bytes: u64,
    pub total_cleanable_mb: f64,
    pub item_count: usize,
    pub info_items: Vec<CleanerItem>,
    pub items: Vec<CleanerItem>,
    pub notes: Vec<String>,
}

/// Aggregated scan across all (or a selected) cleaner categories.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AllCleanersReport {
    pub generated_at: String,
    pub total_cleanable_bytes: u64,
    pub total_cleanable_mb: f64,
    pub total_items: usize,
    pub reports: Vec<CleanerScanReport>,
}

pub(crate) fn bytes_to_mb(bytes: u64) -> f64 {
    ((bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0
}

#[cfg(target_os = "windows")]
pub(crate) fn decode_bytes_with_codepage(
    bytes: &[u8],
    codepage: u32,
    strict: bool,
) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(
            CodePage: u32,
            dwFlags: u32,
            lpMultiByteStr: *const u8,
            cbMultiByte: i32,
            lpWideCharStr: *mut u16,
            cchWideChar: i32,
        ) -> i32;
    }
    const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;
    let flags = if strict { MB_ERR_INVALID_CHARS } else { 0 };
    let in_len = i32::try_from(bytes.len()).ok()?;
    let needed = unsafe {
        MultiByteToWideChar(
            codepage,
            flags,
            bytes.as_ptr(),
            in_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            flags,
            bytes.as_ptr(),
            in_len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&wide[..written as usize]))
}

/// Decodes raw Windows child-process stdout/stderr bytes without corrupting UTF-16LE
/// or active OEM/ANSI codepage text on localized Windows systems.
pub(crate) fn decode_child_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        if let Ok(s) = std::str::from_utf8(rest) {
            return s.to_string();
        }
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (chunks, _) = rest.as_chunks::<2>();
        let units: Vec<u16> = chunks
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units)
            .trim_end_matches('\0')
            .to_string();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (chunks, _) = rest.as_chunks::<2>();
        let units: Vec<u16> = chunks
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units)
            .trim_end_matches('\0')
            .to_string();
    }
    // Check BOM-less UTF-16LE before `from_utf8` because UTF-16LE ASCII contains valid `\0` bytes.
    // Require at least one interior odd-byte NUL (ignoring a single trailing NUL on an even-length
    // C-string like `"abc\0"`) and far more odd NULs than even NULs so both ASCII-heavy and
    // CJK/Arabic UTF-16LE lines ending in `\r\n` decode cleanly without false positives.
    if bytes.len() >= 2 && bytes.len().is_multiple_of(2) {
        let (chunks, _) = bytes.as_chunks::<2>();
        let mut odd_nulls = 0usize;
        let mut interior_odd_nulls = 0usize;
        let mut even_nulls = 0usize;
        let last_idx = chunks.len().saturating_sub(1);
        for (idx, c) in chunks.iter().enumerate() {
            if c[0] == 0 {
                even_nulls += 1;
            }
            if c[1] == 0 {
                odd_nulls += 1;
                if idx < last_idx {
                    interior_odd_nulls += 1;
                }
            }
        }
        let single_ascii_le = chunks.len() == 1
            && chunks[0][1] == 0
            && matches!(chunks[0][0], 0x09 | 0x0A | 0x0D | 0x20..=0x7E);
        if single_ascii_le || (interior_odd_nulls > 0 && odd_nulls > even_nulls.saturating_mul(2)) {
            let units: Vec<u16> = chunks
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16_lossy(&units)
                .trim_end_matches('\0')
                .to_string();
        }
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetConsoleOutputCP() -> u32;
        }
        const CP_OEMCP: u32 = 1;
        const CP_UTF8: u32 = 65001;
        let console_cp = unsafe { GetConsoleOutputCP() };
        if console_cp != 0 && console_cp != CP_UTF8 {
            if let Some(s) = decode_bytes_with_codepage(bytes, console_cp, true) {
                return s;
            }
        }
        if let Some(s) = decode_bytes_with_codepage(bytes, CP_OEMCP, true) {
            return s;
        }
        let acp = crate::platform::decode_ansi_cp_acp(bytes);
        if !acp.is_empty() {
            return acp;
        }
    }
    String::from_utf8_lossy(bytes).to_string()
}

pub(crate) fn system_time_to_unix_secs(st: SystemTime) -> Option<u64> {
    st.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

pub(crate) fn unix_secs_to_rfc3339(secs: u64) -> Option<String> {
    DateTime::<Utc>::from_timestamp(secs as i64, 0).map(|dt| dt.to_rfc3339())
}

pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn age_days_from_unix_secs(mtime_secs: u64, now_secs: u64) -> u64 {
    now_secs.saturating_sub(mtime_secs) / 86_400
}

pub(crate) fn metadata_age_and_last_used(
    meta: &fs::Metadata,
    now_secs: u64,
) -> (Option<u64>, Option<u64>, Option<String>) {
    let mtime = meta.modified().ok().and_then(system_time_to_unix_secs);
    let atime = meta.accessed().ok().and_then(system_time_to_unix_secs);
    let last_secs = match (mtime, atime) {
        (Some(m), Some(a)) => Some(m.max(a)),
        (Some(m), None) => Some(m),
        (None, Some(a)) => Some(a),
        (None, None) => None,
    };
    let age_days = mtime.map(|m| age_days_from_unix_secs(m, now_secs));
    let last_used = last_secs.and_then(unix_secs_to_rfc3339);
    (mtime, age_days, last_used)
}

/// Safely computes total logical bytes and newest file mtime inside a directory without
/// following reparse points, capped at `max_entries`. Falls back to the directory's own
/// mtime only when the directory contains no files.
/// Uses Win32 `FindFirstFileExW` (`read_dir_fast`) with `FIND_FIRST_EX_LARGE_FETCH` to avoid
/// per-file `symlink_metadata` syscalls on Windows NTFS.
pub(crate) fn dir_stats_bounded(dir: &Path, max_entries: usize) -> (u64, Option<u64>, usize) {
    let mut stack = vec![dir.to_path_buf()];
    let mut total_bytes: u64 = 0;
    let mut newest_file_mtime: Option<u64> = None;
    let mut file_count: usize = 0;
    let mut seen: usize = 0;

    while let Some(cur) = stack.pop() {
        let Ok((entries, _partial_err)) = crate::scanner::fs_meta::read_dir_fast(&cur) else {
            continue;
        };
        for entry in entries {
            seen += 1;
            if seen > max_entries {
                break;
            }
            if (entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                continue;
            }
            if entry.is_dir() {
                stack.push(cur.join(&entry.file_name));
            } else {
                if entry.mtime_unix > 0 {
                    newest_file_mtime = Some(
                        newest_file_mtime
                            .map_or(entry.mtime_unix, |prev| prev.max(entry.mtime_unix)),
                    );
                }
                file_count += 1;
                total_bytes = total_bytes.saturating_add(entry.size);
            }
        }
        if seen > max_entries {
            break;
        }
    }

    let newest_mtime = newest_file_mtime.or_else(|| {
        fs::symlink_metadata(crate::safety::to_win32_path(dir))
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(system_time_to_unix_secs)
    });

    (total_bytes, newest_mtime, file_count)
}

/// Runs one or all cleaners depending on `category` (`None` or `"all"` runs all).
pub fn scan_cleaners(
    category: Option<&str>,
    opts: &CleanerOptions,
) -> Result<AllCleanersReport, String> {
    scan_cleaners_with_data_dir(category, opts, None)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CleanerCacheKey {
    category: String,
    min_age_days: Option<u64>,
    scan_roots: Vec<PathBuf>,
    data_dir: Option<PathBuf>,
}

const CLEANER_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);
const CLEANER_CACHE_MAX_ENTRIES: usize = 8;

static CLEANER_CACHE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

static CLEANER_SCAN_CACHE: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::HashMap<CleanerCacheKey, (std::time::Instant, AllCleanersReport)>,
    >,
> = std::sync::OnceLock::new();

/// Clears cached cleaner scan reports and advances the generation counter under the cache mutex
/// so any in-flight scan started before invalidation cannot race and repopulate stale results (B03).
pub fn invalidate_cleaner_scan_cache() {
    let cache =
        CLEANER_SCAN_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(mut g) = cache.lock() {
        CLEANER_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        g.clear();
    } else {
        CLEANER_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
}

fn cleaner_cache_key(
    category: &str,
    opts: &CleanerOptions,
    data_dir: Option<&Path>,
) -> CleanerCacheKey {
    CleanerCacheKey {
        category: category.to_string(),
        min_age_days: opts.min_age_days,
        scan_roots: opts.scan_roots.clone(),
        data_dir: data_dir.map(Path::to_path_buf),
    }
}

fn canonical_norm_key(path: &str) -> String {
    let p = Path::new(path);
    let resolved = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    crate::safety::normalize_path_lower(&resolved.to_string_lossy())
        .trim_end_matches('\\')
        .to_string()
}

/// Deduplicates overlapping actionable cleaner items across reports by canonical path and
/// ancestor/descendant containment so the same bytes are never counted twice and a batch
/// never tries to recycle a child after its parent directory (A11).
/// Only unblocked actionable items participate in overlap suppression, and report totals are
/// always recomputed after deduplication.
fn deduplicate_cleaner_reports(reports: &mut [CleanerScanReport]) {
    let mut seen_exact: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut kept_dir_prefixes: Vec<String> = Vec::new();

    // First pass: collect all unblocked actionable targets in report priority order
    // (dedicated cleaners appear before generic rule packs), removing exact duplicates and
    // descendants of already-selected unblocked directory targets.
    for report in reports.iter_mut() {
        let mut filtered = Vec::with_capacity(report.items.len());
        for item in report.items.drain(..) {
            let is_actionable_fs = !item.info_only
                && item.blocked_reason.is_none()
                && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir");
            if !is_actionable_fs {
                filtered.push(item);
                continue;
            }
            let key = canonical_norm_key(&item.path);
            if key.is_empty() {
                filtered.push(item);
                continue;
            }
            if !seen_exact.insert(key.clone()) {
                continue;
            }
            if kept_dir_prefixes
                .iter()
                .any(|parent| key.starts_with(parent.as_str()))
            {
                continue;
            }
            if item.is_dir || item.action_kind == "recycle_dir" {
                kept_dir_prefixes.push(format!("{key}\\"));
            }
            filtered.push(item);
        }
        report.items = filtered;
    }

    // Second pass: if a later report added an unblocked parent directory whose child was added
    // earlier, drop the child so parent+child are never both in the same batch; always recompute
    // report counts and totals (including for file-only deduplication).
    for report in reports.iter_mut() {
        if !kept_dir_prefixes.is_empty() {
            report.items.retain(|item| {
                let is_actionable_fs = !item.info_only
                    && item.blocked_reason.is_none()
                    && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir");
                if !is_actionable_fs {
                    return true;
                }
                let key = canonical_norm_key(&item.path);
                !kept_dir_prefixes
                    .iter()
                    .any(|parent| key.starts_with(parent.as_str()))
            });
        }
        report.item_count = report.items.len();
        report.total_cleanable_bytes = report
            .items
            .iter()
            .filter(|i| !i.info_only && i.blocked_reason.is_none())
            .map(|i| i.size_bytes)
            .sum();
        report.total_cleanable_mb = bytes_to_mb(report.total_cleanable_bytes);
    }
}

/// Runs one or all cleaners using `data_dir` for community rule-pack discovery and trust lookup.
pub fn scan_cleaners_with_data_dir(
    category: Option<&str>,
    opts: &CleanerOptions,
    data_dir: Option<&Path>,
) -> Result<AllCleanersReport, String> {
    let start_gen = CLEANER_CACHE_GEN.load(std::sync::atomic::Ordering::Acquire);
    let cat = category.unwrap_or("all").trim().to_lowercase();
    let mut reports = Vec::new();
    let scan_community = |opts: &CleanerOptions| match data_dir {
        Some(dir) => rules_engine::scan_community_rules_with_data_dir(opts, dir),
        None => rules_engine::scan_community_rules(opts),
    };

    match cat.as_str() {
        "pro_apps" | "pro-apps" => {
            reports.push(pro_apps::scan_pro_app_junk(opts));
            reports.push(rules_engine::scan_builtin_pack_with_data_dir(
                rules_engine::BUILTIN_CREATIVE_3D_PACK,
                opts,
                data_dir,
            ));
        }
        "browsers" => {
            reports.push(pro_apps::phase4_pro::scan_browser_caches(opts));
        }
        "messaging" => {
            reports.push(pro_apps::phase4_pro::scan_messaging_caches(opts));
        }
        "ai_models" | "ai-models" => {
            reports.push(ai_models::scan_ai_models(opts));
            reports.push(ai_models::scan_ai_model_hygiene_report_with_options(
                opts, data_dir, true,
            ));
        }
        "ai_hygiene" | "ai-hygiene" => {
            reports.push(ai_models::scan_ai_model_hygiene_report_with_options(
                opts, data_dir, true,
            ));
        }
        "packages" => {
            reports.push(packages::scan_package_caches(opts));
        }
        "windows" => {
            reports.push(windows::scan_windows_cleaners(opts));
        }
        "driver_store" | "driver-store" => {
            reports.push(windows::scan_driver_store(opts));
        }
        "compress" => {
            reports.push(compress::scan_cold_folders(opts));
        }
        "wsl_vhdx" | "wsl-vhdx" | "vhdx" => {
            reports.push(dev_env::scan_wsl_docker_vhdx(opts));
        }
        "ide_sdk" | "ide-sdk" => {
            reports.push(rules_engine::scan_builtin_pack_with_data_dir(
                rules_engine::BUILTIN_IDE_SDK_PACK,
                opts,
                data_dir,
            ));
        }
        "game_engines" | "game-engines" => {
            reports.push(dev_env::scan_game_engine_caches(opts));
        }
        "creative_caches" | "creative-caches" => {
            reports.push(rules_engine::scan_builtin_pack_with_data_dir(
                rules_engine::BUILTIN_CREATIVE_3D_PACK,
                opts,
                data_dir,
            ));
        }
        "electron" => {
            reports.push(rules_engine::scan_builtin_pack_with_data_dir(
                rules_engine::BUILTIN_ELECTRON_PACK,
                opts,
                data_dir,
            ));
        }
        "python_venv" | "python-venv" => {
            reports.push(dev_env::scan_python_cuda_and_comfyui(opts));
        }
        "gpu_shaders" | "gpu-shaders" => {
            reports.push(rules_engine::scan_builtin_pack_with_data_dir(
                rules_engine::BUILTIN_GPU_SHADERS_PACK,
                opts,
                data_dir,
            ));
        }
        "steam" => {
            reports.push(steam::scan_steam_cleaners(opts));
        }
        "gaming_launchers" | "gaming-launchers" => {
            reports.push(rules_engine::scan_builtin_pack_with_data_dir(
                rules_engine::BUILTIN_GAMING_LAUNCHERS_PACK,
                opts,
                data_dir,
            ));
        }
        "hygiene" => {
            reports.push(hygiene::scan_hygiene(opts));
        }
        "zero_byte" | "zero-byte" => {
            reports.push(hygiene::scan_zero_byte_files(opts));
        }
        "perceptual" => {
            reports.push(perceptual::scan_perceptual_similar(opts));
        }
        "rules" | "community_rules" => {
            reports.extend(scan_community(opts));
        }
        "all" => {
            use rayon::prelude::*;
            let mut tasks: Vec<Box<dyn FnOnce() -> Vec<CleanerScanReport> + Send + Sync>> = vec![
                Box::new(|| vec![pro_apps::scan_pro_app_junk(opts)]),
                Box::new(|| vec![pro_apps::phase4_pro::scan_browser_caches(opts)]),
                Box::new(|| vec![pro_apps::phase4_pro::scan_messaging_caches(opts)]),
                Box::new(|| vec![ai_models::scan_ai_models(opts)]),
                // Defer full-file AI weight duplicate hashing on ordinary "all" scans (B06).
                Box::new(|| {
                    vec![ai_models::scan_ai_model_hygiene_report_with_options(
                        opts, data_dir, false,
                    )]
                }),
                Box::new(|| vec![packages::scan_package_caches(opts)]),
                Box::new(|| vec![windows::scan_windows_cleaners(opts)]),
                Box::new(|| vec![compress::scan_cold_folders(opts)]),
                Box::new(|| vec![dev_env::scan_wsl_docker_vhdx(opts)]),
                Box::new(|| {
                    vec![rules_engine::scan_builtin_pack_with_data_dir(
                        rules_engine::BUILTIN_IDE_SDK_PACK,
                        opts,
                        data_dir,
                    )]
                }),
                Box::new(|| vec![dev_env::scan_game_engine_caches(opts)]),
                Box::new(|| {
                    vec![rules_engine::scan_builtin_pack_with_data_dir(
                        rules_engine::BUILTIN_CREATIVE_3D_PACK,
                        opts,
                        data_dir,
                    )]
                }),
                Box::new(|| {
                    vec![rules_engine::scan_builtin_pack_with_data_dir(
                        rules_engine::BUILTIN_ELECTRON_PACK,
                        opts,
                        data_dir,
                    )]
                }),
                Box::new(|| vec![dev_env::scan_python_cuda_and_comfyui(opts)]),
                Box::new(|| {
                    vec![rules_engine::scan_builtin_pack_with_data_dir(
                        rules_engine::BUILTIN_GPU_SHADERS_PACK,
                        opts,
                        data_dir,
                    )]
                }),
                Box::new(|| vec![steam::scan_steam_cleaners(opts)]),
                Box::new(|| {
                    vec![rules_engine::scan_builtin_pack_with_data_dir(
                        rules_engine::BUILTIN_GAMING_LAUNCHERS_PACK,
                        opts,
                        data_dir,
                    )]
                }),
                Box::new(|| scan_community(opts)),
            ];
            if !opts.scan_roots.is_empty() {
                tasks.push(Box::new(|| vec![hygiene::scan_hygiene(opts)]));
                tasks.push(Box::new(|| vec![hygiene::scan_zero_byte_files(opts)]));
                tasks.push(Box::new(|| vec![perceptual::scan_perceptual_similar(opts)]));
            }
            let nested: Vec<Vec<CleanerScanReport>> = tasks.into_par_iter().map(|f| f()).collect();
            for batch in nested {
                reports.extend(batch);
            }
        }
        _ => return Err(format!("Unknown cleaner category '{cat}'")),
    }

    deduplicate_cleaner_reports(&mut reports);

    for report in &mut reports {
        for item in &mut report.items {
            let identity = serde_json::to_vec(&(
                &item.cleaner,
                &item.subcategory,
                &item.action_kind,
                &item.path,
            ))
            .expect("cleaner candidate identity is serializable");
            item.id = format!("cleaner-{}", blake3::hash(&identity).to_hex());
        }
    }
    let total_cleanable_bytes: u64 = reports.iter().map(|r| r.total_cleanable_bytes).sum();
    let total_items: usize = reports.iter().map(|r| r.item_count).sum();

    let result = AllCleanersReport {
        generated_at: Utc::now().to_rfc3339(),
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        total_items,
        reports,
    };

    let cache =
        CLEANER_SCAN_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(mut guard) = cache.lock() {
        if CLEANER_CACHE_GEN.load(std::sync::atomic::Ordering::Acquire) == start_gen {
            guard.retain(|_, (ts, _)| ts.elapsed() < CLEANER_CACHE_TTL);
            if guard.len() >= CLEANER_CACHE_MAX_ENTRIES {
                if let Some(oldest_key) = guard
                    .iter()
                    .min_by_key(|(_, (ts, _))| *ts)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_key);
                }
            }
            guard.insert(
                cleaner_cache_key(&cat, opts, data_dir),
                (std::time::Instant::now(), result.clone()),
            );
        }
    }

    Ok(result)
}

/// Converts cleaner scan results into a server-side `StoredPlan` so every destructive
/// or mutating cleaner action goes through the WS2 two-step confirmation flow.
/// Reuses a fresh cached cleaner inventory when available (B03) while still running live
/// safety verification on every planned target.
pub fn build_cleaner_plan(
    category: Option<&str>,
    opts: &CleanerOptions,
    data_dir: Option<&Path>,
) -> Result<(StoredPlan, Value), String> {
    let cat = category.unwrap_or("all").trim().to_lowercase();
    let cached_report = if opts.scan_roots.is_empty() {
        CLEANER_SCAN_CACHE.get().and_then(|cache| {
            cache.lock().ok().and_then(|guard| {
                guard
                    .get(&cleaner_cache_key(&cat, opts, data_dir))
                    .and_then(|(ts, rep)| (ts.elapsed() < CLEANER_CACHE_TTL).then(|| rep.clone()))
            })
        })
    } else {
        None
    };
    let report = match cached_report {
        Some(rep) => rep,
        None => scan_cleaners_with_data_dir(category, opts, data_dir)?,
    };
    build_cleaner_plan_from_report(category, opts, data_dir, report)
}

/// Builds a `StoredPlan` directly from an already-scanned `AllCleanersReport` without rescanning (B03).
pub fn build_cleaner_plan_from_report(
    category: Option<&str>,
    opts: &CleanerOptions,
    data_dir: Option<&Path>,
    report: AllCleanersReport,
) -> Result<(StoredPlan, Value), String> {
    let plan_id = generate_plan_id();
    let safety_ctx = SafetyContext::for_data_dir(data_dir);
    let now_secs = now_unix_secs();
    let req_min_age = opts.min_age_days.unwrap_or(0);

    let mut planned_items: Vec<PlannedItem> = Vec::new();
    let mut excluded_by_rules_count = 0usize;

    for rep in &report.reports {
        for item in &rep.items {
            let (snap_sz, snap_mtime, blocked_meta, excluded_by_rule) =
                match item.action_kind.as_str() {
                    "recycle_file" | "recycle_dir" => {
                        let p = Path::new(&item.path);
                        let meta = fs::symlink_metadata(p).ok();
                        let sz =
                            meta.as_ref()
                                .and_then(|m| if m.is_dir() { None } else { Some(m.len()) });
                        let mtime = meta
                            .as_ref()
                            .and_then(|m| m.modified().ok())
                            .and_then(system_time_to_unix_secs);
                        // B03: Revalidate live age when planning from cached results so freshly
                        // modified (or unreadable-mtime) targets cannot bypass `min_age_days`.
                        let too_fresh = req_min_age > 0
                            && mtime.is_none_or(|mt| {
                                age_days_from_unix_secs(mt, now_secs) < req_min_age
                            });
                        if too_fresh {
                            (
                                sz,
                                mtime,
                                (
                                    Some(format!(
                                        "Target was modified within the last {} day(s)",
                                        req_min_age
                                    )),
                                    Some("target_too_recent".to_string()),
                                    None,
                                    None,
                                ),
                                false,
                            )
                        } else {
                            match check_deletable_with_context(p, &safety_ctx) {
                                Ok(_) => (
                                    sz,
                                    mtime,
                                    (item.blocked_reason.clone(), None, None, None),
                                    false,
                                ),
                                Err(reason) => {
                                    let is_ex = reason.code == "user_excluded";
                                    if is_ex {
                                        excluded_by_rules_count += 1;
                                    }
                                    let hint = reason.resolved_remediation_hint();
                                    (
                                        sz,
                                        mtime,
                                        (
                                            Some(reason.message),
                                            Some(reason.code.to_string()),
                                            reason.offending_path,
                                            Some(hint),
                                        ),
                                        is_ex,
                                    )
                                }
                            }
                        }
                    }
                    _ => (
                        None,
                        None,
                        (item.blocked_reason.clone(), None, None, None),
                        false,
                    ),
                };

            let target = match item.action_kind.as_str() {
                "package_cache_cmd" => item.subcategory.clone(),
                "dism_cleanup" => "dism_start_component_cleanup".to_string(),
                _ => item.path.clone(),
            };

            planned_items.push(PlannedItem {
                id: item.id.clone(),
                kind: item.action_kind.clone(),
                label: item.label.clone(),
                target,
                size_mb: item.size_mb,
                reason: item.reason.clone(),
                risk: item.risk.clone(),
                category: format!("{}:{}", item.cleaner, item.subcategory),
                excluded_by_rule,
                exists_live: item.action_kind == "dism_cleanup"
                    || item.action_kind == "package_cache_cmd"
                    || item.action_kind == "pnputil_delete_driver"
                    || Path::new(&item.path).exists(),
                blocked_reason: blocked_meta.0,
                block_code: blocked_meta.1,
                offending_path: blocked_meta.2,
                remediation_hint: blocked_meta.3,
                snapshot_size_bytes: snap_sz,
                snapshot_mtime_secs: snap_mtime,
                duplicate_proof: None,
            });
        }
    }

    let section_name = format!("cleaners:{}", category.unwrap_or("all"));
    let stored = StoredPlan::new(
        plan_id.clone(),
        section_name.clone(),
        format!(
            "category={} min_age_days={:?}",
            category.unwrap_or("all"),
            opts.min_age_days
        ),
        planned_items,
        &safety_ctx,
    );
    let executable_count = stored
        .items
        .iter()
        .filter(|i| i.kind != "info" && i.blocked_reason.is_none())
        .count();
    let blocked_count = stored
        .items
        .iter()
        .filter(|i| i.blocked_reason.is_some())
        .count();

    let body = json!({
        "plan_id": plan_id,
        "section": section_name,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "executable_count": executable_count,
        "blocked_protected_count": blocked_count,
        "excluded_by_rules_count": excluded_by_rules_count,
        "total_cleanable_bytes": report.total_cleanable_bytes,
        "total_cleanable_mb": report.total_cleanable_mb,
        "items": stored.items,
        "reports": report.reports,
    });

    Ok((stored, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaners::ai_models::{scan_ai_models_with_roots, AiModelRoots};
    use crate::cleaners::compress::{
        preview_compress, validate_compress_target, verify_ntfs_filesystem_name,
    };
    use crate::cleaners::packages::{
        execute_allowlisted_package_cmd, scan_package_caches_with_specs, PackageCacheSpec,
    };
    use crate::cleaners::pro_apps::{
        scan_adobe_media_caches, scan_pro_app_project_roots, scan_revit_journals,
    };
    use crate::cleaners::windows::{
        scan_windows_cleaners_with_roots, WindowsCleanerRoots, DISM_COMMAND_PREVIEW,
    };
    use crate::safety::check_deletable;
    use std::env;
    use std::fs::{File, FileTimes};
    use std::time::Duration;

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "atlas_cleaners_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_with_age_days(path: &Path, data: &[u8], age_days: u64) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let file = File::create(path).unwrap();
        use std::io::Write as _;
        let mut f = file;
        f.write_all(data).unwrap();
        f.flush().unwrap();
        let target_time = SystemTime::now()
            .checked_sub(Duration::from_secs(age_days * 86_400 + 3600))
            .unwrap_or(UNIX_EPOCH);
        let times = FileTimes::new().set_modified(target_time);
        f.set_times(times).unwrap();
    }

    #[test]
    fn revit_backups_keep_newest_3_and_masters_stay_protected() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = make_temp_dir("revit");
        let master_rvt = root.join("tower.rvt");
        let master_rfa = root.join("door.rfa");
        let bad_3digit = root.join("tower.001.rvt");
        let bad_5digit = root.join("tower.00001.rvt");
        fs::write(&master_rvt, b"master rvt").unwrap();
        fs::write(&master_rfa, b"master rfa").unwrap();
        fs::write(&bad_3digit, b"not backup").unwrap();
        fs::write(&bad_5digit, b"not backup").unwrap();

        // 5 Revit model backups with staggered ages (0005 newest, 0001 oldest)
        for i in 1..=5u64 {
            let p = root.join(format!("tower.{:04}.rvt", i));
            write_with_age_days(&p, b"backup data", 10 - i);
        }
        // 4 Revit family backups (0004 newest, 0001 oldest)
        for i in 1..=4u64 {
            let p = root.join(format!("door.{:04}.rfa", i));
            write_with_age_days(&p, b"family backup", 10 - i);
        }

        // Safety gate: masters and non-4-digit patterns MUST remain strictly blocked
        assert_eq!(
            check_deletable(&master_rvt)
                .expect_err("master .rvt blocked")
                .code,
            "protected_pro_asset"
        );
        assert_eq!(
            check_deletable(&master_rfa)
                .expect_err("master .rfa blocked")
                .code,
            "protected_pro_asset"
        );
        assert_eq!(
            check_deletable(&bad_3digit)
                .expect_err("3-digit .rvt blocked")
                .code,
            "protected_pro_asset"
        );
        assert_eq!(
            check_deletable(&bad_5digit)
                .expect_err("5-digit .rvt blocked")
                .code,
            "protected_pro_asset"
        );

        // Exact *.NNNN.rvt / *.NNNN.rfa backup patterns are exempted in safety.rs
        assert!(
            check_deletable(&root.join("tower.0001.rvt")).is_ok(),
            "Revit backup *.NNNN.rvt must be exempted"
        );
        assert!(
            check_deletable(&root.join("door.0001.rfa")).is_ok(),
            "Revit family backup *.NNNN.rfa must be exempted"
        );

        // Scanner keeps newest 3 per model (so only 0001, 0002 for tower.rvt and 0001 for door.rfa)
        let items = scan_pro_app_project_roots(std::slice::from_ref(&root), 0, 3);
        let names: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
        assert_eq!(names.len(), 3, "Expected 3 older backups, got: {:?}", names);
        assert!(names.contains(&"tower.0001.rvt".to_string()));
        assert!(names.contains(&"tower.0002.rvt".to_string()));
        assert!(names.contains(&"door.0001.rfa".to_string()));
        assert!(!names.contains(&"tower.0003.rvt".to_string()));
        assert!(!names.contains(&"tower.0005.rvt".to_string()));
        assert!(!names.contains(&"tower.rvt".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn autocad_backups_require_newer_sibling_dwg() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = make_temp_dir("autocad");

        // Case 1: sibling .dwg is NEWER -> .bak, .sv$, .dwl, .dwl2 are cleanable; .dwg is protected
        let dwg_a = root.join("floorplan.dwg");
        write_with_age_days(&dwg_a, b"dwg master", 1);
        for ext in ["bak", "sv$", "dwl", "dwl2"] {
            write_with_age_days(&root.join(format!("floorplan.{}", ext)), b"cad junk", 5);
        }

        // Case 2: sibling .dwg is OLDER than .bak -> NOT cleanable
        write_with_age_days(&root.join("stale.dwg"), b"older dwg", 10);
        write_with_age_days(&root.join("stale.bak"), b"newer bak", 1);

        // Case 3: orphan .bak with no sibling .dwg -> NOT cleanable
        write_with_age_days(&root.join("orphan.bak"), b"orphan", 20);

        assert_eq!(
            check_deletable(&dwg_a)
                .expect_err("master .dwg blocked")
                .code,
            "protected_pro_asset"
        );
        assert!(check_deletable(&root.join("floorplan.bak")).is_ok());

        let items = scan_pro_app_project_roots(std::slice::from_ref(&root), 0, 3);
        let names: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
        assert_eq!(
            names.len(),
            4,
            "Expected 4 AutoCAD backups, got: {:?}",
            names
        );
        for ext in ["bak", "sv$", "dwl", "dwl2"] {
            assert!(names.contains(&format!("floorplan.{}", ext)));
        }
        assert!(!names.contains(&"stale.bak".to_string()));
        assert!(!names.contains(&"orphan.bak".to_string()));
        assert!(!names.contains(&"floorplan.dwg".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn blender_backups_exempt_blend1_to_blend32_and_protect_master() {
        let _bin = crate::safety::bin_fixture::capacity(1 << 40);
        let root = make_temp_dir("blender");
        let master = root.join("scene.blend");
        let b1 = root.join("scene.blend1");
        let b32 = root.join("scene.blend32");
        let b0 = root.join("scene.blend0");
        let b33 = root.join("scene.blend33");
        for p in [&master, &b1, &b32, &b0, &b33] {
            write_with_age_days(p, b"blender data", 5);
        }

        assert_eq!(
            check_deletable(&master)
                .expect_err("master .blend blocked")
                .code,
            "protected_pro_asset"
        );
        assert!(check_deletable(&b1).is_ok());
        assert!(check_deletable(&b32).is_ok());

        let items = scan_pro_app_project_roots(std::slice::from_ref(&root), 0, 3);
        let names: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
        assert_eq!(
            names.len(),
            2,
            "Expected .blend1 and .blend32, got: {:?}",
            names
        );
        assert!(names.contains(&"scene.blend1".to_string()));
        assert!(names.contains(&"scene.blend32".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn age_filter_applies_to_revit_journals_and_adobe_caches() {
        let root = make_temp_dir("age_filter");
        let jdir = root.join("Journals");
        let adir = root.join("MediaCache");
        write_with_age_days(&jdir.join("journal.0001.txt"), b"old journal", 45);
        write_with_age_days(&jdir.join("journal.0002.txt"), b"fresh journal", 5);

        write_with_age_days(&adir.join("old.cfa"), b"old media cache", 30);
        write_with_age_days(&adir.join("fresh.cfa"), b"fresh media cache", 2);
        // Even if a master .psd were inside a cache folder, it must never be listed
        write_with_age_days(&adir.join("master.psd"), b"psd master", 60);

        let j_items = scan_revit_journals(&[jdir], 30);
        assert_eq!(j_items.len(), 1);
        assert_eq!(j_items[0].label, "journal.0001.txt");

        let a_items = scan_adobe_media_caches(&[adir], 14);
        assert_eq!(a_items.len(), 1);
        assert_eq!(a_items[0].label, "old.cfa");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ai_models_are_always_advanced_never_preselected_and_respect_age_filter() {
        let root = make_temp_dir("ai_models");
        let ollama = root.join("ollama_models");
        let hf = root.join("hf_hub");
        let whisper = root.join("whisper");

        write_with_age_days(
            &ollama.join("blobs").join("sha256-oldmodel"),
            b"weights",
            40,
        );
        write_with_age_days(&ollama.join("blobs").join("sha256-newmodel"), b"weights", 2);
        write_with_age_days(
            &hf.join("models--meta-llama--Llama-3-8B")
                .join("model.safetensors"),
            b"weights",
            45,
        );
        write_with_age_days(&whisper.join("large-v3.pt"), b"weights", 60);

        let roots = AiModelRoots {
            ollama_models: Some(ollama),
            huggingface_hub: Some(hf),
            whisper_cache: Some(whisper),
            ..Default::default()
        };

        let report = scan_ai_models_with_roots(&roots, 30);
        assert_eq!(
            report.items.len(),
            3,
            "Fresh 2-day blob must be filtered out by min_age_days=30"
        );
        for item in &report.items {
            assert_eq!(item.risk, "advanced");
            assert!(!item.preselected, "AI models must NEVER be preselected");
            assert!(item.model_name.is_some());
            assert!(item.last_used.is_some());
        }
        assert!(report
            .items
            .iter()
            .any(|i| i.model_name.as_deref() == Some("meta-llama/Llama-3-8B")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn package_caches_fallback_and_command_allowlist() {
        let root = make_temp_dir("pkg_cache");
        let fake_gradle = root.join("gradle_caches");
        write_with_age_days(&fake_gradle.join("artifact.jar"), b"jar bytes", 20);

        let specs = vec![PackageCacheSpec {
            key: "gradle",
            display_name: "Gradle caches",
            candidate_dirs: vec![fake_gradle],
            detect_bin: None,
            command_preview: None,
            risk: "moderate",
        }];

        let rep = scan_package_caches_with_specs(&specs, 14);
        assert_eq!(rep.items.len(), 1);
        assert_eq!(rep.items[0].action_kind, "recycle_dir");
        assert!(!rep.items[0].preselected);

        // Non-allowlisted package command must be rejected
        let err = execute_allowlisted_package_cmd("malicious; del *")
            .expect_err("Non-allowlisted package command must be blocked");
        assert!(err.contains("Blocked"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_cleaners_report_hiberfil_pagefile_info_only_and_dism_preview() {
        let root = make_temp_dir("win_clean");
        let dumps = root.join("CrashDumps");
        write_with_age_days(&dumps.join("old.dmp"), b"crash dump", 15);
        write_with_age_days(&dumps.join("recent.dmp"), b"crash dump", 1);

        let hiber = root.join("hiberfil.sys");
        let page = root.join("pagefile.sys");
        fs::write(&hiber, vec![0u8; 4096]).unwrap();
        fs::write(&page, vec![0u8; 8192]).unwrap();

        let roots = WindowsCleanerRoots {
            crash_dump_dirs: vec![(dumps, false)],
            hiberfil_path: Some(hiber),
            pagefile_path: Some(page),
            include_dism: true,
            ..Default::default()
        };

        let rep = scan_windows_cleaners_with_roots(&roots, 7);
        assert_eq!(rep.info_items.len(), 2);
        for info in &rep.info_items {
            assert!(info.info_only);
            assert_eq!(info.action_kind, "info");
            assert!(!info.preselected);
        }

        let dism = rep
            .items
            .iter()
            .find(|i| i.subcategory == "dism_component_cleanup")
            .expect("DISM item present");
        assert_eq!(dism.command_preview.as_deref(), Some(DISM_COMMAND_PREVIEW));
        assert!(dism.requires_admin);
        assert!(!dism.preselected);

        let dump_items: Vec<_> = rep
            .items
            .iter()
            .filter(|i| i.subcategory == "crash_dumps")
            .collect();
        assert_eq!(dump_items.len(), 1);
        assert_eq!(dump_items[0].label, "old.dmp");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ntfs_compress_refuses_protected_roots_non_ntfs_and_previews_command() {
        // 1. Protected roots must be refused
        for protected in [r"C:\", r"C:\Windows", r"C:\Program Files"] {
            let err = validate_compress_target(Path::new(protected), None).expect_err(&format!(
                "Expected '{}' to be blocked for compression",
                protected
            ));
            assert!(
                matches!(
                    err.code,
                    "protected_drive_root" | "protected_system_path" | "protected_profile_root"
                ),
                "Unexpected code for '{}': {:?}",
                protected,
                err
            );
        }

        // 2. Non-NTFS volumes must be refused
        for bad_fs in [Some("FAT32"), Some("exFAT"), Some("ReFS"), None] {
            let err = verify_ntfs_filesystem_name(bad_fs, r"E:\")
                .expect_err("Non-NTFS volume must be refused");
            assert_eq!(err.code, "non_ntfs_volume");
        }
        assert_eq!(
            verify_ntfs_filesystem_name(Some("NTFS"), r"C:\").unwrap(),
            "NTFS"
        );

        // 3. Valid temp dir on NTFS produces command preview and estimated savings
        let root = make_temp_dir("compress_preview");
        let cold_dir = root.join("node_modules");
        // Write a 32 KiB repetitive JS file (compressible) aged 120 days
        let payload = "export const hello = 'world';\n".repeat(1200);
        write_with_age_days(&cold_dir.join("index.js"), payload.as_bytes(), 120);

        let prev =
            preview_compress(&cold_dir, 90, None).expect("Preview on temp NTFS dir should succeed");
        assert_eq!(prev.filesystem, "NTFS");
        assert!(prev.eligible_by_age);
        assert!(prev.estimated_saved_bytes > 0);
        assert!(prev.command_preview.contains("compact.exe /C /S:"));
        assert!(prev.command_preview.contains("/EXE:LZX"));
        assert!(prev.undo_command_preview.contains("compact.exe /U /S:"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn wsl_docker_vhdx_detector_is_read_only_and_safety_blocks_vhdx() {
        let root = make_temp_dir("vhdx_39");
        let wsl_vhdx = root
            .join("Packages")
            .join("CanonicalGroupLimited.Ubuntu_79rhkp1fndgsc")
            .join("LocalState")
            .join("ext4.vhdx");
        let docker_vhdx = root
            .join("Docker")
            .join("wsl")
            .join("disk")
            .join("docker_data.vhdx");
        write_with_age_days(&wsl_vhdx, &[0u8; 4096], 5);
        write_with_age_days(&docker_vhdx, &[0u8; 8192], 5);

        // Safety gate MUST strictly block .vhdx from deletion
        assert_eq!(
            check_deletable(&wsl_vhdx)
                .expect_err(".vhdx must be blocked")
                .code,
            "protected_virtual_disk"
        );
        assert_eq!(
            check_deletable(&docker_vhdx)
                .expect_err("docker_data.vhdx must be blocked")
                .code,
            "protected_virtual_disk"
        );

        let rep = crate::cleaners::dev_env::scan_wsl_docker_vhdx_with_roots(&[
            root.join("Packages"),
            root.join("Docker"),
        ]);
        assert!(
            rep.items.is_empty(),
            "VHDX files must NEVER appear in cleanable items"
        );
        assert_eq!(rep.info_items.len(), 2);
        for info in &rep.info_items {
            assert!(info.info_only);
            assert_eq!(info.action_kind, "info");
            let cmd = info
                .command_preview
                .as_deref()
                .expect("shrink guidance present");
            assert!(cmd.contains("wsl --shutdown"));
            assert!(cmd.contains("Optimize-VHD"));
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rules_engine_validates_builtin_packs_and_rejects_unsafe_rules() {
        use crate::cleaners::rules_engine::{
            builtin_rule_packs, parse_rule_pack, scan_rule_pack, validate_rule_pack,
            verify_rule_pack_str, BUILTIN_ELECTRON_PACK, BUILTIN_GAMING_LAUNCHERS_PACK,
            BUILTIN_GPU_SHADERS_PACK, BUILTIN_IDE_SDK_PACK,
        };
        use std::collections::HashMap;

        // All 5 built-in declarative TOML packs must parse and validate cleanly
        let packs = builtin_rule_packs();
        assert_eq!(packs.len(), 5);
        for p in &packs {
            assert!(
                validate_rule_pack(p).is_empty(),
                "Built-in pack '{}' failed validation: {:?}",
                p.name,
                validate_rule_pack(p)
            );
        }

        // Unsafe community TOML packs MUST be rejected by verify_rule_pack_str
        let unsafe_toml = r#"
[pack]
name = "bad-pack"
category = "bad"
description = "unsafe"

[[rule]]
id = "BAD-1"
app = "Evil"
subcategory = "evil"
paths = ["C:\\", "C:\\Windows\\System32", "%APPDATA%\\discord\\Cookies", "%USERPROFILE%"]
globs = ["*.jks", "*.rvt"]
risk = "safe"
action = "recycle"
"#;
        let bad_rep = verify_rule_pack_str(unsafe_toml, None);
        assert!(!bad_rep.ok);
        assert!(bad_rep.errors.len() >= 5);

        // Functional temp-dir verification for #40 (IDE/SDK), #44 (Electron), #47 (GPU), #64 (Launchers)
        let root = make_temp_dir("rules_55");
        let local = root.join("Local");
        let roaming = root.join("Roaming");
        let home = root.join("Home");

        // #40 IDE cache vs protected keystore
        write_with_age_days(
            &local
                .join("JetBrains")
                .join("RustRover2025")
                .join("caches")
                .join("index.dat"),
            b"jb cache",
            20,
        );
        write_with_age_days(
            &home.join(".android").join("cache").join("debug.keystore"),
            b"secret keystore",
            20,
        );
        write_with_age_days(
            &home.join(".android").join("cache").join("tmp.bin"),
            b"android cache",
            20,
        );

        // #44 Electron Discord Cache vs Cookies (auth must never be touched)
        write_with_age_days(
            &roaming.join("discord").join("Cache").join("f_0001"),
            b"cached img",
            10,
        );
        write_with_age_days(
            &roaming.join("discord").join("Cookies").join("Cookies"),
            b"auth token",
            10,
        );

        // #47 GPU shader cache
        write_with_age_days(
            &local.join("NVIDIA").join("DXCache").join("shader.bin"),
            b"shader",
            10,
        );

        // #64 Epic launcher cache
        write_with_age_days(
            &local
                .join("EpicGamesLauncher")
                .join("Saved")
                .join("webcache")
                .join("entry.dat"),
            b"epic cache",
            10,
        );

        let mut env_map = HashMap::new();
        env_map.insert("LOCALAPPDATA".into(), local.to_string_lossy().into());
        env_map.insert("APPDATA".into(), roaming.to_string_lossy().into());
        env_map.insert("USERPROFILE".into(), home.to_string_lossy().into());

        let ide_rep = scan_rule_pack(
            &parse_rule_pack(BUILTIN_IDE_SDK_PACK).unwrap(),
            &CleanerOptions::default(),
            Some(&env_map),
        );
        assert!(ide_rep.items.iter().any(|i| i.path.ends_with("index.dat")));
        assert!(ide_rep.items.iter().any(|i| i.path.ends_with("tmp.bin")));
        assert!(
            !ide_rep.items.iter().any(|i| i.path.contains(".keystore")),
            "Signing keystore must be excluded"
        );

        let elc_rep = scan_rule_pack(
            &parse_rule_pack(BUILTIN_ELECTRON_PACK).unwrap(),
            &CleanerOptions::default(),
            Some(&env_map),
        );
        assert_eq!(elc_rep.items.len(), 1);
        assert!(elc_rep.items[0].path.ends_with("f_0001"));

        let gpu_rep = scan_rule_pack(
            &parse_rule_pack(BUILTIN_GPU_SHADERS_PACK).unwrap(),
            &CleanerOptions::default(),
            Some(&env_map),
        );
        assert!(gpu_rep.items.iter().any(|i| i.path.ends_with("shader.bin")));
        assert!(gpu_rep
            .notes
            .iter()
            .any(|n| n.contains("rebuild compiled shaders")));

        let game_rep = scan_rule_pack(
            &parse_rule_pack(BUILTIN_GAMING_LAUNCHERS_PACK).unwrap(),
            &CleanerOptions::default(),
            Some(&env_map),
        );
        assert!(game_rep.items.iter().any(|i| i.path.ends_with("entry.dat")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn game_engine_caches_respect_dormancy_and_protect_source_assets() {
        let root = make_temp_dir("game_eng_41");

        // Dormant Unity project (30 days old) -> Library & Bee detected
        let dormant_unity = root.join("OldUnityGame");
        write_with_age_days(&dormant_unity.join("Assets").join("hero.cs"), b"code", 30);
        write_with_age_days(
            &dormant_unity
                .join("ProjectSettings")
                .join("ProjectVersion.txt"),
            b"2022",
            30,
        );
        write_with_age_days(
            &dormant_unity.join("Library").join("cache.db"),
            b"cache",
            30,
        );
        write_with_age_days(&dormant_unity.join("Bee").join("dag.bin"), b"bee", 30);

        // Active Godot project (1 day old) -> must NOT be flagged
        let active_godot = root.join("ActiveGodotGame");
        write_with_age_days(&active_godot.join("project.godot"), b"[application]", 1);
        write_with_age_days(
            &active_godot
                .join(".godot")
                .join("imported")
                .join("sprite.ctex"),
            b"tex",
            30,
        );

        // Dormant Unreal project (25 days old) -> DerivedDataCache detected
        let dormant_ue = root.join("OldUnrealGame");
        write_with_age_days(&dormant_ue.join("Game.uproject"), b"{}", 25);
        write_with_age_days(
            &dormant_ue.join("DerivedDataCache").join("ddc.pak"),
            b"ddc",
            25,
        );

        let rep = crate::cleaners::dev_env::scan_game_engine_caches_with_roots(
            std::slice::from_ref(&root),
            &[],
            14,
        );
        assert!(rep.items.iter().any(|i| i.subcategory == "unity_library"));
        assert!(rep.items.iter().any(|i| i.subcategory == "unity_bee"));
        assert!(rep.items.iter().any(|i| i.subcategory == "unreal_ddc"));
        assert!(
            !rep.items.iter().any(|i| i.path.contains("ActiveGodotGame")),
            "Active project (< 14d) must not be flagged"
        );
        assert!(!rep
            .items
            .iter()
            .any(|i| i.path.ends_with(".uproject") || i.path.contains("Assets")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bim_cad_expanded_rules_require_newer_primary_and_collab_age_30d() {
        let root = make_temp_dir("bim_42");

        // Primary newer than backup -> backup flagged
        write_with_age_days(&root.join("villa.3dmbak"), b"old rhino", 10);
        write_with_age_days(&root.join("villa.3dm"), b"new rhino", 1);

        write_with_age_days(&root.join("house.skb"), b"old skp", 10);
        write_with_age_days(&root.join("house.skp"), b"new skp", 1);

        write_with_age_days(&root.join("tower.bpn"), b"old archicad", 10);
        write_with_age_days(&root.join("tower.pln"), b"new archicad", 1);

        // Orphan backup (no primary sibling) -> MUST NOT be flagged
        write_with_age_days(&root.join("orphan.3dmbak"), b"orphan", 20);
        write_with_age_days(&root.join("orphan.skb"), b"orphan", 20);

        // Primary extensions (.3dm, .skp, .pln, .hip) strictly protected
        for ext in ["villa.3dm", "house.skp", "tower.pln"] {
            assert_eq!(
                check_deletable(&root.join(ext))
                    .expect_err("primary BIM model blocked")
                    .code,
                "protected_pro_asset"
            );
        }

        let items = scan_pro_app_project_roots(std::slice::from_ref(&root), 0, 3);
        let names: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(names.contains(&"villa.3dmbak"));
        assert!(names.contains(&"house.skb"));
        assert!(names.contains(&"tower.bpn"));
        assert!(!names.contains(&"orphan.3dmbak"));
        assert!(!names.contains(&"orphan.skb"));

        // Revit CollaborationCache 30-day floor
        let collab = root.join("CollaborationCache");
        write_with_age_days(&collab.join("old_cache.dat"), b"old", 45);
        write_with_age_days(&collab.join("recent_cache.dat"), b"recent", 10);
        let collab_items = crate::cleaners::pro_apps::scan_revit_collaboration_caches(&[collab], 5);
        assert_eq!(collab_items.len(), 1);
        assert_eq!(collab_items[0].label, "old_cache.dat");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ai_model_hygiene_detects_blake3_duplicates_orphans_and_hf_incomplete() {
        let root = make_temp_dir("ai_45");
        let ollama = root.join("ollama");
        let lm_studio = root.join("lmstudio");
        let hf = root.join("hf");

        // Identical weight duplicated across LM Studio and ComfyUI -> keep-at-least-one
        let weight_bytes = b"GGUF_FAKE_WEIGHTS_CONTENT_1234567890";
        write_with_age_days(&lm_studio.join("llama3.gguf"), weight_bytes, 5);
        write_with_age_days(
            &root.join("comfy").join("llama3_copy.gguf"),
            weight_bytes,
            5,
        );

        // Ollama manifest references sha256-aaaa, NOT sha256-bbbb (orphan)
        let manifest_path = ollama
            .join("manifests")
            .join("registry.ollama.ai")
            .join("library")
            .join("llama3")
            .join("latest");
        fs::create_dir_all(manifest_path.parent().unwrap()).unwrap();
        fs::write(&manifest_path, r#"{"layers":[{"digest":"sha256:aaaa"}]}"#).unwrap();
        write_with_age_days(&ollama.join("blobs").join("sha256-aaaa"), b"kept blob", 5);
        write_with_age_days(&ollama.join("blobs").join("sha256-bbbb"), b"orphan blob", 5);

        // HF .incomplete: 3-day-old flagged, 0-day fresh skipped
        write_with_age_days(
            &hf.join("models--org--repo")
                .join("blobs")
                .join("part1.incomplete"),
            b"partial",
            3,
        );
        fs::write(
            hf.join("models--org--repo")
                .join("blobs")
                .join("fresh.incomplete"),
            b"downloading",
        )
        .unwrap();

        let roots = AiModelRoots {
            ollama_models: Some(ollama),
            huggingface_hub: Some(hf),
            lm_studio_models: vec![lm_studio],
            comfyui_models: Some(root.join("comfy")),
            ..Default::default()
        };

        let items = crate::cleaners::ai_models::scan_ai_model_hygiene(&roots);
        let dups: Vec<_> = items
            .iter()
            .filter(|i| i.subcategory == "duplicate_model_weight")
            .collect();
        assert_eq!(dups.len(), 1, "Keep-at-least-one must leave 1 primary copy");

        let orphans: Vec<_> = items
            .iter()
            .filter(|i| i.subcategory == "ollama_orphaned_blob")
            .collect();
        assert_eq!(orphans.len(), 1);
        assert!(orphans[0].path.ends_with("sha256-bbbb"));

        let incs: Vec<_> = items
            .iter()
            .filter(|i| i.subcategory == "hf_incomplete_download")
            .collect();
        assert_eq!(incs.len(), 1);
        assert!(incs[0].path.ends_with("part1.incomplete"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn python_cuda_venv_and_comfyui_multi_install_auditor() {
        let root = make_temp_dir("py_46");
        let proj = root.join("dormant_ai_proj");
        write_with_age_days(&proj.join("train.py"), b"import torch", 30);
        write_with_age_days(&proj.join(".venv").join("pyvenv.cfg"), b"home = C:\\Py", 30);
        write_with_age_days(
            &proj
                .join(".venv")
                .join("Lib")
                .join("site-packages")
                .join("torch")
                .join("lib.dll"),
            &[0u8; 2048],
            30,
        );

        let comfy = root.join("ComfyUI-Installs");
        write_with_age_days(&comfy.join("v0.2.0").join("app.exe"), b"old", 60);
        write_with_age_days(&comfy.join("v0.3.0").join("app.exe"), b"new", 2);
        write_with_age_days(
            &comfy
                .join("ComfyUI-Shared")
                .join("models")
                .join("sdxl.safetensors"),
            b"weights",
            90,
        );

        let rep = crate::cleaners::dev_env::scan_python_cuda_and_comfyui_with_roots(
            std::slice::from_ref(&root),
            &[comfy],
            14,
        );
        assert!(rep
            .items
            .iter()
            .any(|i| i.subcategory == "python_cuda_venv"));
        let old_comfy: Vec<_> = rep
            .items
            .iter()
            .filter(|i| i.subcategory == "comfyui_old_install")
            .collect();
        assert_eq!(old_comfy.len(), 1);
        assert!(old_comfy[0].path.ends_with("v0.2.0"));
        assert!(!rep.items.iter().any(|i| i.path.contains("ComfyUI-Shared")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn steam_vdf_acf_parser_and_orphan_detection() {
        use crate::cleaners::steam::{
            parse_app_manifest_acf, parse_library_folders_vdf, scan_steam_libraries,
        };

        let vdf = r#"
"libraryfolders"
{
    "0"
    {
        "path"      "C:\\Program Files (x86)\\Steam"
    }
    "1"
    {
        "path"      "D:\\SteamLibrary"
    }
}
"#;
        let libs = parse_library_folders_vdf(vdf);
        assert_eq!(libs.len(), 2);
        assert_eq!(
            parse_app_manifest_acf("\"appid\"\t\"730\"").as_deref(),
            Some("730")
        );

        let root = make_temp_dir("steam_48");
        let sa = root.join("steamapps");
        fs::create_dir_all(&sa).unwrap();
        fs::write(
            sa.join("appmanifest_730.acf"),
            "\"AppState\"\n{\n\"appid\" \"730\"\n}",
        )
        .unwrap();
        // Installed 730 shader cache -> protected; uninstalled 999999 -> flagged
        write_with_age_days(
            &sa.join("shadercache").join("730").join("s.bin"),
            b"keep",
            5,
        );
        write_with_age_days(
            &sa.join("shadercache").join("999999").join("o.bin"),
            b"orphan",
            5,
        );
        write_with_age_days(
            &sa.join("workshop")
                .join("content")
                .join("888888")
                .join("mod.pak"),
            b"mod",
            5,
        );
        write_with_age_days(
            &sa.join("common")
                .join("CS2")
                .join("_CommonRedist")
                .join("vcredist.exe"),
            b"redist",
            5,
        );
        // userdata/ must NEVER be touched
        write_with_age_days(
            &root.join("userdata").join("12345").join("save.dat"),
            b"save",
            5,
        );

        let rep = scan_steam_libraries(std::slice::from_ref(&root), 0);
        assert_eq!(rep.items.len(), 3);
        assert!(!rep.items.iter().any(|i| i.path.contains("\\730")));
        assert!(!rep.items.iter().any(|i| i.path.contains("userdata")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn driver_store_pnputil_parser_locale_resilient_and_excludes_active() {
        use crate::cleaners::windows::{
            audit_driver_store_from_outputs, is_valid_oem_inf, parse_pnputil_enum_drivers,
        };

        assert!(is_valid_oem_inf("oem42.inf"));
        assert!(!is_valid_oem_inf("oem42.inf && del *"));
        assert!(!is_valid_oem_inf("ntoskrnl.exe"));

        // Simulated non-English (German) pnputil /enum-drivers output
        let drivers = r#"
Veröffentlichter Name:      oem10.inf
Ursprünglicher Name:        nv_dispig.inf
Anbietername:               NVIDIA
Klassenname:                Display
Klassen-GUID:               {4d36e968-e325-11ce-bfc1-08002be10318}
Treiberversion:             01/15/2025 32.0.15.6636

Veröffentlichter Name:      oem11.inf
Ursprünglicher Name:        nv_dispig.inf
Anbietername:               NVIDIA
Klassenname:                Display
Klassen-GUID:               {4d36e968-e325-11ce-bfc1-08002be10318}
Treiberversion:             03/20/2026 32.0.15.7200

Veröffentlichter Name:      oem12.inf
Ursprünglicher Name:        nv_dispig.inf
Anbietername:               NVIDIA
Klassenname:                Display
Klassen-GUID:               {4d36e968-e325-11ce-bfc1-08002be10318}
Treiberversion:             06/10/2024 31.0.15.5123
"#;
        // Suppose oem10.inf is still bound to an active device -> MUST NOT be flagged!
        let active_devices = "Driver Name: oem10.inf\nDriver Name: oem11.inf\n";

        let parsed = parse_pnputil_enum_drivers(drivers);
        assert_eq!(parsed.len(), 3);

        let rep = audit_driver_store_from_outputs(drivers, active_devices, None);
        assert_eq!(rep.items.len(), 1);
        assert_eq!(rep.items[0].path, "oem12.inf");
        assert_eq!(rep.items[0].risk, "advanced");
        assert!(!rep.items[0].preselected);
        assert_eq!(
            rep.items[0].command_preview.as_deref(),
            Some("pnputil /delete-driver oem12.inf")
        );
    }

    #[test]
    fn perceptual_dhash_phash_grouping_and_keep_at_least_one() {
        use crate::cleaners::perceptual::{
            dhash_from_luma, find_perceptual_groups, hamming_distance, phash_from_luma,
            scan_perceptual_similar_with_config, validate_perceptual_delete_selection,
            PerceptualAlgo, PerceptualConfig,
        };

        let root = make_temp_dir("perc_50");
        let write_gradient_pgm = |p: &Path, w: usize, h: usize, invert: bool| {
            let mut buf = format!("P5\n{} {}\n255\n", w, h).into_bytes();
            for y in 0..h {
                for x in 0..w {
                    let v = ((x * 255 / w.max(1)) as u8).saturating_add((y * 30 / h.max(1)) as u8);
                    buf.push(if invert { 255 - v } else { v });
                }
            }
            fs::write(p, buf).unwrap();
        };

        let img_hi = root.join("photo_hi.pgm");
        let img_lo = root.join("photo_lo.pgm");
        let img_diff = root.join("other.pgm");
        write_gradient_pgm(&img_hi, 32, 32, false);
        write_gradient_pgm(&img_lo, 16, 16, false);
        write_gradient_pgm(&img_diff, 32, 32, true);

        // Verify both dHash & pHash distinguish inverted gradient
        let luma_a: Vec<u8> = (0..1024).map(|i| ((i % 32) * 8) as u8).collect();
        let luma_b: Vec<u8> = luma_a.iter().map(|&v| 255 - v).collect();
        assert!(
            hamming_distance(
                dhash_from_luma(32, 32, &luma_a),
                dhash_from_luma(32, 32, &luma_b)
            ) > 20
        );
        assert!(
            hamming_distance(
                phash_from_luma(32, 32, &luma_a),
                phash_from_luma(32, 32, &luma_b)
            ) > 10
        );

        let cfg = PerceptualConfig {
            algorithm: PerceptualAlgo::DHash,
            max_distance: 8,
            include_videos: false,
        };
        let groups = find_perceptual_groups(std::slice::from_ref(&root), &cfg);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.len(), 2);

        // Keep-at-least-one invariant blocks deleting all members
        let all_paths: Vec<String> = groups[0].items.iter().map(|i| i.path.clone()).collect();
        assert!(validate_perceptual_delete_selection(&groups, &all_paths).is_err());
        assert!(validate_perceptual_delete_selection(&groups, &[all_paths[1].clone()]).is_ok());

        let rep = scan_perceptual_similar_with_config(std::slice::from_ref(&root), &cfg);
        assert_eq!(rep.items.len(), 1);
        assert_eq!(rep.info_items.len(), 1);
        assert!(rep.info_items[0].path.ends_with("photo_hi.pgm"));
        assert!(rep.items[0].path.ends_with("photo_lo.pgm"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hygiene_empty_folders_broken_shortcuts_and_zero_byte_sentinels() {
        use crate::cleaners::hygiene::{scan_hygiene_with_roots, scan_zero_byte_files_with_roots};

        let root = make_temp_dir("hyg_51_63");

        // Empty folder (should flag) vs excluded .git / OneDrive empty folders (must NOT flag)
        fs::create_dir_all(root.join("truly_empty").join("nested_empty")).unwrap();
        fs::create_dir_all(root.join("subrepo").join(".git")).unwrap();
        fs::create_dir_all(root.join("OneDrive")).unwrap();

        // Broken local .url shortcut (should flag) vs valid local .url vs UNC network .url (must skip)
        let valid_target = root.join("real.txt");
        fs::write(&valid_target, b"hello").unwrap();
        let missing_target = root.join("does_not_exist.txt");
        fs::write(
            root.join("broken.url"),
            format!(
                "[InternetShortcut]\nURL=file:///{}\n",
                missing_target.to_string_lossy().replace('\\', "/")
            ),
        )
        .unwrap();
        fs::write(
            root.join("valid.url"),
            format!(
                "[InternetShortcut]\nURL=file:///{}\n",
                valid_target.to_string_lossy().replace('\\', "/")
            ),
        )
        .unwrap();
        fs::write(
            root.join("network.url"),
            "[InternetShortcut]\nURL=file:////server/share/file.txt\n",
        )
        .unwrap();

        let hyg = scan_hygiene_with_roots(std::slice::from_ref(&root), 0);
        let empty_dirs: Vec<_> = hyg
            .items
            .iter()
            .filter(|i| i.subcategory == "empty_folder")
            .collect();
        assert_eq!(empty_dirs.len(), 1);
        assert!(empty_dirs[0].path.ends_with("truly_empty"));

        let broken_links: Vec<_> = hyg
            .items
            .iter()
            .filter(|i| i.subcategory == "broken_shortcut")
            .collect();
        assert_eq!(broken_links.len(), 1);
        assert_eq!(broken_links[0].label, "broken.url");

        // #63 Zero-byte files: flag corrupted.tmp, exclude sentinels (.gitkeep, __init__.py, .nomedia, Cargo.lock)
        fs::write(root.join("corrupted.tmp"), b"").unwrap();
        fs::write(root.join(".gitkeep"), b"").unwrap();
        fs::write(root.join("__init__.py"), b"").unwrap();
        fs::write(root.join(".nomedia"), b"").unwrap();
        fs::write(root.join("Cargo.lock"), b"").unwrap();

        let zb = scan_zero_byte_files_with_roots(std::slice::from_ref(&root), 0);
        assert_eq!(zb.items.len(), 1);
        assert_eq!(zb.items[0].label, "corrupted.tmp");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sys03_rules_engine_rejects_dangerous_wildcards_known_folders_and_system_roots() {
        use crate::cleaners::rules_engine::{
            builtin_rule_packs, parse_rule_pack, validate_rule_pack, verify_rule_pack_str,
        };

        // All built-in rule packs must continue to pass strict validation.
        let builtins = builtin_rule_packs();
        assert!(!builtins.is_empty());
        for pack in &builtins {
            let errs = validate_rule_pack(pack);
            assert!(
                errs.is_empty(),
                "Built-in pack '{}' failed validation: {:?}",
                pack.name,
                errs
            );
        }

        for bad_path in [
            r"C:\*",
            r"%USERPROFILE%\*",
            r"%USERPROFILE%\Documents",
            r"%USERPROFILE%\Documents\202*",
            r"%USERPROFILE%\Desktop\a*",
            r"%SystemDrive%\Windows",
            r"D:\Windows\Temp",
            r"\\server\share\cache",
        ] {
            let toml = format!(
                "[pack]\nname = \"BadPack\"\ncategory = \"custom\"\n\n[[rule]]\nid = \"BAD-1\"\napp = \"Bad\"\nsubcategory = \"bad\"\npaths = [\"{}\"]\nmin_age_days = 0\nrisk = \"safe\"\naction = \"recycle\"\nreason = \"test\"\n",
                bad_path.replace('\\', "\\\\")
            );
            let pack = parse_rule_pack(&toml).expect("valid TOML rule pack");
            let errs = validate_rule_pack(&pack);
            assert!(
                !errs.is_empty(),
                "Expected dangerous rule path '{}' to be rejected by validate_rule_pack",
                bad_path
            );
            let rep = verify_rule_pack_str(&toml, None);
            assert!(
                !rep.ok,
                "Expected dangerous rule path '{}' to be rejected",
                bad_path
            );
        }
    }

    #[test]
    fn sys08_driver_store_handles_dd_mm_yyyy_dates_and_numeric_oem_sorting() {
        use crate::cleaners::windows::audit_driver_store_from_outputs;

        let drivers = r#"
Veröffentlichter Name:      oem9.inf
Ursprünglicher Name:        nv_dispig.inf
Anbietername:               NVIDIA
Klassenname:                Display
Klassen-GUID:               {4d36e968-e325-11ce-bfc1-08002be10318}
Treiberversion:             15.01.2025 32.0.15.7200

Veröffentlichter Name:      oem100.inf
Ursprünglicher Name:        nv_dispig.inf
Anbietername:               NVIDIA
Klassenname:                Display
Klassen-GUID:               {4d36e968-e325-11ce-bfc1-08002be10318}
Treiberversion:             15.01.2025 32.0.15.7200

Veröffentlichter Name:      oem5.inf
Ursprünglicher Name:        nv_dispig.inf
Anbietername:               NVIDIA
Klassenname:                Display
Klassen-GUID:               {4d36e968-e325-11ce-bfc1-08002be10318}
Treiberversion:             20.03.2024 31.0.15.5100
"#;
        // Unrelated active driver so the fail-closed non-empty active check passes while
        // proving numeric sorting (100 > 9) keeps oem100.inf rather than lexicographical oem9.inf.
        let active = "Driver Name: oem1.inf\n";
        let rep = audit_driver_store_from_outputs(drivers, active, None);
        let flagged: Vec<&str> = rep.items.iter().map(|i| i.path.as_str()).collect();
        assert!(!flagged.contains(&"oem100.inf"));
        assert!(flagged.contains(&"oem9.inf"));
        assert!(flagged.contains(&"oem5.inf"));
    }

    #[test]
    fn sys09_hygiene_never_preselects_and_decodes_url_and_zero_unicode_lnk() {
        use crate::cleaners::hygiene::{
            parse_lnk_target_bytes, parse_url_local_target, scan_hygiene_with_roots,
        };

        // Percent-decoding for '#', '&', and spaces in .url shortcuts
        let decoded = parse_url_local_target(
            "[InternetShortcut]\nURL=file:///C:/Users/Dev/R%26D%20%231/notes.txt\n",
        );
        assert_eq!(decoded.as_deref(), Some(r"C:\Users\Dev\R&D #1\notes.txt"));

        // Synthetic MS-SHLLINK with LinkInfoHeaderSize=0x24, Unicode offsets=0, valid ANSI offset
        let mut lnk = vec![0u8; 0x4C];
        lnk[0..4].copy_from_slice(&0x0000_004Cu32.to_le_bytes());
        lnk[0x14..0x18].copy_from_slice(&0x02u32.to_le_bytes()); // HasLinkInfo only
        let ansi_target = b"C:\\Tools\\app.exe\0";
        let li_header_size: u32 = 0x24;
        let ansi_off: u32 = li_header_size;
        let li_size: u32 = li_header_size + ansi_target.len() as u32;
        let mut li = vec![0u8; li_header_size as usize];
        li[0x00..0x04].copy_from_slice(&li_size.to_le_bytes());
        li[0x04..0x08].copy_from_slice(&li_header_size.to_le_bytes());
        li[0x08..0x0C].copy_from_slice(&0x01u32.to_le_bytes()); // VolumeIDAndLocalBasePath
        li[0x10..0x14].copy_from_slice(&ansi_off.to_le_bytes()); // LocalBasePathOffset (ANSI)
                                                                 // 0x1C and 0x20 remain 0 (absent Unicode offsets) -> must fall back to ANSI
        lnk.extend_from_slice(&li);
        lnk.extend_from_slice(ansi_target);
        assert_eq!(
            parse_lnk_target_bytes(&lnk, None).as_deref(),
            Some(r"C:\Tools\app.exe")
        );

        // Hygiene items must never be preselected
        let root = make_temp_dir("sys09_hygiene");
        fs::create_dir_all(root.join("empty_one")).unwrap();
        let rep = scan_hygiene_with_roots(std::slice::from_ref(&root), 0);
        assert!(!rep.items.is_empty());
        assert!(rep.items.iter().all(|i| !i.preselected));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn packages_contract_standalone_recycle_dir_vs_hardlinked_info_and_dedup() {
        let root = make_temp_dir("pkg_contract");
        let npm_dir = root.join("npm-cache");
        let pip_dir = root.join("pip-cache");
        let yarn_dir = root.join("yarn-cache");
        let bun_dir = root.join("bun-cache");
        let poetry_dir = root.join("poetry-cache");
        let go_dir = root.join("go-cache");
        let pnpm_dir1 = root.join("pnpm-store-1");
        let pnpm_dir2 = root.join("pnpm-store-2");
        let conda_dir1 = root.join("conda-pkgs-1");
        let conda_dir2 = root.join("conda-pkgs-2");
        let uv_dir = root.join("uv-cache");

        for (dir, size) in [
            (&npm_dir, 100usize),
            (&pip_dir, 200),
            (&yarn_dir, 300),
            (&bun_dir, 400),
            (&poetry_dir, 500),
            (&go_dir, 600),
            (&pnpm_dir1, 1000),
            (&pnpm_dir2, 2000),
            (&conda_dir1, 3000),
            (&conda_dir2, 4000),
            (&uv_dir, 5000),
        ] {
            write_with_age_days(&dir.join("cached.dat"), &vec![b'x'; size], 30);
        }

        // Duplicate / case-variant candidate dir for npm must deduplicate to a single row.
        let npm_dup_case = PathBuf::from(npm_dir.to_string_lossy().to_uppercase());
        let specs = vec![
            PackageCacheSpec {
                key: "npm",
                display_name: "npm cache",
                candidate_dirs: vec![npm_dir.clone(), npm_dup_case],
                detect_bin: Some("npm"),
                command_preview: Some("npm cache clean --force"),
                risk: "safe",
            },
            PackageCacheSpec {
                key: "pip",
                display_name: "pip cache",
                candidate_dirs: vec![pip_dir],
                detect_bin: Some("pip"),
                command_preview: Some("pip cache purge"),
                risk: "safe",
            },
            PackageCacheSpec {
                key: "yarn",
                display_name: "Yarn cache",
                candidate_dirs: vec![yarn_dir],
                detect_bin: Some("yarn"),
                command_preview: Some("yarn cache clean"),
                risk: "safe",
            },
            PackageCacheSpec {
                key: "bun",
                display_name: "Bun install cache",
                candidate_dirs: vec![bun_dir],
                detect_bin: Some("bun"),
                command_preview: Some("bun pm cache rm"),
                risk: "safe",
            },
            PackageCacheSpec {
                key: "poetry",
                display_name: "Poetry cache",
                candidate_dirs: vec![poetry_dir],
                detect_bin: Some("poetry"),
                command_preview: Some("poetry cache clear . --all --no-interaction"),
                risk: "safe",
            },
            PackageCacheSpec {
                key: "go",
                display_name: "Go build/module cache",
                candidate_dirs: vec![go_dir],
                detect_bin: Some("go"),
                command_preview: Some("go clean -cache"),
                risk: "safe",
            },
            PackageCacheSpec {
                key: "pnpm",
                display_name: "pnpm store",
                candidate_dirs: vec![pnpm_dir1, pnpm_dir2],
                detect_bin: Some("pnpm"),
                command_preview: Some("pnpm store prune"),
                risk: "safe",
            },
            PackageCacheSpec {
                key: "conda",
                display_name: "Conda package cache",
                candidate_dirs: vec![conda_dir1, conda_dir2],
                detect_bin: Some("conda"),
                command_preview: Some("conda clean --packages --tarballs --yes"),
                risk: "safe",
            },
            PackageCacheSpec {
                key: "uv",
                display_name: "uv cache",
                candidate_dirs: vec![uv_dir],
                detect_bin: Some("uv"),
                command_preview: Some("uv cache prune"),
                risk: "safe",
            },
        ];

        let rep = scan_package_caches_with_specs(&specs, 14);

        // No package_cache_cmd items should ever be emitted.
        assert!(
            !rep.items
                .iter()
                .any(|i| i.action_kind == "package_cache_cmd"),
            "package_cache_cmd must never be emitted: {:?}",
            rep.items
        );

        // Standalone caches -> recycle_dir, info_only=false, preselected=true, command_preview kept
        for key in ["npm", "pip", "yarn", "bun", "poetry", "go"] {
            let matching: Vec<_> = rep.items.iter().filter(|i| i.subcategory == key).collect();
            assert_eq!(
                matching.len(),
                1,
                "Expected exactly 1 deduplicated item for '{}', got {}",
                key,
                matching.len()
            );
            let it = matching[0];
            assert_eq!(it.action_kind, "recycle_dir");
            assert!(!it.info_only);
            assert!(it.preselected);
            assert!(it.command_preview.is_some());
        }

        // Content-addressed / hardlinked stores -> single aggregated info row, info_only=true, preselected=false
        for (key, expected_bytes) in [("pnpm", 3000u64), ("conda", 7000u64), ("uv", 5000u64)] {
            let matching: Vec<_> = rep.items.iter().filter(|i| i.subcategory == key).collect();
            assert_eq!(
                matching.len(),
                1,
                "Expected 1 aggregated row for hardlinked store '{}', got {}",
                key,
                matching.len()
            );
            let it = matching[0];
            assert_eq!(it.action_kind, "info");
            assert!(it.info_only);
            assert!(!it.preselected);
            assert!(it.command_preview.is_some());
            assert_eq!(it.size_bytes, expected_bytes);
        }

        // total_cleanable_bytes must sum ONLY non-info_only standalone caches (100+200+300+400+500+600 = 2100)
        assert_eq!(rep.total_cleanable_bytes, 2100);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn packages_bat_and_cmd_resolution_prefers_windows_shims_and_executes_bat() {
        use crate::cleaners::packages::resolve_tool_in_paths;
        use std::os::windows::process::CommandExt;

        let root = make_temp_dir("pkg_bat_cmd");
        let bin_dir = root.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();

        // Simulate Node.js on Windows: extensionless POSIX `npm` script + Windows `npm.cmd`
        fs::write(bin_dir.join("npm"), b"#!/bin/sh\necho posix\n").unwrap();
        fs::write(bin_dir.join("npm.cmd"), b"@echo off\r\necho npm-cmd-ok\r\n").unwrap();
        // Simulate Conda `.bat` shim
        fs::write(
            bin_dir.join("conda.bat"),
            b"@echo off\r\necho conda-bat-ok\r\n",
        )
        .unwrap();
        // Simulate `.exe` taking priority over `.bat`
        fs::write(bin_dir.join("mytool.exe"), b"MZ").unwrap();
        fs::write(bin_dir.join("mytool.bat"), b"@echo off\r\n").unwrap();

        let path_var = env::join_paths([&bin_dir]).unwrap();
        assert_eq!(
            resolve_tool_in_paths("npm", &path_var),
            Some(bin_dir.join("npm.cmd"))
        );
        assert_eq!(
            resolve_tool_in_paths("npm.cmd", &path_var),
            Some(bin_dir.join("npm.cmd"))
        );
        let resolved_conda = resolve_tool_in_paths("conda", &path_var).expect("conda.bat resolved");
        assert_eq!(resolved_conda, bin_dir.join("conda.bat"));
        assert_eq!(
            resolve_tool_in_paths("mytool", &path_var),
            Some(bin_dir.join("mytool.exe"))
        );
        assert_eq!(resolve_tool_in_paths("nonexistent_xyz", &path_var), None);

        // Verify launching the resolved `.bat` path directly succeeds on Windows.
        let mut cmd = std::process::Command::new(&resolved_conda);
        cmd.creation_flags(0x0800_0000);
        let out = cmd.output().expect("resolved .bat shim should execute");
        assert!(out.status.success());
        assert!(decode_child_output(&out.stdout).contains("conda-bat-ok"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_driver_store_and_ai_models_exclude_info_only_from_total_cleanable_bytes() {
        use crate::cleaners::windows::audit_driver_store_from_outputs;

        let root = make_temp_dir("honest_totals");

        // 1. Windows cleaners: WU cache + Delivery Optimization + DISM are info_only; only crash dump is cleanable
        let wu = root.join("WU_Download");
        let do_cache = root.join("DO_Cache");
        let dumps = root.join("CrashDumps");
        write_with_age_days(&wu.join("update.cab"), &[0u8; 4096], 20);
        write_with_age_days(&do_cache.join("peer.bin"), &[0u8; 8192], 20);
        write_with_age_days(&dumps.join("app.dmp"), &[0u8; 1024], 20);

        let win_roots = WindowsCleanerRoots {
            wu_download_cache: Some(wu),
            delivery_optimization_caches: vec![do_cache],
            crash_dump_dirs: vec![(dumps, false)],
            include_dism: true,
            ..Default::default()
        };
        let win_rep = scan_windows_cleaners_with_roots(&win_roots, 7);
        for sub in [
            "windows_update_cache",
            "dism_component_cleanup",
            "delivery_optimization",
        ] {
            let it = win_rep
                .items
                .iter()
                .find(|i| i.subcategory == sub)
                .unwrap_or_else(|| panic!("expected item for {}", sub));
            assert_eq!(it.action_kind, "info", "{} must be info", sub);
            assert!(it.info_only, "{} must be info_only", sub);
            assert!(!it.preselected, "{} must not be preselected", sub);
            assert!(it.requires_admin, "{} must require admin", sub);
            assert!(
                it.command_preview.is_some(),
                "{} must keep command_preview",
                sub
            );
        }
        assert_eq!(
            win_rep.total_cleanable_bytes, 1024,
            "Only reversible crash dump bytes should count in total_cleanable_bytes"
        );

        // 2. DriverStore superseded driver -> info_only=true, action_kind="info", total_cleanable_bytes=0
        let repo = root.join("FileRepository");
        let drv_dir = repo.join("nv_dispig.inf_amd64_test");
        write_with_age_days(&drv_dir.join("nv.sys"), &[0u8; 2048], 20);
        let drivers = r#"
Published Name:      oem10.inf
Original Name:       nv_dispig.inf
Provider Name:       NVIDIA
Class Name:          Display
Class GUID:          {4d36e968-e325-11ce-bfc1-08002be10318}
Driver Version:      03/20/2026 32.0.15.7200

Published Name:      oem9.inf
Original Name:       nv_dispig.inf
Provider Name:       NVIDIA
Class Name:          Display
Class GUID:          {4d36e968-e325-11ce-bfc1-08002be10318}
Driver Version:      01/15/2025 31.0.15.5123
"#;
        let drv_rep =
            audit_driver_store_from_outputs(drivers, "Driver Name: oem10.inf\n", Some(&repo));
        assert_eq!(drv_rep.items.len(), 1);
        assert_eq!(drv_rep.items[0].action_kind, "info");
        assert!(drv_rep.items[0].info_only);
        assert!(!drv_rep.items[0].preselected);
        assert!(drv_rep.items[0].requires_admin);
        assert_eq!(drv_rep.items[0].size_bytes, 2048);
        assert_eq!(
            drv_rep.total_cleanable_bytes, 0,
            "info_only driver store rows must be excluded from total_cleanable_bytes"
        );

        // 3. AI models: Ollama blob (info_only=true) must be excluded from total_cleanable_bytes
        let ollama = root.join("ollama");
        let whisper = root.join("whisper");
        write_with_age_days(&ollama.join("blobs").join("sha256-big"), &[0u8; 5000], 45);
        write_with_age_days(&whisper.join("tiny.pt"), &[0u8; 1500], 45);
        let ai_rep = scan_ai_models_with_roots(
            &AiModelRoots {
                ollama_models: Some(ollama),
                whisper_cache: Some(whisper),
                ..Default::default()
            },
            30,
        );
        assert_eq!(ai_rep.items.len(), 2);
        assert_eq!(
            ai_rep.total_cleanable_bytes, 1500,
            "Ollama info_only blob must not inflate ai_models total_cleanable_bytes"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn revit_yearly_masters_without_sibling_master_are_never_flagged() {
        let root = make_temp_dir("revit_yearly_masters");

        // 5 yearly master Revit models with NO sibling `Tower.rvt` -> NEVER backups!
        for year in 2021..=2025u64 {
            write_with_age_days(
                &root.join(format!("Tower.{}.rvt", year)),
                b"yearly master model",
                (2030 - year) * 10,
            );
            write_with_age_days(
                &root.join(format!("Door.{}.rfa", year)),
                b"yearly master family",
                (2030 - year) * 10,
            );
        }

        // A directory named `Fake.rvt` does NOT count as a regular sibling master file.
        fs::create_dir_all(root.join("Fake.rvt")).unwrap();
        for i in 1..=5u64 {
            write_with_age_days(&root.join(format!("Fake.{:04}.rvt", i)), b"orphan", 20 - i);
        }

        // Backups OF `Tower.2025.rvt` (`Tower.2025.0001.rvt`..`0005.rvt`) DO have sibling `Tower.2025.rvt`.
        for i in 1..=5u64 {
            write_with_age_days(
                &root.join(format!("Tower.2025.{:04}.rvt", i)),
                b"backup of yearly master",
                10 - i,
            );
        }

        let items = scan_pro_app_project_roots(std::slice::from_ref(&root), 0, 3);
        let names: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            names.len(),
            2,
            "Only oldest 2 backups of Tower.2025.rvt should be flagged; got: {:?}",
            names
        );
        assert!(names.contains(&"Tower.2025.0001.rvt"));
        assert!(names.contains(&"Tower.2025.0002.rvt"));
        for year in 2021..=2025 {
            assert!(!names.contains(&format!("Tower.{}.rvt", year).as_str()));
            assert!(!names.contains(&format!("Door.{}.rfa", year).as_str()));
        }
        assert!(!names.iter().any(|n| n.starts_with("Fake.")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn decode_child_output_handles_utf8_bom_utf16_and_oem_codepages() {
        // Plain UTF-8 & UTF-8 with BOM
        assert_eq!(
            decode_child_output("Veröffentlichter".as_bytes()),
            "Veröffentlichter"
        );
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice("日本語テスト".as_bytes());
        assert_eq!(decode_child_output(&utf8_bom), "日本語テスト");

        // UTF-16LE with BOM
        let sample = "Veröffentlichter Name: oem12.inf\r\n";
        let mut utf16le_bom = vec![0xFF, 0xFE];
        for u in sample.encode_utf16() {
            utf16le_bom.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_child_output(&utf16le_bom), sample);

        // UTF-16BE with BOM
        let mut utf16be_bom = vec![0xFE, 0xFF];
        for u in sample.encode_utf16() {
            utf16be_bom.extend_from_slice(&u.to_be_bytes());
        }
        assert_eq!(decode_child_output(&utf16be_bom), sample);

        // BOM-less UTF-16LE (common from piped Windows system tools, including CJK lines ending in \r\n)
        let mut utf16le_raw = Vec::new();
        for u in sample.encode_utf16() {
            utf16le_raw.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_child_output(&utf16le_raw), sample);

        let jp_sample = "アクセスが拒否されました。\r\n";
        let mut jp_utf16le = Vec::new();
        for u in jp_sample.encode_utf16() {
            jp_utf16le.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_child_output(&jp_utf16le), jp_sample);

        // Even-length ASCII string with a single trailing NUL must NOT be mangled as UTF-16LE
        assert_eq!(decode_child_output(b"abc\0"), "abc\0");

        // Explicit Windows OEM (CP850) and ANSI (CP1252) decoding
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                decode_bytes_with_codepage(b"Ver\x94ffentlichter", 850, true).as_deref(),
                Some("Veröffentlichter")
            );
            assert_eq!(
                decode_bytes_with_codepage(b"Ver\xF6ffentlichter", 1252, true).as_deref(),
                Some("Veröffentlichter")
            );
        }
    }

    #[test]
    fn deduplicate_cleaner_reports_resolves_exact_and_ancestor_overlaps_a11() {
        let root = std::env::temp_dir().join(format!(
            "atlas_a11_dedup_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let parent_dir = root.join("DiscordCache");
        let child_file = parent_dir.join("data_0");
        fs::create_dir_all(&parent_dir).unwrap();
        fs::write(&child_file, vec![1u8; 4096]).unwrap();

        let make_item = |cleaner: &str, path: &Path, is_dir: bool, sz: u64| CleanerItem {
            id: "tmp".to_string(),
            cleaner: cleaner.to_string(),
            subcategory: "cache".to_string(),
            label: "cache".to_string(),
            path: path.to_string_lossy().to_string(),
            size_bytes: sz,
            size_mb: bytes_to_mb(sz),
            age_days: Some(10),
            last_used: None,
            risk: "safe".to_string(),
            preselected: true,
            action_kind: if is_dir {
                "recycle_dir".to_string()
            } else {
                "recycle_file".to_string()
            },
            command_preview: None,
            requires_admin: false,
            info_only: false,
            reason: "test".to_string(),
            blocked_reason: None,
            model_name: None,
            is_dir,
        };

        let mut reports = vec![
            CleanerScanReport {
                cleaner: "messaging".to_string(),
                min_age_days: 0,
                scanned_roots: vec![],
                total_cleanable_bytes: 4096,
                total_cleanable_mb: bytes_to_mb(4096),
                item_count: 1,
                items: vec![make_item("messaging", &parent_dir, true, 4096)],
                info_items: vec![],
                notes: vec![],
            },
            CleanerScanReport {
                cleaner: "electron".to_string(),
                min_age_days: 0,
                scanned_roots: vec![],
                total_cleanable_bytes: 8192,
                total_cleanable_mb: bytes_to_mb(8192),
                item_count: 2,
                items: vec![
                    make_item("electron", &parent_dir, true, 4096),
                    make_item("electron", &child_file, false, 4096),
                ],
                info_items: vec![],
                notes: vec![],
            },
        ];

        deduplicate_cleaner_reports(&mut reports);
        assert_eq!(reports[0].item_count, 1);
        assert_eq!(reports[0].total_cleanable_bytes, 4096);
        assert_eq!(reports[1].item_count, 0);
        assert_eq!(reports[1].total_cleanable_bytes, 0);

        // File-only deduplication must still recompute totals (no directory prefixes present).
        let mut file_only = vec![
            CleanerScanReport {
                cleaner: "a".to_string(),
                min_age_days: 0,
                scanned_roots: vec![],
                total_cleanable_bytes: 4096,
                total_cleanable_mb: bytes_to_mb(4096),
                item_count: 1,
                items: vec![make_item("a", &child_file, false, 4096)],
                info_items: vec![],
                notes: vec![],
            },
            CleanerScanReport {
                cleaner: "b".to_string(),
                min_age_days: 0,
                scanned_roots: vec![],
                total_cleanable_bytes: 4096,
                total_cleanable_mb: bytes_to_mb(4096),
                item_count: 1,
                items: vec![make_item("b", &child_file, false, 4096)],
                info_items: vec![],
                notes: vec![],
            },
        ];
        deduplicate_cleaner_reports(&mut file_only);
        assert_eq!(file_only[0].item_count, 1);
        assert_eq!(file_only[1].item_count, 0);
        assert_eq!(file_only[1].total_cleanable_bytes, 0);

        // A blocked parent directory must NOT suppress an executable unblocked child.
        let mut blocked_parent = make_item("a", &parent_dir, true, 4096);
        blocked_parent.blocked_reason = Some("blocked".to_string());
        let mut blocked_reports = vec![
            CleanerScanReport {
                cleaner: "a".to_string(),
                min_age_days: 0,
                scanned_roots: vec![],
                total_cleanable_bytes: 4096,
                total_cleanable_mb: bytes_to_mb(4096),
                item_count: 1,
                items: vec![blocked_parent],
                info_items: vec![],
                notes: vec![],
            },
            CleanerScanReport {
                cleaner: "b".to_string(),
                min_age_days: 0,
                scanned_roots: vec![],
                total_cleanable_bytes: 4096,
                total_cleanable_mb: bytes_to_mb(4096),
                item_count: 1,
                items: vec![make_item("b", &child_file, false, 4096)],
                info_items: vec![],
                notes: vec![],
            },
        ];
        deduplicate_cleaner_reports(&mut blocked_reports);
        assert_eq!(blocked_reports[1].item_count, 1);
        let _ = fs::remove_dir_all(&root);
    }
}
