//! Near-duplicate document (SimHash) & audio (header fingerprint) scanner (`#108`).
//! Mounted via `#[path = "near_duplicates.rs"] pub mod near_duplicates;` in `cleaners/perceptual.rs`.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_DOC_BYTES: u64 = 16 * 1024 * 1024;
const MAX_AUDIO_HEADER_BYTES: usize = 64 * 1024;
const SIMHASH_MAX_HAMMING: u32 = 10;
const MAX_FILES_WALKED: usize = 20_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NearDocItem {
    pub path: String,
    pub size_bytes: u64,
    pub page_count: Option<u32>,
    pub simhash: String,
    pub recommended_keep: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NearDocGroup {
    pub group_id: String,
    pub items: Vec<NearDocItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NearAudioItem {
    pub path: String,
    pub format: String, // "flac" | "mp3" | "m4a" | "wav"
    pub sample_rate_hz: u32,
    pub bits_per_sample: u16,
    pub bitrate_kbps: u32,
    pub duration_secs: u32,
    pub size_bytes: u64,
    pub recommended_keep: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NearAudioGroup {
    pub group_id: String,
    pub items: Vec<NearAudioItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NearDuplicateReport {
    pub doc_groups: Vec<NearDocGroup>,
    pub audio_groups: Vec<NearAudioGroup>,
}

/// Computes a 64-bit SimHash over lowercase alphanumeric tokens (3+ chars).
pub fn text_simhash(text: &str) -> u64 {
    let mut weights = [0i32; 64];
    for tok in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 3)
    {
        let h = blake3::hash(tok.to_ascii_lowercase().as_bytes());
        let v = u64::from_le_bytes(h.as_bytes()[..8].try_into().unwrap());
        for (bit, w) in weights.iter_mut().enumerate() {
            if ((v >> bit) & 1) == 1 {
                *w += 1;
            } else {
                *w -= 1;
            }
        }
    }
    let mut out = 0u64;
    for (bit, w) in weights.iter().enumerate() {
        if *w > 0 {
            out |= 1u64 << bit;
        }
    }
    out
}

/// Extracts printable ASCII runs and approximate PDF `/Type /Page` count.
fn extract_doc_text_and_pages(path: &Path, ext: &str) -> Option<(String, Option<u32>)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_DOC_BYTES {
        return None;
    }
    if super::should_skip_media_attrs(0) {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if ext == "pdf" {
        let raw = String::from_utf8_lossy(&bytes);
        let pages = raw
            .matches("/Type /Page")
            .count()
            .saturating_sub(raw.matches("/Type /Pages").count());
        let mut printable = String::with_capacity(bytes.len().min(65_536));
        for &b in bytes.iter().take(256 * 1024) {
            if b.is_ascii_alphanumeric() || b == b' ' {
                printable.push(b as char);
            } else if !printable.ends_with(' ') {
                printable.push(' ');
            }
        }
        Some((printable, Some(pages.max(1) as u32)))
    } else {
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(256 * 1024)]).to_string();
        Some((text, None))
    }
}

/// Parses FLAC/WAV/MP3/M4A header metadata without decoding full audio streams.
pub fn parse_audio_header(
    ext: &str,
    header: &[u8],
    file_size: u64,
) -> Option<(u32, u16, u32, u32)> {
    match ext {
        "flac" => {
            // fLaC + STREAMINFO metadata block
            if header.len() < 42 || &header[..4] != b"fLaC" {
                return None;
            }
            let sr = ((header[18] as u32) << 12)
                | ((header[19] as u32) << 4)
                | ((header[20] as u32) >> 4);
            let bps = (((header[20] & 0x01) as u16) << 4) | ((header[21] as u16) >> 4);
            let bps = bps + 1;
            let total_samples = ((header[21] as u64 & 0x0F) << 32)
                | ((header[22] as u64) << 24)
                | ((header[23] as u64) << 16)
                | ((header[24] as u64) << 8)
                | (header[25] as u64);
            if sr == 0 {
                return None;
            }
            let dur = (total_samples / sr as u64) as u32;
            let kbps = if dur > 0 {
                ((file_size * 8) / (dur as u64 * 1000)) as u32
            } else {
                0
            };
            Some((sr, bps, kbps, dur))
        }
        "wav" => {
            if header.len() < 44 || &header[..4] != b"RIFF" || &header[8..12] != b"WAVE" {
                return None;
            }
            let sr = u32::from_le_bytes(header[24..28].try_into().ok()?);
            let byte_rate = u32::from_le_bytes(header[28..32].try_into().ok()?);
            let bps = u16::from_le_bytes(header[34..36].try_into().ok()?);
            if sr == 0 || byte_rate == 0 {
                return None;
            }
            let dur = (file_size.saturating_sub(44) / byte_rate as u64) as u32;
            let kbps = (byte_rate * 8) / 1000;
            Some((sr, bps, kbps, dur))
        }
        "mp3" => {
            let mut off = 0usize;
            if header.len() >= 10 && &header[..3] == b"ID3" {
                let sz = ((header[6] as usize & 0x7F) << 21)
                    | ((header[7] as usize & 0x7F) << 14)
                    | ((header[8] as usize & 0x7F) << 7)
                    | (header[9] as usize & 0x7F);
                off = 10 + sz;
            }
            let mut found = None;
            if off + 4 <= header.len() {
                for i in off..header.len().saturating_sub(4) {
                    if header[i] == 0xFF && (header[i + 1] & 0xE0) == 0xE0 {
                        let br_idx = (header[i + 2] >> 4) as usize;
                        let sr_idx = ((header[i + 2] >> 2) & 0x03) as usize;
                        let bitrates = [
                            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
                        ];
                        let srates = [44100, 48000, 32000, 0];
                        let kbps = bitrates.get(br_idx).copied().unwrap_or(0);
                        let sr = srates.get(sr_idx).copied().unwrap_or(0);
                        if kbps > 0 && sr > 0 {
                            let dur = ((file_size * 8) / (kbps as u64 * 1000)) as u32;
                            found = Some((sr, 16, kbps, dur));
                            break;
                        }
                    }
                }
            }
            found
        }
        "m4a" => {
            if header.len() >= 12 && &header[4..8] == b"ftyp" {
                Some((44100, 16, 256, ((file_size * 8) / 256_000) as u32))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn audio_quality_rank(item: &NearAudioItem) -> (u8, u32, u16, u64) {
    let lossless = match item.format.as_str() {
        "flac" | "wav" => 1,
        _ => 0,
    };
    (
        lossless,
        item.bitrate_kbps,
        item.bits_per_sample,
        item.size_bytes,
    )
}

/// Validates keep-at-least-one invariant across near-duplicate doc & audio groups.
pub fn validate_near_dup_selection(
    report: &NearDuplicateReport,
    selected_paths: &[String],
) -> Result<(), String> {
    let sel: HashSet<String> = selected_paths
        .iter()
        .map(|p| crate::safety::normalize_path_lower(p))
        .collect();
    for g in &report.doc_groups {
        if g.items.len() >= 2
            && g.items
                .iter()
                .all(|i| sel.contains(&crate::safety::normalize_path_lower(&i.path)))
        {
            return Err(format!(
                "Keep-at-least-one violation: cannot delete all items in '{}'",
                g.group_id
            ));
        }
    }
    for g in &report.audio_groups {
        if g.items.len() >= 2
            && g.items
                .iter()
                .all(|i| sel.contains(&crate::safety::normalize_path_lower(&i.path)))
        {
            return Err(format!(
                "Keep-at-least-one violation: cannot delete all items in '{}'",
                g.group_id
            ));
        }
    }
    Ok(())
}

/// Scans `roots` for near-duplicate documents and audio files.
pub fn scan_near_duplicates(roots: &[PathBuf]) -> NearDuplicateReport {
    let mut docs: Vec<(u64, NearDocItem)> = Vec::new();
    let mut audios: Vec<(String, NearAudioItem)> = Vec::new();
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
                if seen > MAX_FILES_WALKED {
                    break;
                }
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::fs::MetadataExt;
                    if super::should_skip_media_attrs(meta.file_attributes()) {
                        continue;
                    }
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
                if matches!(ext.as_str(), "pdf" | "txt" | "md") {
                    if let Some((text, page_count)) = extract_doc_text_and_pages(&p, &ext) {
                        if text.split_whitespace().count() >= 5 {
                            let h = text_simhash(&text);
                            docs.push((
                                h,
                                NearDocItem {
                                    path: p.to_string_lossy().to_string(),
                                    size_bytes: meta.len(),
                                    page_count,
                                    simhash: format!("{h:016x}"),
                                    recommended_keep: false,
                                },
                            ));
                        }
                    }
                } else if matches!(ext.as_str(), "flac" | "wav" | "mp3" | "m4a") {
                    let sz = meta.len();
                    if let Ok(mut f) = File::open(&p) {
                        let mut buf = vec![0u8; MAX_AUDIO_HEADER_BYTES.min(sz as usize)];
                        if f.read_exact(&mut buf).is_ok() {
                            if let Some((sr, bps, kbps, dur)) = parse_audio_header(&ext, &buf, sz) {
                                let stem = p
                                    .file_stem()
                                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
                                    .unwrap_or_default();
                                let key = format!("{stem}:{}", dur / 2);
                                audios.push((
                                    key,
                                    NearAudioItem {
                                        path: p.to_string_lossy().to_string(),
                                        format: ext,
                                        sample_rate_hz: sr,
                                        bits_per_sample: bps,
                                        bitrate_kbps: kbps,
                                        duration_secs: dur,
                                        size_bytes: sz,
                                        recommended_keep: false,
                                    },
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    // Group documents by direct Hamming distance to largest-size primary.
    docs.sort_by_key(|(_, d)| std::cmp::Reverse(d.size_bytes));
    let mut doc_clusters: Vec<(u64, Vec<NearDocItem>)> = Vec::new();
    for (h, item) in docs {
        if let Some((_, cluster)) = doc_clusters
            .iter_mut()
            .find(|(ph, _)| (*ph ^ h).count_ones() <= SIMHASH_MAX_HAMMING)
        {
            cluster.push(item);
        } else {
            doc_clusters.push((h, vec![item]));
        }
    }
    let doc_groups: Vec<NearDocGroup> = doc_clusters
        .into_iter()
        .filter(|(_, items)| items.len() >= 2)
        .enumerate()
        .map(|(i, (_, mut items))| {
            items[0].recommended_keep = true;
            NearDocGroup {
                group_id: format!("NDOC-{}", i + 1),
                items,
            }
        })
        .collect();

    // Group audio by normalized stem + ~2s duration bucket; keep highest quality copy.
    let mut audio_map: std::collections::HashMap<String, Vec<NearAudioItem>> =
        std::collections::HashMap::new();
    for (key, item) in audios {
        audio_map.entry(key).or_default().push(item);
    }
    let mut audio_groups: Vec<NearAudioGroup> = audio_map
        .into_values()
        .filter(|v| v.len() >= 2)
        .enumerate()
        .map(|(i, mut items)| {
            items.sort_by_key(|a| std::cmp::Reverse(audio_quality_rank(a)));
            items[0].recommended_keep = true;
            NearAudioGroup {
                group_id: format!("NAUD-{}", i + 1),
                items,
            }
        })
        .collect();
    audio_groups.sort_by(|a, b| a.group_id.cmp(&b.group_id));

    NearDuplicateReport {
        doc_groups,
        audio_groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_wav(sample_rate: u32, bps: u16, data_len: usize) -> Vec<u8> {
        let channels = 2u16;
        let byte_rate = sample_rate * channels as u32 * (bps as u32 / 8);
        let block_align = channels * (bps / 8);
        let mut out = Vec::with_capacity(44 + data_len);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bps.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_len as u32).to_le_bytes());
        out.resize(44 + data_len, 0);
        out
    }

    #[test]
    fn simhash_audio_grouping_and_keep_at_least_one() {
        let dir = std::env::temp_dir().join(format!("atlas_near_dup_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();

        let d1 = dir.join("report_v1.txt");
        let d2 = dir.join("report_v2.txt");
        fs::write(
            &d1,
            "Quarterly engineering architecture review for Windows storage scanner performance and safety invariants.",
        )
        .unwrap();
        fs::write(
            &d2,
            "Quarterly engineering architecture review for Windows storage scanner performance and safety invariants updated.",
        )
        .unwrap();

        let a1 = dir.join("track.wav");
        let a2 = dir.join("sub").join("track.wav");
        fs::write(&a1, build_wav(44_100, 24, 264_600)).unwrap();
        fs::write(&a2, build_wav(44_100, 16, 176_400)).unwrap();

        let rep = scan_near_duplicates(std::slice::from_ref(&dir));
        assert_eq!(rep.doc_groups.len(), 1);
        assert!(rep.doc_groups[0].items.iter().any(|i| i.recommended_keep));
        assert_eq!(rep.audio_groups.len(), 1);
        assert_eq!(rep.audio_groups[0].items[0].bits_per_sample, 24);
        assert!(rep.audio_groups[0].items[0].recommended_keep);

        // Selecting every member of a group must be blocked.
        let all_docs: Vec<String> = rep.doc_groups[0]
            .items
            .iter()
            .map(|i| i.path.clone())
            .collect();
        assert!(validate_near_dup_selection(&rep, &all_docs).is_err());
        assert!(validate_near_dup_selection(&rep, &[all_docs[1].clone()]).is_ok());

        let _ = fs::remove_dir_all(&dir);
    }
}
