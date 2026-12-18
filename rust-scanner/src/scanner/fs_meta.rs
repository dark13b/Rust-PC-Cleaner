use chrono::{DateTime, Utc};
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetCompressedFileSizeW, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetFileInformationByHandle, GetLogicalDrives, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, INVALID_FILE_SIZE,
    OPEN_EXISTING,
};
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
pub const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
pub const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x40000;
pub const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x400000;
pub(super) const CLOUD_FLAGS: u32 =
    FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

/// Returns `true` when Windows file attributes indicate a cloud-only placeholder
/// (OneDrive / Dropbox / iCloud) that MUST NEVER be opened during scanning.
#[inline]
pub fn should_skip_cloud_placeholder(attrs: u32) -> bool {
    (attrs & CLOUD_FLAGS) != 0
}

/// Inspects a file only if it is neither a cloud placeholder nor a reparse point.
/// Guarantees `open_fn` is never invoked for `RECALL_ON_*` or `OFFLINE` placeholders.
pub fn inspect_file_for_scan<F>(path: &Path, attrs: u32, mut open_fn: F) -> std::io::Result<bool>
where
    F: FnMut(&Path) -> std::io::Result<()>,
{
    if should_skip_cloud_placeholder(attrs) || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Ok(false);
    }
    open_fn(path)?;
    Ok(true)
}

/// Formats the explicit multi-user inaccessible folder notice (WS12 #11).
pub fn format_inaccessible_notice(count: usize) -> Option<String> {
    if count == 0 {
        None
    } else {
        Some(format!(
            "{} folders inaccessible (other user profiles)",
            count
        ))
    }
}

const DRIVE_FIXED: u32 = 3;
pub(super) const DAY_SECS: f64 = 86400.0;

pub(super) fn to_wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Converts an absolute Windows path with `>= 248` UTF-16 code units into an extended-length
/// Win32 path (`\\?\...` or `\\?\UNC\...`) so `fs::read_dir` and Win32 APIs (`CreateFileW`,
/// `GetCompressedFileSizeW`, etc.) succeed beyond `MAX_PATH` (260 chars).
/// Leaves shorter paths, relative paths, and already-prefixed `\\?\` / `\\.\` paths unchanged.
pub(crate) fn win32_long_path(path: &Path) -> PathBuf {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.len() < 248 {
        return path.to_path_buf();
    }
    if wide.len() >= 4
        && wide[0] == b'\\' as u16
        && wide[1] == b'\\' as u16
        && (wide[2] == b'?' as u16 || wide[2] == b'.' as u16)
        && wide[3] == b'\\' as u16
    {
        return path.to_path_buf();
    }
    let norm: Vec<u16> = wide
        .into_iter()
        .map(|u| if u == b'/' as u16 { b'\\' as u16 } else { u })
        .collect();
    let is_unc = norm.len() >= 2 && norm[0] == b'\\' as u16 && norm[1] == b'\\' as u16;
    let is_drive_abs = norm.len() >= 3
        && norm[0] < 128
        && (norm[0] as u8).is_ascii_alphabetic()
        && norm[1] == b':' as u16
        && norm[2] == b'\\' as u16;
    if is_unc {
        let mut out: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        out.extend_from_slice(&norm[2..]);
        PathBuf::from(OsString::from_wide(&out))
    } else if is_drive_abs {
        let mut out: Vec<u16> = r"\\?\".encode_utf16().collect();
        out.extend_from_slice(&norm);
        PathBuf::from(OsString::from_wide(&out))
    } else {
        path.to_path_buf()
    }
}

/// Queries `(volume_serial, file_index, n_number_of_links)` via `GetFileInformationByHandle`.
/// Uses a metadata-only handle (`dwDesiredAccess = 0`) with `FILE_FLAG_OPEN_REPARSE_POINT`
/// so it never triggers data reads and never follows symlinks/junctions (returns `None` on reparse points).
pub fn query_hardlink_identity(path: &Path) -> Option<(u32, u64, u32)> {
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return None;
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 || (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return None;
    }
    let file_index = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
    Some((info.dwVolumeSerialNumber, file_index, info.nNumberOfLinks))
}

pub(super) fn allocated_file_size(path: &Path, logical_size: u64) -> u64 {
    // Only call GetCompressedFileSizeW for files >= 64 KB or compressed/sparse to stay blazing fast
    if logical_size < 65536 {
        return logical_size;
    }
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let mut high: u32 = 0;
    let (low, last_err) = unsafe {
        SetLastError(0);
        let lo = GetCompressedFileSizeW(wide.as_ptr(), &mut high);
        let err = if lo == INVALID_FILE_SIZE {
            GetLastError()
        } else {
            0
        };
        (lo, err)
    };
    crate::mft::combine_allocated_size(low, high, last_err, logical_size)
}

pub fn get_fixed_drives() -> Vec<(String, u64, u64, u64)> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for i in 0..26 {
        if (mask & (1 << i)) != 0 {
            let letter = (b'A' + i as u8) as char;
            let root = format!("{}:\\", letter);
            let wide = to_wide(OsStr::new(&root));
            let dtype = unsafe { GetDriveTypeW(wide.as_ptr()) };
            if dtype == DRIVE_FIXED {
                let mut free_avail: u64 = 0;
                let mut total: u64 = 0;
                let mut total_free: u64 = 0;
                let ok = unsafe {
                    GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
                };
                if ok != 0 && total > 0 {
                    let used = total.saturating_sub(total_free);
                    drives.push((root, total, used, total_free));
                }
            }
        }
    }
    drives
}

pub fn fmt_gb(b: u64) -> f64 {
    ((b as f64) / 1_073_741_824.0 * 1000.0).round() / 1000.0
}

pub fn fmt_mb(b: u64) -> f64 {
    ((b as f64) / 1_048_576.0 * 100.0).round() / 100.0
}

pub(super) fn iso_from_unix(ts: u64) -> String {
    DateTime::<Utc>::from_timestamp(ts as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

pub(super) fn sys_time_to_unix(st: Result<SystemTime, std::io::Error>) -> u64 {
    st.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
