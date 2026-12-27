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

/// Candidate filenames checked when discovering the native GPUI binary, including
/// release-packaged architecture-qualified names (A29).
#[cfg(target_os = "windows")]
const GPUI_DESKTOP_BIN_CANDIDATES: &[&str] =
    &[GPUI_DESKTOP_BIN_NAME, "atlas-desktop-windows-x64.exe"];
#[cfg(not(target_os = "windows"))]
const GPUI_DESKTOP_BIN_CANDIDATES: &[&str] = &[GPUI_DESKTOP_BIN_NAME];

/// Looks for the native GPUI `atlas-desktop` binary inside `dir`.
pub fn find_gpui_desktop_binary_in_dir(dir: &Path) -> Option<PathBuf> {
    for name in GPUI_DESKTOP_BIN_CANDIDATES {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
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

/// Builds candidate Edge/Chrome executables on Windows from environment variables
/// (`ProgramFiles(x86)`, `ProgramFiles`, `LOCALAPPDATA`) so non-C: installs and per-user
/// Chrome/Edge installations are detected reliably.
pub fn windows_app_mode_candidates(
    program_files_x86: Option<&str>,
    program_files: Option<&str>,
    local_app_data: Option<&str>,
) -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    let pf86 = program_files_x86
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    let pf = program_files
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));

    out.push((
        "Microsoft Edge (WebView2 App Mode)",
        pf86.join("Microsoft")
            .join("Edge")
            .join("Application")
            .join("msedge.exe"),
    ));
    out.push((
        "Microsoft Edge (WebView2 App Mode)",
        pf.join("Microsoft")
            .join("Edge")
            .join("Application")
            .join("msedge.exe"),
    ));
    if let Some(lad) = local_app_data
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    {
        out.push((
            "Microsoft Edge (WebView2 App Mode)",
            lad.join("Microsoft")
                .join("Edge")
                .join("Application")
                .join("msedge.exe"),
        ));
    }
    out.push((
        "Google Chrome (App Mode)",
        pf.join("Google")
            .join("Chrome")
            .join("Application")
            .join("chrome.exe"),
    ));
    out.push((
        "Google Chrome (App Mode)",
        pf86.join("Google")
            .join("Chrome")
            .join("Application")
            .join("chrome.exe"),
    ));
    if let Some(lad) = local_app_data
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    {
        out.push((
            "Google Chrome (App Mode)",
            lad.join("Google")
                .join("Chrome")
                .join("Application")
                .join("chrome.exe"),
        ));
    }
    out
}

/// Finds the system chromeless app-mode host (Microsoft Edge or Chrome/Chromium),
/// falling back to the default browser when none is installed.
pub fn detect_app_mode_runtime() -> DesktopRuntimeInfo {
    let wv2 = is_webview2_installed();

    #[cfg(target_os = "windows")]
    {
        let pf86 = std::env::var("ProgramFiles(x86)").ok();
        let pf = std::env::var("ProgramFiles").ok();
        let lad = std::env::var("LOCALAPPDATA").ok();
        let candidates =
            windows_app_mode_candidates(pf86.as_deref(), pf.as_deref(), lad.as_deref());

        for (name, path) in candidates {
            if path.is_file() {
                return DesktopRuntimeInfo {
                    available: true,
                    runtime_name: name.to_string(),
                    executable: Some(path.to_string_lossy().to_string()),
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
        "--window-size=1180,700".to_string(),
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
        assert!(args.iter().any(|a| a == "--window-size=1180,700"));
        assert!(args.iter().any(|a| a == "--disable-extensions"));
    }

    #[test]
    fn windows_candidates_use_env_vars_and_include_per_user_chrome() {
        let cands = windows_app_mode_candidates(
            Some(r"D:\PF86"),
            Some(r"D:\PF"),
            Some(r"E:\Users\Alice\AppData\Local"),
        );
        let paths: Vec<String> = cands
            .iter()
            .map(|(_, p)| p.to_string_lossy().to_string())
            .collect();
        assert!(paths
            .iter()
            .any(|p| p == r"D:\PF86\Microsoft\Edge\Application\msedge.exe"));
        assert!(paths
            .iter()
            .any(|p| p == r"D:\PF\Google\Chrome\Application\chrome.exe"));
        assert!(paths
            .iter()
            .any(|p| p == r"E:\Users\Alice\AppData\Local\Google\Chrome\Application\chrome.exe"));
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

    #[cfg(target_os = "windows")]
    #[test]
    fn find_gpui_desktop_binary_in_dir_detects_release_x64_name_a29() {
        let tmp = std::env::temp_dir().join("atlas_gpui_detect_x64_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let x64_bin = tmp.join("atlas-desktop-windows-x64.exe");
        std::fs::write(&x64_bin, b"stub").unwrap();
        assert_eq!(find_gpui_desktop_binary_in_dir(&tmp), Some(x64_bin));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
