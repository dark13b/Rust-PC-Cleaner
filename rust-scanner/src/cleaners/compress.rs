#[path = "game_compress.rs"]
pub mod game_compress;

use crate::action::query_volume_free_bytes;
use crate::cleaners::{
    age_days_from_unix_secs, bytes_to_mb, decode_child_output, now_unix_secs,
    system_time_to_unix_secs, unix_secs_to_rfc3339, CleanerItem, CleanerOptions, CleanerScanReport,
};
use crate::journal::{self, JournalRecord};
use crate::paths::resolve_data_dir_path;
use crate::platform::resolve_system32_exe;
use crate::safety::{
    canonicalize_with_winapi, check_path_syntactic, extract_volume_root, normalize_path_lower,
    BlockReason,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, SetLastError, NO_ERROR};
use windows::Win32::Storage::FileSystem::{
    GetCompressedFileSizeW, GetDriveTypeW, GetVolumeInformationW, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_REPARSE_POINT,
};

const FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG: u32 = 0x0040_0000;
const COMPACT_MAX_CMDLINE_CHARS: usize = 24_000;
const COMPACT_TIMEOUT: Duration = Duration::from_secs(600);
const SKIPPED_VIRTUAL_DISK_EXTS: &[&str] = &["vhdx", "avhdx", "vhd", "vmdk", "vdi"];

pub const DEFAULT_COMPRESS_MIN_AGE_DAYS: u64 = 90;
pub const ENTROPY_SAMPLE_MAX_BYTES: u64 = 10 * 1024 * 1024; // 10 MiB cap
const DRIVE_FIXED: u32 = 3;
const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_COMPRESS_WALK_ENTRIES: usize = 200_000;

/// Windows `compact.exe /EXE:<algo>` compression algorithm choices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompactAlgo {
    #[serde(rename = "XPRESS4K")]
    Xpress4k,
    #[serde(rename = "XPRESS8K")]
    Xpress8k,
    #[serde(rename = "XPRESS16K")]
    Xpress16k,
    #[default]
    #[serde(rename = "LZX")]
    Lzx,
}

pub type CompressionAlgo = CompactAlgo;

impl CompactAlgo {
    pub fn as_cli_flag(self) -> &'static str {
        match self {
            Self::Xpress4k => "XPRESS4K",
            Self::Xpress8k => "XPRESS8K",
            Self::Xpress16k => "XPRESS16K",
            Self::Lzx => "LZX",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_uppercase().as_str() {
            "XPRESS4K" | "X4K" => Ok(Self::Xpress4k),
            "XPRESS8K" | "X8K" => Ok(Self::Xpress8k),
            "XPRESS16K" | "X16K" => Ok(Self::Xpress16k),
            "LZX" => Ok(Self::Lzx),
            other => Err(format!(
                "Invalid compression algorithm '{other}'; expected XPRESS4K, XPRESS8K, XPRESS16K, or LZX"
            )),
        }
    }
}

/// Shannon entropy & compression-ratio estimate computed over up to 10 MiB of sampled bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EntropyEstimate {
    pub sampled_bytes: u64,
    /// Shannon entropy in bits per byte (`0.0` = uniform/highly compressible, `8.0` = random/incompressible).
    pub entropy_bits_per_byte: f64,
    /// Predicted output ratio (`0.0..=1.0`, lower means stronger compression savings).
    pub predicted_ratio: f64,
    /// Recommended algorithm (`"XPRESS4K"`, `"XPRESS8K"`, `"XPRESS16K"`, `"LZX"`, or `"NONE"`).
    pub recommended_algo: String,
    pub compressible: bool,
}

/// Computes Shannon entropy (`0.0..=8.0` bits/byte) from a 256-bucket histogram.
pub fn shannon_entropy_from_histogram(counts: &[u64; 256], total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let total_f = total as f64;
    let mut h = 0.0f64;
    for &c in counts {
        if c > 0 {
            let p = c as f64 / total_f;
            h -= p * p.log2();
        }
    }
    (h * 1000.0).round() / 1000.0
}

/// Contract-aligned entry point sampling up to 10 MiB across eligible non-placeholder files.
pub fn estimate_shannon_entropy(path: &Path) -> EntropyEstimate {
    estimate_folder_entropy(path)
}

/// Estimates Shannon entropy and predicted NTFS compression ratio by sampling up to 10 MiB
/// across files inside `dir` (never reading cloud placeholders or virtual disks).
pub fn estimate_folder_entropy(dir: &Path) -> EntropyEstimate {
    use std::io::Read;
    let mut counts = [0u64; 256];
    let mut sampled = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    let mut stack = vec![dir.to_path_buf()];

    while let Some(cur) = stack.pop() {
        if sampled >= ENTROPY_SAMPLE_MAX_BYTES {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            continue;
        };
        let attrs = meta.file_attributes();
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 || is_cloud_placeholder_attr(attrs) {
            continue;
        }
        if meta.is_file() {
            if !is_virtual_disk_file(&cur) && meta.len() > 0 {
                if let Ok(mut f) = fs::File::open(&cur) {
                    let budget = (ENTROPY_SAMPLE_MAX_BYTES - sampled).min(1024 * 1024);
                    let mut read_this = 0u64;
                    while read_this < budget {
                        let want = (budget - read_this).min(buf.len() as u64) as usize;
                        let Ok(n) = f.read(&mut buf[..want]) else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        for &b in &buf[..n] {
                            counts[usize::from(b)] += 1;
                        }
                        read_this += n as u64;
                        sampled += n as u64;
                    }
                }
            }
            continue;
        }
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in rd.flatten() {
            if sampled >= ENTROPY_SAMPLE_MAX_BYTES {
                break;
            }
            let p = entry.path();
            stack.push(p);
        }
    }

    estimate_from_histogram(&counts, sampled)
}

/// Converts a byte histogram into an `EntropyEstimate` with algorithm guidance.
pub fn estimate_from_histogram(counts: &[u64; 256], sampled_bytes: u64) -> EntropyEstimate {
    let h = shannon_entropy_from_histogram(counts, sampled_bytes);
    let predicted_ratio = if sampled_bytes == 0 {
        1.0
    } else {
        ((h / 8.0) * 1.06).clamp(0.05, 1.0)
    };
    let predicted_ratio_rounded = (predicted_ratio * 1000.0).round() / 1000.0;
    let (compressible, recommended_algo) = if sampled_bytes == 0 || h >= 7.5 {
        (false, "NONE".to_string())
    } else if h >= 6.8 {
        (true, "XPRESS4K".to_string())
    } else if h >= 5.5 {
        (true, "XPRESS8K".to_string())
    } else if h >= 4.0 {
        (true, "XPRESS16K".to_string())
    } else {
        (true, "LZX".to_string())
    };

    EntropyEstimate {
        sampled_bytes,
        entropy_bits_per_byte: h,
        predicted_ratio: predicted_ratio_rounded,
        recommended_algo,
        compressible,
    }
}

/// Extensions that are already compressed and will not benefit from NTFS LZX compression.
const ALREADY_COMPRESSED_EXTS: &[&str] = &[
    "zip", "7z", "rar", "gz", "bz2", "xz", "zst", "lz4", "br", "jpg", "jpeg", "png", "webp",
    "avif", "heic", "mp4", "mkv", "mov", "avi", "webm", "mp3", "aac", "ogg", "flac", "opus",
    "woff2", "pdf", "docx", "xlsx", "pptx", "jar", "apk", "nupkg", "whl",
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompressPreview {
    pub path: String,
    pub canonical_path: String,
    pub volume_root: String,
    pub filesystem: String,
    pub min_age_days: u64,
    pub age_days: Option<u64>,
    pub last_used: Option<String>,
    pub file_count: usize,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub estimated_saved_bytes: u64,
    pub estimated_saved_mb: f64,
    pub command_preview: String,
    pub undo_command_preview: String,
    pub eligible_by_age: bool,
    #[serde(default)]
    pub algorithm: String,
    #[serde(default)]
    pub inventory_truncated: bool,
    #[serde(default)]
    pub unreadable_entries: usize,
    #[serde(default)]
    pub skipped_cloud_placeholders: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entropy: Option<EntropyEstimate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompressExecutionResult {
    pub ok: bool,
    #[serde(default)]
    pub unchanged: bool,
    pub session_id: String,
    pub path: String,
    pub command: String,
    pub allocated_before_bytes: u64,
    pub allocated_after_bytes: u64,
    pub measured_saved_bytes: u64,
    pub measured_saved_mb: f64,
    pub volume_free_delta_bytes: u64,
    #[serde(default)]
    pub skipped_cloud_placeholders: usize,
    pub message: String,
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Queries the volume filesystem name (e.g. `"NTFS"`, `"FAT32"`, `"exFAT"`, `"ReFS"`)
/// via Win32 `GetVolumeInformationW`.
pub fn query_volume_filesystem(volume_root: &str) -> Option<String> {
    let wide = to_wide_null(OsStr::new(volume_root));
    let mut fs_name_buf = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(wide.as_ptr()),
            None,
            None,
            None,
            None,
            Some(&mut fs_name_buf),
        )
    };
    if ok.is_err() {
        return None;
    }
    let len = fs_name_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(fs_name_buf.len());
    let name = String::from_utf16_lossy(&fs_name_buf[..len]);
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Pure helper to validate filesystem name for NTFS compression (unit-testable without non-NTFS hardware).
pub fn verify_ntfs_filesystem_name(
    fs_name: Option<&str>,
    volume_root: &str,
) -> Result<String, BlockReason> {
    match fs_name {
        Some(name) if name.eq_ignore_ascii_case("NTFS") => Ok(name.to_uppercase()),
        Some(other) => Err(BlockReason::new(
            "non_ntfs_volume",
            format!(
                "Volume '{}' uses '{}' instead of NTFS — compact.exe /EXE:LZX requires an NTFS volume",
                volume_root, other
            ),
        )),
        None => Err(BlockReason::new(
            "non_ntfs_volume",
            format!(
                "Cannot determine filesystem for volume '{}' (fail-closed; NTFS required)",
                volume_root
            ),
        )),
    }
}

/// Validates that `path` is safe to compress or decompress:
/// - Not empty, no traversal, not a protected system/profile/known/AI-agent root
/// - Exists, is a directory, and is not a reparse point / junction
/// - Canonicalizes via `GetFinalPathNameByHandleW` and re-checks protected rules + user exclusions
/// - Fixed local drive (`DRIVE_FIXED`)
/// - NTFS filesystem (`GetVolumeInformationW`)
pub fn validate_compress_target(
    path: &Path,
    data_dir: Option<&Path>,
) -> Result<(PathBuf, String, String), BlockReason> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(BlockReason::new("empty_path", "Empty Path"));
    }

    if let Some(reason) = check_path_syntactic(trimmed) {
        return Err(reason);
    }

    let sym_meta = fs::symlink_metadata(path).map_err(|e| {
        BlockReason::new(
            "not_found_or_inaccessible",
            format!("Folder does not exist or cannot be accessed: {}", e),
        )
    })?;
    if (sym_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return Err(BlockReason::new(
            "reparse_point",
            "Reparse point / junction / symlink cannot be compressed",
        ));
    }
    if !sym_meta.is_dir() {
        return Err(BlockReason::new(
            "not_a_directory",
            "NTFS folder compression target must be a directory",
        ));
    }

    let canonical = canonicalize_with_winapi(path)?;
    let canon_str = canonical.to_string_lossy().to_string();
    if let Some(reason) = check_path_syntactic(&canon_str) {
        return Err(reason);
    }

    // Enforce user exclusions from settings.json if data_dir provided
    if let Some(dd) = data_dir {
        crate::settings::check_user_exclusions(&canonical, dd)?;
    }

    let canon_norm = normalize_path_lower(&canon_str);
    let volume_root = extract_volume_root(&canon_norm).ok_or_else(|| {
        BlockReason::new(
            "non_ntfs_volume",
            "UNC or non-local path cannot be compressed with NTFS LZX",
        )
    })?;

    let wide_vol = to_wide_null(OsStr::new(&volume_root));
    let dtype = unsafe { GetDriveTypeW(PCWSTR(wide_vol.as_ptr())) };
    if dtype != DRIVE_FIXED {
        return Err(BlockReason::new(
            "non_fixed_drive",
            format!(
                "Volume '{}' is not a fixed local drive (type={}); refusing NTFS compression",
                volume_root, dtype
            ),
        ));
    }

    let fs_name = query_volume_filesystem(&volume_root);
    let verified_fs = verify_ntfs_filesystem_name(fs_name.as_deref(), &volume_root)?;

    Ok((canonical, volume_root, verified_fs))
}

/// Returns true if file attributes indicate a cloud placeholder or offline file
/// (OneDrive / iCloud / Dropbox) that must not be hydrated during compression.
pub fn is_cloud_placeholder_attr(attrs: u32) -> bool {
    (attrs
        & (FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG))
        != 0
}

/// Pure 64-bit size combiner for `GetCompressedFileSizeW`, disambiguating a valid
/// `u32::MAX` low dword (>= 4 GiB boundary) from an actual Win32 error via `GetLastError`.
pub fn combine_compressed_file_size(low: u32, high: u32, last_error: u32, logical_len: u64) -> u64 {
    if low == u32::MAX && last_error != NO_ERROR.0 {
        logical_len
    } else {
        ((high as u64) << 32) | (low as u64)
    }
}

/// Queries actual on-disk allocated bytes for a single file via `GetCompressedFileSizeW`.
fn file_allocated_bytes(path: &Path, logical_len: u64) -> u64 {
    let wide = to_wide_null(path.as_os_str());
    let mut high: u32 = 0;
    let (low, last_err) = unsafe {
        SetLastError(NO_ERROR);
        let lo = GetCompressedFileSizeW(PCWSTR(wide.as_ptr()), Some(&mut high));
        let err = if lo == u32::MAX {
            GetLastError().0
        } else {
            NO_ERROR.0
        };
        (lo, err)
    };
    combine_compressed_file_size(low, high, last_err, logical_len)
}

#[derive(Default)]
struct FolderCompressionStats {
    file_count: usize,
    logical_bytes: u64,
    allocated_bytes: u64,
    estimated_saved_bytes: u64,
    newest_mtime: Option<u64>,
    skipped_cloud_placeholders: usize,
    skipped_virtual_disks: usize,
    skipped_reparse_points: usize,
    skipped_protected_files: usize,
    inventory_truncated: bool,
    unreadable_entries: usize,
    compressible_files: Vec<PathBuf>,
}

impl FolderCompressionStats {
    fn requires_file_batching(&self) -> bool {
        self.skipped_cloud_placeholders > 0
            || self.skipped_virtual_disks > 0
            || self.skipped_reparse_points > 0
            || self.skipped_protected_files > 0
            || self.inventory_truncated
            || self.unreadable_entries > 0
    }
}

fn is_virtual_disk_file(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|ext| SKIPPED_VIRTUAL_DISK_EXTS.contains(&ext.as_str()))
}

/// Walks a directory (without crossing reparse points, compressing virtual disks, or hydrating
/// cloud placeholders) to measure compression stats and optionally collect eligible files.
fn measure_folder_compression_stats(
    dir: &Path,
    collect_files: bool,
    data_dir: Option<&Path>,
) -> FolderCompressionStats {
    let mut stack = vec![dir.to_path_buf()];
    let mut stats = FolderCompressionStats::default();
    let mut seen = 0usize;

    while let Some(cur) = stack.pop() {
        if seen > MAX_COMPRESS_WALK_ENTRIES {
            stats.inventory_truncated = true;
            break;
        }
        let Ok(rd) = fs::read_dir(&cur) else {
            stats.unreadable_entries += 1;
            continue;
        };
        for entry in rd {
            let Ok(entry) = entry else {
                stats.unreadable_entries += 1;
                continue;
            };
            seen += 1;
            if seen > MAX_COMPRESS_WALK_ENTRIES {
                stats.inventory_truncated = true;
                break;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                stats.unreadable_entries += 1;
                continue;
            };
            let attrs = meta.file_attributes();
            if (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                stats.skipped_reparse_points += 1;
                continue;
            }
            if is_cloud_placeholder_attr(attrs) {
                stats.skipped_cloud_placeholders += 1;
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
                continue;
            }
            if is_virtual_disk_file(&p) {
                stats.skipped_virtual_disks += 1;
                continue;
            }
            // Individual per-file safety validation so fallback file-batching never passes
            // protected or user-excluded files to compact.exe (A23).
            let p_str = p.to_string_lossy();
            let file_blocked = check_path_syntactic(&p_str).is_some()
                || data_dir
                    .is_some_and(|dd| crate::settings::check_user_exclusions(&p, dd).is_err());
            if file_blocked {
                stats.skipped_protected_files += 1;
                continue;
            }
            if let Some(mt) = meta.modified().ok().and_then(system_time_to_unix_secs) {
                stats.newest_mtime = Some(stats.newest_mtime.map_or(mt, |prev| prev.max(mt)));
            }

            stats.file_count += 1;
            let lsz = meta.len();
            let asz = file_allocated_bytes(&p, lsz);
            stats.logical_bytes = stats.logical_bytes.saturating_add(lsz);
            stats.allocated_bytes = stats.allocated_bytes.saturating_add(asz);

            if collect_files {
                stats.compressible_files.push(p.clone());
            }

            // Estimate additional LZX savings only for files not already compressed on disk
            // and not already in a compressed container format.
            if lsz >= 4096 && asz >= lsz {
                let ext = p
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                if !ALREADY_COMPRESSED_EXTS.contains(&ext.as_str()) {
                    // Conservative 35% estimate for source/JS/JSON/text/binary code assets
                    stats.estimated_saved_bytes =
                        stats.estimated_saved_bytes.saturating_add((lsz * 35) / 100);
                }
            }
        }
    }

    if stats.newest_mtime.is_none() {
        stats.newest_mtime = fs::symlink_metadata(dir)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(system_time_to_unix_secs);
    }

    stats
}

pub fn format_compress_command(canonical_path: &Path) -> String {
    format_compress_command_with_algo(canonical_path, CompressionAlgo::Lzx)
}

pub fn format_compress_command_with_algo(canonical_path: &Path, algo: CompressionAlgo) -> String {
    format!(
        "compact.exe /C /S:\"{}\" /EXE:{} /I /Q",
        canonical_path.to_string_lossy(),
        algo.as_cli_flag()
    )
}

pub fn format_decompress_command(canonical_path: &Path) -> String {
    format!(
        "compact.exe /U /S:\"{}\" /I /Q",
        canonical_path.to_string_lossy()
    )
}

/// Builds a read-only preview of NTFS LZX compression for `path` (WS12 #12).
pub fn preview_compress(
    path: &Path,
    min_age_days: u64,
    data_dir: Option<&Path>,
) -> Result<CompressPreview, BlockReason> {
    preview_compress_with_algo(path, min_age_days, data_dir, CompressionAlgo::Lzx)
}

/// Builds a read-only preview with explicit `CompressionAlgo` and Shannon entropy estimate.
pub fn preview_compress_with_algo(
    path: &Path,
    min_age_days: u64,
    data_dir: Option<&Path>,
    algo: CompressionAlgo,
) -> Result<CompressPreview, BlockReason> {
    let (canonical, volume_root, filesystem) = validate_compress_target(path, data_dir)?;
    let stats = measure_folder_compression_stats(&canonical, false, data_dir);
    let entropy = estimate_folder_entropy(&canonical);
    let now_secs = now_unix_secs();
    let age_days = stats
        .newest_mtime
        .map(|m| age_days_from_unix_secs(m, now_secs));
    let eligible_by_age = age_days.unwrap_or(0) >= min_age_days;

    Ok(CompressPreview {
        path: path.to_string_lossy().to_string(),
        canonical_path: canonical.to_string_lossy().to_string(),
        volume_root,
        filesystem,
        min_age_days,
        age_days,
        last_used: stats.newest_mtime.and_then(unix_secs_to_rfc3339),
        file_count: stats.file_count,
        logical_bytes: stats.logical_bytes,
        allocated_bytes: stats.allocated_bytes,
        estimated_saved_bytes: stats.estimated_saved_bytes,
        estimated_saved_mb: bytes_to_mb(stats.estimated_saved_bytes),
        command_preview: format_compress_command_with_algo(&canonical, algo),
        undo_command_preview: format_decompress_command(&canonical),
        eligible_by_age,
        algorithm: algo.as_cli_flag().to_string(),
        inventory_truncated: stats.inventory_truncated,
        unreadable_entries: stats.unreadable_entries,
        skipped_cloud_placeholders: stats.skipped_cloud_placeholders,
        entropy: Some(entropy),
    })
}

/// Partitions file paths into batches whose combined Windows command-line length stays
/// strictly below `COMPACT_MAX_CMDLINE_CHARS` (well under Win32's 32,767-char limit — SYS-07).
fn batch_paths_by_cmdline_budget(files: &[PathBuf], budget_chars: usize) -> Vec<&[PathBuf]> {
    let mut batches = Vec::new();
    let mut start = 0usize;
    let mut used = 0usize;
    for (idx, path) in files.iter().enumerate() {
        let len = path.as_os_str().encode_wide().count() + 3; // quotes + space
        if idx > start && used.saturating_add(len) > budget_chars {
            batches.push(&files[start..idx]);
            start = idx;
            used = len;
        } else {
            used = used.saturating_add(len);
        }
    }
    if start < files.len() {
        batches.push(&files[start..]);
    }
    batches
}

enum CompactRunOutcome {
    NoOp,
    Output(std::process::Output),
}

/// Runs `compact.exe` either on the whole directory (when no cloud placeholders, virtual disks,
/// or nested reparse points exist) or on explicit safe file batches bounded by cmdline length.
fn run_compact_mode(
    canonical: &Path,
    stats: &FolderCompressionStats,
    compress: bool,
    algo: CompressionAlgo,
) -> Result<CompactRunOutcome, std::io::Error> {
    let compact_exe = resolve_system32_exe("compact.exe");
    let exe_flag = format!("/EXE:{}", algo.as_cli_flag());
    let requires_file_batching = stats.requires_file_batching();

    if !requires_file_batching {
        let s_arg = format!("/S:{}", canonical.to_string_lossy());
        let mut cmd = Command::new(&compact_exe);
        if compress {
            cmd.args(["/C", &s_arg, &exe_flag, "/I", "/Q"]);
        } else {
            cmd.args(["/U", &s_arg, "/I", "/Q"]);
        }
        cmd.creation_flags(CREATE_NO_WINDOW);
        let out = crate::project_guard::run_command_with_timeout(&mut cmd, COMPACT_TIMEOUT)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "compact.exe timed out or failed to spawn",
                )
            })?;
        return Ok(CompactRunOutcome::Output(out));
    }

    if stats.compressible_files.is_empty() {
        return Ok(CompactRunOutcome::NoOp);
    }

    let mut last_out = None;
    for chunk in batch_paths_by_cmdline_budget(&stats.compressible_files, COMPACT_MAX_CMDLINE_CHARS)
    {
        let mut cmd = Command::new(&compact_exe);
        if compress {
            cmd.args(["/C", &exe_flag, "/I", "/Q"]);
        } else {
            cmd.args(["/U", "/I", "/Q"]);
        }
        cmd.args(chunk).creation_flags(CREATE_NO_WINDOW);
        let out = crate::project_guard::run_command_with_timeout(&mut cmd, COMPACT_TIMEOUT)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "compact.exe batch timed out or failed to spawn",
                )
            })?;
        if !out.status.success() {
            return Ok(CompactRunOutcome::Output(out));
        }
        last_out = Some(out);
    }
    Ok(match last_out {
        Some(o) => CompactRunOutcome::Output(o),
        None => CompactRunOutcome::NoOp,
    })
}

/// Executes `compact.exe /C /S:<path> /EXE:LZX /I /Q` after re-validating safety & NTFS,
/// measures actual allocated-size delta before/after, and appends a record to `journal.jsonl`.
pub fn execute_compress(
    path: &Path,
    data_dir: Option<&Path>,
    plan_id: Option<&str>,
) -> Result<CompressExecutionResult, BlockReason> {
    execute_compress_with_algo(path, data_dir, plan_id, CompressionAlgo::Lzx)
}

/// Executes `compact.exe` with the chosen `CompressionAlgo` (`XPRESS4K`/`XPRESS8K`/`XPRESS16K`/`LZX`).
pub fn execute_compress_with_algo(
    path: &Path,
    data_dir: Option<&Path>,
    plan_id: Option<&str>,
    algo: CompressionAlgo,
) -> Result<CompressExecutionResult, BlockReason> {
    let (canonical, volume_root, _fs) = validate_compress_target(path, data_dir)?;
    let session_id = journal::new_session_id();
    let cmd_preview = format_compress_command_with_algo(&canonical, algo);

    let before_stats = measure_folder_compression_stats(&canonical, true, data_dir);
    let allocated_before = before_stats.allocated_bytes;
    let skipped_cloud = before_stats.skipped_cloud_placeholders;
    let vol_free_before = query_volume_free_bytes(&volume_root).unwrap_or(0);

    let out = run_compact_mode(&canonical, &before_stats, true, algo);

    match out {
        Ok(CompactRunOutcome::NoOp) => Ok(CompressExecutionResult {
            ok: false,
            unchanged: true,
            session_id,
            path: canonical.to_string_lossy().to_string(),
            command: cmd_preview,
            allocated_before_bytes: allocated_before,
            allocated_after_bytes: allocated_before,
            measured_saved_bytes: 0,
            measured_saved_mb: 0.0,
            volume_free_delta_bytes: 0,
            skipped_cloud_placeholders: skipped_cloud,
            message: format!(
                "No eligible local non-virtual-disk files to compress (skipped {} cloud placeholder(s), {} virtual disk(s))",
                skipped_cloud, before_stats.skipped_virtual_disks
            ),
        }),
        Ok(CompactRunOutcome::Output(o)) if o.status.success() => {
            let after_stats = measure_folder_compression_stats(&canonical, false, data_dir);
            let allocated_after = after_stats.allocated_bytes;
            let vol_free_after = query_volume_free_bytes(&volume_root).unwrap_or(vol_free_before);
            let measured_saved_bytes = allocated_before.saturating_sub(allocated_after);
            let volume_free_delta_bytes = vol_free_after.saturating_sub(vol_free_before);

            if let Some(dir) = data_dir {
                let _ = journal::append_record(
                    dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "compress_folder".to_string(),
                        original_path: canonical.to_string_lossy().to_string(),
                        size: measured_saved_bytes,
                        mtime: None,
                        plan_id: plan_id.map(str::to_string),
                        result: "ok".to_string(),
                        error: None,
                        restored_path: None,
                        restored_item_id: None,
                    },
                );
            }

            let cloud_note = if skipped_cloud > 0 {
                format!("; skipped {} cloud placeholder(s)", skipped_cloud)
            } else {
                String::new()
            };

            Ok(CompressExecutionResult {
                ok: true,
                unchanged: false,
                session_id,
                path: canonical.to_string_lossy().to_string(),
                command: cmd_preview,
                allocated_before_bytes: allocated_before,
                allocated_after_bytes: allocated_after,
                measured_saved_bytes,
                measured_saved_mb: bytes_to_mb(measured_saved_bytes),
                volume_free_delta_bytes,
                skipped_cloud_placeholders: skipped_cloud,
                message: format!(
                    "Compressed with NTFS {} (saved {:.2} MB on disk, zero files deleted{})",
                    algo.as_cli_flag(),
                    bytes_to_mb(measured_saved_bytes),
                    cloud_note
                ),
            })
        }
        Ok(CompactRunOutcome::Output(o)) => {
            let code = o.status.code().unwrap_or(-1);
            let stderr = decode_child_output(&o.stderr).trim().to_string();
            let err_msg = format!(
                "compact.exe exited with code {}: {}",
                code,
                if stderr.is_empty() {
                    decode_child_output(&o.stdout).trim().to_string()
                } else {
                    stderr
                }
            );
            if let Some(dir) = data_dir {
                let _ = journal::append_record(
                    dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "compress_folder".to_string(),
                        original_path: canonical.to_string_lossy().to_string(),
                        size: 0,
                        mtime: None,
                        plan_id: plan_id.map(str::to_string),
                        result: "error".to_string(),
                        error: Some(err_msg.clone()),
                        restored_path: None,
                        restored_item_id: None,
                    },
                );
            }
            Ok(CompressExecutionResult {
                ok: false,
                unchanged: true,
                session_id,
                path: canonical.to_string_lossy().to_string(),
                command: cmd_preview,
                allocated_before_bytes: allocated_before,
                allocated_after_bytes: allocated_before,
                measured_saved_bytes: 0,
                measured_saved_mb: 0.0,
                volume_free_delta_bytes: 0,
                skipped_cloud_placeholders: skipped_cloud,
                message: err_msg,
            })
        }
        Err(e) => Err(BlockReason::new(
            "compact_launch_failed",
            format!("Failed to launch compact.exe: {}", e),
        )),
    }
}

/// Undo NTFS compression via `compact.exe /U /S:<path> /I /Q` and logs to `journal.jsonl`.
pub fn undo_compress(
    path: &Path,
    data_dir: Option<&Path>,
) -> Result<CompressExecutionResult, BlockReason> {
    let (canonical, volume_root, _fs) = validate_compress_target(path, data_dir)?;
    let session_id = journal::new_session_id();
    let cmd_preview = format_decompress_command(&canonical);

    let before_stats = measure_folder_compression_stats(&canonical, true, data_dir);
    let allocated_before = before_stats.allocated_bytes;
    let skipped_cloud = before_stats.skipped_cloud_placeholders;
    let vol_free_before = query_volume_free_bytes(&volume_root).unwrap_or(0);

    // Mirror cloud-placeholder / virtual-disk / reparse-point safety on decompress too (SYS-07)
    let out = run_compact_mode(&canonical, &before_stats, false, CompressionAlgo::Lzx);

    match out {
        Ok(CompactRunOutcome::NoOp) => Ok(CompressExecutionResult {
            ok: false,
            unchanged: true,
            session_id,
            path: canonical.to_string_lossy().to_string(),
            command: cmd_preview,
            allocated_before_bytes: allocated_before,
            allocated_after_bytes: allocated_before,
            measured_saved_bytes: 0,
            measured_saved_mb: 0.0,
            volume_free_delta_bytes: 0,
            skipped_cloud_placeholders: skipped_cloud,
            message: format!(
                "No local non-placeholder files required decompression (skipped {} cloud placeholder(s))",
                skipped_cloud
            ),
        }),
        Ok(CompactRunOutcome::Output(o)) if o.status.success() => {
            let after_stats = measure_folder_compression_stats(&canonical, false, data_dir);
            let allocated_after = after_stats.allocated_bytes;
            let vol_free_after = query_volume_free_bytes(&volume_root).unwrap_or(vol_free_before);

            if let Some(dir) = data_dir {
                let _ = journal::append_record(
                    dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "decompress_folder".to_string(),
                        original_path: canonical.to_string_lossy().to_string(),
                        size: allocated_after.saturating_sub(allocated_before),
                        mtime: None,
                        plan_id: None,
                        result: "ok".to_string(),
                        error: None,
                        restored_path: None,
                        restored_item_id: None,
                    },
                );
            }

            Ok(CompressExecutionResult {
                ok: true,
                unchanged: false,
                session_id,
                path: canonical.to_string_lossy().to_string(),
                command: cmd_preview,
                allocated_before_bytes: allocated_before,
                allocated_after_bytes: allocated_after,
                measured_saved_bytes: 0,
                measured_saved_mb: 0.0,
                volume_free_delta_bytes: vol_free_after.saturating_sub(vol_free_before),
                skipped_cloud_placeholders: skipped_cloud,
                message: "Decompressed folder via compact.exe /U successfully".to_string(),
            })
        }
        Ok(CompactRunOutcome::Output(o)) => {
            let code = o.status.code().unwrap_or(-1);
            let stderr = decode_child_output(&o.stderr).trim().to_string();
            let detail = if stderr.is_empty() {
                decode_child_output(&o.stdout).trim().to_string()
            } else {
                stderr
            };
            let err_msg = format!("compact.exe /U exited with code {}: {}", code, detail);
            if let Some(dir) = data_dir {
                let _ = journal::append_record(
                    dir,
                    &JournalRecord {
                        item_id: journal::new_item_id(),
                        session_id: session_id.clone(),
                        timestamp: journal::now_rfc3339(),
                        action_kind: "decompress_folder".to_string(),
                        original_path: canonical.to_string_lossy().to_string(),
                        size: 0,
                        mtime: None,
                        plan_id: None,
                        result: "error".to_string(),
                        error: Some(err_msg.clone()),
                        restored_path: None,
                        restored_item_id: None,
                    },
                );
            }
            Ok(CompressExecutionResult {
                ok: false,
                unchanged: true,
                session_id,
                path: canonical.to_string_lossy().to_string(),
                command: cmd_preview,
                allocated_before_bytes: allocated_before,
                allocated_after_bytes: allocated_before,
                measured_saved_bytes: 0,
                measured_saved_mb: 0.0,
                volume_free_delta_bytes: 0,
                skipped_cloud_placeholders: skipped_cloud,
                message: err_msg,
            })
        }
        Err(e) => Err(BlockReason::new(
            "compact_launch_failed",
            format!("Failed to launch compact.exe /U: {}", e),
        )),
    }
}

/// Scans `opts.scan_roots` for cold folders (`node_modules`, old project folders, cold archives)
/// untouched for `min_age_days` (default 90) eligible for NTFS LZX compression.
pub fn scan_cold_folders(opts: &CleanerOptions) -> CleanerScanReport {
    let min_age_days = opts.min_age_days.unwrap_or(DEFAULT_COMPRESS_MIN_AGE_DAYS);
    let mut scanned_roots = Vec::new();
    let mut items = Vec::new();
    let mut next_id = 1usize;

    for root in &opts.scan_roots {
        if !root.is_dir() {
            continue;
        }
        scanned_roots.push(root.to_string_lossy().to_string());

        // Inspect immediate children and nested `node_modules` up to depth 2
        let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
        if let Ok(rd) = fs::read_dir(root) {
            for entry in rd.flatten() {
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
                {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if name == "node_modules" {
                    candidates.push((p, "cold_node_modules"));
                } else {
                    let nm = p.join("node_modules");
                    if nm.is_dir() {
                        candidates.push((nm, "cold_node_modules"));
                    }
                    candidates.push((p, "cold_folder"));
                }
            }
        }

        let effective_data_dir = resolve_data_dir_path(false);
        for (cand, subcat) in candidates {
            match preview_compress(&cand, min_age_days, Some(&effective_data_dir)) {
                Ok(prev) => {
                    if !prev.eligible_by_age || prev.estimated_saved_bytes == 0 {
                        continue;
                    }
                    let label = cand
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| prev.canonical_path.clone());
                    items.push(CleanerItem {
                        id: format!("CMP-{}", next_id),
                        cleaner: "compress".to_string(),
                        subcategory: subcat.to_string(),
                        label,
                        path: prev.canonical_path,
                        size_bytes: prev.estimated_saved_bytes,
                        size_mb: prev.estimated_saved_mb,
                        age_days: prev.age_days,
                        last_used: prev.last_used,
                        risk: "safe".to_string(),
                        preselected: false,
                        action_kind: "compress_folder".to_string(),
                        command_preview: Some(prev.command_preview),
                        requires_admin: false,
                        info_only: false,
                        reason: format!(
                            "Cold folder untouched {}+ days — NTFS LZX compression saves ~{:.2} MB with zero data loss (reversible via compact /U)",
                            min_age_days, prev.estimated_saved_mb
                        ),
                        blocked_reason: None,
                        model_name: None,
                        is_dir: true,
                    });
                    next_id += 1;
                }
                Err(_) => continue,
            }
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();

    CleanerScanReport {
        cleaner: "compress".to_string(),
        min_age_days,
        scanned_roots,
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items: Vec::new(),
        items,
        notes: vec![
            "Reclaim space with zero data loss: NTFS LZX compression (compact.exe /C /S /EXE:LZX) is fully reversible via compact.exe /U.".to_string(),
            "Refuses protected system/profile roots and non-NTFS volumes.".to_string(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_file_size_disambiguates_4gib_boundary_from_errors() {
        // Exactly 0x1_FFFF_FFFF (~8 GiB - 1): low == u32::MAX, high == 1, NO_ERROR -> valid 64-bit size
        let size = combine_compressed_file_size(u32::MAX, 1, NO_ERROR.0, 12345);
        assert_eq!(size, 0x0000_0001_FFFF_FFFFu64);

        // Exactly 4 GiB - 1: low == u32::MAX, high == 0, NO_ERROR -> u32::MAX
        let size_4g = combine_compressed_file_size(u32::MAX, 0, NO_ERROR.0, 12345);
        assert_eq!(size_4g, u32::MAX as u64);

        // Error case: low == u32::MAX with non-zero GetLastError -> falls back to logical_len
        let fallback = combine_compressed_file_size(u32::MAX, 0, 5, 98765);
        assert_eq!(fallback, 98765);

        // Normal file: low < u32::MAX -> combines high and low
        let normal = combine_compressed_file_size(4096, 2, 0, 1);
        assert_eq!(normal, (2u64 << 32) | 4096);
    }

    #[test]
    fn compress_skips_all_five_virtual_disk_extensions() {
        for ext in ["vhdx", "avhdx", "vhd", "vmdk", "vdi", "VDI"] {
            assert!(is_virtual_disk_file(Path::new(&format!(
                "C:\\vm\\disk.{ext}"
            ))));
        }
        assert!(!is_virtual_disk_file(Path::new(r"C:\vm\notes.txt")));
    }

    #[test]
    fn cloud_placeholder_attribute_filtering_detects_all_placeholder_flags() {
        assert!(!is_cloud_placeholder_attr(0x20)); // FILE_ATTRIBUTE_ARCHIVE
        assert!(is_cloud_placeholder_attr(FILE_ATTRIBUTE_OFFLINE.0));
        assert!(is_cloud_placeholder_attr(
            FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG
        ));
        assert!(is_cloud_placeholder_attr(
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG
        ));
        assert!(is_cloud_placeholder_attr(
            0x20 | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG
        ));
    }

    #[test]
    fn shannon_entropy_distinguishes_compressible_vs_random_and_parses_algos() {
        let dir = std::env::temp_dir().join(format!(
            "atlas_entropy_{}_{}",
            std::process::id(),
            journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Low-entropy repeating text
        fs::write(dir.join("zeros.bin"), vec![b'A'; 64 * 1024]).unwrap();
        let low = estimate_shannon_entropy(&dir);
        assert_eq!(low.entropy_bits_per_byte, 0.0);
        assert!(low.compressible);
        assert_eq!(low.recommended_algo, "LZX");
        assert!(low.predicted_ratio <= 0.1);

        // High-entropy pseudo-random bytes (uniform distribution across 0..256)
        let mut counts = [0u64; 256];
        counts.fill(1000);
        let high = estimate_from_histogram(&counts, 256_000);
        assert!((high.entropy_bits_per_byte - 8.0).abs() < 0.01);
        assert!(!high.compressible);
        assert_eq!(high.recommended_algo, "NONE");

        // Algo parser roundtrip
        for (raw, expected) in [
            ("XPRESS4K", CompactAlgo::Xpress4k),
            ("xpress8k", CompactAlgo::Xpress8k),
            ("XPRESS16K", CompactAlgo::Xpress16k),
            ("lzx", CompactAlgo::Lzx),
        ] {
            assert_eq!(CompactAlgo::parse(raw).unwrap(), expected);
        }
        assert!(CompactAlgo::parse("BOGUS").is_err());

        let cmd =
            format_compress_command_with_algo(Path::new(r"C:\Games\Test"), CompactAlgo::Xpress8k);
        assert!(cmd.contains("/EXE:XPRESS8K"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncated_or_unreadable_inventory_forces_file_batching_instead_of_recursive_s() {
        let mut stats = FolderCompressionStats::default();
        assert!(!stats.requires_file_batching());

        stats.inventory_truncated = true;
        assert!(stats.requires_file_batching());

        stats.inventory_truncated = false;
        stats.unreadable_entries = 1;
        assert!(stats.requires_file_batching());
    }
}
