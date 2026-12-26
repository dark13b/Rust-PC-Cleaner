//! Similar audio/music duplicate finder — pure-Rust metadata & energy fingerprint matching.
//!
//! Zero external audio crates, zero `unsafe` decoding:
//! - Parses WAV (`RIFF/WAVE`), FLAC (`fLaC` STREAMINFO + VORBIS_COMMENT), and MP3 (ID3v2/v1 + MPEG header)
//! - Computes a 16-bin payload energy signature to match untagged/re-tagged duplicates
//! - Enforces the strict keep-at-least-one invariant (mirrors `perceptual.rs`)

use crate::cleaners::compress::is_cloud_placeholder_attr;
use crate::cleaners::{
    bytes_to_mb, metadata_age_and_last_used, now_unix_secs, CleanerItem, CleanerOptions,
    CleanerScanReport,
};
use crate::safety::normalize_path_lower;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
#[cfg(target_os = "windows")]
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma"];
const MAX_AUDIO_FILES: usize = 20_000;
const HEADER_READ_BYTES: usize = 64 * 1024;
const ENERGY_BINS: usize = 16;
const ENERGY_WINDOW_BYTES: usize = 4096;

pub const DEFAULT_DURATION_TOLERANCE_SECS: f64 = 3.0;
pub const DEFAULT_MAX_ENERGY_DISTANCE: u32 = 240;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioDupConfig {
    pub duration_tolerance_secs: f64,
    pub max_energy_distance: u32,
    pub min_age_days: u64,
}

impl Default for AudioDupConfig {
    fn default() -> Self {
        Self {
            duration_tolerance_secs: DEFAULT_DURATION_TOLERANCE_SECS,
            max_energy_distance: DEFAULT_MAX_ENERGY_DISTANCE,
            min_age_days: 0,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AudioMetadata {
    pub format: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate_hz: Option<u32>,
    pub channels: Option<u16>,
    pub lossless: bool,
    pub audio_data_offset: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioDupItem {
    pub path: String,
    pub name: String,
    pub format: String,
    pub size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    pub similarity_pct: u8,
    pub is_primary: bool,
    #[serde(skip_serializing)]
    pub sample_rate_hz: Option<u32>,
    #[serde(skip_serializing)]
    pub lossless: bool,
    #[serde(skip_serializing)]
    pub modified: Option<String>,
    #[serde(skip_serializing)]
    pub age_days: Option<u64>,
    #[serde(skip_serializing)]
    pub energy_sig: Vec<u8>,
    #[serde(skip_serializing)]
    pub similarity_reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioDupGroup {
    pub group_id: String,
    pub match_reason: String,
    pub reclaimable_bytes: u64,
    pub items: Vec<AudioDupItem>,
}

/// Contract-aligned scan report returned by `scan_similar_audio`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AudioDupReport {
    pub scanned_files: usize,
    pub group_count: usize,
    pub reclaimable_bytes: u64,
    pub groups: Vec<AudioDupGroup>,
}

fn read_u16_le(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u32_be(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn decode_syncsafe_u32(b: &[u8]) -> Option<u32> {
    if b.len() < 4 {
        return None;
    }
    Some(
        ((u32::from(b[0] & 0x7F)) << 21)
            | ((u32::from(b[1] & 0x7F)) << 14)
            | ((u32::from(b[2] & 0x7F)) << 7)
            | u32::from(b[3] & 0x7F),
    )
}

fn decode_id3_text(raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let encoding = raw[0];
    let payload = &raw[1..];
    let text = match encoding {
        0 | 3 => String::from_utf8_lossy(payload).to_string(),
        1 | 2 => {
            let (le, body) = if payload.starts_with(&[0xFF, 0xFE]) {
                (true, &payload[2..])
            } else if payload.starts_with(&[0xFE, 0xFF]) {
                (false, &payload[2..])
            } else {
                (encoding == 1, payload)
            };
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| {
                    if le {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                })
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(payload).to_string(),
    };
    let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_wav_metadata(header: &[u8], file_len: u64) -> AudioMetadata {
    let mut meta = AudioMetadata {
        format: "wav".to_string(),
        lossless: true,
        audio_data_offset: 44,
        ..Default::default()
    };
    if header.len() < 12 || &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return meta;
    }
    let mut pos = 12usize;
    let mut byte_rate = 0u32;
    let mut data_size = 0u32;
    while pos + 8 <= header.len() {
        let chunk_id = &header[pos..pos + 4];
        let Some(chunk_len) = read_u32_le(header, pos + 4) else {
            break;
        };
        let body_start = pos + 8;
        if chunk_id == b"fmt " && body_start + 16 <= header.len() {
            meta.channels = read_u16_le(header, body_start + 2);
            meta.sample_rate_hz = read_u32_le(header, body_start + 4);
            byte_rate = read_u32_le(header, body_start + 8).unwrap_or(0);
            if byte_rate > 0 {
                meta.bitrate_kbps = Some((byte_rate.saturating_mul(8)) / 1000);
            }
        } else if chunk_id == b"data" {
            data_size = chunk_len;
            meta.audio_data_offset = body_start as u64;
            break;
        }
        let padded = (chunk_len as usize).saturating_add((chunk_len as usize) & 1);
        let Some(next) = body_start.checked_add(padded) else {
            break;
        };
        pos = next;
    }
    let effective_data = if data_size > 0 {
        u64::from(data_size)
    } else {
        file_len.saturating_sub(meta.audio_data_offset)
    };
    if byte_rate > 0 {
        meta.duration_secs =
            Some((effective_data as f64 / byte_rate as f64 * 100.0).round() / 100.0);
    }
    meta
}

fn parse_flac_metadata(header: &[u8], file_len: u64) -> AudioMetadata {
    let mut meta = AudioMetadata {
        format: "flac".to_string(),
        lossless: true,
        audio_data_offset: 4,
        ..Default::default()
    };
    if header.len() < 8 || &header[0..4] != b"fLaC" {
        return meta;
    }
    let mut pos = 4usize;
    while pos + 4 <= header.len() {
        let flags = header[pos];
        let is_last = (flags & 0x80) != 0;
        let block_type = flags & 0x7F;
        let block_len = ((usize::from(header[pos + 1])) << 16)
            | ((usize::from(header[pos + 2])) << 8)
            | usize::from(header[pos + 3]);
        let body_start = pos + 4;
        let body_end = body_start.saturating_add(block_len).min(header.len());
        let body = &header[body_start..body_end];

        if block_type == 0 && body.len() >= 18 {
            let sr = ((u32::from(body[10])) << 12)
                | ((u32::from(body[11])) << 4)
                | (u32::from(body[12]) >> 4);
            let channels = u16::from((body[12] >> 1) & 0x07) + 1;
            let total_samples = ((u64::from(body[13] & 0x0F)) << 32)
                | ((u64::from(body[14])) << 24)
                | ((u64::from(body[15])) << 16)
                | ((u64::from(body[16])) << 8)
                | u64::from(body[17]);
            if sr > 0 {
                meta.sample_rate_hz = Some(sr);
                meta.channels = Some(channels);
                if total_samples > 0 {
                    let dur = total_samples as f64 / sr as f64;
                    meta.duration_secs = Some((dur * 100.0).round() / 100.0);
                    if dur > 0.0 {
                        meta.bitrate_kbps =
                            Some(((file_len as f64 * 8.0) / dur / 1000.0).round() as u32);
                    }
                }
            }
        } else if block_type == 4 && body.len() >= 8 {
            if let Some(vendor_len) = read_u32_le(body, 0).map(|v| v as usize) {
                let mut cpos = 4usize.saturating_add(vendor_len);
                if let Some(count) = read_u32_le(body, cpos) {
                    cpos += 4;
                    for _ in 0..count.min(64) {
                        let Some(entry_len) = read_u32_le(body, cpos).map(|v| v as usize) else {
                            break;
                        };
                        cpos += 4;
                        let Some(entry) = body.get(cpos..cpos.saturating_add(entry_len)) else {
                            break;
                        };
                        cpos += entry_len;
                        let s = String::from_utf8_lossy(entry);
                        if let Some((k, v)) = s.split_once('=') {
                            let val = v.trim();
                            if val.is_empty() {
                                continue;
                            }
                            if k.eq_ignore_ascii_case("title") && meta.title.is_none() {
                                meta.title = Some(val.to_string());
                            } else if k.eq_ignore_ascii_case("artist") && meta.artist.is_none() {
                                meta.artist = Some(val.to_string());
                            } else if k.eq_ignore_ascii_case("album") && meta.album.is_none() {
                                meta.album = Some(val.to_string());
                            }
                        }
                    }
                }
            }
        }

        meta.audio_data_offset = body_end as u64;
        if is_last {
            break;
        }
        let Some(next) = body_start.checked_add(block_len) else {
            break;
        };
        pos = next;
    }
    meta
}

fn parse_mp3_metadata(header: &[u8], trailer: Option<&[u8]>, file_len: u64) -> AudioMetadata {
    let mut meta = AudioMetadata {
        format: "mp3".to_string(),
        lossless: false,
        ..Default::default()
    };
    let mut audio_off = 0usize;

    if header.len() >= 10 && &header[0..3] == b"ID3" {
        let ver = header[3];
        if let Some(tag_size) = decode_syncsafe_u32(&header[6..10]) {
            audio_off = 10usize.saturating_add(tag_size as usize);
            meta.audio_data_offset = audio_off as u64;
            let limit = audio_off.min(header.len());
            let mut pos = 10usize;
            while pos + 10 <= limit {
                let fid = &header[pos..pos + 4];
                if fid.iter().all(|&b| b == 0) {
                    break;
                }
                let fsize = if ver >= 4 {
                    decode_syncsafe_u32(&header[pos + 4..pos + 8]).unwrap_or(0) as usize
                } else {
                    read_u32_be(header, pos + 4).unwrap_or(0) as usize
                };
                if fsize == 0 || pos + 10 + fsize > limit {
                    break;
                }
                let body = &header[pos + 10..pos + 10 + fsize];
                match fid {
                    b"TIT2" if meta.title.is_none() => meta.title = decode_id3_text(body),
                    b"TPE1" if meta.artist.is_none() => meta.artist = decode_id3_text(body),
                    b"TALB" if meta.album.is_none() => meta.album = decode_id3_text(body),
                    _ => {}
                }
                pos += 10 + fsize;
            }
        }
    }

    if let Some(tail) = trailer {
        if tail.len() == 128 && &tail[0..3] == b"TAG" {
            let clean = |s: &[u8]| {
                let txt = String::from_utf8_lossy(s);
                let t = txt.trim_matches(|c: char| c == '\0' || c.is_whitespace());
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            };
            if meta.title.is_none() {
                meta.title = clean(&tail[3..33]);
            }
            if meta.artist.is_none() {
                meta.artist = clean(&tail[33..63]);
            }
            if meta.album.is_none() {
                meta.album = clean(&tail[63..93]);
            }
        }
    }

    const BITRATES_V1_L3: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const SAMPLE_RATES_V1: [u32; 4] = [44_100, 48_000, 32_000, 0];

    let start = audio_off.min(header.len());
    for i in start..header.len().saturating_sub(3) {
        if header[i] == 0xFF && (header[i + 1] & 0xE0) == 0xE0 {
            let ver_bits = (header[i + 1] >> 3) & 0x03;
            let layer_bits = (header[i + 1] >> 1) & 0x03;
            let br_idx = ((header[i + 2] >> 4) & 0x0F) as usize;
            let sr_idx = ((header[i + 2] >> 2) & 0x03) as usize;
            let ch_mode = (header[i + 3] >> 6) & 0x03;
            if ver_bits == 3 && layer_bits == 1 {
                let br = BITRATES_V1_L3[br_idx];
                let sr = SAMPLE_RATES_V1[sr_idx];
                if br > 0 && sr > 0 {
                    meta.bitrate_kbps = Some(br);
                    meta.sample_rate_hz = Some(sr);
                    meta.channels = Some(if ch_mode == 3 { 1 } else { 2 });
                    let audio_bytes = file_len.saturating_sub(meta.audio_data_offset);
                    let dur = (audio_bytes as f64 * 8.0) / (f64::from(br) * 1000.0);
                    meta.duration_secs = Some((dur * 100.0).round() / 100.0);
                    break;
                }
            }
        }
    }

    meta
}

/// Parses audio metadata directly from a file without reading the entire payload.
pub fn parse_audio_metadata(path: &Path) -> Option<AudioMetadata> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !AUDIO_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    let mut header = vec![0u8; HEADER_READ_BYTES.min(file_len as usize)];
    let n = f.read(&mut header).ok()?;
    header.truncate(n);

    let meta = match ext.as_str() {
        "wav" => parse_wav_metadata(&header, file_len),
        "flac" => parse_flac_metadata(&header, file_len),
        "mp3" => {
            let trailer = if file_len >= 128 && f.seek(SeekFrom::End(-128)).is_ok() {
                let mut t = [0u8; 128];
                if f.read_exact(&mut t).is_ok() {
                    Some(t)
                } else {
                    None
                }
            } else {
                None
            };
            parse_mp3_metadata(&header, trailer.as_ref().map(|t| &t[..]), file_len)
        }
        other => AudioMetadata {
            format: other.to_string(),
            lossless: other == "wav" || other == "flac",
            ..Default::default()
        },
    };
    Some(meta)
}

/// Computes a lightweight 16-bin energy/amplitude signature across the audio payload.
pub fn compute_energy_signature(path: &Path, data_offset: u64, file_len: u64) -> Vec<u8> {
    if file_len <= data_offset + 64 {
        return vec![0u8; ENERGY_BINS];
    }
    let Ok(mut f) = File::open(path) else {
        return vec![0u8; ENERGY_BINS];
    };
    let payload_len = file_len - data_offset;
    let step = payload_len / ENERGY_BINS as u64;
    let mut sig = Vec::with_capacity(ENERGY_BINS);
    let mut buf = vec![0u8; ENERGY_WINDOW_BYTES];

    for i in 0..ENERGY_BINS as u64 {
        let off = data_offset + i * step;
        if f.seek(SeekFrom::Start(off)).is_err() {
            sig.push(0);
            continue;
        }
        let want = (payload_len.saturating_sub(i * step) as usize).min(ENERGY_WINDOW_BYTES);
        let n = f.read(&mut buf[..want]).unwrap_or(0);
        if n == 0 {
            sig.push(0);
            continue;
        }
        let mean_energy: f64 = buf[..n]
            .iter()
            .map(|&b| (f64::from(b) - 127.5).abs())
            .sum::<f64>()
            / n as f64;
        sig.push((mean_energy * 2.0).round().clamp(0.0, 255.0) as u8);
    }
    sig
}

pub fn energy_distance(a: &[u8], b: &[u8]) -> u32 {
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| u32::from(x.abs_diff(y)))
        .sum()
}

fn normalize_tag(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn match_audio_pair(
    a: &AudioDupItem,
    b: &AudioDupItem,
    cfg: &AudioDupConfig,
) -> Option<(String, u8)> {
    if let (Some(ta), Some(tb)) = (&a.title, &b.title) {
        let nta = normalize_tag(ta);
        let ntb = normalize_tag(tb);
        if !nta.is_empty() && nta == ntb {
            let artist_ok = match (&a.artist, &b.artist) {
                (Some(aa), Some(ab)) => {
                    let na = normalize_tag(aa);
                    let nb = normalize_tag(ab);
                    na.is_empty() || nb.is_empty() || na == nb
                }
                _ => true,
            };
            let dur_ok = match (a.duration_secs, b.duration_secs) {
                (Some(da), Some(db)) => (da - db).abs() <= cfg.duration_tolerance_secs,
                _ => true,
            };
            if artist_ok && dur_ok {
                return Some(("matching_title_artist_duration".to_string(), 98));
            }
        }
    }
    if let (Some(da), Some(db)) = (a.duration_secs, b.duration_secs) {
        if (da - db).abs() <= cfg.duration_tolerance_secs && da >= 1.0 {
            let dist = energy_distance(&a.energy_sig, &b.energy_sig);
            if dist <= cfg.max_energy_distance {
                let pct = (100.0 - (dist as f64 / (ENERGY_BINS as f64 * 255.0)) * 100.0)
                    .round()
                    .clamp(50.0, 100.0) as u8;
                return Some((
                    format!(
                        "similar_duration_and_energy(dt={:.1}s,dist={})",
                        (da - db).abs(),
                        dist
                    ),
                    pct,
                ));
            }
        }
    }
    None
}

/// Enforces the keep-at-least-one invariant across all audio similarity groups.
pub fn validate_audio_delete_selection(
    groups: &[AudioDupGroup],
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
                "Blocked by keep-at-least-one invariant: cannot delete all {} audio files in group '{}'",
                g.items.len(),
                g.group_id
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn should_skip_attrs(attrs: u32) -> bool {
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 || is_cloud_placeholder_attr(attrs)
}

#[cfg(not(target_os = "windows"))]
fn should_skip_attrs(_attrs: u32) -> bool {
    false
}

/// Contract-aligned entry point returning `AudioDupReport`.
pub fn scan_similar_audio(roots: &[PathBuf], min_age_days: u64) -> AudioDupReport {
    let cfg = AudioDupConfig {
        min_age_days,
        ..Default::default()
    };
    let (scanned_files, groups) = scan_audio_groups_inner(roots, &cfg);
    let reclaimable_bytes = groups.iter().map(|g| g.reclaimable_bytes).sum();
    AudioDupReport {
        scanned_files,
        group_count: groups.len(),
        reclaimable_bytes,
        groups,
    }
}

pub fn find_audio_dup_groups(roots: &[PathBuf], cfg: &AudioDupConfig) -> Vec<AudioDupGroup> {
    scan_audio_groups_inner(roots, cfg).1
}

fn scan_audio_groups_inner(roots: &[PathBuf], cfg: &AudioDupConfig) -> (usize, Vec<AudioDupGroup>) {
    use rayon::prelude::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const MAX_AUDIO_WALK_ENTRIES: usize = 200_000;
    let now_secs = now_unix_secs();

    struct AudioCandidate {
        path: PathBuf,
        name: String,
        size_bytes: u64,
        age_days: Option<u64>,
        modified: Option<String>,
    }

    let mut candidates = Vec::new();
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
                if walk_seen > MAX_AUDIO_WALK_ENTRIES || candidates.len() >= MAX_AUDIO_FILES {
                    break 'outer;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                #[cfg(target_os = "windows")]
                let attrs = meta.file_attributes();
                #[cfg(not(target_os = "windows"))]
                let attrs = 0u32;
                if meta.file_type().is_symlink() || should_skip_attrs(attrs) {
                    continue;
                }
                if meta.is_dir() {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if !matches!(name.as_str(), ".git" | "node_modules" | "target") {
                        stack.push(p);
                    }
                    continue;
                }
                let ext = p
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if !AUDIO_EXTS.contains(&ext.as_str()) {
                    continue;
                }
                let (_mt, age_days, modified) = metadata_age_and_last_used(&meta, now_secs);
                candidates.push(AudioCandidate {
                    path: p,
                    name: entry.file_name().to_string_lossy().to_string(),
                    size_bytes: meta.len(),
                    age_days,
                    modified,
                });
            }
        }
    }

    let scanned_files_atomic = AtomicUsize::new(0);
    let mut entries: Vec<AudioDupItem> = candidates
        .into_par_iter()
        .filter_map(|c| {
            let ameta = parse_audio_metadata(&c.path)?;
            scanned_files_atomic.fetch_add(1, Ordering::Relaxed);
            if c.age_days.unwrap_or(0) < cfg.min_age_days {
                return None;
            }
            let energy_sig =
                compute_energy_signature(&c.path, ameta.audio_data_offset, c.size_bytes);
            Some(AudioDupItem {
                path: c.path.to_string_lossy().to_string(),
                name: c.name,
                format: ameta.format,
                size_bytes: c.size_bytes,
                duration_secs: ameta.duration_secs,
                bitrate_kbps: ameta.bitrate_kbps,
                title: ameta.title,
                artist: ameta.artist,
                similarity_pct: 100,
                is_primary: false,
                sample_rate_hz: ameta.sample_rate_hz,
                lossless: ameta.lossless,
                modified: c.modified,
                age_days: c.age_days,
                energy_sig,
                similarity_reason: String::new(),
            })
        })
        .collect();
    let scanned_files = scanned_files_atomic.load(Ordering::Relaxed);

    entries.sort_by(|a, b| {
        b.lossless
            .cmp(&a.lossless)
            .then_with(|| {
                b.bitrate_kbps
                    .unwrap_or(0)
                    .cmp(&a.bitrate_kbps.unwrap_or(0))
            })
            .then_with(|| {
                b.sample_rate_hz
                    .unwrap_or(0)
                    .cmp(&a.sample_rate_hz.unwrap_or(0))
            })
            .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    // Bucket clusters by quantized duration (bucket width = max(duration_tolerance_secs, 1.0))
    // so unrelated audio tracks of different durations are not compared quadratically (B13).
    let bucket_width = cfg.duration_tolerance_secs.max(1.0);
    let mut by_dur_bucket: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut no_dur_clusters: Vec<usize> = Vec::new();
    let mut clusters: Vec<Vec<AudioDupItem>> = Vec::new();

    for mut item in entries {
        let mut best: Option<(usize, String, u8)> = None;
        let check_cluster = |ci: usize, best: &mut Option<(usize, String, u8)>| {
            if best.as_ref().is_some_and(|(b, _, _)| ci >= *b) {
                return;
            }
            if let Some((reason, pct)) = match_audio_pair(&clusters[ci][0], &item, cfg) {
                *best = Some((ci, reason, pct));
            }
        };

        if let Some(dur) = item.duration_secs {
            let b = (dur / bucket_width).floor() as i64;
            for nb in (b - 1)..=(b + 1) {
                if let Some(indices) = by_dur_bucket.get(&nb) {
                    for &ci in indices {
                        check_cluster(ci, &mut best);
                    }
                }
            }
            for &ci in &no_dur_clusters {
                check_cluster(ci, &mut best);
            }
        } else {
            for ci in 0..clusters.len() {
                check_cluster(ci, &mut best);
            }
        }

        if let Some((ci, reason, pct)) = best {
            item.similarity_reason = reason;
            item.similarity_pct = pct;
            clusters[ci].push(item);
        } else {
            let ci = clusters.len();
            if let Some(dur) = item.duration_secs {
                let b = (dur / bucket_width).floor() as i64;
                by_dur_bucket.entry(b).or_default().push(ci);
            } else {
                no_dur_clusters.push(ci);
            }
            clusters.push(vec![item]);
        }
    }

    let mut groups = Vec::new();
    for (idx, mut members) in clusters.into_iter().filter(|c| c.len() >= 2).enumerate() {
        members[0].is_primary = true;
        members[0].similarity_pct = 100;
        let match_reason = members
            .get(1)
            .map(|m| m.similarity_reason.clone())
            .unwrap_or_else(|| "similar_audio".to_string());
        let reclaimable_bytes: u64 = members.iter().skip(1).map(|m| m.size_bytes).sum();
        for m in members.iter_mut().skip(1) {
            m.is_primary = false;
        }
        groups.push(AudioDupGroup {
            group_id: format!("AUDIO-GRP-{}", idx + 1),
            match_reason,
            reclaimable_bytes,
            items: members,
        });
    }
    (scanned_files, groups)
}

/// Converts audio similarity groups into a `CleanerScanReport` with primary copies protected.
pub fn scan_audio_dups_with_config(roots: &[PathBuf], cfg: &AudioDupConfig) -> CleanerScanReport {
    let groups = find_audio_dup_groups(roots, cfg);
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
            if m.is_primary {
                info_items.push(CleanerItem {
                    id: format!("AUD-KEEP-{}", next_id),
                    cleaner: "audio_dups".to_string(),
                    subcategory: "similar_audio_primary".to_string(),
                    label: format!("{} ({}, kept primary)", m.name, m.format.to_uppercase()),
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
                        "Primary audio copy in {} (keep-at-least-one protected)",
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
                    id: format!("AUD-DUP-{}", next_id),
                    cleaner: "audio_dups".to_string(),
                    subcategory: "similar_audio".to_string(),
                    label: format!("{} ({})", m.name, m.format.to_uppercase()),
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
                        "Similar audio in {} ({}, {}%); primary kept at '{}'",
                        group.group_id, m.similarity_reason, m.similarity_pct, primary_path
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
        cleaner: "audio_dups".to_string(),
        min_age_days: cfg.min_age_days,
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
            "Keep-at-least-one invariant enforced: the highest-quality copy in each audio group is protected."
                .to_string(),
        ],
    }
}

pub fn scan_audio_dups(opts: &CleanerOptions) -> CleanerScanReport {
    scan_audio_dups_with_config(
        &opts.scan_roots,
        &AudioDupConfig {
            min_age_days: opts.min_age_days.unwrap_or(0),
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_wav(sample_rate: u32, channels: u16, pcm: &[u8]) -> Vec<u8> {
        let bps: u16 = 16;
        let byte_rate = sample_rate * u32::from(channels) * u32::from(bps / 8);
        let block_align = channels * (bps / 8);
        let data_len = pcm.len() as u32;
        let riff_len = 36 + data_len;
        let mut out = Vec::with_capacity(44 + pcm.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_len.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bps.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out.extend_from_slice(pcm);
        out
    }

    fn make_id3_mp3(title: &str, artist: &str, payload: &[u8]) -> Vec<u8> {
        let mut frames = Vec::new();
        for (id, text) in [(b"TIT2", title), (b"TPE1", artist)] {
            let mut body = vec![3u8];
            body.extend_from_slice(text.as_bytes());
            frames.extend_from_slice(id);
            frames.extend_from_slice(&(body.len() as u32).to_be_bytes());
            frames.extend_from_slice(&[0u8, 0u8]);
            frames.extend_from_slice(&body);
        }
        let sz = frames.len() as u32;
        let syncsafe = [
            ((sz >> 21) & 0x7F) as u8,
            ((sz >> 14) & 0x7F) as u8,
            ((sz >> 7) & 0x7F) as u8,
            (sz & 0x7F) as u8,
        ];
        let mut out = Vec::new();
        out.extend_from_slice(b"ID3");
        out.extend_from_slice(&[3, 0, 0]);
        out.extend_from_slice(&syncsafe);
        out.extend_from_slice(&frames);
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn groups_matching_id3_tracks_and_enforces_keep_at_least_one() {
        let root = std::env::temp_dir().join(format!(
            "atlas_audio_dup_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        fs::write(
            root.join("track_hq.mp3"),
            make_id3_mp3("Night Drive", "Synth", &vec![0x55; 32_000]),
        )
        .unwrap();
        fs::write(
            root.join("track_copy.mp3"),
            make_id3_mp3("night drive", "Synth", &vec![0x55; 32_000]),
        )
        .unwrap();
        fs::write(
            root.join("other.mp3"),
            make_id3_mp3("Morning Sun", "Jazz", &vec![0x12; 16_000]),
        )
        .unwrap();

        let report = scan_similar_audio(std::slice::from_ref(&root), 0);
        assert_eq!(report.scanned_files, 3);
        assert_eq!(report.group_count, 1);
        assert!(report.reclaimable_bytes > 0);
        let grp = &report.groups[0];
        assert_eq!(grp.items.len(), 2);
        assert!(grp.items[0].is_primary);
        assert!(!grp.items[1].is_primary);

        let both = vec![grp.items[0].path.clone(), grp.items[1].path.clone()];
        assert!(validate_audio_delete_selection(&report.groups, &both).is_err());
        assert!(
            validate_audio_delete_selection(&report.groups, &[grp.items[1].path.clone()]).is_ok()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_wav_duration_and_matches_by_energy() {
        let root = std::env::temp_dir().join(format!(
            "atlas_audio_wav_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let pcm: Vec<u8> = (0..176_400).map(|i| (i % 251) as u8).collect();
        let wav = make_wav(44_100, 1, &pcm);
        fs::write(root.join("a.wav"), &wav).unwrap();
        fs::write(root.join("b.wav"), &wav).unwrap();

        let meta = parse_audio_metadata(&root.join("a.wav")).unwrap();
        assert_eq!(meta.format, "wav");
        assert!(meta.lossless);
        assert!((meta.duration_secs.unwrap() - 2.0).abs() < 0.05);

        let report = scan_similar_audio(std::slice::from_ref(&root), 0);
        assert_eq!(report.group_count, 1);

        let _ = fs::remove_dir_all(&root);
    }
}
