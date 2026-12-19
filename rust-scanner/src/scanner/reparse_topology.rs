//! Reparse-point / junction / symlink topology analyzer (`#109`).
//! Uses `FSCTL_GET_REPARSE_POINT` and visited-set cycle detection.

use super::fs_meta::{to_wide, win32_long_path, FILE_ATTRIBUTE_REPARSE_POINT};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::FSCTL_GET_REPARSE_POINT;
use windows_sys::Win32::System::IO::DeviceIoControl;

const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
const MAX_SCAN_ENTRIES: usize = 40_000;
const MAX_LINKS: usize = 500;
const MAX_DEPTH: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReparseLinkInfo {
    pub path: String,
    pub kind: String, // "junction" | "symlink" | "mount_point"
    pub target: String,
    pub status: String, // "healthy" | "broken" | "circular"
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReparseTopologyReport {
    pub links: Vec<ReparseLinkInfo>,
}

/// Parses a `REPARSE_DATA_BUFFER` into `(kind, target)`.
pub fn parse_reparse_buffer(buf: &[u8]) -> Option<(&'static str, String)> {
    if buf.len() < 16 {
        return None;
    }
    let tag = u32::from_le_bytes(buf[0..4].try_into().ok()?);
    let read_utf16 = |off: usize, len: usize| -> Option<String> {
        let slice = buf.get(off..off.checked_add(len)?)?;
        let units: Vec<u16> = slice
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Some(String::from_utf16_lossy(&units))
    };

    if tag == IO_REPARSE_TAG_SYMLINK && buf.len() >= 20 {
        let sub_off = u16::from_le_bytes([buf[8], buf[9]]) as usize;
        let sub_len = u16::from_le_bytes([buf[10], buf[11]]) as usize;
        let target = read_utf16(20 + sub_off, sub_len)?;
        Some(("symlink", target.trim_start_matches("\\??\\").to_string()))
    } else if tag == IO_REPARSE_TAG_MOUNT_POINT {
        let sub_off = u16::from_le_bytes([buf[8], buf[9]]) as usize;
        let sub_len = u16::from_le_bytes([buf[10], buf[11]]) as usize;
        let target = read_utf16(16 + sub_off, sub_len)?;
        let clean = target.trim_start_matches("\\??\\").to_string();
        let kind = if clean.starts_with("Volume{") {
            "mount_point"
        } else {
            "junction"
        };
        Some((kind, clean))
    } else {
        None
    }
}

/// Reads the reparse target of `path` using `FSCTL_GET_REPARSE_POINT`.
pub fn read_reparse_target(path: &Path) -> Option<(&'static str, String)> {
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return None;
    }
    let mut buf = vec![0u8; 16 * 1024];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_GET_REPARSE_POINT,
            std::ptr::null(),
            0,
            buf.as_mut_ptr() as *mut _,
            buf.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        return None;
    }
    parse_reparse_buffer(&buf[..returned as usize])
}

/// Classifies whether a reparse link chain is `healthy`, `broken`, or `circular`.
pub fn classify_link_status(
    source: &Path,
    target: &str,
    mut target_resolver: impl FnMut(&Path) -> Option<String>,
    mut exists_fn: impl FnMut(&Path) -> bool,
) -> &'static str {
    let norm = |p: &Path| crate::safety::normalize_path_lower(&p.to_string_lossy());
    let mut visited = HashSet::new();
    let src_norm = norm(source);
    visited.insert(src_norm.clone());

    let mut cur = PathBuf::from(target);
    for _ in 0..32 {
        let cur_norm = norm(&cur);
        // Self-loop or ancestor loop (e.g., C:\A\link -> C:\A)
        if !visited.insert(cur_norm.clone())
            || (!cur_norm.is_empty()
                && src_norm.starts_with(cur_norm.trim_end_matches('\\'))
                && src_norm
                    .as_bytes()
                    .get(cur_norm.trim_end_matches('\\').len())
                    == Some(&b'\\'))
        {
            return "circular";
        }
        if let Some(next) = target_resolver(&cur) {
            cur = PathBuf::from(next);
            continue;
        }
        return if exists_fn(&cur) { "healthy" } else { "broken" };
    }
    "circular"
}

pub fn scan_reparse_topology(drive: &str) -> ReparseTopologyReport {
    let letter = drive
        .trim()
        .chars()
        .find(|c| c.is_ascii_alphabetic())
        .unwrap_or('C')
        .to_ascii_uppercase();
    let root = PathBuf::from(format!("{}:\\", letter));
    let mut links = Vec::new();
    let mut visited_dirs = HashSet::new();
    let mut stack = vec![(root, 0usize)];
    let mut seen = 0usize;

    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DEPTH || seen >= MAX_SCAN_ENTRIES || links.len() >= MAX_LINKS {
            continue;
        }
        let key = crate::safety::normalize_path_lower(&dir.to_string_lossy());
        if !visited_dirs.insert(key) {
            continue;
        }
        let Ok(rd) = fs::read_dir(win32_long_path(&dir)) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen >= MAX_SCAN_ENTRIES || links.len() >= MAX_LINKS {
                break;
            }
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(win32_long_path(&p)) else {
                continue;
            };
            let attrs = meta.file_attributes();
            if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                if let Some((kind, target)) = read_reparse_target(&p) {
                    let status = classify_link_status(
                        &p,
                        &target,
                        |next| read_reparse_target(next).map(|(_, t)| t),
                        |next| win32_long_path(next).exists(),
                    );
                    links.push(ReparseLinkInfo {
                        path: p.to_string_lossy().to_string(),
                        kind: kind.to_string(),
                        target,
                        status: status.to_string(),
                    });
                }
            } else if meta.is_dir() && depth < MAX_DEPTH {
                let name = entry.file_name();
                if name != OsStr::new("$Recycle.Bin") && name != OsStr::new("Windows") {
                    stack.push((p, depth + 1));
                }
            }
        }
    }

    ReparseTopologyReport { links }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycle_detection_and_reparse_buffer_parsing() {
        // Direct cycle A -> B -> A
        let status = classify_link_status(
            Path::new(r"C:\Test\A"),
            r"C:\Test\B",
            |p| {
                if p == Path::new(r"C:\Test\B") {
                    Some(r"C:\Test\A".to_string())
                } else {
                    None
                }
            },
            |_| true,
        );
        assert_eq!(status, "circular");

        // Ancestor cycle C:\Test\Sub\Loop -> C:\Test
        let ancestor_loop = classify_link_status(
            Path::new(r"C:\Test\Sub\Loop"),
            r"C:\Test",
            |_| None,
            |_| true,
        );
        assert_eq!(ancestor_loop, "circular");

        // Broken target
        assert_eq!(
            classify_link_status(Path::new(r"C:\Test\L"), r"C:\Missing", |_| None, |_| false),
            "broken"
        );

        // Healthy target
        assert_eq!(
            classify_link_status(Path::new(r"C:\Test\L"), r"D:\Data", |_| None, |_| true),
            "healthy"
        );

        // Parse synthetic junction buffer
        let target_u16: Vec<u16> = r"\??\D:\RealDir".encode_utf16().collect();
        let mut buf = vec![0u8; 16 + target_u16.len() * 2];
        buf[0..4].copy_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        buf[8..10].copy_from_slice(&0u16.to_le_bytes());
        buf[10..12].copy_from_slice(&((target_u16.len() * 2) as u16).to_le_bytes());
        for (i, u) in target_u16.iter().enumerate() {
            buf[16 + i * 2..16 + i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        assert_eq!(
            parse_reparse_buffer(&buf),
            Some(("junction", r"D:\RealDir".to_string()))
        );
    }
}
