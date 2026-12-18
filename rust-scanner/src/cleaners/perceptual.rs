//! Perceptual similar-image & similar-video finder (`dHash` / `pHash`) — Issue #50.
//!
//! Zero-dependency implementation:
//! - Pure-Rust `dHash` (9x8 horizontal gradient) and `pHash` (32x32 2D DCT 8x8 low-freq)
//! - Fast native BMP/PPM/PGM decoder + Windows GDI+ (`gdiplus.dll`) decoder for JPEG/PNG/GIF/TIFF
//! - Optional `ffmpeg` keyframe sampling for videos (`.mp4`, `.mkv`, `.mov`, `.avi`, `.webm`)
//! - Strict server-side keep-at-least-one invariant (`validate_perceptual_delete_selection`)

use crate::cleaners::compress::is_cloud_placeholder_attr;
use crate::cleaners::{
    bytes_to_mb, metadata_age_and_last_used, now_unix_secs, CleanerItem, CleanerOptions,
    CleanerScanReport,
};
use crate::safety::normalize_path_lower;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::f64::consts::PI;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const DEFAULT_MAX_HAMMING_DISTANCE: u32 = 10;
const MAX_MEDIA_FILES: usize = 20_000;
const MAX_DECODE_FILE_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB cap (SYS-15)
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(15);
const CREATE_NO_WINDOW: u32 = 0x08000000;

const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "bmp", "gif", "tif", "tiff", "ppm", "pgm",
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

/// Windows GDI+ fallback decoder for JPEG, PNG, GIF, TIFF (zero external crates).
mod gdiplus_decode {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    struct GdiplusStartupInput {
        gdiplus_version: u32,
        debug_event_callback: *const c_void,
        suppress_background_thread: i32,
        suppress_external_codecs: i32,
    }

    #[repr(C)]
    struct GpRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }

    #[repr(C)]
    struct BitmapData {
        width: u32,
        height: u32,
        stride: i32,
        pixel_format: i32,
        scan0: *mut u8,
        reserved: usize,
    }

    const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
    const IMAGE_LOCK_MODE_READ: u32 = 1;

    #[link(name = "gdiplus")]
    extern "system" {
        fn GdiplusStartup(
            token: *mut usize,
            input: *const GdiplusStartupInput,
            output: *mut c_void,
        ) -> i32;
        fn GdipCreateBitmapFromFile(filename: *const u16, bitmap: *mut *mut c_void) -> i32;
        fn GdipGetImageWidth(image: *mut c_void, width: *mut u32) -> i32;
        fn GdipGetImageHeight(image: *mut c_void, height: *mut u32) -> i32;
        fn GdipBitmapLockBits(
            bitmap: *mut c_void,
            rect: *const GpRect,
            flags: u32,
            format: i32,
            locked_bitmap_data: *mut BitmapData,
        ) -> i32;
        fn GdipBitmapUnlockBits(bitmap: *mut c_void, locked_bitmap_data: *mut BitmapData) -> i32;
        fn GdipDisposeImage(image: *mut c_void) -> i32;
    }

    static GDIPLUS_TOKEN: OnceLock<Result<usize, ()>> = OnceLock::new();

    fn ensure_gdiplus_initialized() -> bool {
        GDIPLUS_TOKEN
            .get_or_init(|| {
                let mut token = 0usize;
                let input = GdiplusStartupInput {
                    gdiplus_version: 1,
                    debug_event_callback: ptr::null(),
                    suppress_background_thread: 0,
                    suppress_external_codecs: 0,
                };
                if unsafe { GdiplusStartup(&mut token, &input, ptr::null_mut()) } == 0 {
                    Ok(token)
                } else {
                    Err(())
                }
            })
            .is_ok()
    }

    pub fn decode_with_gdiplus(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
        if !ensure_gdiplus_initialized() {
            return None;
        }
        let wide: Vec<u16> = OsStr::new(path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let mut bmp: *mut c_void = ptr::null_mut();
            let result = (|| {
                if GdipCreateBitmapFromFile(wide.as_ptr(), &mut bmp) != 0 || bmp.is_null() {
                    return None;
                }
                let (mut w, mut h) = (0u32, 0u32);
                if GdipGetImageWidth(bmp, &mut w) != 0
                    || GdipGetImageHeight(bmp, &mut h) != 0
                    || w == 0
                    || h == 0
                    || w > 16_384
                    || h > 16_384
                {
                    return None;
                }
                let rect = GpRect {
                    x: 0,
                    y: 0,
                    width: w as i32,
                    height: h as i32,
                };
                let mut bdata = BitmapData {
                    width: 0,
                    height: 0,
                    stride: 0,
                    pixel_format: 0,
                    scan0: ptr::null_mut(),
                    reserved: 0,
                };
                if GdipBitmapLockBits(
                    bmp,
                    &rect,
                    IMAGE_LOCK_MODE_READ,
                    PIXEL_FORMAT_32BPP_ARGB,
                    &mut bdata,
                ) != 0
                {
                    return None;
                }

                // Strictly validate returned BitmapData dimensions, stride, and pixel format
                // before any pointer arithmetic (SYS-15).
                let uw = w as usize;
                let uh = h as usize;
                let min_stride = uw.checked_mul(4)?;
                let stride_abs = bdata.stride.unsigned_abs() as usize;
                let valid_buffer = !bdata.scan0.is_null()
                    && bdata.pixel_format == PIXEL_FORMAT_32BPP_ARGB
                    && (bdata.width as usize) >= uw
                    && (bdata.height as usize) >= uh
                    && stride_abs >= min_stride;

                let decoded = if valid_buffer {
                    let mut luma = vec![0u8; uw.checked_mul(uh)?];
                    for y in 0..uh {
                        let row_offset = (y as isize).checked_mul(bdata.stride as isize)?;
                        let row_ptr = bdata.scan0.offset(row_offset);
                        for x in 0..uw {
                            let px = row_ptr.add(x * 4);
                            let b = *px;
                            let g = *px.add(1);
                            let r = *px.add(2);
                            luma[y * uw + x] = rgb_to_luma(r, g, b);
                        }
                    }
                    Some((uw, uh, luma))
                } else {
                    None
                };
                let _ = GdipBitmapUnlockBits(bmp, &mut bdata);
                decoded
            })();
            if !bmp.is_null() {
                let _ = GdipDisposeImage(bmp);
            }
            result
        }
    }
}

/// Returns `true` when file attributes indicate a reparse point or cloud-only placeholder
/// (`FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`)
/// that must never be opened (prevents triggering OneDrive/cloud downloads via GDI+ or `ffmpeg`).
#[inline]
pub fn should_skip_media_attrs(attrs: u32) -> bool {
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 || is_cloud_placeholder_attr(attrs)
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
        ])
        .creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Decodes an image file into `(width, height, grayscale_luma)`.
pub fn decode_image_luma(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if should_skip_media_attrs(meta.file_attributes()) || meta.len() > MAX_DECODE_FILE_BYTES {
        return None;
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "bmp" | "ppm" | "pgm") {
        if let Ok(bytes) = fs::read(path) {
            if ext == "bmp" {
                if let Some(res) = decode_bmp_bytes(&bytes) {
                    return Some(res);
                }
            } else if let Some(res) = decode_pnm_bytes(&bytes) {
                return Some(res);
            }
        }
    }
    gdiplus_decode::decode_with_gdiplus(path)
}

/// Computes a perceptual hash for a video by sampling a representative keyframe via `ffmpeg` (if installed).
fn hash_video_keyframe(path: &Path, algo: PerceptualAlgo) -> Option<(usize, usize, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if should_skip_media_attrs(meta.file_attributes()) {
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
pub fn find_perceptual_groups(roots: &[PathBuf], cfg: &PerceptualConfig) -> Vec<PerceptualGroup> {
    let now_secs = now_unix_secs();
    let mut entries: Vec<PerceptualMediaItem> = Vec::new();
    let mut seen = 0usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                seen += 1;
                if seen > MAX_MEDIA_FILES {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if should_skip_media_attrs(meta.file_attributes()) {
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

                let decoded = if is_img {
                    decode_image_luma(&p).map(|(w, h, luma)| {
                        let hash = match cfg.algorithm {
                            PerceptualAlgo::DHash => dhash_from_luma(w, h, &luma),
                            PerceptualAlgo::PHash => phash_from_luma(w, h, &luma),
                        };
                        (w, h, hash, "image")
                    })
                } else {
                    hash_video_keyframe(&p, cfg.algorithm).map(|(w, h, hash)| (w, h, hash, "video"))
                };

                let Some((w, h, hash, kind)) = decoded else {
                    continue;
                };
                let (_mt, age_days, modified) = metadata_age_and_last_used(&meta, now_secs);
                entries.push(PerceptualMediaItem {
                    path: p.to_string_lossy().to_string(),
                    media_kind: kind.to_string(),
                    format: ext,
                    width: w,
                    height: h,
                    size_bytes: meta.len(),
                    modified,
                    age_days,
                    hash,
                    distance_to_primary: 0,
                    is_primary: false,
                });
            }
        }
    }

    // Group visually similar items by direct distance to the highest-quality primary
    // (eliminates transitive Union-Find chaining of unrelated photos — SYS-15).
    entries.sort_by(|a, b| {
        (b.width.saturating_mul(b.height))
            .cmp(&a.width.saturating_mul(a.height))
            .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut raw_clusters: Vec<Vec<PerceptualMediaItem>> = Vec::new();
    for item in entries {
        if let Some(cluster) = raw_clusters.iter_mut().find(|cluster| {
            let primary = &cluster[0];
            primary.media_kind == item.media_kind
                && hamming_distance(primary.hash, item.hash) <= cfg.max_distance
        }) {
            cluster.push(item);
        } else {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_OFFLINE};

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
}
