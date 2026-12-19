//! Read-only NVMe/SATA SMART health collector (`#135`).
//! Uses `IOCTL_STORAGE_QUERY_PROPERTY` (`StorageAdapterProtocolSpecificProperty`) with graceful fallback.

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::IOCTL_STORAGE_QUERY_PROPERTY;
use windows_sys::Win32::System::IO::DeviceIoControl;

const STORAGE_ADAPTER_PROTOCOL_SPECIFIC_PROPERTY: u32 = 49;
const PROPERTY_STANDARD_QUERY: u32 = 0;
const PROTOCOL_TYPE_NVME: u32 = 3;
const NVME_DATA_TYPE_LOG_PAGE: u32 = 2;
const NVME_LOG_PAGE_HEALTH_INFO: u32 = 0x02;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DriveSmartHealth {
    pub device: String,
    pub model: String,
    pub protocol: String, // "NVMe" | "SATA" | "Unknown"
    pub available: bool,
    pub unavailable_reason: Option<String>,
    pub temperature_c: Option<i32>,
    pub wear_used_pct: Option<u8>,
    pub available_spare_pct: Option<u8>,
    pub power_on_hours: Option<u64>,
    pub tbw_bytes: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub media_errors: Option<u64>,
    pub backup_soon_alert: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SmartReport {
    pub drives: Vec<DriveSmartHealth>,
}

fn read_u128_low_u64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvmeHealthMetrics {
    pub temperature_c: i32,
    pub wear_used_pct: u8,
    pub available_spare_pct: u8,
    pub power_on_hours: u64,
    pub tbw_bytes: u64,
    pub unsafe_shutdowns: u64,
    pub media_errors: u64,
    pub backup_soon_alert: bool,
}

/// Parses a 512-byte NVMe SMART / Health Information Log (Log Page `0x02`).
pub fn parse_nvme_health_log(log: &[u8]) -> Option<NvmeHealthMetrics> {
    if log.len() < 176 {
        return None;
    }
    let crit_warn = log[0];
    let temp_k = u16::from_le_bytes([log[1], log[2]]) as i32;
    let temperature_c = temp_k - 273;
    let available_spare_pct = log[3];
    let wear_used_pct = log[5];
    // Data Units Written (in units of 1000 * 512 = 512,000 bytes)
    let data_units_written = read_u128_low_u64(log, 48)?;
    let tbw_bytes = data_units_written.saturating_mul(512_000);
    let power_on_hours = read_u128_low_u64(log, 128)?;
    let unsafe_shutdowns = read_u128_low_u64(log, 144)?;
    let media_errors = read_u128_low_u64(log, 160)?;
    let backup_soon_alert =
        crit_warn != 0 || wear_used_pct >= 90 || available_spare_pct <= 10 || media_errors > 0;
    Some(NvmeHealthMetrics {
        temperature_c,
        wear_used_pct,
        available_spare_pct,
        power_on_hours,
        tbw_bytes,
        unsafe_shutdowns,
        media_errors,
        backup_soon_alert,
    })
}

fn query_physical_drive_nvme(index: u32) -> DriveSmartHealth {
    let device = format!("PhysicalDrive{index}");
    let path = format!(r"\\.\{device}");
    let wide: Vec<u16> = OsStr::new(&path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return DriveSmartHealth {
            device,
            model: "Unknown".to_string(),
            protocol: "Unknown".to_string(),
            available: false,
            unavailable_reason: Some(
                "Drive handle unavailable (may require Administrator or virtualized disk)"
                    .to_string(),
            ),
            temperature_c: None,
            wear_used_pct: None,
            available_spare_pct: None,
            power_on_hours: None,
            tbw_bytes: None,
            unsafe_shutdowns: None,
            media_errors: None,
            backup_soon_alert: false,
        };
    }

    // Request buffer: STORAGE_PROPERTY_QUERY (8B) + STORAGE_PROTOCOL_SPECIFIC_DATA (40B) + 512B log
    let mut buf = vec![0u8; 8 + 40 + 512];
    buf[0..4].copy_from_slice(&STORAGE_ADAPTER_PROTOCOL_SPECIFIC_PROPERTY.to_le_bytes());
    buf[4..8].copy_from_slice(&PROPERTY_STANDARD_QUERY.to_le_bytes());
    buf[8..12].copy_from_slice(&PROTOCOL_TYPE_NVME.to_le_bytes());
    buf[12..16].copy_from_slice(&NVME_DATA_TYPE_LOG_PAGE.to_le_bytes());
    buf[16..20].copy_from_slice(&NVME_LOG_PAGE_HEALTH_INFO.to_le_bytes());
    buf[24..28].copy_from_slice(&40u32.to_le_bytes()); // ProtocolDataOffset
    buf[28..32].copy_from_slice(&512u32.to_le_bytes()); // ProtocolDataLength

    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            buf.as_ptr() as *const _,
            buf.len() as u32,
            buf.as_mut_ptr() as *mut _,
            buf.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    unsafe {
        CloseHandle(handle);
    }

    if ok == 0 || (returned as usize) < 48 + 176 {
        return DriveSmartHealth {
            device,
            model: "Unknown".to_string(),
            protocol: "Unknown".to_string(),
            available: false,
            unavailable_reason: Some(
                "NVMe health log unavailable (non-NVMe controller, VM disk, or requires elevation)"
                    .to_string(),
            ),
            temperature_c: None,
            wear_used_pct: None,
            available_spare_pct: None,
            power_on_hours: None,
            tbw_bytes: None,
            unsafe_shutdowns: None,
            media_errors: None,
            backup_soon_alert: false,
        };
    }

    let data_offset = 8 + u32::from_le_bytes(buf[24..28].try_into().unwrap_or([0; 4])) as usize;
    let log_slice = buf.get(data_offset..returned as usize).unwrap_or(&[]);
    if let Some(m) = parse_nvme_health_log(log_slice) {
        DriveSmartHealth {
            device,
            model: "NVMe Drive".to_string(),
            protocol: "NVMe".to_string(),
            available: true,
            unavailable_reason: None,
            temperature_c: Some(m.temperature_c),
            wear_used_pct: Some(m.wear_used_pct),
            available_spare_pct: Some(m.available_spare_pct),
            power_on_hours: Some(m.power_on_hours),
            tbw_bytes: Some(m.tbw_bytes),
            unsafe_shutdowns: Some(m.unsafe_shutdowns),
            media_errors: Some(m.media_errors),
            backup_soon_alert: m.backup_soon_alert,
        }
    } else {
        DriveSmartHealth {
            device,
            model: "NVMe Drive".to_string(),
            protocol: "NVMe".to_string(),
            available: false,
            unavailable_reason: Some("Truncated NVMe health payload".to_string()),
            temperature_c: None,
            wear_used_pct: None,
            available_spare_pct: None,
            power_on_hours: None,
            tbw_bytes: None,
            unsafe_shutdowns: None,
            media_errors: None,
            backup_soon_alert: false,
        }
    }
}

pub fn collect_smart_health() -> SmartReport {
    let mut drives = Vec::new();
    for idx in 0..4u32 {
        let path = format!(r"\\.\PhysicalDrive{idx}");
        let wide: Vec<u16> = OsStr::new(&path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            continue;
        }
        unsafe {
            CloseHandle(h);
        }
        drives.push(query_physical_drive_nvme(idx));
    }
    if drives.is_empty() {
        drives.push(DriveSmartHealth {
            device: "PhysicalDrive0".to_string(),
            model: "Unknown".to_string(),
            protocol: "Unknown".to_string(),
            available: false,
            unavailable_reason: Some("No accessible physical drives exposed (virtualized environment or restricted permissions)".to_string()),
            temperature_c: None,
            wear_used_pct: None,
            available_spare_pct: None,
            power_on_hours: None,
            tbw_bytes: None,
            unsafe_shutdowns: None,
            media_errors: None,
            backup_soon_alert: false,
        });
    }
    SmartReport { drives }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvme_health_log_and_triggers_backup_alert() {
        let mut log = vec![0u8; 512];
        log[0] = 0; // no critical warning
        log[1..3].copy_from_slice(&318u16.to_le_bytes()); // 45 C
        log[3] = 95; // spare %
        log[5] = 92; // wear % >= 90 -> alert!
        log[48..56].copy_from_slice(&1000u64.to_le_bytes()); // 512 MB TBW
        log[128..136].copy_from_slice(&1234u64.to_le_bytes()); // power-on hours
        log[144..152].copy_from_slice(&7u64.to_le_bytes()); // unsafe shutdowns
        log[160..168].copy_from_slice(&0u64.to_le_bytes()); // media errors

        let m = parse_nvme_health_log(&log).unwrap();
        assert_eq!(m.temperature_c, 45);
        assert_eq!(m.wear_used_pct, 92);
        assert_eq!(m.available_spare_pct, 95);
        assert_eq!(m.power_on_hours, 1234);
        assert_eq!(m.tbw_bytes, 512_000_000);
        assert_eq!(m.unsafe_shutdowns, 7);
        assert_eq!(m.media_errors, 0);
        assert!(m.backup_soon_alert);

        assert!(parse_nvme_health_log(&[0u8; 16]).is_none());
    }
}
