use chrono::{DateTime, Utc};
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_FILE_NOT_FOUND, ERROR_INVALID_FUNCTION,
    ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, ERROR_NO_MORE_FILES, FILETIME,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FileBasicInfo, FileCompressionInfo, FileIdExtdDirectoryInfo, FileIdInfo,
    FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
    GetCompressedFileSizeW, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileAttributesExW,
    GetFileAttributesW, GetFileExInfoStandard, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetLogicalDrives, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO, FILE_COMPRESSION_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_EXTD_DIR_INFO, FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH,
    INVALID_FILE_ATTRIBUTES, INVALID_FILE_SIZE, OPEN_EXISTING, WIN32_FILE_ATTRIBUTE_DATA,
    WIN32_FIND_DATAW,
};
pub const FILE_ATTRIBUTE_DEVICE: u32 = 0x40;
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
/// and `FILE_FLAG_OPEN_NO_RECALL` so it never triggers data reads, never recalls offline storage,
/// and never follows symlinks/junctions (returns `None` on reparse points or cloud placeholders).
pub fn query_hardlink_identity(path: &Path) -> Option<(u32, u64, u32)> {
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let pre_attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if pre_attrs == INVALID_FILE_ATTRIBUTES
        || (pre_attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || (pre_attrs & FILE_ATTRIBUTE_DEVICE) != 0
        || should_skip_cloud_placeholder(pre_attrs)
    {
        return None;
    }
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL
                | FILE_FLAG_BACKUP_SEMANTICS
                | FILE_FLAG_OPEN_REPARSE_POINT
                | FILE_FLAG_OPEN_NO_RECALL,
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
    if ok == 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DEVICE) != 0
        || should_skip_cloud_placeholder(info.dwFileAttributes)
    {
        return None;
    }
    let file_index = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
    Some((info.dwVolumeSerialNumber, file_index, info.nNumberOfLinks))
}

/// Fast single-syscall existence check (`GetFileAttributesW`) that never opens a file handle.
#[inline]
pub(crate) fn path_exists_fast(path: &Path) -> bool {
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    attrs != INVALID_FILE_ATTRIBUTES
}

/// Pre-open path attribute check via `GetFileAttributesExW` (note: primary `FILE_ATTRIBUTE_RECALL_ON_OPEN`
/// filtering occurs during directory enumeration in `walk_dir` / `read_dir_fast*`; this pre-open
/// guard provides a non-opening defense-in-depth check before `CreateFileW(..., FILE_FLAG_OPEN_NO_RECALL)`).
/// Returns `(logical_size, mtime_ns, attributes)` iff the target is a regular, local, non-directory,
/// non-device, non-reparse, non-cloud-placeholder file.
pub(crate) fn precheck_regular_local_file(path: &Path) -> Option<(u64, u128, u32)> {
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let mut data: WIN32_FILE_ATTRIBUTE_DATA = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        GetFileAttributesExW(
            wide.as_ptr(),
            GetFileExInfoStandard,
            (&mut data as *mut WIN32_FILE_ATTRIBUTE_DATA).cast(),
        )
    };
    if ok == 0 {
        return None;
    }
    let attrs = data.dwFileAttributes;
    if (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0
        || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || (attrs & FILE_ATTRIBUTE_DEVICE) != 0
        || should_skip_cloud_placeholder(attrs)
    {
        return None;
    }
    let size = (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow);
    let mtime_ns = filetime_to_unix_ns(data.ftLastWriteTime);
    Some((size, mtime_ns, attrs))
}

/// Pre-open directory check verifying `path` is a local, non-reparse, non-cloud-placeholder directory.
#[inline]
pub(crate) fn precheck_non_reparse_dir(path: &Path) -> bool {
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    attrs != INVALID_FILE_ATTRIBUTES
        && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0
        && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
        && (attrs & FILE_ATTRIBUTE_DEVICE) == 0
        && !should_skip_cloud_placeholder(attrs)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LiveFileIdentity {
    pub(crate) vol_serial: u32,
    pub(crate) file_id_128: u128,
    pub(crate) n_links: u32,
    pub(crate) logical_size: u64,
    pub(crate) mtime_ns: u128,
    pub(crate) has_extd_id: bool,
    pub(crate) has_basic_info: bool,
}

/// Queries 128-bit `FileIdInfo` + `FileBasicInfo` (`ChangeTime` / `CreationTime` / `LastWriteTime`)
/// + `BY_HANDLE_FILE_INFORMATION` from an already-open file handle, returning `None` if the handle
/// refers to a directory, device, reparse point, or cloud placeholder.
/// Folding NTFS/ReFS `FILE_BASIC_INFO.ChangeTime` into the upper 64 bits of `mtime_ns` guarantees
/// warm `HashCache` invalidation even when an in-place same-size modification restores `LastWriteTime`
/// via Win32 `SetFileTime` (`B02`/`B03`/`B08`).
pub(crate) fn query_identity_128_from_raw_handle(
    handle: *mut core::ffi::c_void,
) -> Option<LiveFileIdentity> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    if ok == 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DEVICE) != 0
        || should_skip_cloud_placeholder(info.dwFileAttributes)
    {
        return None;
    }
    let file_index_64 = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
    let logical_size = ((info.nFileSizeHigh as u64) << 32) | (info.nFileSizeLow as u64);
    let base_mtime_ns = filetime_to_unix_ns(info.ftLastWriteTime);

    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    let basic_ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    let (mtime_ns, has_basic_info) = if basic_ok != 0 {
        if (basic.FileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0
            || (basic.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
            || (basic.FileAttributes & FILE_ATTRIBUTE_DEVICE) != 0
            || should_skip_cloud_placeholder(basic.FileAttributes)
        {
            return None;
        }
        let mtime_ticks = basic.LastWriteTime.max(0) as u64;
        let change_ticks = basic.ChangeTime.max(0) as u64;
        let ctime_ticks = basic.CreationTime.max(0) as u64;
        let meta_mix = change_ticks
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(ctime_ticks.rotate_left(17));
        let mixed = filetime_ticks_to_unix_ns(mtime_ticks) ^ (u128::from(meta_mix) << 64);
        (mixed, true)
    } else {
        (base_mtime_ns, false)
    };

    let mut id_info: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    let id_ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&mut id_info as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    let (file_id_128, has_extd_id) = if id_ok != 0 {
        (u128::from_le_bytes(id_info.FileId.Identifier), true)
    } else {
        (u128::from(file_index_64), false)
    };

    Some(LiveFileIdentity {
        vol_serial: info.dwVolumeSerialNumber,
        file_id_128,
        n_links: info.nNumberOfLinks,
        logical_size,
        mtime_ns,
        has_extd_id,
        has_basic_info,
    })
}

/// Opens a zero-data metadata handle (`FILE_READ_ATTRIBUTES` with `0`-access fallback,
/// `FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_OPEN_REPARSE_POINT`) after `precheck_regular_local_file`
/// to verify live 128-bit `FileId`, link count, size, and `(LastWriteTime, ChangeTime, CreationTime)`.
pub(crate) fn query_live_file_identity_128(path: &Path) -> Option<LiveFileIdentity> {
    let _ = precheck_regular_local_file(path)?;
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let flags = FILE_ATTRIBUTE_NORMAL
        | FILE_FLAG_BACKUP_SEMANTICS
        | FILE_FLAG_OPEN_REPARSE_POINT
        | FILE_FLAG_OPEN_NO_RECALL;
    let mut handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            )
        };
    }
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return None;
    }
    let guard = RawHandleGuard(handle);
    query_identity_128_from_raw_handle(guard.0)
}

/// Opens a single metadata handle to retrieve both hardlink identity and (optionally)
/// compressed/allocated on-disk size, halving kernel transitions for large/compressed files.
pub(super) fn query_hardlink_and_allocated(
    path: &Path,
    need_alloc: bool,
    logical_size: u64,
) -> Option<(u32, u128, u32, u64)> {
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let flags = FILE_ATTRIBUTE_NORMAL
        | FILE_FLAG_BACKUP_SEMANTICS
        | FILE_FLAG_OPEN_REPARSE_POINT
        | FILE_FLAG_OPEN_NO_RECALL;
    let access = if need_alloc { FILE_READ_ATTRIBUTES } else { 0 };
    let mut handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    let mut has_read_attr = need_alloc;
    if (handle == INVALID_HANDLE_VALUE || handle.is_null()) && need_alloc {
        // Fallback to zero-access handle if FILE_READ_ATTRIBUTES was denied (e.g., locked system files).
        has_read_attr = false;
        handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            )
        };
    }
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return None;
    }

    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    let mut alloc_sz = logical_size;
    if ok != 0 && has_read_attr && logical_size >= 65536 {
        let mut comp: FILE_COMPRESSION_INFO = unsafe { std::mem::zeroed() };
        let cok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileCompressionInfo,
                (&mut comp as *mut FILE_COMPRESSION_INFO).cast(),
                std::mem::size_of::<FILE_COMPRESSION_INFO>() as u32,
            )
        };
        if cok != 0 {
            let compressed = comp.CompressedFileSize as u64;
            alloc_sz = if compressed == 0 && logical_size > 0 {
                0
            } else {
                compressed.min(logical_size)
            };
        }
    }
    let id_opt = query_identity_128_from_raw_handle(handle);
    unsafe {
        CloseHandle(handle);
    }
    let id = id_opt?;
    Some((
        id.vol_serial,
        id.file_id_128,
        id.n_links,
        alloc_sz,
    ))
}

const WIN_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;

#[inline]
pub(super) fn filetime_ticks_to_unix_secs(ticks: u64) -> u64 {
    ticks.saturating_sub(WIN_TO_UNIX_EPOCH_100NS) / 10_000_000
}

#[inline]
pub(super) fn filetime_ticks_to_unix_ns(ticks: u64) -> u128 {
    u128::from(ticks.saturating_sub(WIN_TO_UNIX_EPOCH_100NS)) * 100
}

#[inline]
pub(super) fn filetime_to_unix_secs(ft: FILETIME) -> u64 {
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    filetime_ticks_to_unix_secs(ticks)
}

#[inline]
pub(super) fn filetime_to_unix_ns(ft: FILETIME) -> u128 {
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    filetime_ticks_to_unix_ns(ticks)
}

#[derive(Debug)]
pub(crate) struct FastDirEntry {
    pub(crate) file_name: OsString,
    pub(crate) attributes: u32,
    pub(crate) size: u64,
    pub(crate) mtime_unix: u64,
    pub(crate) ctime_unix: u64,
    pub(crate) mtime_ns: u128,
    pub(crate) file_id_128: u128,
}

impl FastDirEntry {
    #[inline]
    pub(crate) fn is_dir(&self) -> bool {
        (self.attributes & FILE_ATTRIBUTE_DIRECTORY) != 0
    }
}

struct FindHandleGuard(*mut core::ffi::c_void);

impl Drop for FindHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                FindClose(self.0);
            }
        }
    }
}

/// High-throughput Win32 directory enumerator using `FindFirstFileExW` with
/// `FindExInfoBasic` (skips 8.3 short names) and `FIND_FIRST_EX_LARGE_FETCH`
/// (64 KiB kernel enumeration buffers). Returns metadata directly from `WIN32_FIND_DATAW`
/// without per-entry `stat` calls, plus an optional partial-enumeration error if `FindNextFileW`
/// terminated abnormally mid-directory (A41).
pub(crate) fn read_dir_fast(
    dir: &Path,
) -> std::io::Result<(Vec<FastDirEntry>, Option<std::io::Error>)> {
    let long_dir = win32_long_path(dir);
    let mut pattern: Vec<u16> = long_dir.as_os_str().encode_wide().collect();
    if pattern.last().copied() != Some(b'\\' as u16) {
        pattern.push(b'\\' as u16);
    }
    pattern.push(b'*' as u16);
    pattern.push(0);

    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe {
        FindFirstFileExW(
            pattern.as_ptr(),
            FindExInfoBasic,
            (&mut data as *mut WIN32_FIND_DATAW).cast(),
            FindExSearchNameMatch,
            std::ptr::null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        let err = unsafe { GetLastError() };
        if err == ERROR_FILE_NOT_FOUND || err == ERROR_NO_MORE_FILES {
            return Ok((Vec::new(), None));
        }
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }

    let guard = FindHandleGuard(handle);
    let mut entries = Vec::with_capacity(32);
    let mut partial_error = None;

    loop {
        let name_len = data
            .cFileName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(data.cFileName.len());
        let name_slice = &data.cFileName[..name_len];
        let is_dot = (name_len == 1 && name_slice[0] == b'.' as u16)
            || (name_len == 2 && name_slice[0] == b'.' as u16 && name_slice[1] == b'.' as u16);
        if !is_dot && name_len > 0 {
            let size = (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow);
            entries.push(FastDirEntry {
                file_name: OsString::from_wide(name_slice),
                attributes: data.dwFileAttributes,
                size,
                mtime_unix: filetime_to_unix_secs(data.ftLastWriteTime),
                ctime_unix: filetime_to_unix_secs(data.ftCreationTime),
                mtime_ns: filetime_to_unix_ns(data.ftLastWriteTime),
                file_id_128: 0,
            });
        }

        let ok = unsafe { FindNextFileW(guard.0, &mut data) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NO_MORE_FILES {
                break;
            }
            // Surface unexpected mid-enumeration errors while keeping entries read so far (A41).
            partial_error = Some(std::io::Error::from_raw_os_error(err as i32));
            break;
        }
    }

    Ok((entries, partial_error))
}

#[repr(align(8))]
struct AlignedDirInfoBuf([u8; 65536]);

thread_local! {
    static DIR_ID_INFO_BUF: std::cell::RefCell<AlignedDirInfoBuf> =
        std::cell::RefCell::new(AlignedDirInfoBuf([0u8; 65536]));
}

struct RawHandleGuard(*mut core::ffi::c_void);

impl Drop for RawHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Exact 88-byte fixed prefix of `FILE_ID_EXTD_DIR_INFO` (excluding `FileName: [u16; 1]` and
/// trailing struct alignment padding), preventing any out-of-bounds read when the last entry in
/// a 64 KiB buffer has a 2- or 4-byte filename ending right at `buf.len()` (B05).
#[repr(C)]
#[derive(Clone, Copy)]
struct FileIdExtdDirInfoHeader {
    next_entry_offset: u32,
    file_index: u32,
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    end_of_file: i64,
    allocation_size: i64,
    file_attributes: u32,
    file_name_length: u32,
    ea_size: u32,
    reparse_point_tag: u32,
    file_id: [u8; 16],
}

const EXTD_DIR_HEADER_LEN: usize = 88;
const _: () = assert!(std::mem::size_of::<FileIdExtdDirInfoHeader>() == EXTD_DIR_HEADER_LEN);
const _: () = assert!(std::mem::offset_of!(FILE_ID_EXTD_DIR_INFO, FileName) == EXTD_DIR_HEADER_LEN);

/// Bounds- and alignment-checked parser for a `FileIdExtdDirectoryInfo` buffer batch.
/// Returns `Err` on any truncated, unaligned, or overlapping record so callers surface `partial_error`.
pub(super) fn parse_file_id_extd_dir_info_buffer(
    buf: &[u8],
    entries: &mut Vec<FastDirEntry>,
) -> std::io::Result<()> {
    let invalid = |msg: &'static str| std::io::Error::new(std::io::ErrorKind::InvalidData, msg);
    let mut off = 0usize;
    loop {
        if off % 8 != 0 {
            return Err(invalid("unaligned FILE_ID_EXTD_DIR_INFO entry offset"));
        }
        let header_end = off
            .checked_add(EXTD_DIR_HEADER_LEN)
            .ok_or_else(|| invalid("FILE_ID_EXTD_DIR_INFO header offset overflow"))?;
        if header_end > buf.len() {
            return Err(invalid("truncated FILE_ID_EXTD_DIR_INFO header"));
        }

        let hdr: FileIdExtdDirInfoHeader = unsafe {
            std::ptr::read_unaligned(buf.as_ptr().add(off) as *const FileIdExtdDirInfoHeader)
        };
        let next_off = hdr.next_entry_offset as usize;
        if next_off != 0 && next_off % 8 != 0 {
            return Err(invalid("unaligned FILE_ID_EXTD_DIR_INFO NextEntryOffset"));
        }
        let record_end = if next_off == 0 {
            buf.len()
        } else {
            off.checked_add(next_off)
                .ok_or_else(|| invalid("FILE_ID_EXTD_DIR_INFO NextEntryOffset overflow"))?
        };
        if record_end > buf.len() || record_end <= off {
            return Err(invalid("FILE_ID_EXTD_DIR_INFO NextEntryOffset out of bounds"));
        }

        let name_bytes = hdr.file_name_length as usize;
        if name_bytes < 2 || name_bytes % 2 != 0 {
            return Err(invalid("invalid FILE_ID_EXTD_DIR_INFO FileNameLength"));
        }
        let name_end = header_end
            .checked_add(name_bytes)
            .ok_or_else(|| invalid("FILE_ID_EXTD_DIR_INFO FileNameLength overflow"))?;
        if name_end > record_end {
            return Err(invalid("FILE_ID_EXTD_DIR_INFO FileName exceeds record bounds"));
        }

        let raw_name = &buf[header_end..name_end];
        let name_u16_len = name_bytes / 2;
        let is_dot = (name_u16_len == 1 && raw_name == [b'.', 0])
            || (name_u16_len == 2 && raw_name == [b'.', 0, b'.', 0]);
        if !is_dot {
            let file_name = if name_u16_len <= 260 {
                let mut stack_u16 = [0u16; 260];
                for (dst, chunk) in stack_u16[..name_u16_len]
                    .iter_mut()
                    .zip(raw_name.chunks_exact(2))
                {
                    *dst = u16::from_le_bytes([chunk[0], chunk[1]]);
                }
                OsString::from_wide(&stack_u16[..name_u16_len])
            } else {
                let wide_vec: Vec<u16> = raw_name
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                OsString::from_wide(&wide_vec)
            };

            let size = hdr.end_of_file.max(0) as u64;
            let mtime_ticks = hdr.last_write_time.max(0) as u64;
            let ctime_ticks = hdr.creation_time.max(0) as u64;
            let file_id_128 = u128::from_le_bytes(hdr.file_id);
            entries.push(FastDirEntry {
                file_name,
                attributes: hdr.file_attributes,
                size,
                mtime_unix: filetime_ticks_to_unix_secs(mtime_ticks),
                ctime_unix: filetime_ticks_to_unix_secs(ctime_ticks),
                mtime_ns: filetime_ticks_to_unix_ns(mtime_ticks),
                file_id_128,
            });
        }

        if next_off == 0 {
            break;
        }
        off = record_end;
    }
    Ok(())
}

/// Bulk directory enumerator using `GetFileInformationByHandleEx(..., FileIdExtdDirectoryInfo)`
/// with a 64 KiB thread-local buffer. Unlike `FileIdBothDirectoryInfo`, `FileIdExtdDirectoryInfo`
/// omits 8.3 `ShortName` lookups (matching `FindExInfoBasic` speed) while returning full 128-bit
/// `FileId`, logical `EndOfFile`, attributes, and 100-ns timestamps in bulk with zero per-file opens.
pub(crate) fn read_dir_fast_with_ids(
    dir: &Path,
    is_root: bool,
) -> std::io::Result<(Vec<FastDirEntry>, Option<std::io::Error>)> {
    let long_dir = win32_long_path(dir);
    let wide = to_wide(long_dir.as_os_str());
    let flags = if is_root {
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_NO_RECALL
    } else {
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL
    };
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        let err = unsafe { GetLastError() };
        if err == ERROR_INVALID_FUNCTION
            || err == ERROR_NOT_SUPPORTED
            || err == ERROR_INVALID_PARAMETER
        {
            return read_dir_fast(dir);
        }
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }
    let guard = RawHandleGuard(handle);

    enum DirIdOutcome {
        Ok(Vec<FastDirEntry>, Option<std::io::Error>),
        Fallback,
    }

    let outcome = DIR_ID_INFO_BUF.with(|cell| {
        let mut buf_guard = cell.borrow_mut();
        let buf = &mut buf_guard.0;
        let mut entries = Vec::with_capacity(32);
        let mut partial_error = None;
        let mut first_batch = true;

        loop {
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    guard.0,
                    FileIdExtdDirectoryInfo,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_NO_MORE_FILES || (first_batch && err == ERROR_FILE_NOT_FOUND) {
                    break;
                }
                if first_batch
                    && (err == ERROR_INVALID_FUNCTION
                        || err == ERROR_NOT_SUPPORTED
                        || err == ERROR_INVALID_PARAMETER)
                {
                    return DirIdOutcome::Fallback;
                }
                partial_error = Some(std::io::Error::from_raw_os_error(err as i32));
                break;
            }
            first_batch = false;

            if let Err(parse_err) = parse_file_id_extd_dir_info_buffer(buf, &mut entries) {
                partial_error = Some(parse_err);
                break;
            }
        }
        DirIdOutcome::Ok(entries, partial_error)
    });

    drop(guard);
    match outcome {
        DirIdOutcome::Ok(entries, partial) => Ok((entries, partial)),
        DirIdOutcome::Fallback => read_dir_fast(dir),
    }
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

// ============================================================================
// #103: Space overhead analyzer (VSS shadow storage, sparse delta, NTFS ADS)
// ============================================================================

const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x200;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct AdsStreamEntry {
    pub path: String,
    pub stream_name: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SpaceOverheadReport {
    pub drive: String,
    pub visible_bytes: u64,
    pub vss_used_bytes: Option<u64>,
    pub vss_allocated_bytes: Option<u64>,
    pub vss_requires_elevation: bool,
    pub system_volume_info_bytes: u64,
    pub sparse_saved_bytes: u64,
    pub ads_total_bytes: u64,
    pub top_ads_streams: Vec<AdsStreamEntry>,
}

fn parse_size_unit_bytes(text: &str) -> Option<u64> {
    let mut parts = text.split_whitespace();
    let num_raw = parts.next()?.replace(',', "");
    let num: f64 = num_raw.parse().ok()?;
    let unit = parts.next().unwrap_or("B").to_ascii_uppercase();
    let mul = match unit.as_str() {
        "B" | "BYTES" => 1.0,
        "KB" | "KIB" => 1024.0,
        "MB" | "MIB" => 1024.0 * 1024.0,
        "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((num * mul).round() as u64)
}

/// Parses read-only `vssadmin list shadowstorage` output (handles English and localized lines
/// by extracting `(used_bytes, allocated_bytes)` from numeric+unit pairs when present).
pub fn parse_vss_shadowstorage(
    output: &str,
    target_drive: &str,
) -> (Option<u64>, Option<u64>, bool) {
    let lower = output.to_ascii_lowercase();
    if lower.contains("sufficient permissions")
        || lower.contains("access is denied")
        || lower.contains("elevated")
    {
        return (None, None, true);
    }
    let drive_needle = format!(
        "({}:)",
        target_drive
            .trim()
            .chars()
            .find(|c| c.is_ascii_alphabetic())
            .unwrap_or('C')
            .to_ascii_lowercase()
    );
    let mut in_matching_block = false;
    let mut used: Option<u64> = None;
    let mut allocated: Option<u64> = None;
    let mut seen_sizes_in_block: Vec<u64> = Vec::new();

    for line in output.lines() {
        let t = line.trim();
        let tl = t.to_ascii_lowercase();
        if tl.contains(&drive_needle) {
            in_matching_block = true;
            seen_sizes_in_block.clear();
            continue;
        }
        if t.is_empty() && in_matching_block {
            break;
        }
        if !in_matching_block {
            continue;
        }
        if let Some((_, rhs)) = t.split_once(':') {
            let rhs_t = rhs.trim();
            // Strip trailing percentage like "(12%)"
            let clean = rhs_t.split('(').next().unwrap_or(rhs_t).trim();
            if let Some(bytes) = parse_size_unit_bytes(clean) {
                if tl.contains("used") {
                    used = Some(bytes);
                } else if tl.contains("allocated") {
                    allocated = Some(bytes);
                }
                seen_sizes_in_block.push(bytes);
            }
        }
    }
    // Localized fallback: first numeric size = used, second = allocated
    if used.is_none() && !seen_sizes_in_block.is_empty() {
        used = Some(seen_sizes_in_block[0]);
    }
    if allocated.is_none() && seen_sizes_in_block.len() >= 2 {
        allocated = Some(seen_sizes_in_block[1]);
    }
    (used, allocated, false)
}

#[repr(C)]
struct Win32FindStreamData {
    stream_size: i64,
    c_stream_name: [u16; 296],
}

#[link(name = "kernel32")]
extern "system" {
    fn FindFirstStreamW(
        lp_file_name: *const u16,
        info_level: u32,
        lp_find_stream_data: *mut std::ffi::c_void,
        dw_flags: u32,
    ) -> *mut std::ffi::c_void;
    fn FindNextStreamW(
        h_find_stream: *mut std::ffi::c_void,
        lp_find_stream_data: *mut std::ffi::c_void,
    ) -> i32;
}

/// Enumerates named Alternate Data Streams (`:$DATA` excluded) on a single NTFS file.
pub fn list_file_ads_streams(path: &Path) -> Vec<AdsStreamEntry> {
    let long_p = win32_long_path(path);
    let wide = to_wide(long_p.as_os_str());
    let mut data: Win32FindStreamData = unsafe { std::mem::zeroed() };
    let handle = unsafe { FindFirstStreamW(wide.as_ptr(), 0, (&mut data as *mut _) as *mut _, 0) };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return Vec::new();
    }
    let mut out = Vec::new();
    loop {
        let len = data
            .c_stream_name
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(data.c_stream_name.len());
        let name = String::from_utf16_lossy(&data.c_stream_name[..len]);
        if !name.is_empty() && !name.eq_ignore_ascii_case("::$DATA") && data.stream_size > 0 {
            out.push(AdsStreamEntry {
                path: path.to_string_lossy().to_string(),
                stream_name: name,
                size_bytes: data.stream_size as u64,
            });
        }
        let next = unsafe { FindNextStreamW(handle, (&mut data as *mut _) as *mut _) };
        if next == 0 {
            break;
        }
    }
    unsafe {
        FindClose(handle);
    }
    out
}

/// Scans a directory root for sparse savings and NTFS Alternate Data Streams (bounded).
pub fn scan_ads_and_sparse(root: &Path, max_files: usize) -> (u64, u64, Vec<AdsStreamEntry>) {
    use std::os::windows::fs::MetadataExt;
    let mut sparse_saved = 0u64;
    let mut ads_total = 0u64;
    let mut top_ads: Vec<AdsStreamEntry> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;

    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(win32_long_path(&dir)) else {
            continue;
        };
        for entry in rd.flatten() {
            if seen >= max_files {
                break;
            }
            let p = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(win32_long_path(&p)) else {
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
            seen += 1;
            let logical = meta.len();
            if (attrs & FILE_ATTRIBUTE_SPARSE_FILE) != 0 {
                let alloc = allocated_file_size(&p, logical);
                sparse_saved = sparse_saved.saturating_add(logical.saturating_sub(alloc));
            }
            for s in list_file_ads_streams(&p) {
                ads_total = ads_total.saturating_add(s.size_bytes);
                top_ads.push(s);
            }
        }
    }
    top_ads.sort_by_key(|s| std::cmp::Reverse(s.size_bytes));
    top_ads.truncate(50);
    (sparse_saved, ads_total, top_ads)
}

pub fn analyze_space_overhead(drive: &str, visible_bytes: u64) -> SpaceOverheadReport {
    let letter = drive
        .trim()
        .chars()
        .find(|c| c.is_ascii_alphabetic())
        .unwrap_or('C')
        .to_ascii_uppercase();
    let drive_label = format!("{letter}:");
    let root = PathBuf::from(format!("{letter}:\\"));

    let (vss_used_bytes, vss_allocated_bytes, vss_requires_elevation) = {
        let vss = crate::platform::resolve_system32_exe("vssadmin.exe");
        let mut cmd = std::process::Command::new(vss);
        cmd.args(["list", "shadowstorage"]);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        match crate::project_guard::run_command_with_timeout(
            &mut cmd,
            std::time::Duration::from_secs(5),
        ) {
            Some(out) => {
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                parse_vss_shadowstorage(&text, &drive_label)
            }
            None => (None, None, false),
        }
    };

    let svi_path = root.join("System Volume Information");
    let system_volume_info_bytes = std::fs::read_dir(&svi_path)
        .ok()
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.metadata().ok().map(|m| m.len()))
                .fold(0u64, u64::saturating_add)
        })
        .unwrap_or(0);

    let sample_dir = std::env::var("USERPROFILE")
        .ok()
        .filter(|_| letter == 'C')
        .map(PathBuf::from)
        .unwrap_or_else(|| root.clone());
    let (sparse_saved_bytes, ads_total_bytes, top_ads_streams) =
        scan_ads_and_sparse(&sample_dir, 5_000);

    SpaceOverheadReport {
        drive: drive_label,
        visible_bytes,
        vss_used_bytes,
        vss_allocated_bytes,
        vss_requires_elevation,
        system_volume_info_bytes,
        sparse_saved_bytes,
        ads_total_bytes,
        top_ads_streams,
    }
}

#[cfg(test)]
mod overhead_tests {
    use super::*;

    #[test]
    fn vss_parser_english_localized_and_elevation_denied() {
        let en = "\
For volume: (C:)\\\\?\\Volume{abc}\\
   Shadow Copy Storage volume: (C:)\\\\?\\Volume{abc}\\
   Used Shadow Copy Storage space: 4.50 GB (2%)
   Allocated Shadow Copy Storage space: 10.00 GB (4%)
   Maximum Shadow Copy Storage space: 20.00 GB (8%)
";
        let (used, alloc, elev) = parse_vss_shadowstorage(en, "C:");
        assert!(!elev);
        assert_eq!(used, Some((4.5 * 1024.0 * 1024.0 * 1024.0) as u64));
        assert_eq!(alloc, Some(10 * 1024 * 1024 * 1024));

        // Localized labels still extract used/allocated numerically.
        let de = "\
Für Volume: (C:)\\\\?\\Volume{abc}\\
   Volumenkopie-Speicherort: (C:)\\\\?\\Volume{abc}\\
   Verwendeter Speicherplatz: 2.00 GB (1%)
   Zugewiesener Speicherplatz: 5.00 GB (2%)
";
        let (used_de, alloc_de, elev_de) = parse_vss_shadowstorage(de, "C:");
        assert!(!elev_de);
        assert_eq!(used_de, Some(2 * 1024 * 1024 * 1024));
        assert_eq!(alloc_de, Some(5 * 1024 * 1024 * 1024));

        let denied = "Error: You don't have the sufficient permissions to perform this command.";
        assert_eq!(parse_vss_shadowstorage(denied, "C:"), (None, None, true));
    }

    #[test]
    fn detects_ntfs_ads_stream_in_tempdir() {
        let dir = std::env::temp_dir().join(format!("atlas_ads_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.txt");
        std::fs::write(&file, b"main").unwrap();
        let ads_path = format!("{}:atlas_stream", file.display());
        if std::fs::write(&ads_path, b"hidden_payload_1234").is_ok() {
            let (sparse, total, top) = scan_ads_and_sparse(&dir, 100);
            let _ = sparse;
            assert!(total >= 19);
            assert!(top
                .iter()
                .any(|s| s.stream_name.contains("atlas_stream") && s.size_bytes == 19));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
