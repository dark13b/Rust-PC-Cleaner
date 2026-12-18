//! Opt-in Windows System Tray Companion & Scheduled Dry-Run Growth Alerts (#54):
//! - Strictly opt-in (`--tray` CLI mode / `tray_alerts_enabled` setting, default `false`).
//! - Scheduled checks are 100% read-only (snapshot diff + Windows Toast alert only;
//!   zero automatic deletions ever occur in background mode).
//! - Native Win32 `Shell_NotifyIconW` tray icon with Open Dashboard, Quick Scan,
//!   Check Growth Now, and Quit menu actions.

use crate::snapshots::{compute_snapshot_diff, DiffBaseline};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const DEFAULT_GROWTH_ALERT_THRESHOLD_GB: u32 = 10;
pub const MIN_GROWTH_ALERT_THRESHOLD_GB: u32 = 1;
pub const MAX_GROWTH_ALERT_THRESHOLD_GB: u32 = 500;
pub const DEFAULT_GROWTH_ALERT_INTERVAL_HOURS: u32 = 24;
pub const TOAST_AUMID: &str = "ATLAS.StorageGuardian";
pub const TOAST_AUMID_REG_SUBKEY: &str = r"Software\Classes\AppUserModelId\ATLAS.StorageGuardian";
pub const TOAST_DISPLAY_NAME: &str = "ATLAS Storage Guardian";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GrowthAlertReport {
    pub triggered: bool,
    pub read_only: bool,
    pub threshold_gb: f64,
    pub total_delta_gb: f64,
    pub baseline: String,
    pub top_folder: Option<String>,
    pub top_folder_delta_gb: Option<f64>,
    pub title: String,
    pub message: String,
    pub dashboard_url: String,
}

/// Builds the Toast/dashboard launch URL for the "What Grew" view, attaching a single-use
/// `#atlas-bootstrap=<nonce>` fragment when a server bootstrap nonce is provided so clicking
/// a Windows Toast opens an authenticated session instead of hitting HTTP 401.
pub fn build_growth_dashboard_url(base_url: &str, bootstrap_nonce: Option<&str>) -> String {
    let trimmed = base_url.trim_end_matches('/');
    match bootstrap_nonce.map(str::trim).filter(|s| !s.is_empty()) {
        Some(nonce) => format!("{trimmed}/?view=what-grew&tab=storage#atlas-bootstrap={nonce}"),
        None => format!("{trimmed}/?view=what-grew#storage"),
    }
}

/// Evaluates read-only snapshot growth against `threshold_gb`.
/// Never modifies or deletes any files.
pub fn evaluate_growth_alert(
    data_dir: &Path,
    threshold_gb: f64,
    base_url: &str,
) -> GrowthAlertReport {
    evaluate_growth_alert_with_nonce(data_dir, threshold_gb, base_url, None)
}

/// Evaluates read-only snapshot growth against `threshold_gb` and attaches an optional
/// one-time bootstrap nonce to `dashboard_url`. Never modifies or deletes any files.
pub fn evaluate_growth_alert_with_nonce(
    data_dir: &Path,
    threshold_gb: f64,
    base_url: &str,
    bootstrap_nonce: Option<&str>,
) -> GrowthAlertReport {
    let clamped_threshold = threshold_gb.clamp(
        MIN_GROWTH_ALERT_THRESHOLD_GB as f64,
        MAX_GROWTH_ALERT_THRESHOLD_GB as f64,
    );
    let diff = compute_snapshot_diff(data_dir, DiffBaseline::LastWeek);
    let dashboard_url = build_growth_dashboard_url(base_url, bootstrap_nonce);

    if !diff.available {
        return GrowthAlertReport {
            triggered: false,
            read_only: true,
            threshold_gb: clamped_threshold,
            total_delta_gb: 0.0,
            baseline: diff.baseline,
            top_folder: None,
            top_folder_delta_gb: None,
            title: "ATLAS Storage Guardian".to_string(),
            message: diff
                .note
                .unwrap_or_else(|| "Need at least 2 scans to compare storage growth.".to_string()),
            dashboard_url,
        };
    }

    let top = diff.entries.first();
    let top_folder = top.map(|e| e.path.clone());
    let top_folder_delta_gb = top.map(|e| e.delta_gb);
    let triggered = diff.total_delta_gb >= clamped_threshold;

    let message = if triggered {
        if let (Some(folder), Some(gb)) = (&top_folder, top_folder_delta_gb) {
            format!(
                "Storage grew +{:.1} GB ({}, threshold {:.0} GB). Top growth: {} (+{:.1} GB). Click to inspect What Grew.",
                diff.total_delta_gb, diff.baseline, clamped_threshold, folder, gb
            )
        } else {
            format!(
                "Storage grew +{:.1} GB ({}, threshold {:.0} GB). Click to inspect What Grew.",
                diff.total_delta_gb, diff.baseline, clamped_threshold
            )
        }
    } else {
        format!(
            "Storage delta is {:+.2} GB (below {:.0} GB alert threshold).",
            diff.total_delta_gb, clamped_threshold
        )
    };

    GrowthAlertReport {
        triggered,
        read_only: true,
        threshold_gb: clamped_threshold,
        total_delta_gb: diff.total_delta_gb,
        baseline: diff.baseline,
        top_folder,
        top_folder_delta_gb,
        title: if triggered {
            format!("ATLAS Alert: Disk grew +{:.1} GB", diff.total_delta_gb)
        } else {
            "ATLAS Storage Guardian".to_string()
        },
        message,
        dashboard_url,
    }
}

/// Escapes XML special characters for Windows Toast payload safety.
pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\r' | '\n' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Registers `HKCU\Software\Classes\AppUserModelId\ATLAS.StorageGuardian` with
/// `DisplayName = "ATLAS Storage Guardian"` so Windows 10/11 displays unpackaged Toast notifications.
#[cfg(target_os = "windows")]
pub fn register_toast_aumid_under(subkey: &str) -> Result<(), String> {
    use crate::platform::registry::{RegKey, HKEY_CURRENT_USER};

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(subkey)
        .map_err(|e| format!("Failed to create HKCU\\{subkey}: {e}"))?;
    key.set_value("DisplayName", TOAST_DISPLAY_NAME)
        .map_err(|e| format!("Failed to set DisplayName for HKCU\\{subkey}: {e}"))?;
    Ok(())
}

/// Ensures the ATLAS Toast AUMID is registered under HKCU before creating Windows Toasts.
pub fn ensure_toast_aumid_registered() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        register_toast_aumid_under(TOAST_AUMID_REG_SUBKEY)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(())
    }
}

/// Dispatches a native Windows Toast notification using WinRT via PowerShell (no extra crates).
/// Clicking the toast launches the ATLAS "What Grew" dashboard URL.
pub fn send_growth_toast(alert: &GrowthAlertReport) -> Result<(), String> {
    // Enforce loopback URL boundary before embedding into Toast protocol launch attribute (SYS-16).
    crate::platform::desktop::validate_loopback_url(&alert.dashboard_url)?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        use std::time::Duration;

        ensure_toast_aumid_registered()?;

        const CREATE_NO_WINDOW: u32 = 0x08000000;
        const TOAST_TIMEOUT: Duration = Duration::from_secs(15);

        let title = xml_escape(&alert.title);
        let body = xml_escape(&alert.message);
        let launch_url = xml_escape(&alert.dashboard_url);

        let toast_xml = format!(
            "<toast activationType=\"protocol\" launch=\"{launch_url}\"><visual><binding template=\"ToastGeneric\"><text>{title}</text><text>{body}</text></binding></visual></toast>"
        );

        // Pass the XML via stdin to avoid any PowerShell command-line escaping hazards.
        let ps_script = r#"
$ErrorActionPreference = 'Stop'
$xmlText = [Console]::In.ReadToEnd()
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument
$xml.LoadXml($xmlText)
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
$notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('ATLAS.StorageGuardian')
$notifier.Show($toast)
"#;

        let ps_exe =
            crate::platform::resolve_system32_exe(r"WindowsPowerShell\v1.0\powershell.exe");
        let mut cmd = Command::new(ps_exe);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps_script])
            .creation_flags(CREATE_NO_WINDOW);

        let output = crate::platform::run_command_with_stdin_timeout(
            &mut cmd,
            toast_xml.as_bytes(),
            TOAST_TIMEOUT,
        )
        .map_err(|e| format!("Toast notification process failed: {}", e))?;
        if !output.status.success() {
            let stderr = crate::platform::decode_windows_cli_output(&output.stderr);
            return Err(format!(
                "Windows Toast notification failed: {}",
                stderr.trim()
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = alert;
        Err("Windows Toast notifications are only available on Windows".to_string())
    }
}

/// Actions emitted by the Windows System Tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenDashboard,
    QuickScan,
    CheckGrowthNow,
    Quit,
}

/// Spawns the native Win32 System Tray icon on a dedicated OS thread (Windows only).
/// Invokes `on_action` whenever the user clicks a tray menu item or double-clicks the icon.
#[cfg(target_os = "windows")]
pub fn spawn_windows_tray<F>(
    tooltip: &str,
    on_action: F,
) -> std::io::Result<std::thread::JoinHandle<()>>
where
    F: Fn(TrayAction) + Send + Sync + 'static,
{
    let tip = tooltip.to_string();
    let cb = std::sync::Arc::new(on_action);
    std::thread::Builder::new()
        .name("atlas-tray".to_string())
        .spawn(move || {
            win_tray::run_tray_loop(&tip, cb);
        })
}

#[cfg(target_os = "windows")]
mod win_tray {
    use super::TrayAction;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::{Arc, OnceLock};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostQuitMessage, RegisterClassW,
        SetForegroundWindow, TrackPopupMenu, TranslateMessage, CW_USEDEFAULT, IDI_APPLICATION,
        MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_COMMAND,
        WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW,
    };

    const WM_TRAYICON: u32 = WM_APP + 1;
    const ID_OPEN_DASHBOARD: usize = 1001;
    const ID_QUICK_SCAN: usize = 1002;
    const ID_CHECK_GROWTH: usize = 1003;
    const ID_QUIT: usize = 1004;

    static TRAY_CALLBACK: OnceLock<Arc<dyn Fn(TrayAction) + Send + Sync>> = OnceLock::new();

    fn wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAYICON => {
                let event = (lparam & 0xFFFF) as u32;
                if event == WM_LBUTTONDBLCLK {
                    if let Some(cb) = TRAY_CALLBACK.get() {
                        cb(TrayAction::OpenDashboard);
                    }
                    return 0;
                }
                if event == WM_RBUTTONUP {
                    let hmenu = CreatePopupMenu();
                    if !hmenu.is_null() {
                        let open_lbl = wide_null("Open ATLAS Dashboard");
                        let scan_lbl = wide_null("Quick Storage Scan");
                        let grow_lbl = wide_null("Check Growth Now (Read-Only)");
                        let quit_lbl = wide_null("Quit ATLAS");

                        AppendMenuW(hmenu, MF_STRING, ID_OPEN_DASHBOARD, open_lbl.as_ptr());
                        AppendMenuW(hmenu, MF_STRING, ID_QUICK_SCAN, scan_lbl.as_ptr());
                        AppendMenuW(hmenu, MF_STRING, ID_CHECK_GROWTH, grow_lbl.as_ptr());
                        AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());
                        AppendMenuW(hmenu, MF_STRING, ID_QUIT, quit_lbl.as_ptr());

                        let mut pt = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        SetForegroundWindow(hwnd);
                        TrackPopupMenu(
                            hmenu,
                            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                            pt.x,
                            pt.y,
                            0,
                            hwnd,
                            std::ptr::null(),
                        );
                        DestroyMenu(hmenu);
                    }
                    return 0;
                }
            }
            WM_COMMAND => {
                let id = wparam & 0xFFFF;
                if let Some(cb) = TRAY_CALLBACK.get() {
                    match id {
                        ID_OPEN_DASHBOARD => cb(TrayAction::OpenDashboard),
                        ID_QUICK_SCAN => cb(TrayAction::QuickScan),
                        ID_CHECK_GROWTH => cb(TrayAction::CheckGrowthNow),
                        ID_QUIT => {
                            cb(TrayAction::Quit);
                            DestroyWindow(hwnd);
                        }
                        _ => {}
                    }
                }
                return 0;
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub fn run_tray_loop(tooltip: &str, cb: Arc<dyn Fn(TrayAction) + Send + Sync>) {
        let _ = TRAY_CALLBACK.set(cb);
        let class_name = wide_null("ATLAS_SystemTray_Window");

        unsafe {
            #[link(name = "kernel32")]
            extern "system" {
                fn GetModuleHandleW(lpModuleName: *const u16) -> *mut core::ffi::c_void;
            }
            let hinst = GetModuleHandleW(std::ptr::null());
            let embedded_icon = if !hinst.is_null() {
                // Win32 MAKEINTRESOURCEW(1) passes integer resource ID 1 in the low word.
                let res_id_1 = std::ptr::without_provenance::<u16>(1);
                LoadIconW(hinst, res_id_1)
            } else {
                std::ptr::null_mut()
            };
            let app_icon = if !embedded_icon.is_null() {
                embedded_icon
            } else {
                LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
            };

            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: app_icon,
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }

            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAYICON;
            nid.hIcon = app_icon;

            let tip_wide = wide_null(tooltip);
            let max_copy = tip_wide.len().min(nid.szTip.len().saturating_sub(1));
            nid.szTip[..max_copy].copy_from_slice(&tip_wide[..max_copy]);

            Shell_NotifyIconW(NIM_ADD, &nid);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshots::save_snapshot_from_entries;
    use chrono::{Duration as ChronoDuration, Utc};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "atlas_tray_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn xml_escape_prevents_toast_injection() {
        let escaped = xml_escape("C:\\Users\\<script>&\"'test\nline2");
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('>'));
        assert!(!escaped.contains('\n'));
        assert!(escaped.contains("&lt;script&gt;&amp;&quot;&apos;test line2"));
    }

    #[test]
    fn evaluate_growth_alert_triggers_only_above_threshold_and_stays_readonly() {
        let dir = make_temp("growth");
        // No snapshots yet -> not triggered
        let empty = evaluate_growth_alert(&dir, 10.0, "http://127.0.0.1:8742");
        assert!(!empty.triggered);
        assert!(empty.read_only);

        // Save two snapshots: 5 GB -> 20 GB (+15 GB growth)
        let now = Utc::now();
        let older = now - ChronoDuration::days(7);
        save_snapshot_from_entries(
            &dir,
            vec![("C:\\Videos".to_string(), 5_368_709_120u64, 10)],
            older,
        )
        .unwrap();
        save_snapshot_from_entries(
            &dir,
            vec![("C:\\Videos".to_string(), 21_474_836_480u64, 25)],
            now,
        )
        .unwrap();

        let triggered = evaluate_growth_alert(&dir, 10.0, "http://127.0.0.1:8742");
        assert!(triggered.triggered);
        assert!(triggered.read_only);
        assert!(triggered.total_delta_gb >= 14.9);
        assert_eq!(
            triggered.dashboard_url,
            "http://127.0.0.1:8742/?view=what-grew#storage"
        );

        let below = evaluate_growth_alert(&dir, 50.0, "http://127.0.0.1:8742");
        assert!(!below.triggered);

        let with_nonce = evaluate_growth_alert_with_nonce(
            &dir,
            10.0,
            "http://127.0.0.1:8742",
            Some("deadbeef0123"),
        );
        assert_eq!(
            with_nonce.dashboard_url,
            "http://127.0.0.1:8742/?view=what-grew&tab=storage#atlas-bootstrap=deadbeef0123"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn register_toast_aumid_sets_display_name_under_hkcu() {
        use crate::platform::registry::{RegKey, HKEY_CURRENT_USER, KEY_READ};

        let test_subkey = format!(
            r"Software\ATLAS_ToastAumid_Test_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        );
        register_toast_aumid_under(&test_subkey).expect("register toast AUMID");

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = hkcu
            .open_subkey_with_flags(&test_subkey, KEY_READ)
            .expect("open registered AUMID key");
        let display: String = key.get_value("DisplayName").expect("DisplayName value");
        assert_eq!(display, TOAST_DISPLAY_NAME);

        let _ = hkcu.delete_subkey_all(&test_subkey);
    }
}
