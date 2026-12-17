//! Native Full Desktop App Launcher (#59):
//! Launches ATLAS in a dedicated, chromeless native desktop window powered by
//! the system Edge/WebView2 or Chromium app-mode runtime, preserving the exact
//! `127.0.0.1` loopback + `X-Atlas-Token` security boundary without bundling a
//! 100+ MB Electron runtime. Browser fallback (`--browser`) remains intact.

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
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;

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
                if let Ok(pv) = key.get_value::<String, _>("pv") {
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

/// Finds an installed system app-mode host (Microsoft Edge or Chrome/Chromium) for native window launch.
pub fn detect_desktop_runtime() -> DesktopRuntimeInfo {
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

/// Builds the command-line arguments for launching an isolated chromeless native desktop window.
pub fn build_app_window_args(url: &str, profile_dir: &Path) -> Vec<String> {
    vec![
        format!("--app={}", url),
        format!("--user-data-dir={}", profile_dir.to_string_lossy()),
        "--window-size=1360,860".to_string(),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-extensions".to_string(),
    ]
}

/// Opens `url` in a native chromeless desktop window using an isolated profile under `data_dir`.
/// Falls back cleanly to the system default browser if no app-mode host is installed.
pub fn launch_desktop_window(url: &str, data_dir: &Path) -> Result<DesktopRuntimeInfo, String> {
    validate_loopback_url(url)?;
    let info = detect_desktop_runtime();
    if let Some(ref exe) = info.executable {
        let profile_dir: PathBuf = data_dir.join("desktop-profile");
        let _ = std::fs::create_dir_all(&profile_dir);
        let args = build_app_window_args(url, &profile_dir);
        let mut cmd = Command::new(exe);
        cmd.args(&args);
        cmd.spawn()
            .map_err(|e| format!("Failed to spawn native desktop shell '{}': {}", exe, e))?;
        Ok(info)
    } else {
        open_browser_fallback(url)?;
        Ok(info)
    }
}

fn open_browser_fallback(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("rundll32.exe");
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
        assert!(args.iter().any(|a| a == "--disable-extensions"));
    }
}
