//! Unified Recovery Center (#151): Recycle Bin drive quotas, Recycle Bin items, and
//! active/stale operation receipt inspection + safe reconciliation.

use crate::action::receipts::{self, ActiveReceiptView};
use crate::platform::registry::{RegKey, KEY_READ};
use crate::safety::to_win32_wide_null;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use windows::core::{Interface, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{FILETIME, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_RecycleBinFolder, IEnumShellItems, IShellItem, IShellItem2,
    SHGetKnownFolderItem, KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY,
};

const MAX_RECYCLE_ITEMS: usize = 200;
const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
const DRIVE_FIXED: u32 = 3;

const PKEY_DISPLACED_FROM: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
    pid: 2,
};
const PKEY_DISPLACED_DATE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9b174b33_40ff_11d2_a27e_00c04fc30871),
    pid: 3,
};
const PKEY_FILE_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x41cf5ae0_f75a_4806_bd87_59c7d9248eb9),
    pid: 100,
};
const PKEY_SIZE: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb725f130_47ef_101a_a5f1_02608c9eebac),
    pid: 12,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecycleBinDriveInfo {
    pub drive: String,
    pub used_bytes: u64,
    pub item_count: u64,
    pub max_quota_bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecycleBinItemInfo {
    pub name: String,
    pub original_path: String,
    pub deleted_at: String,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecoveryOverview {
    pub drives: Vec<RecycleBinDriveInfo>,
    pub items: Vec<RecycleBinItemInfo>,
    pub active_receipts: Vec<ActiveReceiptView>,
}

#[repr(C)]
struct ShQueryRbInfo {
    cb_size: u32,
    i64_size: i64,
    i64_num_items: i64,
}

fn query_drive_max_quota_bytes(drive_root: &str) -> Option<u64> {
    let mut guid_buf = [0u16; 64];
    let wide = to_win32_wide_null(Path::new(drive_root));
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW(
            wide.as_ptr(),
            guid_buf.as_mut_ptr(),
            guid_buf.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let len = guid_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(guid_buf.len());
    let vol_guid = String::from_utf16_lossy(&guid_buf[..len]);
    let guid_only = vol_guid
        .trim_start_matches(r"\\?\Volume")
        .trim_end_matches('\\');
    if guid_only.is_empty() {
        return None;
    }
    let subkey =
        format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid_only}");
    let hkcu = RegKey::predef(windows_sys::Win32::System::Registry::HKEY_CURRENT_USER);
    let key = hkcu.open_subkey_with_flags(&subkey, KEY_READ).ok()?;
    let max_mb: u32 = key.get_value("MaxCapacity").ok()?;
    Some((max_mb as u64).saturating_mul(1_048_576))
}

pub fn query_recycle_bin_drives() -> Vec<RecycleBinDriveInfo> {
    #[link(name = "shell32")]
    extern "system" {
        fn SHQueryRecycleBinW(
            psz_root_path: *const u16,
            p_sh_query_rb_info: *mut ShQueryRbInfo,
        ) -> i32;
    }

    let mut drives = Vec::new();
    for letter in b'A'..=b'Z' {
        let drive = format!("{}:\\", letter as char);
        let wide = to_win32_wide_null(Path::new(&drive));
        let dtype =
            unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) };
        if dtype != DRIVE_FIXED {
            continue;
        }
        let mut info = ShQueryRbInfo {
            cb_size: std::mem::size_of::<ShQueryRbInfo>() as u32,
            i64_size: 0,
            i64_num_items: 0,
        };
        let hr = unsafe { SHQueryRecycleBinW(wide.as_ptr(), &mut info) };
        if hr != 0 {
            continue;
        }
        drives.push(RecycleBinDriveInfo {
            max_quota_bytes: query_drive_max_quota_bytes(&drive),
            drive,
            used_bytes: info.i64_size.max(0) as u64,
            item_count: info.i64_num_items.max(0) as u64,
        });
    }
    drives
}

unsafe fn pwstr_to_string_and_free(pw: PWSTR) -> Option<String> {
    if pw.is_null() {
        return None;
    }
    let s = pw.to_string().ok();
    CoTaskMemFree(Some(pw.0 as *const std::ffi::c_void));
    s
}

fn filetime_to_rfc3339(ft: FILETIME) -> String {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    let secs = ticks / 10_000_000;
    secs.checked_sub(WINDOWS_TO_UNIX_EPOCH_SECS)
        .and_then(|u| DateTime::<Utc>::from_timestamp(u as i64, 0))
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

pub fn list_recycle_bin_items(limit: usize) -> Vec<RecycleBinItemInfo> {
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let _guard = if hr.is_ok() {
        ComGuard(true)
    } else if hr == RPC_E_CHANGED_MODE {
        ComGuard(false)
    } else {
        return Vec::new();
    };

    let mut out = Vec::new();
    unsafe {
        let Ok(rb_folder): Result<IShellItem, _> =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)
        else {
            return out;
        };
        let Ok(enum_items): Result<IEnumShellItems, _> =
            rb_folder.BindToHandler(None, &BHID_EnumItems)
        else {
            return out;
        };
        while out.len() < limit {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            if enum_items.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else {
                continue;
            };
            let Ok(item2) = item.cast::<IShellItem2>() else {
                continue;
            };
            let orig_dir = item2
                .GetString(&PKEY_DISPLACED_FROM)
                .ok()
                .and_then(|pw| pwstr_to_string_and_free(pw))
                .unwrap_or_default();
            let name = item2
                .GetString(&PKEY_FILE_NAME)
                .ok()
                .and_then(|pw| pwstr_to_string_and_free(pw))
                .or_else(|| {
                    item.GetDisplayName(SIGDN_NORMALDISPLAY)
                        .ok()
                        .and_then(|pw| pwstr_to_string_and_free(pw))
                })
                .unwrap_or_default();
            let original_path = if orig_dir.is_empty() {
                name.clone()
            } else {
                format!("{}\\{}", orig_dir.trim_end_matches('\\'), name)
            };
            let deleted_at = item2
                .GetFileTime(&PKEY_DISPLACED_DATE)
                .ok()
                .map(filetime_to_rfc3339)
                .unwrap_or_default();
            let size_bytes = item2.GetUInt64(&PKEY_SIZE).unwrap_or(0);
            out.push(RecycleBinItemInfo {
                name,
                original_path,
                deleted_at,
                size_bytes,
            });
        }
    }
    let _ = PCWSTR::null();
    out
}

pub fn build_recovery_overview(data_dir: &Path) -> RecoveryOverview {
    RecoveryOverview {
        drives: query_recycle_bin_drives(),
        items: list_recycle_bin_items(MAX_RECYCLE_ITEMS),
        active_receipts: receipts::list_active_receipts(data_dir),
    }
}

pub fn reconcile_receipt(
    data_dir: &Path,
    operation_id: &str,
    confirmed: bool,
) -> Result<Value, String> {
    if !confirmed {
        return Err("Explicit confirmation (confirmed: true) is required".to_string());
    }
    let target = operation_id.trim();
    if target.is_empty() {
        return Err("operation_id is required".to_string());
    }
    let reconciled_count = receipts::reconcile_stale_receipts(data_dir);
    let remaining = receipts::list_active_receipts(data_dir);
    let still_active = remaining.iter().any(|r| r.operation_id == target);
    Ok(json!({
        "ok": true,
        "operation_id": target,
        "reconciled_count": reconciled_count,
        "still_active": still_active,
        "active_receipts": remaining,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn recycle_bin_quota_query_and_receipt_listing_and_reconcile() {
        let dir = std::env::temp_dir().join(format!(
            "atlas_p3_recovery_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let active = dir.join("operation-receipts").join("active");
        let archive = dir.join("operation-receipts").join("archive");
        fs::create_dir_all(&active).unwrap();
        fs::create_dir_all(&archive).unwrap();

        // Write an aborted_clean receipt (safe to reconcile).
        let safe_path = active.join("op_safe_aborted");
        fs::write(
            &safe_path,
            format!(
                "{}\n{}\n",
                json!({"operation": "recycle", "path": r"C:\Temp\a.tmp", "state": "intent"}),
                json!({"state": "aborted_clean", "error": "file locked"})
            ),
        )
        .unwrap();

        // Write an active intent-only receipt (must remain active).
        let live_path = active.join("op_live_intent");
        fs::write(
            &live_path,
            format!(
                "{}\n",
                json!({"operation": "recycle", "path": r"C:\Temp\b.tmp", "state": "intent"})
            ),
        )
        .unwrap();

        let drives = query_recycle_bin_drives();
        assert!(
            !drives.is_empty(),
            "expected at least one fixed drive Recycle Bin entry"
        );

        let listed = receipts::list_active_receipts(&dir);
        assert_eq!(listed.len(), 2);
        assert!(listed
            .iter()
            .any(|r| r.operation_id == "op_safe_aborted" && r.state == "aborted_clean"));
        assert!(listed
            .iter()
            .any(|r| r.operation_id == "op_live_intent" && r.state == "in_flight"));

        let rec = reconcile_receipt(&dir, "op_safe_aborted", true).unwrap();
        assert_eq!(rec["ok"], true);
        assert_eq!(rec["reconciled_count"], 1);
        assert_eq!(rec["still_active"], false);

        let after = receipts::list_active_receipts(&dir);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].operation_id, "op_live_intent");

        let _ = fs::remove_dir_all(&dir);
    }
}
