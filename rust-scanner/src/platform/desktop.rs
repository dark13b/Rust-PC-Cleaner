//! Native Chromeless Desktop Window Launcher (#59 / P0.4):
//! Launches ATLAS by default in an isolated chromeless Edge/Chrome `--app=` window
//! (`--class=ATLAS`) with fallback to the default browser (`--browser`), and supports
//! opt-in `--gpui` launch of the experimental `atlas-desktop` GPUI companion binary.
//! Always enforces the strict `127.0.0.1` loopback security boundary.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopRuntimeInfo {
    pub available: bool,
    pub runtime_name: String,
    pub executable: Option<String>,
    pub webview2_installed: bool,
}

/// Validates that a desktop window target URL is strictly loopback (`127.0.0.1:<port>` or
/// `localhost:<port>`) with numeric port digits followed only by `/`, `?`, `#`, or end-of-string
/// (no `@`, no whitespace, no control characters).
pub fn validate_loopback_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return Err(
            "Refusing to open empty or control-character URL in ATLAS desktop shell".to_string(),
        );
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| lower.strip_prefix("http://localhost:"))
        .ok_or_else(|| {
            format!(
                "Refusing to open non-loopback URL '{}' in ATLAS desktop shell",
                url
            )
        })?;

    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let port_part = &rest[..auth_end];
    let valid_port = !port_part.is_empty()
        && port_part.bytes().all(|b| b.is_ascii_digit())
        && port_part.parse::<u16>().map(|p| p > 0).unwrap_or(false);
    if !valid_port {
        return Err(format!(
            "Refusing to open malformed loopback URL '{}' in ATLAS desktop shell",
            url
        ));
    }
    Ok(())
}

/// Checks whether the Windows WebView2 Runtime is installed via HKLM/HKCU registry or Edge paths.
#[cfg(target_os = "windows")]
pub fn is_webview2_installed() -> bool {
    use crate::platform::registry::{RegKey, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};

    const WEBVIEW2_CLIENT_GUID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    let subkeys = [
        format!(
            r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{}",
            WEBVIEW2_CLIENT_GUID
        ),
        format!(
            r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{}",
            WEBVIEW2_CLIENT_GUID
        ),
    ];

    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let root = RegKey::predef(hive);
        for sub in &subkeys {
            if let Ok(key) = root.open_subkey_with_flags(sub, KEY_READ) {
                if let Ok(pv) = key.get_value::<String>("pv") {
                    if !pv.trim().is_empty() && pv.trim() != "0.0.0.0" {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(not(target_os = "windows"))]
pub fn is_webview2_installed() -> bool {
    false
}

/// Expected filename of the native GPUI desktop companion binary.
#[cfg(target_os = "windows")]
pub const GPUI_DESKTOP_BIN_NAME: &str = "atlas-desktop.exe";
#[cfg(not(target_os = "windows"))]
pub const GPUI_DESKTOP_BIN_NAME: &str = "atlas-desktop";

/// Looks for the native GPUI `atlas-desktop` binary inside `dir`.
pub fn find_gpui_desktop_binary_in_dir(dir: &Path) -> Option<PathBuf> {
    let candidate = dir.join(GPUI_DESKTOP_BIN_NAME);
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

/// Looks for the native GPUI `atlas-desktop` binary next to the running `atlas` executable.
pub fn find_gpui_desktop_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    find_gpui_desktop_binary_in_dir(dir)
}

/// Builds CLI arguments for launching the opt-in native GPUI `atlas-desktop` binary.
pub fn build_gpui_desktop_args(
    url: &str,
    data_dir: &Path,
    focus_path: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        "--url".to_string(),
        url.to_string(),
        "--data-dir".to_string(),
        data_dir.to_string_lossy().to_string(),
    ];
    if let Some(fp) = focus_path.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--focus-path".to_string());
        args.push(fp.to_string());
    }
    args
}

/// Finds the system chromeless app-mode host (Microsoft Edge or Chrome/Chromium),
/// falling back to the default browser when none is installed.
pub fn detect_app_mode_runtime() -> DesktopRuntimeInfo {
    let wv2 = is_webview2_installed();

    #[cfg(target_os = "windows")]
    {
        let candidates: &[(&str, &str)] = &[
            (
                "Microsoft Edge (WebView2 App Mode)",
                r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            ),
            (
                "Microsoft Edge (WebView2 App Mode)",
                r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            ),
            (
                "Google Chrome (App Mode)",
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            ),
            (
                "Google Chrome (App Mode)",
                r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
            ),
        ];

        for (name, path) in candidates {
            if Path::new(path).is_file() {
                return DesktopRuntimeInfo {
                    available: true,
                    runtime_name: (*name).to_string(),
                    executable: Some((*path).to_string()),
                    webview2_installed: wv2,
                };
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let candidates = [
            (
                "Microsoft Edge (App Mode)",
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            ),
            (
                "Google Chrome (App Mode)",
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            ),
        ];
        for (name, path) in candidates {
            if Path::new(path).is_file() {
                return DesktopRuntimeInfo {
                    available: true,
                    runtime_name: name.to_string(),
                    executable: Some(path.to_string()),
                    webview2_installed: false,
                };
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        for (name, bin) in [
            ("Microsoft Edge (App Mode)", "/usr/bin/microsoft-edge"),
            ("Google Chrome (App Mode)", "/usr/bin/google-chrome"),
            ("Chromium (App Mode)", "/usr/bin/chromium"),
            ("Chromium (App Mode)", "/usr/bin/chromium-browser"),
        ] {
            if Path::new(bin).is_file() {
                return DesktopRuntimeInfo {
                    available: true,
                    runtime_name: name.to_string(),
                    executable: Some(bin.to_string()),
                    webview2_installed: false,
                };
            }
        }
    }

    DesktopRuntimeInfo {
        available: false,
        runtime_name: "Default Browser Fallback".to_string(),
        executable: None,
        webview2_installed: wv2,
    }
}

/// Finds the default desktop runtime (chromeless system app-mode host, or browser fallback).
pub fn detect_desktop_runtime() -> DesktopRuntimeInfo {
    detect_app_mode_runtime()
}

/// Builds the command-line arguments for launching an isolated chromeless native desktop window.
pub fn build_app_window_args(url: &str, profile_dir: &Path) -> Vec<String> {
    vec![
        format!("--app={}", url),
        format!("--user-data-dir={}", profile_dir.to_string_lossy()),
        "--class=ATLAS".to_string(),
        "--window-size=1360,860".to_string(),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-extensions".to_string(),
    ]
}

/// Opens `url` in an isolated chromeless system app-mode window by default, or in the
/// opt-in GPUI `atlas-desktop` companion binary when `prefer_gpui == true` and present
/// next to `atlas.exe`. Returns the runtime info and the spawned `Child` handle (when
/// a dedicated window process was launched, `None` for default-browser fallback).
pub fn launch_desktop_window_with_child(
    url: &str,
    data_dir: &Path,
    prefer_gpui: bool,
    focus_path: Option<&str>,
) -> Result<(DesktopRuntimeInfo, Option<std::process::Child>), String> {
    validate_loopback_url(url)?;

    if prefer_gpui {
        if let Some(gpui_bin) = find_gpui_desktop_binary() {
            let args = build_gpui_desktop_args(url, data_dir, focus_path);
            let mut cmd = Command::new(&gpui_bin);
            cmd.args(&args);
            let child = cmd.spawn().map_err(|e| {
                format!(
                    "Failed to spawn native GPUI desktop app '{}': {}",
                    gpui_bin.display(),
                    e
                )
            })?;
            return Ok((
                DesktopRuntimeInfo {
                    available: true,
                    runtime_name: "ATLAS Native Desktop (GPUI)".to_string(),
                    executable: Some(gpui_bin.to_string_lossy().to_string()),
                    webview2_installed: is_webview2_installed(),
                },
                Some(child),
            ));
        }
    }

    let info = detect_app_mode_runtime();
    if let Some(ref exe) = info.executable {
        let profile_dir: PathBuf = data_dir.join("desktop-profile");
        let _ = std::fs::create_dir_all(&profile_dir);
        let args = build_app_window_args(url, &profile_dir);
        let mut cmd = Command::new(exe);
        cmd.args(&args);
        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn native desktop shell '{}': {}", exe, e))?;
        Ok((info, Some(child)))
    } else {
        open_browser_fallback(url)?;
        Ok((info, None))
    }
}

/// Opens `url` in an isolated chromeless system app-mode window by default, or in the
/// opt-in GPUI `atlas-desktop` companion binary when `prefer_gpui == true` and present
/// next to `atlas.exe`. Falls back gracefully to the default browser when no app-mode
/// host is installed.
pub fn launch_desktop_window(
    url: &str,
    data_dir: &Path,
    prefer_gpui: bool,
    focus_path: Option<&str>,
) -> Result<DesktopRuntimeInfo, String> {
    launch_desktop_window_with_child(url, data_dir, prefer_gpui, focus_path).map(|(info, _)| info)
}

fn open_browser_fallback(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new(crate::platform::resolve_system32_exe("rundll32.exe"));
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.spawn()
        .map_err(|e| format!("Failed to open browser fallback: {}", e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_url_validation_rejects_external_hosts() {
        assert!(validate_loopback_url("http://127.0.0.1:8742").is_ok());
        assert!(validate_loopback_url("http://localhost:8742/?view=what-grew").is_ok());
        assert!(validate_loopback_url("http://127.0.0.1:8742#storage").is_ok());
        assert!(validate_loopback_url("https://evil.example.com").is_err());
        assert!(validate_loopback_url("http://192.168.1.5:8742").is_err());
        assert!(validate_loopback_url("file:///C:/Windows/win.ini").is_err());
        // Authority & control-char bypasses
        assert!(validate_loopback_url("http://127.0.0.1:@evil.com").is_err());
        assert!(validate_loopback_url("http://localhost:8742@evil.com/path").is_err());
        assert!(validate_loopback_url("http://127.0.0.1:0/path").is_err());
        assert!(validate_loopback_url("http://127.0.0.1:8742\n--evil").is_err());
    }

    #[test]
    fn app_window_args_isolate_profile_and_disable_extensions() {
        let args = build_app_window_args("http://127.0.0.1:8742", Path::new(r"C:\ATLAS\profile"));
        assert!(args.iter().any(|a| a == "--app=http://127.0.0.1:8742"));
        assert!(args.iter().any(|a| a.starts_with("--user-data-dir=")));
        assert!(args.iter().any(|a| a == "--class=ATLAS"));
        assert!(args.iter().any(|a| a == "--disable-extensions"));
    }

    #[test]
    fn gpui_desktop_args_pass_loopback_url_and_data_dir() {
        let args =
            build_gpui_desktop_args("http://127.0.0.1:8742", Path::new(r"C:\ATLAS\data"), None);
        assert_eq!(
            args,
            vec![
                "--url".to_string(),
                "http://127.0.0.1:8742".to_string(),
                "--data-dir".to_string(),
                r"C:\ATLAS\data".to_string(),
            ]
        );
    }

    #[test]
    fn gpui_desktop_args_forward_focus_path_when_present() {
        let args = build_gpui_desktop_args(
            "http://127.0.0.1:8742/?view=storage",
            Path::new(r"C:\ATLAS\data"),
            Some(r"D:\Projects\BigRepo"),
        );
        assert_eq!(
            args,
            vec![
                "--url".to_string(),
                "http://127.0.0.1:8742/?view=storage".to_string(),
                "--data-dir".to_string(),
                r"C:\ATLAS\data".to_string(),
                "--focus-path".to_string(),
                r"D:\Projects\BigRepo".to_string(),
            ]
        );

        let empty_focus = build_gpui_desktop_args(
            "http://127.0.0.1:8742",
            Path::new(r"C:\ATLAS\data"),
            Some("   "),
        );
        assert!(!empty_focus.iter().any(|a| a == "--focus-path"));
    }

    #[test]
    fn find_gpui_desktop_binary_in_dir_detects_companion_exe() {
        let tmp = std::env::temp_dir().join("atlas_gpui_detect_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(find_gpui_desktop_binary_in_dir(&tmp).is_none());

        let fake_bin = tmp.join(GPUI_DESKTOP_BIN_NAME);
        std::fs::write(&fake_bin, b"stub").unwrap();
        assert_eq!(find_gpui_desktop_binary_in_dir(&tmp), Some(fake_bin));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
