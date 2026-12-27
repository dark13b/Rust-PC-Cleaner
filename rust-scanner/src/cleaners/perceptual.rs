//! Perceptual similar-image & similar-video finder (`dHash` / `pHash`) — Issue #50 / #97.
//!
//! Pure-Rust image decoding (zero `gdiplus.dll` FFI, zero `unsafe` decoder code):
//! - Pure-Rust `dHash` (9x8 horizontal gradient) and `pHash` (32x32 2D DCT 8x8 low-freq)
//! - Fast native BMP/PPM/PGM decoder + `image` crate (`Limits`-bounded) for PNG/JPEG/GIF/BMP/TIFF/WebP/PNM
//! - Optional `ffmpeg` keyframe sampling for videos (`.mp4`, `.mkv`, `.mov`, `.avi`, `.webm`)
//! - Strict server-side keep-at-least-one invariant (`validate_perceptual_delete_selection`)

#[path = "near_duplicates.rs"]
pub mod near_duplicates;

use crate::cleaners::compress::is_cloud_placeholder_attr;
use crate::cleaners::{
    bytes_to_mb, metadata_age_and_last_used, now_unix_secs, CleanerItem, CleanerOptions,
    CleanerScanReport,
};
use crate::safety::normalize_path_lower;
use image::{ImageReader, Limits};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::f64::consts::PI;
use std::fs;
use std::io::Cursor;
#[cfg(target_os = "windows")]
use std::os::windows::fs::MetadataExt;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
#[cfg(target_os = "windows")]
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const DEFAULT_MAX_HAMMING_DISTANCE: u32 = 10;
const MAX_MEDIA_FILES: usize = 20_000;
const MAX_DECODE_FILE_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB cap (SYS-15)
const MAX_IMAGE_DIM: u32 = 8_192;
const MAX_IMAGE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "bmp", "gif", "tif", "tiff", "webp", "ppm", "pgm",
];
const VIDEO_EXTS: &[&str] = &["mp4", "mkv", "mov", "avi", "webm"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PerceptualAlgo {
    DHash,
    PHash,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PerceptualConfig {
    pub algorithm: PerceptualAlgo,
    pub max_distance: u32,
    pub include_videos: bool,
}

impl Default for PerceptualConfig {
    fn default() -> Self {
        Self {
            algorithm: PerceptualAlgo::DHash,
            max_distance: DEFAULT_MAX_HAMMING_DISTANCE,
            include_videos: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PerceptualMediaItem {
    pub path: String,
    pub media_kind: String, // "image" | "video"
    pub format: String,
    pub width: usize,
    pub height: usize,
    pub size_bytes: u64,
    pub modified: Option<String>,
    pub age_days: Option<u64>,
    pub hash: u64,
    pub distance_to_primary: u32,
    pub is_primary: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PerceptualGroup {
    pub group_id: String,
    pub algorithm: PerceptualAlgo,
    pub max_distance: u32,
    pub items: Vec<PerceptualMediaItem>,
}

/// Computes the Hamming distance between two 64-bit perceptual hashes.
#[inline]
pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Resizes a grayscale luma buffer (`width * height`) to `dst_w * dst_h` using bilinear sampling.
pub fn resize_luma(src: &[u8], src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Vec<f64> {
    let mut out = vec![0.0f64; dst_w * dst_h];
    if src_w == 0 || src_h == 0 || src.len() < src_w * src_h {
        return out;
    }
    let scale_x = src_w as f64 / dst_w as f64;
    let scale_y = src_h as f64 / dst_h as f64;

    for dy in 0..dst_h {
        let sy = ((dy as f64 + 0.5) * scale_y - 0.5).clamp(0.0, (src_h - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = sy - y0 as f64;

        for dx in 0..dst_w {
            let sx = ((dx as f64 + 0.5) * scale_x - 0.5).clamp(0.0, (src_w - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = sx - x0 as f64;

            let p00 = src[y0 * src_w + x0] as f64;
            let p10 = src[y0 * src_w + x1] as f64;
            let p01 = src[y1 * src_w + x0] as f64;
            let p11 = src[y1 * src_w + x1] as f64;

            let top = p00 + (p10 - p00) * fx;
            let bot = p01 + (p11 - p01) * fx;
            out[dy * dst_w + dx] = top + (bot - top) * fy;
        }
    }
    out
}

/// Computes a 64-bit difference hash (`dHash`) from grayscale luma pixels.
pub fn dhash_from_luma(width: usize, height: usize, luma: &[u8]) -> u64 {
    let small = resize_luma(luma, width, height, 9, 8);
    let mut hash = 0u64;
    let mut bit = 0u32;
    for y in 0..8 {
        for x in 0..8 {
            if small[y * 9 + x] < small[y * 9 + x + 1] {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

/// Computes a 64-bit DCT perceptual hash (`pHash`) from grayscale luma pixels.
pub fn phash_from_luma(width: usize, height: usize, luma: &[u8]) -> u64 {
    const N: usize = 32;
    const LOW: usize = 8;
    let img = resize_luma(luma, width, height, N, N);

    // Precompute cosine table for separable 2D DCT (only need first 8 frequencies!)
    let mut cos_tbl = [[0.0f64; N]; LOW];
    for (u, row) in cos_tbl.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = ((2.0 * x as f64 + 1.0) * (u as f64) * PI / (2.0 * N as f64)).cos();
        }
    }

    // 1D DCT along rows (only compute first LOW=8 frequency columns)
    let mut temp = [0.0f64; N * LOW];
    for y in 0..N {
        for u in 0..LOW {
            let mut sum = 0.0;
            for x in 0..N {
                sum += img[y * N + x] * cos_tbl[u][x];
            }
            temp[y * LOW + u] = sum;
        }
    }

    // 1D DCT along columns (only compute first LOW=8 frequency rows)
    let mut dct = [0.0f64; LOW * LOW];
    for v in 0..LOW {
        for u in 0..LOW {
            let mut sum = 0.0;
            for y in 0..N {
                sum += temp[y * LOW + u] * cos_tbl[v][y];
            }
            dct[v * LOW + u] = sum;
        }
    }

    // Median of the 63 AC coefficients (excluding DC at [0,0])
    let mut ac: Vec<f64> = dct[1..].to_vec();
    ac.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = ac[ac.len() / 2];

    let mut hash = 0u64;
    for (i, &coeff) in dct.iter().enumerate() {
        if i > 0 && coeff > median {
            hash |= 1u64 << i;
        }
    }
    hash
}

// ============================================================================
// Pure-Rust BMP / PPM / PGM decoder + Windows GDI+ fallback for JPEG/PNG/GIF/TIFF
// ============================================================================

#[inline]
fn rgb_to_luma(r: u8, g: u8, b: u8) -> u8 {
    ((77u32 * r as u32 + 150u32 * g as u32 + 29u32 * b as u32) >> 8) as u8
}

/// Decodes uncompressed 24-bit or 32-bit BMP into `(width, height, luma)`.
fn decode_bmp_bytes(data: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if data.len() < 54 || &data[0..2] != b"BM" {
        return None;
    }
    let pixel_offset = u32::from_le_bytes([data[10], data[11], data[12], data[13]]) as usize;
    let width = i32::from_le_bytes([data[18], data[19], data[20], data[21]]);
    let height_raw = i32::from_le_bytes([data[22], data[23], data[24], data[25]]);
    let bpp = u16::from_le_bytes([data[28], data[29]]);
    let compression = u32::from_le_bytes([data[30], data[31], data[32], data[33]]);
    if width <= 0 || height_raw == 0 || compression != 0 || (bpp != 24 && bpp != 32) {
        return None;
    }
    let w = width as usize;
    let top_down = height_raw < 0;
    let h = height_raw.unsigned_abs() as usize;
    if w > 16_384 || h > 16_384 {
        return None;
    }
    let bytes_per_px = (bpp / 8) as usize;
    let row_stride = (w * bytes_per_px).div_ceil(4) * 4;
    if pixel_offset + row_stride * h > data.len() {
        return None;
    }

    let mut luma = vec![0u8; w * h];
    for y in 0..h {
        let src_row = if top_down { y } else { h - 1 - y };
        let row_start = pixel_offset + src_row * row_stride;
        for x in 0..w {
            let px = row_start + x * bytes_per_px;
            let b = data[px];
            let g = data[px + 1];
            let r = data[px + 2];
            luma[y * w + x] = rgb_to_luma(r, g, b);
        }
    }
    Some((w, h, luma))
}

/// Decodes binary PPM (`P6`) or PGM (`P5`) into `(width, height, luma)`.
pub fn decode_pnm_bytes(data: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if data.len() < 7 {
        return None;
    }
    let is_ppm = data.starts_with(b"P6");
    let is_pgm = data.starts_with(b"P5");
    if !is_ppm && !is_pgm {
        return None;
    }
    let mut pos = 2usize;
    let mut header_nums = Vec::with_capacity(3);

    while header_nums.len() < 3 && pos < data.len() {
        // Skip whitespace & `#` comments
        while pos < data.len() {
            if data[pos] == b'#' {
                while pos < data.len() && data[pos] != b'\n' {
                    pos += 1;
                }
            } else if data[pos].is_ascii_whitespace() {
                pos += 1;
            } else {
                break;
            }
        }
        let start = pos;
        while pos < data.len() && !data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            return None;
        }
        let num = std::str::from_utf8(&data[start..pos])
            .ok()?
            .parse::<usize>()
            .ok()?;
        header_nums.push(num);
    }
    if header_nums.len() != 3 || pos >= data.len() {
        return None;
    }
    // Single whitespace byte separates maxval from binary pixel data
    pos += 1;
    let (w, h, maxval) = (header_nums[0], header_nums[1], header_nums[2]);
    if w == 0 || h == 0 || maxval == 0 || maxval > 255 || w > 16_384 || h > 16_384 {
        return None;
    }

    if is_pgm {
        let pixels = data.get(pos..pos + w * h)?;
        Some((w, h, pixels.to_vec()))
    } else {
        let pixels = data.get(pos..pos + w * h * 3)?;
        let mut luma = Vec::with_capacity(w * h);
        for chunk in pixels.as_chunks::<3>().0 {
            luma.push(rgb_to_luma(chunk[0], chunk[1], chunk[2]));
        }
        Some((w, h, luma))
    }
}

/// Pure-Rust `image`-crate decoder bounded by strict pixel dimensions and allocation limits.
pub fn decode_image_bytes_luma(data: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if data.is_empty() || (data.len() as u64) > MAX_DECODE_FILE_BYTES {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);
    reader.limits(limits);

    let img = reader.decode().ok()?;
    let gray = img.to_luma8();
    let (w, h) = (gray.width() as usize, gray.height() as usize);
    if w == 0 || h == 0 || w > MAX_IMAGE_DIM as usize || h > MAX_IMAGE_DIM as usize {
        return None;
    }
    Some((w, h, gray.into_raw()))
}

/// Returns `true` when file attributes indicate a reparse point or cloud-only placeholder
/// (`FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`)
/// that must never be opened (prevents triggering OneDrive/cloud downloads).
#[cfg(target_os = "windows")]
#[inline]
pub fn should_skip_media_attrs(attrs: u32) -> bool {
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 || is_cloud_placeholder_attr(attrs)
}

#[cfg(not(target_os = "windows"))]
#[inline]
pub fn should_skip_media_attrs(_attrs: u32) -> bool {
    false
}

#[cfg(target_os = "windows")]
#[inline]
fn metadata_attrs(meta: &fs::Metadata) -> u32 {
    meta.file_attributes()
}

#[cfg(not(target_os = "windows"))]
#[inline]
fn metadata_attrs(_meta: &fs::Metadata) -> u32 {
    0
}

/// Builds the `ffmpeg` keyframe-extraction command using lossless `OsStr` path passing.
fn build_ffmpeg_command(path: &Path) -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-v")
        .arg("error")
        .arg("-i")
        .arg(path.as_os_str())
        .args([
            "-vf",
            "scale=32:32",
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-vcodec",
            "ppm",
            "-",
        ]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Decodes an image file into `(width, height, grayscale_luma)` using pure-Rust decoders only.
pub fn decode_image_luma(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink()
        || should_skip_media_attrs(metadata_attrs(&meta))
        || meta.len() > MAX_DECODE_FILE_BYTES
    {
        return None;
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let bytes = fs::read(path).ok()?;
    if ext == "bmp" {
        if let Some(res) = decode_bmp_bytes(&bytes) {
            return Some(res);
        }
    } else if matches!(ext.as_str(), "ppm" | "pgm") {
        if let Some(res) = decode_pnm_bytes(&bytes) {
            return Some(res);
        }
    }
    decode_image_bytes_luma(&bytes)
}

/// Computes a perceptual hash for a video by sampling a representative keyframe via `ffmpeg` (if installed).
fn hash_video_keyframe(path: &Path, algo: PerceptualAlgo) -> Option<(usize, usize, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || should_skip_media_attrs(metadata_attrs(&meta)) {
        return None;
    }
    let mut cmd = build_ffmpeg_command(path);
    let output = crate::project_guard::run_command_with_timeout(&mut cmd, FFMPEG_TIMEOUT)?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    let (w, h, luma) = decode_pnm_bytes(&output.stdout)?;
    let hash = match algo {
        PerceptualAlgo::DHash => dhash_from_luma(w, h, &luma),
        PerceptualAlgo::PHash => phash_from_luma(w, h, &luma),
    };
    Some((w, h, hash))
}

// ============================================================================
// Grouping & Server-Side Keep-at-Least-One Enforcement
// ============================================================================

/// Enforces the keep-at-least-one invariant across all perceptual similarity groups.
/// Returns `Err` if `selected_paths` would delete every member of any group.
pub fn validate_perceptual_delete_selection(
    groups: &[PerceptualGroup],
    selected_paths: &[String],
) -> Result<(), String> {
    let selected: HashSet<String> = selected_paths
        .iter()
        .map(|p| normalize_path_lower(p))
        .collect();
    for g in groups {
        if g.items.len() < 2 {
            continue;
        }
        let all_selected = g
            .items
            .iter()
            .all(|item| selected.contains(&normalize_path_lower(&item.path)));
        if all_selected {
            return Err(format!(
                "Blocked by keep-at-least-one invariant: cannot delete all {} items in similarity group '{}'",
                g.items.len(),
                g.group_id
            ));
        }
    }
    Ok(())
}

/// Finds visually similar image (and optionally video) groups across `roots`.
/// Separates filesystem walk budget from media count, parallelizes decoding/hashing via Rayon,
/// and uses exact pigeonhole band indexing for `max_distance <= 8` to avoid quadratic clustering (B13).
pub fn find_perceptual_groups(roots: &[PathBuf], cfg: &PerceptualConfig) -> Vec<PerceptualGroup> {
    use rayon::prelude::*;
    use std::collections::HashMap;

    const MAX_PERCEPTUAL_WALK_ENTRIES: usize = 200_000;
    let now_secs = now_unix_secs();

    struct MediaCandidate {
        path: PathBuf,
        ext: String,
        is_img: bool,
        size_bytes: u64,
        age_days: Option<u64>,
        modified: Option<String>,
    }

    let mut candidates: Vec<MediaCandidate> = Vec::new();
    let mut walk_seen = 0usize;

    'outer: for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                walk_seen += 1;
                if walk_seen > MAX_PERCEPTUAL_WALK_ENTRIES || candidates.len() >= MAX_MEDIA_FILES {
                    break 'outer;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if meta.file_type().is_symlink() || should_skip_media_attrs(metadata_attrs(&meta)) {
                    continue;
                }
                if meta.is_dir() {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    if !matches!(name.as_str(), ".git" | "node_modules" | "target") {
                        stack.push(p);
                    }
                    continue;
                }

                let ext = p
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let is_img = IMAGE_EXTS.contains(&ext.as_str());
                let is_vid = cfg.include_videos && VIDEO_EXTS.contains(&ext.as_str());
                if !is_img && !is_vid {
                    continue;
                }

                let (_mt, age_days, modified) = metadata_age_and_last_used(&meta, now_secs);
                candidates.push(MediaCandidate {
                    path: p,
                    ext,
                    is_img,
                    size_bytes: meta.len(),
                    age_days,
                    modified,
                });
            }
        }
    }

    let mut entries: Vec<PerceptualMediaItem> = candidates
        .into_par_iter()
        .filter_map(|c| {
            let decoded = if c.is_img {
                decode_image_luma(&c.path).map(|(w, h, luma)| {
                    let hash = match cfg.algorithm {
                        PerceptualAlgo::DHash => dhash_from_luma(w, h, &luma),
                        PerceptualAlgo::PHash => phash_from_luma(w, h, &luma),
                    };
                    (w, h, hash, "image")
                })
            } else {
                hash_video_keyframe(&c.path, cfg.algorithm)
                    .map(|(w, h, hash)| (w, h, hash, "video"))
            };
            let (w, h, hash, kind) = decoded?;
            Some(PerceptualMediaItem {
                path: c.path.to_string_lossy().to_string(),
                media_kind: kind.to_string(),
                format: c.ext,
                width: w,
                height: h,
                size_bytes: c.size_bytes,
                modified: c.modified,
                age_days: c.age_days,
                hash,
                distance_to_primary: 0,
                is_primary: false,
            })
        })
        .collect();

    // Group visually similar items by direct distance to the highest-quality primary
    // (eliminates transitive Union-Find chaining of unrelated photos — SYS-15).
    entries.sort_by(|a, b| {
        (b.width.saturating_mul(b.height))
            .cmp(&a.width.saturating_mul(a.height))
            .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    // Exact multi-band pigeonhole index for max_distance <= 8 (9 disjoint 7-bit bands cover
    // bits 0..63; any two hashes with Hamming distance <= 8 MUST match on >= 1 band).
    let use_bands = cfg.max_distance <= 8;
    let mut band_index: [HashMap<(bool, u8), Vec<usize>>; 9] =
        std::array::from_fn(|_| HashMap::new());
    let mut raw_clusters: Vec<Vec<PerceptualMediaItem>> = Vec::new();

    for item in entries {
        let is_video = item.media_kind == "video";
        let matched_idx = if use_bands {
            let mut best: Option<usize> = None;
            for (band, bucket) in band_index.iter().enumerate() {
                let key = (is_video, ((item.hash >> (band * 7)) & 0x7F) as u8);
                if let Some(indices) = bucket.get(&key) {
                    for &ci in indices {
                        if best.is_some_and(|b| ci >= b) {
                            continue;
                        }
                        let primary = &raw_clusters[ci][0];
                        if primary.media_kind == item.media_kind
                            && hamming_distance(primary.hash, item.hash) <= cfg.max_distance
                        {
                            best = Some(ci);
                        }
                    }
                }
            }
            best
        } else {
            raw_clusters.iter().position(|cluster| {
                let primary = &cluster[0];
                primary.media_kind == item.media_kind
                    && hamming_distance(primary.hash, item.hash) <= cfg.max_distance
            })
        };

        if let Some(ci) = matched_idx {
            raw_clusters[ci].push(item);
        } else {
            let ci = raw_clusters.len();
            if use_bands {
                for (band, bucket) in band_index.iter_mut().enumerate() {
                    let key = (is_video, ((item.hash >> (band * 7)) & 0x7F) as u8);
                    bucket.entry(key).or_default().push(ci);
                }
            }
            raw_clusters.push(vec![item]);
        }
    }

    let mut groups = Vec::new();
    let mut gid = 1usize;
    for mut members in raw_clusters {
        if members.len() < 2 {
            continue;
        }
        let primary_hash = members[0].hash;
        members[0].is_primary = true;
        members[0].distance_to_primary = 0;
        for m in members.iter_mut().skip(1) {
            m.is_primary = false;
            m.distance_to_primary = hamming_distance(primary_hash, m.hash);
        }
        groups.push(PerceptualGroup {
            group_id: format!("PERC-GRP-{}", gid),
            algorithm: cfg.algorithm,
            max_distance: cfg.max_distance,
            items: members,
        });
        gid += 1;
    }

    groups
}

/// Converts perceptual similarity groups into a `CleanerScanReport`.
/// Primary (best-quality) items are placed in `info_items` (kept), and only visually similar
/// duplicates are placed in `items` as `advanced` (`preselected: false`, `recycle_file`).
pub fn scan_perceptual_similar_with_config(
    roots: &[PathBuf],
    cfg: &PerceptualConfig,
) -> CleanerScanReport {
    let groups = find_perceptual_groups(roots, cfg);
    let mut items = Vec::new();
    let mut info_items = Vec::new();
    let mut next_id = 1usize;

    for group in groups {
        let primary_path = group
            .items
            .first()
            .map(|i| i.path.clone())
            .unwrap_or_default();
        for m in group.items {
            let fname = Path::new(&m.path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| m.path.clone());
            if m.is_primary {
                info_items.push(CleanerItem {
                    id: format!("PERC-KEEP-{}", next_id),
                    cleaner: "perceptual".to_string(),
                    subcategory: format!("similar_{}_primary", m.media_kind),
                    label: format!("{} ({}x{}, kept primary)", fname, m.width, m.height),
                    path: m.path,
                    size_bytes: m.size_bytes,
                    size_mb: bytes_to_mb(m.size_bytes),
                    age_days: m.age_days,
                    last_used: m.modified,
                    risk: "advanced".to_string(),
                    preselected: false,
                    action_kind: "info".to_string(),
                    command_preview: None,
                    requires_admin: false,
                    info_only: true,
                    reason: format!(
                        "Primary copy in {} (keep-at-least-one protected)",
                        group.group_id
                    ),
                    blocked_reason: Some(
                        "Keep-at-least-one invariant: primary copy is protected".to_string(),
                    ),
                    model_name: None,
                    is_dir: false,
                });
            } else {
                items.push(CleanerItem {
                    id: format!("PERC-DUP-{}", next_id),
                    cleaner: "perceptual".to_string(),
                    subcategory: format!("similar_{}", m.media_kind),
                    label: format!(
                        "{} ({}x{}, dist={})",
                        fname, m.width, m.height, m.distance_to_primary
                    ),
                    path: m.path,
                    size_bytes: m.size_bytes,
                    size_mb: bytes_to_mb(m.size_bytes),
                    age_days: m.age_days,
                    last_used: m.modified,
                    risk: "advanced".to_string(),
                    preselected: false,
                    action_kind: "recycle_file".to_string(),
                    command_preview: None,
                    requires_admin: false,
                    info_only: false,
                    reason: format!(
                        "Visually similar {} in {} (Hamming dist={} <= {}); primary kept at '{}'",
                        m.media_kind,
                        group.group_id,
                        m.distance_to_primary,
                        group.max_distance,
                        primary_path
                    ),
                    blocked_reason: None,
                    model_name: None,
                    is_dir: false,
                });
            }
            next_id += 1;
        }
    }

    items.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    let total_cleanable_bytes: u64 = items.iter().map(|i| i.size_bytes).sum();

    CleanerScanReport {
        cleaner: "perceptual".to_string(),
        min_age_days: 0,
        scanned_roots: roots
            .iter()
            .map(|r| r.to_string_lossy().to_string())
            .collect(),
        total_cleanable_bytes,
        total_cleanable_mb: bytes_to_mb(total_cleanable_bytes),
        item_count: items.len(),
        info_items,
        items,
        notes: vec![
            "Keep-at-least-one invariant enforced: the highest-resolution primary copy in each similarity group is never flagged for deletion."
                .to_string(),
        ],
    }
}

pub fn scan_perceptual_similar(opts: &CleanerOptions) -> CleanerScanReport {
    scan_perceptual_similar_with_config(&opts.scan_roots, &PerceptualConfig::default())
}

// ============================================================================
// #153: Safe duplicate-allowlisted thumbnails & pure-Rust JPEG EXIF parser
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaExifItem {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
    pub mtime: String,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub date_taken: Option<String>,
}

/// Checks whether `target` exists in `<data_dir>/duplicates.json` or an optional perceptual allowlist.
pub fn is_path_in_dup_allowlist(data_dir: &Path, target: &str, extra_allowlist: &[String]) -> bool {
    let want = normalize_path_lower(target);
    if want.is_empty() {
        return false;
    }
    if extra_allowlist
        .iter()
        .any(|p| normalize_path_lower(p) == want)
    {
        return true;
    }
    let dups_path = data_dir.join("duplicates.json");
    let Some(val) = crate::paths::safe_read_json(&dups_path) else {
        return false;
    };
    for key in ["verified_groups", "near_duplicates"] {
        if let Some(groups) = val[key].as_array() {
            for g in groups {
                for field in ["files", "items"] {
                    if let Some(items) = g[field].as_array() {
                        for item in items {
                            if let Some(p) = item["path"].as_str() {
                                if normalize_path_lower(p) == want {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    false
}

/// Pure-Rust minimal JPEG EXIF APP1 IFD parser for Make (`0x010F`), Model (`0x0110`), DateTimeOriginal (`0x9003`) / DateTime (`0x0132`).
pub fn parse_jpeg_exif(data: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    if data.len() < 16 || data[0] != 0xFF || data[1] != 0xD8 {
        return (None, None, None);
    }
    let mut pos = 2usize;
    let mut tiff: Option<&[u8]> = None;
    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            break;
        }
        let marker = data[pos + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let seg_len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        if seg_len < 2 || pos + 2 + seg_len > data.len() {
            break;
        }
        let seg = &data[pos + 4..pos + 2 + seg_len];
        if marker == 0xE1 && seg.len() >= 14 && &seg[..6] == b"Exif\0\0" {
            tiff = Some(&seg[6..]);
            break;
        }
        pos += 2 + seg_len;
    }
    let Some(t) = tiff else {
        return (None, None, None);
    };
    let le = match &t[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return (None, None, None),
    };
    let u16_at = |off: usize| -> Option<u16> {
        let s = t.get(off..off + 2)?;
        Some(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let u32_at = |off: usize| -> Option<u32> {
        let s = t.get(off..off + 4)?;
        Some(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };
    let read_ascii = |val_off: usize, count: usize| -> Option<String> {
        let slice = t.get(val_off..val_off.checked_add(count)?)?;
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        let s = String::from_utf8_lossy(&slice[..end]).trim().to_string();
        (!s.is_empty()).then_some(s)
    };

    let (mut make, mut model, mut date) = (None, None, None);
    let mut ifds = Vec::new();
    let mut visited = std::collections::HashSet::new();
    if let Some(ifd0) = u32_at(4) {
        ifds.push(ifd0 as usize);
    }
    while let Some(ifd_off) = ifds.pop() {
        if visited.len() >= 8 || !visited.insert(ifd_off) {
            continue;
        }
        let Some(entries) = u16_at(ifd_off) else {
            continue;
        };
        for i in 0..(entries as usize).min(128) {
            let e_off = ifd_off + 2 + i * 12;
            let (Some(tag), Some(typ), Some(cnt)) =
                (u16_at(e_off), u16_at(e_off + 2), u32_at(e_off + 4))
            else {
                break;
            };
            if tag == 0x8769 {
                if let Some(sub) = u32_at(e_off + 8) {
                    ifds.push(sub as usize);
                }
            } else if typ == 2 && cnt > 0 && cnt <= 256 {
                let off = if cnt <= 4 {
                    e_off + 8
                } else if let Some(p) = u32_at(e_off + 8) {
                    p as usize
                } else {
                    continue;
                };
                match tag {
                    0x010F => make = read_ascii(off, cnt as usize),
                    0x0110 => model = read_ascii(off, cnt as usize),
                    0x9003 => date = read_ascii(off, cnt as usize),
                    0x0132 if date.is_none() => date = read_ascii(off, cnt as usize),
                    _ => {}
                }
            }
        }
    }
    (make, model, date)
}

/// Generates a PNG thumbnail (`<=256x256`) for a local non-reparse, non-cloud image.
pub fn generate_png_thumbnail(path: &Path) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "File not found".to_string())?;
    if meta.file_type().is_symlink() || should_skip_media_attrs(metadata_attrs(&meta)) {
        return Err("Refusing to thumbnail cloud placeholder or reparse point".to_string());
    }
    if meta.len() > MAX_DECODE_FILE_BYTES {
        return Err("Image exceeds thumbnail size limit".to_string());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let mut reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|_| "Unsupported image format".to_string())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|_| "Failed to decode image".to_string())?;
    let thumb = img.thumbnail(256, 256);
    let mut out = Vec::new();
    thumb
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Extracts metadata + EXIF fields for a local non-reparse, non-cloud image.
pub fn extract_media_exif(path: &Path) -> Result<MediaExifItem, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "File not found".to_string())?;
    if meta.file_type().is_symlink() || should_skip_media_attrs(metadata_attrs(&meta)) {
        return Err("Cloud placeholder or reparse point skipped".to_string());
    }
    let size_bytes = meta.len();
    let (_mt, _age, modified) = metadata_age_and_last_used(&meta, now_unix_secs());
    let head_len = size_bytes.min(256 * 1024) as usize;
    let bytes = fs::read(path)
        .map(|b| b.into_iter().take(head_len.max(1)).collect::<Vec<_>>())
        .unwrap_or_default();
    let (camera_make, camera_model, date_taken) = parse_jpeg_exif(&bytes);
    let (width, height) = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .unwrap_or((0, 0));
    Ok(MediaExifItem {
        path: path.to_string_lossy().to_string(),
        width,
        height,
        size_bytes,
        mtime: modified.unwrap_or_default(),
        camera_make,
        camera_model,
        date_taken,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "windows")]
    use std::ffi::{OsStr, OsString};
    #[cfg(target_os = "windows")]
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    #[cfg(target_os = "windows")]
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_OFFLINE};

    #[test]
    fn pure_rust_image_decoder_handles_png_corrupt_and_dimension_bombs() {
        // Encode a valid 16x16 horizontal gradient PNG via `image`.
        let mut png_bytes = Vec::new();
        let img = image::GrayImage::from_fn(16, 16, |x, _y| image::Luma([(x * 16) as u8]));
        img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .expect("encode png");

        let (w, h, luma) = decode_image_bytes_luma(&png_bytes).expect("decode png");
        assert_eq!((w, h), (16, 16));
        assert_eq!(luma.len(), 256);
        assert_eq!(dhash_from_luma(w, h, &luma), u64::MAX);
        // pHash is deterministic across identical images.
        assert_eq!(phash_from_luma(w, h, &luma), phash_from_luma(w, h, &luma));

        // Truncated/corrupt PNG returns None cleanly without panic.
        assert!(decode_image_bytes_luma(&png_bytes[..png_bytes.len() / 2]).is_none());
        assert!(decode_image_bytes_luma(b"not an image at all").is_none());
        assert!(decode_image_bytes_luma(&[]).is_none());

        // Oversized PNG header bomb (10000x10000 > MAX_IMAGE_DIM=8192) is rejected cleanly.
        let mut bomb = Vec::from([0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        bomb.extend_from_slice(&13u32.to_be_bytes());
        bomb.extend_from_slice(b"IHDR");
        bomb.extend_from_slice(&10_000u32.to_be_bytes());
        bomb.extend_from_slice(&10_000u32.to_be_bytes());
        bomb.extend_from_slice(&[8, 2, 0, 0, 0]);
        bomb.extend_from_slice(&0u32.to_be_bytes());
        assert!(decode_image_bytes_luma(&bomb).is_none());
    }

    #[test]
    fn perceptual_module_contains_no_gdiplus_or_decoder_unsafe() {
        let src = include_str!("perceptual.rs");
        let prod_code: String = src
            .split("#[cfg(test)]")
            .next()
            .unwrap_or(src)
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!prod_code.contains("gdiplus"));
        assert!(!prod_code.contains("unsafe "));
        assert!(!prod_code.contains("scan0"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn perceptual_skips_cloud_placeholder_attributes_and_preserves_osstr_for_ffmpeg() {
        const FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG: u32 = 0x0040_0000;

        assert!(!should_skip_media_attrs(FILE_ATTRIBUTE_ARCHIVE.0));
        assert!(should_skip_media_attrs(FILE_ATTRIBUTE_REPARSE_POINT.0));
        assert!(should_skip_media_attrs(FILE_ATTRIBUTE_OFFLINE.0));
        assert!(should_skip_media_attrs(FILE_ATTRIBUTE_RECALL_ON_OPEN_FLAG));
        assert!(should_skip_media_attrs(
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG
        ));
        assert!(should_skip_media_attrs(
            FILE_ATTRIBUTE_ARCHIVE.0 | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS_FLAG
        ));

        // Real temp `.pgm` marked FILE_ATTRIBUTE_OFFLINE must be skipped by both
        // `decode_image_luma` and `find_perceptual_groups`.
        let root = std::env::temp_dir().join(format!(
            "atlas_perceptual_cloud_{}",
            crate::journal::new_item_id()
        ));
        fs::create_dir_all(&root).unwrap();
        let pgm = b"P5\n8 8\n255\n"
            .iter()
            .copied()
            .chain(0u8..64)
            .collect::<Vec<_>>();
        let local_a = root.join("local_a.pgm");
        let local_b = root.join("local_b.pgm");
        let offline_c = root.join("offline_c.pgm");
        fs::write(&local_a, &pgm).unwrap();
        fs::write(&local_b, &pgm).unwrap();
        fs::write(&offline_c, &pgm).unwrap();

        let wide: Vec<u16> = offline_c
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let set_ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(
                wide.as_ptr(),
                FILE_ATTRIBUTE_OFFLINE.0,
            )
        };
        assert_ne!(set_ok, 0, "SetFileAttributesW(OFFLINE) should succeed");

        assert!(
            decode_image_luma(&offline_c).is_none(),
            "OFFLINE placeholder must never be opened/decoded"
        );
        let groups =
            find_perceptual_groups(std::slice::from_ref(&root), &PerceptualConfig::default());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.len(), 2);
        assert!(
            !groups[0]
                .items
                .iter()
                .any(|i| i.path.ends_with("offline_c.pgm")),
            "OFFLINE placeholder must be excluded from perceptual groups"
        );

        // Verify `build_ffmpeg_command` passes exact OsStr (even with unpaired UTF-16 surrogate).
        let mut units: Vec<u16> = r"C:\Media\clip_".encode_utf16().collect();
        units.push(0xD800); // Unpaired surrogate that `to_string_lossy` would corrupt to U+FFFD
        units.extend(".mp4".encode_utf16());
        let non_utf8_path = PathBuf::from(OsString::from_wide(&units));
        let cmd = build_ffmpeg_command(&non_utf8_path);
        let args: Vec<&OsStr> = cmd.get_args().collect();
        let i_pos = args
            .iter()
            .position(|a| *a == OsStr::new("-i"))
            .expect("-i flag present");
        assert_eq!(
            args[i_pos + 1],
            non_utf8_path.as_os_str(),
            "ffmpeg -i argument must preserve exact OsStr without lossy UTF-8 conversion"
        );

        let _ = unsafe {
            windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(
                wide.as_ptr(),
                FILE_ATTRIBUTE_ARCHIVE.0,
            )
        };
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn jpeg_exif_ifd_parser_extracts_make_model_and_date() {
        // Minimal little-endian TIFF inside JPEG APP1 Exif segment
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        // IFD0 at offset 8: 2 entries (Make, Model)
        tiff.extend_from_slice(&2u16.to_le_bytes());
        let data_start = 8 + 2 + 24 + 4; // 38
                                         // Entry 1: Make (0x010F), ASCII (2), len 6 ("Canon\0")
        tiff.extend_from_slice(&0x010Fu16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&6u32.to_le_bytes());
        tiff.extend_from_slice(&(data_start as u32).to_le_bytes());
        // Entry 2: DateTime (0x0132), ASCII (2), len 20
        tiff.extend_from_slice(&0x0132u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&20u32.to_le_bytes());
        tiff.extend_from_slice(&((data_start + 6) as u32).to_le_bytes());
        // Next IFD = 0
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(b"Canon\0");
        tiff.extend_from_slice(b"2026:01:02 03:04:05\0");

        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let seg_len = (2 + 6 + tiff.len()) as u16;
        jpg.extend_from_slice(&seg_len.to_be_bytes());
        jpg.extend_from_slice(b"Exif\0\0");
        jpg.extend_from_slice(&tiff);
        jpg.extend_from_slice(&[0xFF, 0xD9]);

        let (make, model, date) = parse_jpeg_exif(&jpg);
        assert_eq!(make.as_deref(), Some("Canon"));
        assert_eq!(model, None);
        assert_eq!(date.as_deref(), Some("2026:01:02 03:04:05"));
    }

    #[test]
    fn jpeg_exif_cyclic_sub_ifd_terminates() {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        // IFD0 at offset 8 with 1 entry pointing 0x8769 back to offset 8 (cycle!).
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());

        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let seg_len = (2 + 6 + tiff.len()) as u16;
        jpg.extend_from_slice(&seg_len.to_be_bytes());
        jpg.extend_from_slice(b"Exif\0\0");
        jpg.extend_from_slice(&tiff);
        jpg.extend_from_slice(&[0xFF, 0xD9]);

        assert_eq!(parse_jpeg_exif(&jpg), (None, None, None));
    }
}
