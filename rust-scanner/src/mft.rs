use rayon::prelude::*;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_HANDLE_EOF,
    ERROR_JOURNAL_DELETE_IN_PROGRESS, ERROR_JOURNAL_ENTRY_DELETED, ERROR_JOURNAL_NOT_ACTIVE,
    GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetCompressedFileSizeW, GetVolumeInformationW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    INVALID_FILE_SIZE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{
    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, MFT_ENUM_DATA_V0,
    READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0, USN_REASON_CLOSE, USN_REASON_DATA_EXTEND,
    USN_REASON_DATA_OVERWRITE, USN_REASON_DATA_TRUNCATION, USN_REASON_FILE_CREATE,
    USN_REASON_FILE_DELETE, USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME, USN_RECORD_V2,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// Low 48 bits of an NTFS File Reference Number (strips 16-bit sequence number).
pub const FRN_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
/// NTFS root directory MFT record number is always 5.
pub const NTFS_ROOT_FRN: u64 = 5;

pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
pub const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
pub const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x40000;
pub const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x400000;
pub const CLOUD_PLACEHOLDER_FLAGS: u32 =
    FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

/// Default maximum number of USN deltas before falling back to a full MFT rescan.
pub const DEFAULT_MAX_USN_DELTAS: usize = 50_000;

const IOCTL_BUF_SIZE: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MftError {
    NotElevated,
    NotNtfs(String),
    JournalNotActive,
    JournalChanged,
    DeltasTooLarge(usize),
    InvalidDrive(String),
    Io(String),
}

impl std::fmt::Display for MftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MftError::NotElevated => write!(
                f,
                "not elevated (Administrator privileges required for MFT)"
            ),
            MftError::NotNtfs(fs) => write!(f, "filesystem is not NTFS (found {})", fs),
            MftError::JournalNotActive => write!(f, "USN journal is not active on volume"),
            MftError::JournalChanged => write!(f, "USN journal ID changed or cursor out of range"),
            MftError::DeltasTooLarge(n) => {
                write!(f, "USN delta count ({}) exceeded fallback threshold", n)
            }
            MftError::InvalidDrive(d) => write!(f, "invalid drive specification: {}", d),
            MftError::Io(e) => write!(f, "MFT/USN I/O error: {}", e),
        }
    }
}

impl std::error::Error for MftError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeInfo {
    pub drive_letter: char,
    pub root_path: String,
    pub volume_serial: u32,
    pub fs_name: String,
    pub is_ntfs: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsnJournalInfo {
    pub journal_id: u64,
    pub first_usn: i64,
    pub next_usn: i64,
    pub lowest_valid_usn: i64,
    pub max_usn: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MftRawRecord {
    pub frn: u64,
    pub parent_frn: u64,
    pub name: String,
    pub attributes: u32,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MftEntry {
    pub frn: u64,
    pub parent_frn: u64,
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub attributes: u32,
    pub allocated_size: u64,
    pub mtime: u64,
    pub ctime: u64,
    pub in_recycle_bin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsnDelta {
    pub frn: u64,
    pub parent_frn: u64,
    pub name: String,
    pub reason: u32,
    pub attributes: u32,
    pub usn: i64,
    pub is_dir: bool,
    pub is_deleted: bool,
}

#[derive(Clone, Debug)]
pub struct MftScanResult {
    pub volume: VolumeInfo,
    pub journal: UsnJournalInfo,
    pub entries: Vec<MftEntry>,
    pub cloud_skipped: u64,
    pub reparse_skipped: u64,
    pub elapsed_ms: u64,
}

#[inline]
pub fn is_cloud_placeholder(attrs: u32) -> bool {
    (attrs & CLOUD_PLACEHOLDER_FLAGS) != 0
}

#[inline]
pub fn is_reparse_point(attrs: u32) -> bool {
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[inline]
pub fn is_recycle_bin_path(path_lower: &str) -> bool {
    path_lower.contains("\\$recycle.bin\\") || path_lower.ends_with("\\$recycle.bin")
}

fn to_wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub fn normalize_drive_letter(drive: &str) -> Result<char, MftError> {
    let trimmed = drive.trim().trim_start_matches(r"\\?\");
    let first = trimmed
        .chars()
        .next()
        .ok_or_else(|| MftError::InvalidDrive(drive.to_string()))?;
    if !first.is_ascii_alphabetic() {
        return Err(MftError::InvalidDrive(drive.to_string()));
    }
    Ok(first.to_ascii_uppercase())
}

/// Returns `true` if the current process is running with elevated Administrator privileges.
pub fn is_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

/// Queries volume serial number and filesystem name via `GetVolumeInformationW`.
pub fn query_volume_info(drive: &str) -> Result<VolumeInfo, MftError> {
    let letter = normalize_drive_letter(drive)?;
    let root_path = format!("{}:\\", letter);
    let wide_root = to_wide(OsStr::new(&root_path));

    let mut vol_name = [0u16; 261];
    let mut fs_name_buf = [0u16; 261];
    let mut serial: u32 = 0;
    let mut max_comp_len: u32 = 0;
    let mut fs_flags: u32 = 0;

    let ok = unsafe {
        GetVolumeInformationW(
            wide_root.as_ptr(),
            vol_name.as_mut_ptr(),
            vol_name.len() as u32,
            &mut serial,
            &mut max_comp_len,
            &mut fs_flags,
            fs_name_buf.as_mut_ptr(),
            fs_name_buf.len() as u32,
        )
    };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        return Err(MftError::Io(format!(
            "GetVolumeInformationW({}) failed with Win32 error {}",
            root_path, err
        )));
    }

    let fs_len = fs_name_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(fs_name_buf.len());
    let fs_name = String::from_utf16_lossy(&fs_name_buf[..fs_len]);
    let is_ntfs = fs_name.eq_ignore_ascii_case("NTFS");

    Ok(VolumeInfo {
        drive_letter: letter,
        root_path,
        volume_serial: serial,
        fs_name,
        is_ntfs,
    })
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn open_volume_handle(drive_letter: char) -> Result<OwnedHandle, MftError> {
    let dev_path = format!(r"\\.\{}:", drive_letter);
    let wide = to_wide(OsStr::new(&dev_path));
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        let err = unsafe { GetLastError() };
        if err == ERROR_ACCESS_DENIED {
            return Err(MftError::NotElevated);
        }
        return Err(MftError::Io(format!(
            "CreateFileW({}) failed with Win32 error {}",
            dev_path, err
        )));
    }
    Ok(OwnedHandle(handle))
}

fn query_usn_journal_handle(handle: HANDLE) -> Result<UsnJournalInfo, MftError> {
    let mut data: USN_JOURNAL_DATA_V0 = unsafe { std::mem::zeroed() };
    let mut bytes_returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_QUERY_USN_JOURNAL,
            std::ptr::null(),
            0,
            (&mut data as *mut USN_JOURNAL_DATA_V0).cast(),
            std::mem::size_of::<USN_JOURNAL_DATA_V0>() as u32,
            &mut bytes_returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err == ERROR_JOURNAL_NOT_ACTIVE || err == ERROR_JOURNAL_DELETE_IN_PROGRESS {
            return Err(MftError::JournalNotActive);
        }
        if err == ERROR_ACCESS_DENIED {
            return Err(MftError::NotElevated);
        }
        return Err(MftError::Io(format!(
            "FSCTL_QUERY_USN_JOURNAL failed with Win32 error {}",
            err
        )));
    }
    Ok(UsnJournalInfo {
        journal_id: data.UsnJournalID,
        first_usn: data.FirstUsn,
        next_usn: data.NextUsn,
        lowest_valid_usn: data.LowestValidUsn,
        max_usn: data.MaxUsn,
    })
}

/// Queries the active USN journal metadata for a local NTFS drive.
pub fn query_usn_journal(drive: &str) -> Result<UsnJournalInfo, MftError> {
    let vol = query_volume_info(drive)?;
    if !vol.is_ntfs {
        return Err(MftError::NotNtfs(vol.fs_name));
    }
    let handle = open_volume_handle(vol.drive_letter)?;
    query_usn_journal_handle(handle.0)
}

/// Parses a sequence of `USN_RECORD_V2` structs from a raw IOCTL output buffer.
/// `start_offset` is typically 8 (to skip the leading 8-byte next-FRN or next-USN cursor).
pub fn parse_usn_records_v2(buf: &[u8], start_offset: usize) -> Vec<UsnDelta> {
    let mut out = Vec::new();
    let mut offset = start_offset;
    let min_v2_size = std::mem::size_of::<USN_RECORD_V2>();

    while offset + 4 <= buf.len() {
        let record_len = u32::from_le_bytes([
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]) as usize;
        if record_len == 0 || offset + record_len > buf.len() {
            break;
        }
        if record_len >= min_v2_size {
            // Read USN_RECORD_V2 unaligned safely
            let rec: USN_RECORD_V2 = unsafe {
                std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<USN_RECORD_V2>())
            };
            if rec.MajorVersion == 2 {
                let name_off = rec.FileNameOffset as usize;
                let name_len = rec.FileNameLength as usize;
                if name_off + name_len <= record_len && name_len.is_multiple_of(2) {
                    let name_bytes = &buf[offset + name_off..offset + name_off + name_len];
                    let utf16: Vec<u16> = name_bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_le_bytes(*c))
                        .collect();
                    let name = String::from_utf16_lossy(&utf16);
                    let is_dir = (rec.FileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
                    let is_deleted =
                        (rec.Reason & (USN_REASON_FILE_DELETE | USN_REASON_RENAME_OLD_NAME)) != 0;
                    out.push(UsnDelta {
                        frn: rec.FileReferenceNumber & FRN_MASK,
                        parent_frn: rec.ParentFileReferenceNumber & FRN_MASK,
                        name,
                        reason: rec.Reason,
                        attributes: rec.FileAttributes,
                        usn: rec.Usn,
                        is_dir,
                        is_deleted,
                    });
                }
            }
        }
        offset += record_len;
    }
    out
}

/// Reconstructs full Windows paths for every MFT record from parent FRN links.
/// Protected against cycles and orphan records.
pub fn reconstruct_paths(root_path: &str, records: &[MftRawRecord]) -> HashMap<u64, String> {
    let root_trimmed = root_path.trim_end_matches('\\');
    let by_frn: HashMap<u64, (u64, &str)> = records
        .iter()
        .map(|r| (r.frn, (r.parent_frn, r.name.as_str())))
        .collect();

    let mut resolved: HashMap<u64, String> = HashMap::with_capacity(records.len() + 1);
    resolved.insert(NTFS_ROOT_FRN, format!("{}\\", root_trimmed));

    let mut chain: Vec<u64> = Vec::with_capacity(32);

    for rec in records {
        if resolved.contains_key(&rec.frn) {
            continue;
        }
        chain.clear();
        let mut cur = rec.frn;
        let mut base_path: Option<String> = None;

        for _ in 0..256 {
            if let Some(p) = resolved.get(&cur) {
                base_path = Some(p.clone());
                break;
            }
            if cur == NTFS_ROOT_FRN {
                base_path = Some(format!("{}\\", root_trimmed));
                break;
            }
            if chain.contains(&cur) {
                // Cycle guard
                break;
            }
            chain.push(cur);
            match by_frn.get(&cur) {
                Some(&(parent, _)) if parent != cur => cur = parent,
                _ => break,
            }
        }

        if let Some(mut acc) = base_path {
            for &node_frn in chain.iter().rev() {
                if let Some(&(_, name)) = by_frn.get(&node_frn) {
                    if !acc.ends_with('\\') {
                        acc.push('\\');
                    }
                    acc.push_str(name);
                    resolved.insert(node_frn, acc.clone());
                }
            }
        }
    }

    resolved
}

/// Resolves allocated size (via `GetCompressedFileSizeW`), mtime, and ctime for a file path.
/// NEVER opens cloud placeholders or reparse points.
pub fn resolve_file_metadata(path: &Path, attrs: u32) -> Option<(u64, u64, u64)> {
    if is_cloud_placeholder(attrs) || is_reparse_point(attrs) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    let logical_sz = meta.len();
    let alloc_sz = if logical_sz >= 65536 || (attrs & 0x800) != 0 || (attrs & 0x200) != 0 {
        let wide = to_wide(path.as_os_str());
        let mut high: u32 = 0;
        let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
        if low == INVALID_FILE_SIZE {
            logical_sz
        } else {
            let comp = ((high as u64) << 32) | (low as u64);
            if comp == 0 && logical_sz > 0 {
                0
            } else {
                comp.min(logical_sz)
            }
        }
    } else {
        logical_sz
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let ctime = meta
        .created()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some((alloc_sz, mtime, ctime))
}

/// Enumerates the NTFS Master File Table via `FSCTL_ENUM_USN_DATA` and builds the full file tree.
/// Requires elevation and a local NTFS volume; returns `MftError::NotElevated` or `MftError::NotNtfs`
/// otherwise so callers can seamlessly fall back to the rayon directory walker.
pub fn enumerate_mft(drive: &str) -> Result<MftScanResult, MftError> {
    let t0 = Instant::now();
    let volume = query_volume_info(drive)?;
    if !volume.is_ntfs {
        return Err(MftError::NotNtfs(volume.fs_name));
    }

    let handle = open_volume_handle(volume.drive_letter)?;
    let journal = query_usn_journal_handle(handle.0)?;

    let mut enum_data = MFT_ENUM_DATA_V0 {
        StartFileReferenceNumber: 0,
        LowUsn: 0,
        HighUsn: journal.next_usn,
    };

    let mut buf = vec![0u8; IOCTL_BUF_SIZE];
    let mut raw_records: Vec<MftRawRecord> = Vec::with_capacity(65_536);
    let mut cloud_skipped: u64 = 0;
    let mut reparse_skipped: u64 = 0;

    loop {
        let mut bytes_returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle.0,
                FSCTL_ENUM_USN_DATA,
                (&enum_data as *const MFT_ENUM_DATA_V0).cast(),
                std::mem::size_of::<MFT_ENUM_DATA_V0>() as u32,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut bytes_returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_HANDLE_EOF {
                break;
            }
            if err == ERROR_ACCESS_DENIED {
                return Err(MftError::NotElevated);
            }
            return Err(MftError::Io(format!(
                "FSCTL_ENUM_USN_DATA failed with Win32 error {}",
                err
            )));
        }
        let n = bytes_returned as usize;
        if n <= 8 {
            break;
        }
        let next_frn = u64::from_le_bytes([
            buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
        ]);
        let parsed = parse_usn_records_v2(&buf[..n], 8);
        for rec in parsed {
            if is_reparse_point(rec.attributes) {
                reparse_skipped += 1;
                continue;
            }
            if !rec.is_dir && is_cloud_placeholder(rec.attributes) {
                cloud_skipped += 1;
                continue;
            }
            raw_records.push(MftRawRecord {
                frn: rec.frn,
                parent_frn: rec.parent_frn,
                name: rec.name,
                attributes: rec.attributes,
                is_dir: rec.is_dir,
            });
        }
        enum_data.StartFileReferenceNumber = next_frn;
    }

    let paths_map = reconstruct_paths(&volume.root_path, &raw_records);

    // Enrich file sizes & timestamps in parallel (never opening cloud placeholders or reparse points)
    let entries: Vec<MftEntry> = raw_records
        .into_par_iter()
        .filter_map(|rec| {
            let path = paths_map.get(&rec.frn)?.clone();
            let plower = path.to_lowercase();
            let in_recycle_bin = is_recycle_bin_path(&plower);
            let (allocated_size, mtime, ctime) = if rec.is_dir {
                (0, 0, 0)
            } else {
                resolve_file_metadata(Path::new(&path), rec.attributes).unwrap_or((0, 0, 0))
            };
            Some(MftEntry {
                frn: rec.frn,
                parent_frn: rec.parent_frn,
                name: rec.name,
                path,
                is_dir: rec.is_dir,
                attributes: rec.attributes,
                allocated_size,
                mtime,
                ctime,
                in_recycle_bin,
            })
        })
        .collect();

    Ok(MftScanResult {
        volume,
        journal,
        entries,
        cloud_skipped,
        reparse_skipped,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

/// Reads incremental USN journal deltas since `start_usn` for a volume with `journal_id`.
/// Returns `MftError::JournalChanged` if the journal ID changed or `start_usn` is no longer valid,
/// and `MftError::DeltasTooLarge` if the number of records exceeds `max_deltas`.
pub fn read_usn_deltas(
    drive: &str,
    journal_id: u64,
    start_usn: i64,
    max_deltas: usize,
) -> Result<(Vec<UsnDelta>, i64), MftError> {
    let volume = query_volume_info(drive)?;
    if !volume.is_ntfs {
        return Err(MftError::NotNtfs(volume.fs_name));
    }
    let handle = open_volume_handle(volume.drive_letter)?;
    let current = query_usn_journal_handle(handle.0)?;

    if current.journal_id != journal_id || start_usn < current.lowest_valid_usn {
        return Err(MftError::JournalChanged);
    }
    if start_usn >= current.next_usn {
        return Ok((Vec::new(), current.next_usn));
    }

    let reason_mask = USN_REASON_FILE_CREATE
        | USN_REASON_FILE_DELETE
        | USN_REASON_DATA_OVERWRITE
        | USN_REASON_DATA_EXTEND
        | USN_REASON_DATA_TRUNCATION
        | USN_REASON_RENAME_OLD_NAME
        | USN_REASON_RENAME_NEW_NAME
        | USN_REASON_CLOSE;

    let mut read_data = READ_USN_JOURNAL_DATA_V0 {
        StartUsn: start_usn,
        ReasonMask: reason_mask,
        ReturnOnlyOnClose: 0,
        Timeout: 0,
        BytesToWaitFor: 0,
        UsnJournalID: journal_id,
    };

    let mut buf = vec![0u8; IOCTL_BUF_SIZE];
    let mut all_deltas: Vec<UsnDelta> = Vec::new();
    let mut cursor_usn = start_usn;

    loop {
        let mut bytes_returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle.0,
                FSCTL_READ_USN_JOURNAL,
                (&read_data as *const READ_USN_JOURNAL_DATA_V0).cast(),
                std::mem::size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut bytes_returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_HANDLE_EOF {
                break;
            }
            if err == ERROR_JOURNAL_ENTRY_DELETED {
                return Err(MftError::JournalChanged);
            }
            if err == ERROR_JOURNAL_NOT_ACTIVE || err == ERROR_JOURNAL_DELETE_IN_PROGRESS {
                return Err(MftError::JournalNotActive);
            }
            if err == ERROR_ACCESS_DENIED {
                return Err(MftError::NotElevated);
            }
            return Err(MftError::Io(format!(
                "FSCTL_READ_USN_JOURNAL failed with Win32 error {}",
                err
            )));
        }
        let n = bytes_returned as usize;
        if n <= 8 {
            break;
        }
        let next_usn = i64::from_le_bytes([
            buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
        ]);
        let parsed = parse_usn_records_v2(&buf[..n], 8);
        if parsed.is_empty() && next_usn <= cursor_usn {
            break;
        }
        cursor_usn = next_usn;
        all_deltas.extend(parsed);
        if all_deltas.len() > max_deltas {
            return Err(MftError::DeltasTooLarge(all_deltas.len()));
        }
        if next_usn >= current.next_usn {
            break;
        }
        read_data.StartUsn = next_usn;
    }

    Ok((all_deltas, cursor_usn))
}

/// Returns current unix timestamp in seconds.
pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_usn_v2_record(
        frn: u64,
        parent_frn: u64,
        usn: i64,
        reason: u32,
        attrs: u32,
        name: &str,
    ) -> Vec<u8> {
        let utf16: Vec<u16> = name.encode_utf16().collect();
        let name_bytes_len = utf16.len() * 2;
        let header_size = 60usize; // Fixed offset of FileName in USN_RECORD_V2
        let raw_len = header_size + name_bytes_len;
        let aligned_len = (raw_len + 7) & !7;
        let mut buf = vec![0u8; aligned_len];

        buf[0..4].copy_from_slice(&(aligned_len as u32).to_le_bytes()); // RecordLength
        buf[4..6].copy_from_slice(&2u16.to_le_bytes()); // MajorVersion = 2
        buf[6..8].copy_from_slice(&0u16.to_le_bytes()); // MinorVersion = 0
        buf[8..16].copy_from_slice(&frn.to_le_bytes()); // FileReferenceNumber
        buf[16..24].copy_from_slice(&parent_frn.to_le_bytes()); // ParentFileReferenceNumber
        buf[24..32].copy_from_slice(&usn.to_le_bytes()); // Usn
                                                         // 32..40 TimeStamp = 0
        buf[40..44].copy_from_slice(&reason.to_le_bytes()); // Reason
                                                            // 44..48 SourceInfo, 48..52 SecurityId = 0
        buf[52..56].copy_from_slice(&attrs.to_le_bytes()); // FileAttributes
        buf[56..58].copy_from_slice(&(name_bytes_len as u16).to_le_bytes()); // FileNameLength
        buf[58..60].copy_from_slice(&(header_size as u16).to_le_bytes()); // FileNameOffset

        for (i, unit) in utf16.iter().enumerate() {
            let off = header_size + i * 2;
            buf[off..off + 2].copy_from_slice(&unit.to_le_bytes());
        }
        buf
    }

    #[test]
    fn parse_usn_records_v2_parses_multiple_records_and_masks_frn() {
        let mut payload = Vec::new();
        // Leading 8-byte cursor
        payload.extend_from_slice(&999u64.to_le_bytes());
        payload.extend(build_synthetic_usn_v2_record(
            0x0003_0000_0000_0042,
            0x0005_0000_0000_0005,
            1024,
            USN_REASON_FILE_CREATE,
            0x20,
            "report.pdf",
        ));
        payload.extend(build_synthetic_usn_v2_record(
            0x0001_0000_0000_0099,
            0x0003_0000_0000_0042,
            2048,
            USN_REASON_FILE_DELETE,
            FILE_ATTRIBUTE_DIRECTORY,
            "old_dir",
        ));

        let records = parse_usn_records_v2(&payload, 8);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].frn, 0x42);
        assert_eq!(records[0].parent_frn, NTFS_ROOT_FRN);
        assert_eq!(records[0].name, "report.pdf");
        assert!(!records[0].is_dir);
        assert!(!records[0].is_deleted);

        assert_eq!(records[1].frn, 0x99);
        assert_eq!(records[1].parent_frn, 0x42);
        assert_eq!(records[1].name, "old_dir");
        assert!(records[1].is_dir);
        assert!(records[1].is_deleted);
    }

    #[test]
    fn reconstruct_paths_builds_nested_tree_and_handles_cycles() {
        let records = vec![
            MftRawRecord {
                frn: 10,
                parent_frn: NTFS_ROOT_FRN,
                name: "Projects".to_string(),
                attributes: FILE_ATTRIBUTE_DIRECTORY,
                is_dir: true,
            },
            MftRawRecord {
                frn: 20,
                parent_frn: 10,
                name: "ATLAS".to_string(),
                attributes: FILE_ATTRIBUTE_DIRECTORY,
                is_dir: true,
            },
            MftRawRecord {
                frn: 30,
                parent_frn: 20,
                name: "data.bin".to_string(),
                attributes: 0x20,
                is_dir: false,
            },
            // Cyclic orphan pair: must not hang
            MftRawRecord {
                frn: 100,
                parent_frn: 101,
                name: "cycle_a".to_string(),
                attributes: FILE_ATTRIBUTE_DIRECTORY,
                is_dir: true,
            },
            MftRawRecord {
                frn: 101,
                parent_frn: 100,
                name: "cycle_b".to_string(),
                attributes: FILE_ATTRIBUTE_DIRECTORY,
                is_dir: true,
            },
        ];

        let map = reconstruct_paths("C:\\", &records);
        assert_eq!(map.get(&NTFS_ROOT_FRN).map(String::as_str), Some("C:\\"));
        assert_eq!(map.get(&10).map(String::as_str), Some("C:\\Projects"));
        assert_eq!(
            map.get(&20).map(String::as_str),
            Some("C:\\Projects\\ATLAS")
        );
        assert_eq!(
            map.get(&30).map(String::as_str),
            Some("C:\\Projects\\ATLAS\\data.bin")
        );
        assert!(!map.contains_key(&100));
        assert!(!map.contains_key(&101));
    }

    #[test]
    fn cloud_placeholder_and_reparse_detection_flags() {
        assert!(is_cloud_placeholder(FILE_ATTRIBUTE_RECALL_ON_OPEN));
        assert!(is_cloud_placeholder(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS));
        assert!(is_cloud_placeholder(FILE_ATTRIBUTE_OFFLINE));
        assert!(!is_cloud_placeholder(0x20));
        assert!(is_reparse_point(FILE_ATTRIBUTE_REPARSE_POINT));
        assert!(!is_reparse_point(0x20));
        assert!(is_recycle_bin_path(r"c:\$recycle.bin\s-1-5-21\foo.tmp"));
        assert!(!is_recycle_bin_path(r"c:\users\dev\file.txt"));
    }

    #[test]
    fn normalize_drive_letter_handles_variants() {
        assert_eq!(normalize_drive_letter("c:").unwrap(), 'C');
        assert_eq!(normalize_drive_letter("D:\\").unwrap(), 'D');
        assert_eq!(normalize_drive_letter(r"\\?\e:\").unwrap(), 'E');
        assert!(normalize_drive_letter("123").is_err());
    }
}
