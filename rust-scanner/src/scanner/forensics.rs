//! Runaway log/dump & magic-byte mismatch forensics (`#112`).
//! Only reads up to 512 bytes from non-cloud local files.

use super::fs_meta::{
    iso_from_unix, should_skip_cloud_placeholder, sys_time_to_unix, win32_long_path,
    FILE_ATTRIBUTE_REPARSE_POINT,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

pub const RUNAWAY_THRESHOLD_BYTES: u64 = 500 * 1024 * 1024;
const MAX_SCAN_FILES: usize = 30_000;
const MAX_RESULTS: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunawayLogInfo {
    pub path: String,
    pub kind: String, // "log" | "dump"
    pub size_bytes: u64,
    pub modified: String,
    pub owner_hint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MagicMismatchInfo {
    pub path: String,
    pub declared_ext: String,
    pub detected_magic: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ForensicsReport {
    pub runaway_logs: Vec<RunawayLogInfo>,
    pub magic_mismatches: Vec<MagicMismatchInfo>,
}

/// Detects common binary magic signatures from the first <=512 bytes.
pub fn detect_magic(header: &[u8]) -> Option<&'static str> {
    if header.starts_with(b"MZ") {
        Some("PE/EXE")
    } else if header.starts_with(b"\x7FELF") {
        Some("ELF")
    } else if header.starts_with(b"%PDF-") {
        Some("PDF")
    } else if header.starts_with(b"\x89PNG\r\n\x1A\n") {
        Some("PNG")
    } else if header.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("JPEG")
    } else if header.starts_with(b"PK\x03\x04") {
        Some("ZIP")
    } else if header.starts_with(b"Rar!\x1A\x07") {
        Some("RAR")
    } else if header.len() >= 6 && header[..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
        Some("7Z")
    } else if header.starts_with(b"SQLite format 3\0") {
        Some("SQLite")
    } else {
        None
    }
}

fn is_mismatch(ext: &str, magic: &str) -> bool {
    match ext {
        "jpg" | "jpeg" => magic != "JPEG",
        "png" => magic != "PNG",
        "pdf" => magic != "PDF",
        "zip" | "docx" | "xlsx" | "pptx" | "jar" | "apk" => magic != "ZIP",
        "exe" | "dll" | "sys" => magic != "PE/EXE",
        "txt" | "log" | "csv" | "json" | "md" => magic == "PE/EXE" || magic == "ELF",
        _ => false,
    }
}

/// Scans `roots` for runaway `.log`/`.dmp`/`.etl` files (`>= threshold_bytes`) and magic mismatches.
pub fn scan_forensics_roots(roots: &[&Path], threshold_bytes: u64) -> ForensicsReport {
    let mut runaway_logs = Vec::new();
    let mut magic_mismatches = Vec::new();
    let mut seen = 0usize;

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(win32_long_path(&dir)) else {
                continue;
            };
            for entry in rd.flatten() {
                if seen >= MAX_SCAN_FILES {
                    break;
                }
                seen += 1;
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(win32_long_path(&p)) else {
                    continue;
                };
                let attrs = meta.file_attributes();
                if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(p);
                    continue;
                }
                if !meta.is_file() || should_skip_cloud_placeholder(attrs) {
                    continue;
                }
                let ext = p
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let sz = meta.len();

                if sz >= threshold_bytes && matches!(ext.as_str(), "log" | "dmp" | "etl" | "mdmp") {
                    let kind = if ext == "log" || ext == "etl" {
                        "log"
                    } else {
                        "dump"
                    };
                    let owner_hint = p
                        .parent()
                        .and_then(|par| par.file_name())
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "Unknown".to_string());
                    runaway_logs.push(RunawayLogInfo {
                        path: p.to_string_lossy().to_string(),
                        kind: kind.to_string(),
                        size_bytes: sz,
                        modified: iso_from_unix(sys_time_to_unix(meta.modified())),
                        owner_hint,
                    });
                }

                if sz >= 16
                    && magic_mismatches.len() < MAX_RESULTS
                    && matches!(
                        ext.as_str(),
                        "jpg" | "jpeg" | "png" | "pdf" | "zip" | "txt" | "log"
                    )
                {
                    if let Ok(mut f) = File::open(win32_long_path(&p)) {
                        let mut buf = [0u8; 512];
                        let n = f.read(&mut buf).unwrap_or(0);
                        if let Some(magic) = detect_magic(&buf[..n]) {
                            if is_mismatch(&ext, magic) {
                                magic_mismatches.push(MagicMismatchInfo {
                                    path: p.to_string_lossy().to_string(),
                                    declared_ext: ext,
                                    detected_magic: magic.to_string(),
                                    size_bytes: sz,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    runaway_logs.sort_by_key(|r| std::cmp::Reverse(r.size_bytes));
    runaway_logs.truncate(MAX_RESULTS);
    ForensicsReport {
        runaway_logs,
        magic_mismatches,
    }
}

pub fn scan_default_forensics() -> ForensicsReport {
    let mut owned = Vec::new();
    for var in ["LOCALAPPDATA", "APPDATA", "TEMP"] {
        if let Ok(v) = std::env::var(var) {
            if !v.trim().is_empty() {
                owned.push(std::path::PathBuf::from(v));
            }
        }
    }
    let refs: Vec<&Path> = owned.iter().map(|p| p.as_path()).collect();
    scan_forensics_roots(&refs, RUNAWAY_THRESHOLD_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_magic_mismatch_and_large_log_or_dump() {
        let dir = std::env::temp_dir().join(format!("atlas_forensics_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let fake_jpg = dir.join("not_a_photo.jpg");
        fs::write(&fake_jpg, b"MZ\x90\x00\x03\x00\x00\x00FAKE_PE_HEADER_DATA").unwrap();

        let big_log = dir.join("app.log");
        fs::write(&big_log, vec![b'x'; 2048]).unwrap();
        let big_dmp = dir.join("crash.dmp");
        fs::write(&big_dmp, vec![0u8; 4096]).unwrap();

        let rep = scan_forensics_roots(&[dir.as_path()], 1024);
        assert_eq!(rep.runaway_logs.len(), 2);
        assert_eq!(rep.runaway_logs[0].kind, "dump");
        assert_eq!(rep.runaway_logs[1].kind, "log");
        assert_eq!(rep.magic_mismatches.len(), 1);
        assert_eq!(rep.magic_mismatches[0].declared_ext, "jpg");
        assert_eq!(rep.magic_mismatches[0].detected_magic, "PE/EXE");

        let _ = fs::remove_dir_all(&dir);
    }
}
