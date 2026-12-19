//! Zero-extraction archive inspector (`#111`): ZIP EOCD, TAR, ISO9660, and 7z magic.
//! Zero temp files, bounded reads, detects zip-bomb compression ratios (>100:1).

use super::fs_meta::win32_long_path;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAX_PEEK_ENTRIES: usize = 10_000;
const MAX_TOP_ENTRIES: usize = 50;
const BOMB_RATIO_THRESHOLD: u64 = 100;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveEntryStat {
    pub name: String,
    pub uncompressed_bytes: u64,
    pub compressed_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchivePeekReport {
    pub path: String,
    pub format: String, // "zip" | "tar.gz" | "tar" | "7z" | "iso"
    pub entry_count: usize,
    pub compressed_bytes: u64,
    pub uncompressed_bytes: u64,
    pub suspicious_ratio: bool,
    pub duplicate_unpacked_dir: Option<String>,
    pub top_entries: Vec<ArchiveEntryStat>,
}

fn find_duplicate_unpacked_dir(archive_path: &Path) -> Option<String> {
    let stem = archive_path.file_stem()?.to_str()?;
    let stem = stem.strip_suffix(".tar").unwrap_or(stem);
    let sibling = archive_path.parent()?.join(stem);
    sibling
        .is_dir()
        .then(|| sibling.to_string_lossy().to_string())
}

fn parse_zip_eocd(
    f: &mut File,
    file_size: u64,
) -> Option<(usize, u64, u64, Vec<ArchiveEntryStat>)> {
    let tail_len = file_size.min(65_557) as usize;
    f.seek(SeekFrom::Start(file_size - tail_len as u64)).ok()?;
    let mut tail = vec![0u8; tail_len];
    f.read_exact(&mut tail).ok()?;

    let mut eocd_pos = None;
    for i in (0..=tail.len().saturating_sub(22)).rev() {
        if &tail[i..i + 4] == b"PK\x05\x06" {
            eocd_pos = Some(i);
            break;
        }
    }
    let pos = eocd_pos?;
    let total_entries = u16::from_le_bytes([tail[pos + 10], tail[pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes(tail[pos + 12..pos + 16].try_into().ok()?) as u64;
    let cd_offset = u32::from_le_bytes(tail[pos + 16..pos + 20].try_into().ok()?) as u64;
    if cd_offset >= file_size {
        return Some((total_entries, file_size, 0, Vec::new()));
    }

    let read_len = cd_size.min(file_size - cd_offset).min(16 * 1024 * 1024) as usize;
    f.seek(SeekFrom::Start(cd_offset)).ok()?;
    let mut cd = vec![0u8; read_len];
    f.read_exact(&mut cd).ok()?;

    let mut off = 0usize;
    let mut comp_total = 0u64;
    let mut uncomp_total = 0u64;
    let mut entries = Vec::new();
    let mut parsed = 0usize;
    while off + 46 <= cd.len() && parsed < MAX_PEEK_ENTRIES {
        if &cd[off..off + 4] != b"PK\x01\x02" {
            break;
        }
        let comp = u32::from_le_bytes(cd[off + 20..off + 24].try_into().ok()?) as u64;
        let uncomp = u32::from_le_bytes(cd[off + 24..off + 28].try_into().ok()?) as u64;
        let name_len = u16::from_le_bytes([cd[off + 28], cd[off + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[off + 30], cd[off + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[off + 32], cd[off + 33]]) as usize;
        let name_start = off + 46;
        let name_end = name_start.saturating_add(name_len).min(cd.len());
        let name = String::from_utf8_lossy(&cd[name_start..name_end]).to_string();
        comp_total = comp_total.saturating_add(comp);
        uncomp_total = uncomp_total.saturating_add(uncomp);
        entries.push(ArchiveEntryStat {
            name,
            uncompressed_bytes: uncomp,
            compressed_bytes: comp,
        });
        parsed += 1;
        off = name_end
            .saturating_add(extra_len)
            .saturating_add(comment_len);
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.uncompressed_bytes));
    entries.truncate(MAX_TOP_ENTRIES);
    Some((
        total_entries.max(parsed),
        if comp_total == 0 {
            file_size
        } else {
            comp_total
        },
        uncomp_total,
        entries,
    ))
}

fn parse_tar_headers(f: &mut File) -> (usize, u64, Vec<ArchiveEntryStat>) {
    let mut hdr = [0u8; 512];
    let mut count = 0usize;
    let mut total = 0u64;
    let mut entries = Vec::new();
    while count < MAX_PEEK_ENTRIES {
        if f.read_exact(&mut hdr).is_err() || hdr.iter().all(|&b| b == 0) {
            break;
        }
        let name_end = hdr[..100].iter().position(|&b| b == 0).unwrap_or(100);
        let name = String::from_utf8_lossy(&hdr[..name_end]).trim().to_string();
        let size_str = std::str::from_utf8(&hdr[124..136])
            .unwrap_or("")
            .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
        let sz = u64::from_str_radix(size_str, 8).unwrap_or(0);
        count += 1;
        total = total.saturating_add(sz);
        if !name.is_empty() {
            entries.push(ArchiveEntryStat {
                name,
                uncompressed_bytes: sz,
                compressed_bytes: sz,
            });
        }
        let padded = sz.div_ceil(512).saturating_mul(512);
        if f.seek(SeekFrom::Current(padded as i64)).is_err() {
            break;
        }
    }
    entries.sort_by_key(|e| std::cmp::Reverse(e.uncompressed_bytes));
    entries.truncate(MAX_TOP_ENTRIES);
    (count, total, entries)
}

fn is_iso9660(f: &mut File, file_size: u64) -> bool {
    if file_size < 0x8006 {
        return false;
    }
    let mut sig = [0u8; 5];
    f.seek(SeekFrom::Start(0x8001)).is_ok() && f.read_exact(&mut sig).is_ok() && &sig == b"CD001"
}

pub fn peek_archive(path: &Path) -> Result<ArchivePeekReport, String> {
    let long_p = win32_long_path(path);
    let meta = fs::symlink_metadata(&long_p).map_err(|e| format!("Cannot inspect file: {e}"))?;
    if !meta.is_file() {
        return Err("Archive path must be a regular file.".into());
    }
    let file_size = meta.len();
    let mut f = File::open(&long_p).map_err(|e| format!("Cannot open archive: {e}"))?;
    let mut magic = [0u8; 264];
    let n = f.read(&mut magic).unwrap_or(0);
    let m = &magic[..n];

    let dup_dir = find_duplicate_unpacked_dir(path);
    let (format, entry_count, comp, uncomp, top_entries) =
        if m.starts_with(b"PK\x03\x04") || m.starts_with(b"PK\x05\x06") {
            let (c, comp_b, uncomp_b, top) =
                parse_zip_eocd(&mut f, file_size).unwrap_or((0, file_size, 0, Vec::new()));
            ("zip", c, comp_b, uncomp_b, top)
        } else if m.len() >= 6 && m[..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
            ("7z", 0, file_size, 0, Vec::new())
        } else if m.len() >= 2 && m[0] == 0x1F && m[1] == 0x8B {
            ("tar.gz", 0, file_size, 0, Vec::new())
        } else if m.len() >= 262 && &m[257..262] == b"ustar" {
            let _ = f.seek(SeekFrom::Start(0));
            let (c, uncomp_b, top) = parse_tar_headers(&mut f);
            ("tar", c, file_size, uncomp_b, top)
        } else if is_iso9660(&mut f, file_size) {
            ("iso", 1, file_size, file_size, Vec::new())
        } else {
            return Err("Unsupported or unrecognized archive format.".into());
        };

    let suspicious_ratio = comp > 0 && uncomp / comp.max(1) >= BOMB_RATIO_THRESHOLD;
    Ok(ArchivePeekReport {
        path: path.to_string_lossy().to_string(),
        format: format.to_string(),
        entry_count,
        compressed_bytes: comp,
        uncompressed_bytes: uncomp,
        suspicious_ratio,
        duplicate_unpacked_dir: dup_dir,
        top_entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn build_synthetic_zip(entry_name: &str, comp_size: u32, uncomp_size: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        // Minimal local header magic so peek_archive detects ZIP.
        buf.extend_from_slice(b"PK\x03\x04");
        buf.extend_from_slice(&[0u8; 26]);
        let cd_offset = buf.len() as u32;
        // Central directory header (46 bytes + name)
        buf.extend_from_slice(b"PK\x01\x02");
        buf.extend_from_slice(&[0u8; 16]);
        buf.extend_from_slice(&comp_size.to_le_bytes());
        buf.extend_from_slice(&uncomp_size.to_le_bytes());
        buf.extend_from_slice(&(entry_name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&[0u8; 16]);
        buf.extend_from_slice(entry_name.as_bytes());
        let cd_size = (buf.len() as u32) - cd_offset;
        // EOCD (22 bytes)
        buf.extend_from_slice(b"PK\x05\x06");
        buf.extend_from_slice(&[0u8; 6]);
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_offset.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf
    }

    #[test]
    fn zip_bomb_ratio_detected_fast_without_extraction() {
        let dir = std::env::temp_dir().join(format!("atlas_archive_peek_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bomb")).unwrap();
        let zip_path = dir.join("bomb.zip");
        // Claim 100 MiB uncompressed inside a 1024-byte compressed entry (>100:1 ratio).
        fs::write(
            &zip_path,
            build_synthetic_zip("huge.bin", 1024, 100 * 1024 * 1024),
        )
        .unwrap();

        let t0 = Instant::now();
        let rep = peek_archive(&zip_path).unwrap();
        assert!(t0.elapsed().as_millis() < 50);
        assert_eq!(rep.format, "zip");
        assert_eq!(rep.entry_count, 1);
        assert!(rep.suspicious_ratio);
        assert!(rep.duplicate_unpacked_dir.is_some());
        assert_eq!(rep.top_entries[0].name, "huge.bin");

        let _ = fs::remove_dir_all(&dir);
    }
}
