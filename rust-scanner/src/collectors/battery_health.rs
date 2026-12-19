//! Battery health & wear collector (`#138`) using `GetSystemPowerStatus`.
//! Gracefully reports `ac_only_desktop: true` on desktops without batteries.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatteryHealthReport {
    pub has_battery: bool,
    pub ac_only_desktop: bool,
    pub ac_online: bool,
    pub charge_pct: Option<u8>,
    pub design_capacity_mwh: Option<u32>,
    pub full_charge_capacity_mwh: Option<u32>,
    pub health_pct: Option<f64>,
    pub wear_pct: Option<f64>,
    pub cycle_count: Option<u32>,
    pub rate_mw: Option<i32>,
}

/// Computes `(health_pct, wear_pct)` from `(design_mwh, full_charge_mwh)`.
pub fn compute_battery_health(design_mwh: u32, full_charge_mwh: u32) -> (f64, f64) {
    if design_mwh == 0 {
        return (100.0, 0.0);
    }
    let health = ((full_charge_mwh as f64 / design_mwh as f64) * 1000.0).round() / 10.0;
    let health_clamped = health.clamp(0.0, 100.0);
    let wear = ((100.0 - health_clamped) * 10.0).round() / 10.0;
    (health_clamped, wear.max(0.0))
}

#[repr(C)]
#[derive(Default)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
}

#[derive(Default)]
struct BatteryIoctlDetails {
    design_capacity_mwh: Option<u32>,
    full_charge_capacity_mwh: Option<u32>,
    cycle_count: Option<u32>,
    rate_mw: Option<i32>,
}

#[cfg(target_os = "windows")]
fn query_battery_ioctl_details() -> BatteryIoctlDetails {
    use std::ffi::c_void;
    use std::ptr;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }
    #[repr(C)]
    struct SpDeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: Guid,
        flags: u32,
        reserved: usize,
    }
    #[repr(C)]
    struct BatteryQueryInformation {
        battery_tag: u32,
        information_level: u32,
        at_rate: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct BatteryInformation {
        capabilities: u32,
        technology: u8,
        reserved: [u8; 3],
        chemistry: [u8; 4],
        designed_capacity: u32,
        full_charged_capacity: u32,
        default_alert1: u32,
        default_alert2: u32,
        critical_bias: u32,
        cycle_count: u32,
    }
    #[repr(C)]
    struct BatteryWaitStatus {
        battery_tag: u32,
        timeout: u32,
        power_state: u32,
        low_capacity: u32,
        high_capacity: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct BatteryStatus {
        power_state: u32,
        capacity: u32,
        voltage: u32,
        rate: i32,
    }

    #[link(name = "setupapi")]
    extern "system" {
        fn SetupDiGetClassDevsW(
            class_guid: *const Guid,
            enumerator: *const u16,
            hwnd_parent: *mut c_void,
            flags: u32,
        ) -> *mut c_void;
        fn SetupDiEnumDeviceInterfaces(
            dev_info_set: *mut c_void,
            dev_info_data: *mut c_void,
            interface_class_guid: *const Guid,
            member_index: u32,
            dev_interface_data: *mut SpDeviceInterfaceData,
        ) -> i32;
        fn SetupDiGetDeviceInterfaceDetailW(
            dev_info_set: *mut c_void,
            dev_interface_data: *mut SpDeviceInterfaceData,
            detail_data: *mut u8,
            detail_data_size: u32,
            required_size: *mut u32,
            dev_info_data: *mut c_void,
        ) -> i32;
        fn SetupDiDestroyDeviceInfoList(dev_info_set: *mut c_void) -> i32;
    }

    // GUID_DEVCLASS_BATTERY {72631E54-78A4-11D0-BCF7-00AA00B7B32A}
    const GUID_DEVCLASS_BATTERY: Guid = Guid {
        data1: 0x7263_1E54,
        data2: 0x78A4,
        data3: 0x11D0,
        data4: [0xBC, 0xF7, 0x00, 0xAA, 0x00, 0xB7, 0xB3, 0x2A],
    };
    const DIGCF_PRESENT: u32 = 0x02;
    const DIGCF_DEVICEINTERFACE: u32 = 0x10;
    const IOCTL_BATTERY_QUERY_TAG: u32 = 0x0029_4040;
    const IOCTL_BATTERY_QUERY_INFORMATION: u32 = 0x0029_4044;
    const IOCTL_BATTERY_QUERY_STATUS: u32 = 0x0029_404C;
    const BATTERY_INFORMATION_LEVEL: u32 = 0;

    let mut out = BatteryIoctlDetails::default();
    let hdev = unsafe {
        SetupDiGetClassDevsW(
            &GUID_DEVCLASS_BATTERY,
            ptr::null(),
            ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if hdev == INVALID_HANDLE_VALUE || hdev.is_null() {
        return out;
    }

    let mut if_data = SpDeviceInterfaceData {
        cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
        interface_class_guid: GUID_DEVCLASS_BATTERY,
        flags: 0,
        reserved: 0,
    };
    let ok_enum = unsafe {
        SetupDiEnumDeviceInterfaces(
            hdev,
            ptr::null_mut(),
            &GUID_DEVCLASS_BATTERY,
            0,
            &mut if_data,
        )
    };
    if ok_enum == 0 {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(hdev);
        }
        return out;
    }

    let mut req_len: u32 = 0;
    unsafe {
        let _ = SetupDiGetDeviceInterfaceDetailW(
            hdev,
            &mut if_data,
            ptr::null_mut(),
            0,
            &mut req_len,
            ptr::null_mut(),
        );
    }
    if !(8..=8192).contains(&req_len) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(hdev);
        }
        return out;
    }
    let mut buf = vec![0u8; req_len as usize];
    // SP_DEVICE_INTERFACE_DETAIL_DATA_W::cbSize is 8 on 64-bit Windows, 6 on 32-bit.
    let cb_size: u32 = if std::mem::size_of::<usize>() == 8 {
        8
    } else {
        6
    };
    buf[..4].copy_from_slice(&cb_size.to_le_bytes());
    let ok_detail = unsafe {
        SetupDiGetDeviceInterfaceDetailW(
            hdev,
            &mut if_data,
            buf.as_mut_ptr(),
            req_len,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if ok_detail == 0 {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(hdev);
        }
        return out;
    }
    let path_ptr = unsafe { buf.as_ptr().add(4) as *const u16 };
    let hbat = unsafe {
        CreateFileW(
            path_ptr,
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    if hbat != INVALID_HANDLE_VALUE && !hbat.is_null() {
        let mut wait_ms: u32 = 0;
        let mut tag: u32 = 0;
        let mut bytes_ret: u32 = 0;
        let ok_tag = unsafe {
            DeviceIoControl(
                hbat,
                IOCTL_BATTERY_QUERY_TAG,
                &mut wait_ms as *mut _ as *const c_void,
                std::mem::size_of::<u32>() as u32,
                &mut tag as *mut _ as *mut c_void,
                std::mem::size_of::<u32>() as u32,
                &mut bytes_ret,
                ptr::null_mut(),
            )
        };
        if ok_tag != 0 && tag != 0 {
            let bqi = BatteryQueryInformation {
                battery_tag: tag,
                information_level: BATTERY_INFORMATION_LEVEL,
                at_rate: 0,
            };
            let mut bi = BatteryInformation::default();
            let ok_info = unsafe {
                DeviceIoControl(
                    hbat,
                    IOCTL_BATTERY_QUERY_INFORMATION,
                    &bqi as *const _ as *const c_void,
                    std::mem::size_of::<BatteryQueryInformation>() as u32,
                    &mut bi as *mut _ as *mut c_void,
                    std::mem::size_of::<BatteryInformation>() as u32,
                    &mut bytes_ret,
                    ptr::null_mut(),
                )
            };
            if ok_info != 0 {
                if bi.designed_capacity > 0 {
                    out.design_capacity_mwh = Some(bi.designed_capacity);
                }
                if bi.full_charged_capacity > 0 {
                    out.full_charge_capacity_mwh = Some(bi.full_charged_capacity);
                }
                if bi.cycle_count > 0 {
                    out.cycle_count = Some(bi.cycle_count);
                }
            }
            let bws = BatteryWaitStatus {
                battery_tag: tag,
                timeout: 0,
                power_state: 0,
                low_capacity: 0,
                high_capacity: 0,
            };
            let mut bs = BatteryStatus::default();
            let ok_stat = unsafe {
                DeviceIoControl(
                    hbat,
                    IOCTL_BATTERY_QUERY_STATUS,
                    &bws as *const _ as *const c_void,
                    std::mem::size_of::<BatteryWaitStatus>() as u32,
                    &mut bs as *mut _ as *mut c_void,
                    std::mem::size_of::<BatteryStatus>() as u32,
                    &mut bytes_ret,
                    ptr::null_mut(),
                )
            };
            if ok_stat != 0 && bs.rate != i32::MIN {
                out.rate_mw = Some(bs.rate);
            }
        }
        unsafe {
            let _ = CloseHandle(hbat);
        }
    }
    unsafe {
        let _ = SetupDiDestroyDeviceInfoList(hdev);
    }
    out
}

#[cfg(not(target_os = "windows"))]
fn query_battery_ioctl_details() -> BatteryIoctlDetails {
    BatteryIoctlDetails::default()
}

pub fn collect_battery_health() -> BatteryHealthReport {
    let mut s = SystemPowerStatus::default();
    let ok = unsafe { GetSystemPowerStatus(&mut s) };
    if ok == 0 {
        return BatteryHealthReport {
            has_battery: false,
            ac_only_desktop: true,
            ac_online: true,
            charge_pct: None,
            design_capacity_mwh: None,
            full_charge_capacity_mwh: None,
            health_pct: None,
            wear_pct: None,
            cycle_count: None,
            rate_mw: None,
        };
    }

    let no_battery = (s.battery_flag & 128) != 0 || s.battery_flag == 255;
    let ac_online = s.ac_line_status != 0;
    if no_battery {
        return BatteryHealthReport {
            has_battery: false,
            ac_only_desktop: true,
            ac_online,
            charge_pct: None,
            design_capacity_mwh: None,
            full_charge_capacity_mwh: None,
            health_pct: None,
            wear_pct: None,
            cycle_count: None,
            rate_mw: None,
        };
    }

    let charge_pct = (s.battery_life_percent <= 100).then_some(s.battery_life_percent);
    let details = query_battery_ioctl_details();
    let (health_pct, wear_pct) = match (
        details.design_capacity_mwh,
        details.full_charge_capacity_mwh,
    ) {
        (Some(d), Some(f)) if d > 0 => {
            let (h, w) = compute_battery_health(d, f);
            (Some(h), Some(w))
        }
        _ => (None, None),
    };
    BatteryHealthReport {
        has_battery: true,
        ac_only_desktop: false,
        ac_online,
        charge_pct,
        design_capacity_mwh: details.design_capacity_mwh,
        full_charge_capacity_mwh: details.full_charge_capacity_mwh,
        health_pct,
        wear_pct,
        cycle_count: details.cycle_count,
        rate_mw: details.rate_mw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_health_math_and_graceful_query() {
        let (h, w) = compute_battery_health(50_000, 42_500);
        assert_eq!(h, 85.0);
        assert_eq!(w, 15.0);
        assert_eq!(compute_battery_health(0, 100), (100.0, 0.0));
        assert_eq!(compute_battery_health(40_000, 45_000), (100.0, 0.0));

        let rep = collect_battery_health();
        assert_eq!(rep.has_battery, !rep.ac_only_desktop);
    }
}
