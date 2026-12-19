//! Read-only analyzer for removable/network volumes (`#110`).
//! Cleanup is strictly disabled; `safety::check_deletable` keeps blocking non-fixed volumes.

use super::fs_meta::{to_wide, win32_long_path, FILE_ATTRIBUTE_REPARSE_POINT};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_REMOTE: u32 = 4;
const MAX_ENTRIES: usize = 50_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExternalVolumeInfo {
    pub root: String,
    pub drive_type: String, // "removable" | "network"
    pub fs_name: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExternalFolderStat {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExternalFileStat {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExternalAnalyzeReport {
    pub root: String,
    pub read_only: bool,
    pub cleanup_disabled: bool,
    pub drive_type: String,
    pub folders: Vec<ExternalFolderStat>,
    pub largest_files: Vec<ExternalFileStat>,
}

fn volume_fs_name(root: &str) -> String {
    let wide = to_wide(OsStr::new(root));
    let mut fs_buf = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs_buf.as_mut_ptr(),
            fs_buf.len() as u32,
        )
    };
    if ok == 0 {
        return "Unknown".to_string();
    }
    let len = fs_buf.iter().position(|&c| c == 0).unwrap_or(fs_buf.len());
    String::from_utf16_lossy(&fs_buf[..len])
}

pub fn list_external_volumes() -> Vec<ExternalVolumeInfo> {
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26 {
        if (mask & (1 << i)) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{}:\\", letter);
        let wide = to_wide(OsStr::new(&root));
        let dtype = unsafe { GetDriveTypeW(wide.as_ptr()) };
        let kind = match dtype {
            DRIVE_REMOVABLE => "removable",
            DRIVE_REMOTE => "network",
            _ => continue,
        };
        let (mut free_avail, mut total, mut total_free) = (0u64, 0u64, 0u64);
        let _ = unsafe {
            GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
        };
        out.push(ExternalVolumeInfo {
            fs_name: volume_fs_name(&root),
            root,
            drive_type: kind.to_string(),
            total_bytes: total,
            free_bytes: total_free,
        });
    }
    out
}

/// Performs a bounded read-only folder & largest-file analysis on `root`.
pub fn analyze_readonly_root(
    root: &Path,
    drive_type: &str,
) -> Result<ExternalAnalyzeReport, String> {
    if !root.is_dir() {
        return Err(format!("Volume root is not accessible: {}", root.display()));
    }
    let mut folders_map: HashMap<PathBuf, (u64, u64)> = HashMap::new();
    let mut largest: Vec<ExternalFileStat> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;

    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(win32_long_path(&dir)) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                break;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(win32_long_path(&p)) else {
                continue;
            };
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                continue;
            }
            if meta.is_dir() {
                stack.push(p);
            } else if meta.is_file() {
                let sz = meta.len();
                let top_folder = p
                    .strip_prefix(root)
                    .ok()
                    .and_then(|rel| rel.components().next())
                    .map(|c| root.join(c))
                    .unwrap_or_else(|| root.to_path_buf());
                let slot = folders_map.entry(top_folder).or_insert((0, 0));
                slot.0 = slot.0.saturating_add(sz);
                slot.1 = slot.1.saturating_add(1);
                largest.push(ExternalFileStat {
                    path: p.to_string_lossy().to_string(),
                    name: entry.file_name().to_string_lossy().to_string(),
                    size_bytes: sz,
                });
            }
        }
    }

    let mut folders: Vec<ExternalFolderStat> = folders_map
        .into_iter()
        .map(|(p, (size_bytes, file_count))| ExternalFolderStat {
            name: p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.to_string_lossy().to_string()),
            path: p.to_string_lossy().to_string(),
            size_bytes,
            file_count,
        })
        .collect();
    folders.sort_by_key(|f| std::cmp::Reverse(f.size_bytes));
    folders.truncate(100);

    largest.sort_by_key(|f| std::cmp::Reverse(f.size_bytes));
    largest.truncate(50);

    Ok(ExternalAnalyzeReport {
        root: root.to_string_lossy().to_string(),
        read_only: true,
        cleanup_disabled: true,
        drive_type: drive_type.to_string(),
        folders,
        largest_files: largest,
    })
}

pub fn analyze_external_volume(root: &str) -> Result<ExternalAnalyzeReport, String> {
    let norm = crate::safety::normalize_path_lower(root);
    let vol = list_external_volumes()
        .into_iter()
        .find(|v| crate::safety::normalize_path_lower(&v.root) == norm)
        .ok_or_else(|| {
            "Requested root is not a connected removable or network volume.".to_string()
        })?;
    analyze_readonly_root(Path::new(&vol.root), &vol.drive_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readonly_analysis_flags_cleanup_disabled_and_safety_blocks_non_fixed() {
        let dir = std::env::temp_dir().join(format!("atlas_readonly_vol_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Photos")).unwrap();
        fs::write(dir.join("Photos").join("a.bin"), vec![1u8; 2048]).unwrap();

        let rep = analyze_readonly_root(&dir, "removable").unwrap();
        assert!(rep.read_only);
        assert!(rep.cleanup_disabled);
        assert_eq!(rep.folders.len(), 1);
        assert_eq!(rep.folders[0].size_bytes, 2048);
        assert_eq!(rep.largest_files.len(), 1);

        // Confirm safety.rs continues to block non-fixed/UNC paths.
        assert!(crate::safety::check_deletable(Path::new(r"\\server\share\file.bin")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
