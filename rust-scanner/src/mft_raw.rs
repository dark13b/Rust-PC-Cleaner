//! Direct read-only Raw NTFS `$MFT` parser for WizTree-class full-volume scans.
//!
//! Reads `\\.\<drive>:` sequentially via `FSCTL_GET_NTFS_VOLUME_DATA` + `$MFT` Record 0
//! data runs in 4 MiB aligned chunks, extracting filenames, parent FRNs, timestamps,
//! logical/allocated/compressed sizes, and reparse/cloud attributes directly from MFT
//! records with **zero per-file Win32 syscalls**.
//!
//! On any unexpected volume geometry, fragmented `$MFT` `$ATTRIBUTE_LIST`, or I/O error,
//! callers fall back transparently to `FSCTL_ENUM_USN_DATA`.

use crate::mft::{
    is_cloud_placeholder, is_recycle_bin_path, is_reparse_point, open_volume_handle,
    query_usn_journal_handle, query_volume_info, reconstruct_paths, MftEntry, MftError,
    MftRawRecord, MftScanResult, CLOUD_PLACEHOLDER_FLAGS, FIRST_USER_FRN, FRN_MASK, NTFS_ROOT_FRN,
};
use std::collections::HashMap;
use std::time::Instant;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED};
use windows_sys::Win32::Storage::FileSystem::{
    ReadFile, SetFilePointerEx, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BEGIN,
};
use windows_sys::Win32::System::Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER};
use windows_sys::Win32::System::IO::DeviceIoControl;

const FILE_MAGIC: &[u8; 4] = b"FILE";
const ATTR_STANDARD_INFO: u32 = 0x10;
const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_REPARSE_POINT: u32 = 0xC0;
const ATTR_END_MARKER: u32 = 0xFFFF_FFFF;

const MFT_RECORD_IN_USE: u16 = 0x0001;
const MFT_RECORD_IS_DIR: u16 = 0x0002;

const ATTR_FLAG_COMPRESSED: u16 = 0x0001;
const ATTR_FLAG_SPARSE: u16 = 0x8000;

/// 4 MiB sequential read buffer for peak NVMe/SATA throughput while staying memory-light.
const RAW_MFT_CHUNK_BYTES: usize = 4 * 1024 * 1024;
/// Upper safety cap on a single volume's `$MFT` valid data length (16 GiB).
const MAX_MFT_VALID_BYTES: u64 = 16 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MftExtent {
    pub(crate) lcn: u64,
    pub(crate) cluster_count: u64,
}

#[derive(Clone, Debug)]
struct ParsedRecord {
    frn: u64,
    base_frn: u64,
    is_dir: bool,
    parent_frn: Option<u64>,
    name: Option<String>,
    name_ns_rank: u8,
    attributes: u32,
    allocated_size: u64,
    has_data: bool,
    mtime: u64,
    ctime: u64,
}

#[inline]
fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let slice: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(slice))
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let slice: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice))
}

#[inline]
fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let slice: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(u64::from_le_bytes(slice))
}

#[inline]
fn ntfs_filetime_to_unix(ticks: u64) -> u64 {
    ticks.saturating_sub(116_444_736_000_000_000) / 10_000_000
}

/// Applies the NTFS Update Sequence Array (USA) fixup to an in-memory FILE record buffer.
/// Returns `false` if the record header is malformed or a sector signature does not match the USN.
pub(crate) fn apply_usa_fixup(record: &mut [u8]) -> bool {
    if record.len() < 512 || record.get(0..4) != Some(FILE_MAGIC.as_slice()) {
        return false;
    }
    let Some(usa_offset) = read_u16_le(record, 4).map(usize::from) else {
        return false;
    };
    let Some(usa_count) = read_u16_le(record, 6).map(usize::from) else {
        return false;
    };
    if usa_count < 2 || usa_offset < 42 {
        return false;
    }
    let Some(usa_end) = usa_count
        .checked_mul(2)
        .and_then(|n| usa_offset.checked_add(n))
    else {
        return false;
    };
    if usa_end > record.len() {
        return false;
    }
    let sectors = usa_count - 1;
    if sectors * 512 > record.len() {
        return false;
    }
    let usn = [record[usa_offset], record[usa_offset + 1]];
    for s in 0..sectors {
        let sector_end = (s + 1) * 512 - 2;
        if record[sector_end] != usn[0] || record[sector_end + 1] != usn[1] {
            return false;
        }
        let fix_off = usa_offset + (s + 1) * 2;
        record[sector_end] = record[fix_off];
        record[sector_end + 1] = record[fix_off + 1];
    }
    true
}

/// Decodes NTFS non-resident mapping pairs (data runs) into physical cluster extents.
pub(crate) fn decode_data_runs(runs: &[u8]) -> Result<Vec<MftExtent>, MftError> {
    let mut extents = Vec::new();
    let mut pos = 0usize;
    let mut current_lcn: i64 = 0;

    while pos < runs.len() {
        let header = runs[pos];
        if header == 0 {
            break;
        }
        let len_size = (header & 0x0F) as usize;
        let off_size = ((header >> 4) & 0x0F) as usize;
        pos += 1;
        if len_size == 0 || len_size > 8 || off_size > 8 {
            return Err(MftError::Io("Invalid NTFS data run header".into()));
        }
        if pos + len_size + off_size > runs.len() {
            return Err(MftError::Io("Truncated NTFS data run".into()));
        }

        let mut len_bytes = [0u8; 8];
        len_bytes[..len_size].copy_from_slice(&runs[pos..pos + len_size]);
        let cluster_count = u64::from_le_bytes(len_bytes);
        pos += len_size;

        if off_size == 0 {
            // Sparse run — not valid for contiguous $MFT record reads.
            return Err(MftError::Io(
                "Unsupported sparse run in $MFT data attribute".into(),
            ));
        }

        let mut off_bytes = [0u8; 8];
        off_bytes[..off_size].copy_from_slice(&runs[pos..pos + off_size]);
        // Sign-extend two's complement variable-width LCN delta.
        if (runs[pos + off_size - 1] & 0x80) != 0 {
            for b in &mut off_bytes[off_size..] {
                *b = 0xFF;
            }
        }
        let lcn_delta = i64::from_le_bytes(off_bytes);
        pos += off_size;

        current_lcn = current_lcn
            .checked_add(lcn_delta)
            .ok_or_else(|| MftError::Io("Overflow in NTFS data run LCN".into()))?;
        if current_lcn < 0 || cluster_count == 0 {
            return Err(MftError::Io("Negative LCN or zero-length MFT run".into()));
        }
        extents.push(MftExtent {
            lcn: current_lcn as u64,
            cluster_count,
        });
    }

    if extents.is_empty() {
        return Err(MftError::Io("No data runs found in $MFT record 0".into()));
    }
    Ok(extents)
}

/// Extracts `$MFT`'s cluster extents from Record 0's unnamed non-resident `$DATA` attribute.
/// Returns `Err` if `$MFT` Record 0 itself spills into an `$ATTRIBUTE_LIST`.
pub(crate) fn extract_mft_extents_from_record0(
    record: &mut [u8],
) -> Result<Vec<MftExtent>, MftError> {
    if !apply_usa_fixup(record) {
        return Err(MftError::Io(
            "$MFT record 0 failed USA fixup validation".into(),
        ));
    }
    let first_attr = read_u16_le(record, 20).unwrap_or(0) as usize;
    let used_size = (read_u32_le(record, 24).unwrap_or(0) as usize).min(record.len());
    if first_attr < 42 || first_attr >= used_size {
        return Err(MftError::Io(
            "Invalid $MFT record 0 attribute offset".into(),
        ));
    }

    let mut off = first_attr;
    let mut extents: Option<Vec<MftExtent>> = None;

    while off + 8 <= used_size {
        let attr_type = read_u32_le(record, off).unwrap_or(ATTR_END_MARKER);
        if attr_type == ATTR_END_MARKER {
            break;
        }
        let attr_len = read_u32_le(record, off + 4).unwrap_or(0) as usize;
        if attr_len < 16 || off + attr_len > used_size {
            break;
        }
        let attr = &record[off..off + attr_len];
        if attr_type == ATTR_ATTRIBUTE_LIST {
            return Err(MftError::Io(
                "$MFT record 0 has $ATTRIBUTE_LIST; falling back to USN enumeration".into(),
            ));
        }
        if attr_type == ATTR_DATA {
            let non_resident = attr[8];
            let name_len = attr[9];
            if non_resident == 1 && name_len == 0 && attr.len() >= 64 {
                let runs_off = read_u16_le(attr, 32).unwrap_or(0) as usize;
                if runs_off >= 64 && runs_off < attr.len() {
                    extents = Some(decode_data_runs(&attr[runs_off..])?);
                }
            }
        }
        off += attr_len;
    }

    extents.ok_or_else(|| MftError::Io("$MFT record 0 missing non-resident $DATA".into()))
}

#[inline]
fn namespace_rank(ns: u8) -> u8 {
    match ns {
        1 | 3 => 3, // Win32 or Win32&DOS (highest priority)
        0 => 2,     // POSIX
        2 => 1,     // DOS 8.3 short name (lowest priority)
        _ => 0,
    }
}

/// Parses a single in-memory NTFS FILE record after applying USA fixup in place.
fn parse_mft_record(frn: u64, record: &mut [u8]) -> Option<ParsedRecord> {
    if record.len() < 48 || record.get(0..4) != Some(FILE_MAGIC.as_slice()) {
        return None;
    }
    let flags = read_u16_le(record, 22)?;
    if (flags & MFT_RECORD_IN_USE) == 0 {
        return None;
    }
    if !apply_usa_fixup(record) {
        return None;
    }

    let is_dir = (flags & MFT_RECORD_IS_DIR) != 0;
    let base_frn = read_u64_le(record, 32)? & FRN_MASK;
    let first_attr = read_u16_le(record, 20)? as usize;
    let used_size = (read_u32_le(record, 24)? as usize).min(record.len());
    if first_attr < 42 || first_attr >= used_size {
        return None;
    }

    let mut parent_frn: Option<u64> = None;
    let mut name: Option<String> = None;
    let mut name_ns_rank: u8 = 0;
    let mut attributes: u32 = if is_dir { FILE_ATTRIBUTE_DIRECTORY } else { 0 };
    let mut allocated_size: u64 = 0;
    let mut has_data = false;
    let mut mtime: u64 = 0;
    let mut ctime: u64 = 0;

    let mut off = first_attr;
    while off + 8 <= used_size {
        let attr_type = read_u32_le(record, off)?;
        if attr_type == ATTR_END_MARKER {
            break;
        }
        let attr_len = read_u32_le(record, off + 4)? as usize;
        if attr_len < 16 || off + attr_len > used_size {
            break;
        }
        let attr = &record[off..off + attr_len];
        let non_resident = attr[8];
        let name_len = attr[9];

        match attr_type {
            ATTR_STANDARD_INFO if non_resident == 0 && attr.len() >= 24 => {
                let val_len = read_u32_le(attr, 16)? as usize;
                let val_off = read_u16_le(attr, 20)? as usize;
                if let Some(val) = attr.get(val_off..val_off.saturating_add(val_len)) {
                    if val.len() >= 36 {
                        if let Some(ct) = read_u64_le(val, 0) {
                            ctime = ntfs_filetime_to_unix(ct);
                        }
                        if let Some(mt) = read_u64_le(val, 8) {
                            mtime = ntfs_filetime_to_unix(mt);
                        }
                        if let Some(dos_attrs) = read_u32_le(val, 32) {
                            attributes |= dos_attrs;
                        }
                    }
                }
            }
            ATTR_FILE_NAME if non_resident == 0 && attr.len() >= 24 => {
                let val_len = read_u32_le(attr, 16)? as usize;
                let val_off = read_u16_le(attr, 20)? as usize;
                if let Some(val) = attr.get(val_off..val_off.saturating_add(val_len)) {
                    if val.len() >= 66 {
                        let fn_name_len = val[64] as usize;
                        let ns = val[65];
                        let rank = namespace_rank(ns);
                        if let Some(fn_flags) = read_u32_le(val, 56) {
                            // Propagate reparse/cloud/directory attribute flags from $FILE_NAME too.
                            attributes |=
                                fn_flags & (FILE_ATTRIBUTE_REPARSE_POINT | CLOUD_PLACEHOLDER_FLAGS);
                        }
                        if rank > name_ns_rank {
                            let bytes_end = 66usize.saturating_add(fn_name_len.saturating_mul(2));
                            if let Some(utf16_bytes) = val.get(66..bytes_end) {
                                let units: Vec<u16> = utf16_bytes
                                    .as_chunks::<2>()
                                    .0
                                    .iter()
                                    .map(|c| u16::from_le_bytes(*c))
                                    .collect();
                                if let Ok(decoded) = String::from_utf16(&units) {
                                    if !decoded.is_empty() {
                                        if let Some(pfrn) = read_u64_le(val, 0) {
                                            parent_frn = Some(pfrn & FRN_MASK);
                                            name = Some(decoded);
                                            name_ns_rank = rank;
                                        }
                                    }
                                }
                            }
                        }
                        if ctime == 0 {
                            if let Some(ct) = read_u64_le(val, 8) {
                                ctime = ntfs_filetime_to_unix(ct);
                            }
                        }
                        if mtime == 0 {
                            if let Some(mt) = read_u64_le(val, 16) {
                                mtime = ntfs_filetime_to_unix(mt);
                            }
                        }
                    }
                }
            }
            ATTR_DATA if name_len == 0 => {
                if non_resident == 0 && attr.len() >= 24 {
                    let val_len = read_u32_le(attr, 16)? as u64;
                    allocated_size = val_len;
                    has_data = true;
                } else if non_resident == 1 && attr.len() >= 64 {
                    let lowest_vcn = read_u64_le(attr, 16)?;
                    if lowest_vcn == 0 {
                        let attr_flags = read_u16_le(attr, 12).unwrap_or(0);
                        let comp_unit = read_u16_le(attr, 34).unwrap_or(0);
                        let real_size = read_u64_le(attr, 48).unwrap_or(0);
                        let is_comp_or_sparse = comp_unit > 0
                            || (attr_flags & (ATTR_FLAG_COMPRESSED | ATTR_FLAG_SPARSE)) != 0;
                        let effective = if is_comp_or_sparse && attr.len() >= 72 {
                            let comp_size = read_u64_le(attr, 64).unwrap_or(real_size);
                            if comp_size == 0 && real_size > 0 {
                                0
                            } else {
                                comp_size.min(real_size)
                            }
                        } else {
                            real_size
                        };
                        allocated_size = effective;
                        has_data = true;
                    }
                }
            }
            ATTR_REPARSE_POINT => {
                attributes |= FILE_ATTRIBUTE_REPARSE_POINT;
            }
            _ => {}
        }

        off += attr_len;
    }

    Some(ParsedRecord {
        frn,
        base_frn,
        is_dir,
        parent_frn,
        name,
        name_ns_rank,
        attributes,
        allocated_size: if is_dir { 0 } else { allocated_size },
        has_data,
        mtime,
        ctime,
    })
}

fn read_volume_at(
    handle: windows_sys::Win32::Foundation::HANDLE,
    offset: u64,
    buf: &mut [u8],
) -> Result<usize, MftError> {
    let offset_i64 = i64::try_from(offset)
        .map_err(|_| MftError::Io(format!("Volume offset {} exceeds i64::MAX", offset)))?;
    let mut new_pos: i64 = 0;
    let ok = unsafe { SetFilePointerEx(handle, offset_i64, &mut new_pos, FILE_BEGIN) };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        return Err(MftError::Io(format!(
            "SetFilePointerEx({}) failed with Win32 error {}",
            offset, err
        )));
    }
    let mut read_bytes: u32 = 0;
    let ok = unsafe {
        ReadFile(
            handle,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut read_bytes,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err == ERROR_ACCESS_DENIED {
            return Err(MftError::NotElevated);
        }
        return Err(MftError::Io(format!(
            "ReadFile(offset={}, len={}) failed with Win32 error {}",
            offset,
            buf.len(),
            err
        )));
    }
    Ok(read_bytes as usize)
}

/// Enumerates a local NTFS volume by reading its `$MFT` extents directly in sequential 4 MiB chunks.
/// Returns `MftScanResult` with exact sizes, timestamps, and paths with zero per-file Win32 syscalls.
pub(crate) fn enumerate_mft_raw_local(drive: &str) -> Result<MftScanResult, MftError> {
    let t0 = Instant::now();
    let volume = query_volume_info(drive)?;
    if !volume.is_ntfs {
        return Err(MftError::NotNtfs(volume.fs_name));
    }

    let handle = open_volume_handle(volume.drive_letter)?;
    let journal = query_usn_journal_handle(handle.0)?;

    let mut ntfs_data: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    let mut bytes_returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            FSCTL_GET_NTFS_VOLUME_DATA,
            std::ptr::null(),
            0,
            (&mut ntfs_data as *mut NTFS_VOLUME_DATA_BUFFER).cast(),
            std::mem::size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
            &mut bytes_returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err == ERROR_ACCESS_DENIED {
            return Err(MftError::NotElevated);
        }
        return Err(MftError::Io(format!(
            "FSCTL_GET_NTFS_VOLUME_DATA failed with Win32 error {}",
            err
        )));
    }

    let bytes_per_sector = ntfs_data.BytesPerSector as usize;
    let bytes_per_cluster = ntfs_data.BytesPerCluster as u64;
    let record_size = ntfs_data.BytesPerFileRecordSegment as usize;
    let mft_valid_len = ntfs_data.MftValidDataLength as u64;
    let mft_start_lcn = ntfs_data.MftStartLcn as u64;

    if !bytes_per_sector.is_power_of_two()
        || !(512..=4096).contains(&bytes_per_sector)
        || bytes_per_cluster < bytes_per_sector as u64
        || !bytes_per_cluster.is_power_of_two()
        || !(512..=4096).contains(&record_size)
        || !record_size.is_power_of_two()
        || mft_valid_len < record_size as u64
        || mft_valid_len > MAX_MFT_VALID_BYTES
        || mft_start_lcn == 0
    {
        return Err(MftError::Io("Unsupported NTFS volume geometry".into()));
    }

    // Read Record 0 ($MFT itself) using sector-aligned buffer to locate all $MFT cluster extents.
    let rec0_read_len = record_size.max(bytes_per_sector);
    let mut rec0_buf = vec![0u8; rec0_read_len];
    let rec0_offset = mft_start_lcn
        .checked_mul(bytes_per_cluster)
        .ok_or_else(|| MftError::Io("Overflow computing $MFT start offset".into()))?;
    let got0 = read_volume_at(handle.0, rec0_offset, &mut rec0_buf)?;
    if got0 < record_size {
        return Err(MftError::Io("Short read on $MFT record 0".into()));
    }
    let extents = extract_mft_extents_from_record0(&mut rec0_buf[..record_size])?;

    // Verify extent coverage matches $MFT valid length and every extent aligns to record_size
    // so FRN indexing across extents can never drift.
    let mut total_extent_bytes: u64 = 0;
    for extent in &extents {
        let ext_bytes = extent
            .cluster_count
            .checked_mul(bytes_per_cluster)
            .ok_or_else(|| MftError::Io("Overflow computing $MFT extent length".into()))?;
        if !ext_bytes.is_multiple_of(record_size as u64) {
            return Err(MftError::Io(
                "$MFT extent not aligned to file record segment size".into(),
            ));
        }
        total_extent_bytes = total_extent_bytes
            .checked_add(ext_bytes)
            .ok_or_else(|| MftError::Io("Overflow summing $MFT extent lengths".into()))?;
    }
    if total_extent_bytes < mft_valid_len {
        return Err(MftError::Io(
            "$MFT data runs cover fewer bytes than MftValidDataLength".into(),
        ));
    }

    let est_records = (mft_valid_len / record_size as u64).min(2_000_000) as usize;
    let mut base_records: HashMap<u64, ParsedRecord> = HashMap::with_capacity(est_records / 2);
    let mut extensions: Vec<ParsedRecord> = Vec::new();

    // Ensure chunk size is aligned to both sector size and MFT record size.
    let align = bytes_per_sector.max(record_size);
    let chunk_cap = (RAW_MFT_CHUNK_BYTES / align) * align;
    let mut chunk_buf = vec![0u8; chunk_cap];

    let mut remaining_mft = mft_valid_len;
    let mut frn_cursor: u64 = 0;

    for extent in extents {
        if remaining_mft < record_size as u64 {
            break;
        }
        let extent_bytes = extent
            .cluster_count
            .checked_mul(bytes_per_cluster)
            .ok_or_else(|| MftError::Io("Overflow computing $MFT extent length".into()))?;
        let mut extent_offset = extent
            .lcn
            .checked_mul(bytes_per_cluster)
            .ok_or_else(|| MftError::Io("Overflow computing $MFT extent offset".into()))?;
        let mut extent_rem = extent_bytes.min(remaining_mft);

        while extent_rem >= record_size as u64 {
            let want = (extent_rem as usize).min(chunk_cap);
            let expected_recs = want / record_size;
            // Round up to sector alignment when reading the tail of $MFT.
            let aligned_read = want.div_ceil(bytes_per_sector) * bytes_per_sector;
            let got = read_volume_at(handle.0, extent_offset, &mut chunk_buf[..aligned_read])?;
            let usable = got.min(want);
            let complete_recs = usable / record_size;
            if complete_recs < expected_recs {
                return Err(MftError::Io(format!(
                    "Unexpected short read mid-$MFT (got {} of {} records)",
                    complete_recs, expected_recs
                )));
            }

            for i in 0..complete_recs {
                let rec_frn = frn_cursor + i as u64;
                let start = i * record_size;
                let end = start + record_size;
                if let Some(parsed) = parse_mft_record(rec_frn, &mut chunk_buf[start..end]) {
                    if parsed.base_frn == 0 {
                        base_records.insert(parsed.frn, parsed);
                    } else {
                        extensions.push(parsed);
                    }
                }
            }

            let consumed = (complete_recs * record_size) as u64;
            frn_cursor += complete_recs as u64;
            extent_offset += consumed;
            extent_rem -= consumed;
            remaining_mft -= consumed;
        }
    }

    // Merge extension records ($ATTRIBUTE_LIST overflow segments) onto their base records.
    for ext in extensions {
        if let Some(base) = base_records.get_mut(&ext.base_frn) {
            base.attributes |= ext.attributes;
            if !base.has_data && ext.has_data && !base.is_dir {
                base.allocated_size = ext.allocated_size;
                base.has_data = true;
            }
            if ext.name_ns_rank > base.name_ns_rank {
                if let (Some(pfrn), Some(n)) = (ext.parent_frn, ext.name) {
                    base.parent_frn = Some(pfrn);
                    base.name = Some(n);
                    base.name_ns_rank = ext.name_ns_rank;
                }
            }
            if base.mtime == 0 && ext.mtime > 0 {
                base.mtime = ext.mtime;
            }
            if base.ctime == 0 && ext.ctime > 0 {
                base.ctime = ext.ctime;
            }
        }
    }

    let mut raw_records: Vec<MftRawRecord> = Vec::with_capacity(base_records.len());
    let mut cloud_skipped: u64 = 0;
    let mut reparse_skipped: u64 = 0;

    for rec in base_records.values() {
        if rec.frn < FIRST_USER_FRN {
            continue;
        }
        let (Some(parent_frn), Some(name)) = (rec.parent_frn, rec.name.as_ref()) else {
            continue;
        };
        if parent_frn < FIRST_USER_FRN && parent_frn != NTFS_ROOT_FRN {
            continue;
        }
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
            parent_frn,
            name: name.clone(),
            attributes: rec.attributes,
            is_dir: rec.is_dir,
        });
    }

    let paths_map = reconstruct_paths(&volume.root_path, &raw_records);

    let mut entries: Vec<MftEntry> = Vec::with_capacity(raw_records.len());
    for rec in raw_records {
        let Some(path) = paths_map.get(&rec.frn) else {
            continue;
        };
        let Some(parsed) = base_records.get(&rec.frn) else {
            continue;
        };
        let plower = path.to_lowercase();
        let in_recycle_bin = is_recycle_bin_path(&plower);
        entries.push(MftEntry {
            frn: rec.frn,
            parent_frn: rec.parent_frn,
            name: rec.name,
            path: path.clone(),
            is_dir: rec.is_dir,
            attributes: rec.attributes,
            allocated_size: if rec.is_dir { 0 } else { parsed.allocated_size },
            mtime: parsed.mtime,
            ctime: parsed.ctime,
            in_recycle_bin,
        });
    }

    Ok(MftScanResult {
        volume,
        journal,
        entries,
        cloud_skipped,
        reparse_skipped,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_mft_record(
        flags: u16,
        base_frn: u64,
        attrs_payload: &[u8],
        usn: u16,
    ) -> Vec<u8> {
        let mut rec = vec![0u8; 1024];
        rec[0..4].copy_from_slice(FILE_MAGIC);
        // USA at offset 48, count = 3 (1 USN + 2 sectors)
        rec[4..6].copy_from_slice(&48u16.to_le_bytes());
        rec[6..8].copy_from_slice(&3u16.to_le_bytes());
        // First attribute at offset 56 (8-byte aligned)
        let first_attr = 56usize;
        rec[20..22].copy_from_slice(&(first_attr as u16).to_le_bytes());
        rec[22..24].copy_from_slice(&flags.to_le_bytes());
        let used_size = first_attr + attrs_payload.len() + 4;
        rec[24..28].copy_from_slice(&(used_size as u32).to_le_bytes());
        rec[28..32].copy_from_slice(&1024u32.to_le_bytes());
        rec[32..40].copy_from_slice(&base_frn.to_le_bytes());

        rec[first_attr..first_attr + attrs_payload.len()].copy_from_slice(attrs_payload);
        rec[first_attr + attrs_payload.len()..first_attr + attrs_payload.len() + 4]
            .copy_from_slice(&ATTR_END_MARKER.to_le_bytes());

        // Populate USA and replace end-of-sector bytes with USN
        rec[48..50].copy_from_slice(&usn.to_le_bytes());
        let s0 = [rec[510], rec[511]];
        let s1 = [rec[1022], rec[1023]];
        rec[50..52].copy_from_slice(&s0);
        rec[52..54].copy_from_slice(&s1);
        rec[510..512].copy_from_slice(&usn.to_le_bytes());
        rec[1022..1024].copy_from_slice(&usn.to_le_bytes());
        rec
    }

    fn resident_attr(attr_type: u32, value: &[u8]) -> Vec<u8> {
        let header_len = 24usize;
        let total = (header_len + value.len() + 7) & !7;
        let mut out = vec![0u8; total];
        out[0..4].copy_from_slice(&attr_type.to_le_bytes());
        out[4..8].copy_from_slice(&(total as u32).to_le_bytes());
        out[8] = 0; // resident
        out[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
        out[20..22].copy_from_slice(&(header_len as u16).to_le_bytes());
        out[header_len..header_len + value.len()].copy_from_slice(value);
        out
    }

    fn file_name_value(parent_frn: u64, name: &str, ns: u8, flags: u32) -> Vec<u8> {
        let utf16: Vec<u16> = name.encode_utf16().collect();
        let mut val = vec![0u8; 66 + utf16.len() * 2];
        val[0..8].copy_from_slice(&parent_frn.to_le_bytes());
        val[56..60].copy_from_slice(&flags.to_le_bytes());
        val[64] = utf16.len() as u8;
        val[65] = ns;
        for (i, u) in utf16.iter().enumerate() {
            val[66 + i * 2..68 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        val
    }

    #[test]
    fn decode_data_runs_handles_multi_extent_signed_deltas() {
        // Run 1: len=0x10 (16 clusters), lcn_delta=+0x100 (256)
        // Run 2: len=0x08 (8 clusters), lcn_delta=-0x20 (-32 => LCN 224)
        // Terminator: 0x00
        let runs = [0x21, 0x10, 0x00, 0x01, 0x11, 0x08, 0xE0, 0x00];
        let extents = decode_data_runs(&runs).expect("decode runs");
        assert_eq!(
            extents,
            vec![
                MftExtent {
                    lcn: 256,
                    cluster_count: 16
                },
                MftExtent {
                    lcn: 224,
                    cluster_count: 8
                },
            ]
        );
    }

    #[test]
    fn parse_mft_record_prefers_win32_name_and_reads_nonresident_and_compressed_sizes() {
        let unix_ts: u64 = 1_750_000_000;
        let ft = unix_ts * 10_000_000 + 116_444_736_000_000_000;
        let mut std_info = vec![0u8; 48];
        std_info[0..8].copy_from_slice(&ft.to_le_bytes()); // ctime
        std_info[8..16].copy_from_slice(&ft.to_le_bytes()); // mtime
        std_info[32..36].copy_from_slice(&0x20u32.to_le_bytes()); // archive

        let mut payload = Vec::new();
        payload.extend(resident_attr(ATTR_STANDARD_INFO, &std_info));
        // DOS 8.3 short name first, Win32 long name second
        payload.extend(resident_attr(
            ATTR_FILE_NAME,
            &file_name_value(NTFS_ROOT_FRN, "REPORT~1.PDF", 2, 0x20),
        ));
        payload.extend(resident_attr(
            ATTR_FILE_NAME,
            &file_name_value(NTFS_ROOT_FRN, "Annual Report 2026.pdf", 1, 0x20),
        ));

        // Non-resident compressed $DATA: real_size = 10_000_000, compressed_size = 3_500_000
        let mut data_attr = vec![0u8; 72];
        data_attr[0..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
        data_attr[4..8].copy_from_slice(&72u32.to_le_bytes());
        data_attr[8] = 1; // non-resident
        data_attr[12..14].copy_from_slice(&ATTR_FLAG_COMPRESSED.to_le_bytes());
        data_attr[34..36].copy_from_slice(&4u16.to_le_bytes()); // compression_unit
        data_attr[48..56].copy_from_slice(&10_000_000u64.to_le_bytes());
        data_attr[64..72].copy_from_slice(&3_500_000u64.to_le_bytes());
        payload.extend(data_attr);

        let mut rec = build_synthetic_mft_record(MFT_RECORD_IN_USE, 0, &payload, 0x1234);
        let parsed = parse_mft_record(42, &mut rec).expect("parse record");
        assert_eq!(parsed.frn, 42);
        assert_eq!(parsed.name.as_deref(), Some("Annual Report 2026.pdf"));
        assert_eq!(parsed.parent_frn, Some(NTFS_ROOT_FRN));
        assert_eq!(parsed.allocated_size, 3_500_000);
        assert_eq!(parsed.mtime, unix_ts);
        assert_eq!(parsed.ctime, unix_ts);
        assert!(!parsed.is_dir);
    }

    #[test]
    fn usa_fixup_rejects_torn_sector() {
        let mut rec = build_synthetic_mft_record(MFT_RECORD_IN_USE, 0, &[], 0xABCD);
        // Corrupt sector 0 signature
        rec[510] ^= 0xFF;
        assert!(!apply_usa_fixup(&mut rec));
    }

    #[test]
    fn parse_mft_record_flags_reparse_points_and_skips_unused_records() {
        let mut payload = Vec::new();
        payload.extend(resident_attr(
            ATTR_FILE_NAME,
            &file_name_value(NTFS_ROOT_FRN, "symlink_dir", 1, 0),
        ));
        payload.extend(resident_attr(ATTR_REPARSE_POINT, &[0u8; 16]));

        let mut rec =
            build_synthetic_mft_record(MFT_RECORD_IN_USE | MFT_RECORD_IS_DIR, 0, &payload, 0x0007);
        let parsed = parse_mft_record(99, &mut rec).expect("parse reparse record");
        assert!(is_reparse_point(parsed.attributes));

        let mut deleted = build_synthetic_mft_record(0, 0, &payload, 0x0008);
        assert!(parse_mft_record(100, &mut deleted).is_none());
    }

    #[test]
    fn extract_mft_extents_from_record0_reads_runs_and_rejects_attribute_list() {
        // Non-resident unnamed $DATA with 1 run: len=0x20 (32 clusters), lcn=+0x400 (1024)
        let runs = [0x21u8, 0x20, 0x00, 0x04, 0x00];
        let mut data_attr = vec![0u8; 72];
        data_attr[0..4].copy_from_slice(&ATTR_DATA.to_le_bytes());
        data_attr[4..8].copy_from_slice(&72u32.to_le_bytes());
        data_attr[8] = 1; // non-resident
        data_attr[32..34].copy_from_slice(&64u16.to_le_bytes());
        data_attr[64..64 + runs.len()].copy_from_slice(&runs);

        let mut rec0 = build_synthetic_mft_record(MFT_RECORD_IN_USE, 0, &data_attr, 0x0011);
        let extents = extract_mft_extents_from_record0(&mut rec0).expect("extract extents");
        assert_eq!(
            extents,
            vec![MftExtent {
                lcn: 1024,
                cluster_count: 32
            }]
        );

        // If Record 0 has $ATTRIBUTE_LIST, we must fail safely to trigger USN fallback.
        let mut payload = resident_attr(ATTR_ATTRIBUTE_LIST, &[0u8; 24]);
        payload.extend(&data_attr);
        let mut fragmented = build_synthetic_mft_record(MFT_RECORD_IN_USE, 0, &payload, 0x0012);
        assert!(extract_mft_extents_from_record0(&mut fragmented).is_err());
    }
}
