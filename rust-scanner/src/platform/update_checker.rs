//! Opt-in, manual-only signed GitHub Release update checker (#169).
//!
//! Zero background polling: runs strictly when the user clicks "Check for Updates"
//! (`POST /api/system/update-check`). Uses built-in WinHTTP (`winhttp.dll`) and
//! `WinVerifyTrust` (`wintrust.dll`) with zero external crates.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub const ALLOWED_RELEASE_URL_PREFIX: &str = "https://github.com/dark13b/Rust-PC-Cleaner/releases/";
pub const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/dark13b/Rust-PC-Cleaner/releases/latest";
const ALLOWED_API_HOST: &str = "api.github.com";
const ALLOWED_API_PATH_PREFIX: &str = "/repos/dark13b/Rust-PC-Cleaner/releases/";
const ALLOWED_WEB_HOST: &str = "github.com";
const ALLOWED_WEB_PATH_PREFIX: &str = "/dark13b/Rust-PC-Cleaner/releases/";
const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024; // 2 MiB cap

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl SemVer {
    /// Parses strict `major.minor.patch` (allowing an optional leading `'v'`).
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let s = s
            .strip_prefix('v')
            .or_else(|| s.strip_prefix('V'))
            .unwrap_or(s);
        let core = s.split(['-', '+']).next()?;
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_url: String,
    pub published_at: String,
    pub highlights: String,
    pub sha256_sums: BTreeMap<String, String>,
    pub authenticode_guidance: String,
}

/// Validates that a release URL points strictly to the official GitHub releases prefix.
pub fn validate_release_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if !trimmed.starts_with(ALLOWED_RELEASE_URL_PREFIX) {
        return Err(format!(
            "Untrusted release URL rejected (must start with '{ALLOWED_RELEASE_URL_PREFIX}')"
        ));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Release URL contains invalid whitespace or control characters".to_string());
    }
    Ok(trimmed.to_string())
}

/// Parses `SHA256SUMS.txt` (`<64-hex>  <filename>`) into a filename -> lowercase hex map.
pub fn parse_sha256sums(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut iter = line.split_whitespace();
        let Some(hash) = iter.next() else {
            continue;
        };
        let Some(raw_name) = iter.next() else {
            continue;
        };
        let name = raw_name.trim_start_matches('*');
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty() {
            map.insert(name.to_string(), hash.to_ascii_lowercase());
        }
    }
    map
}

/// Verifies that `actual_hex` matches the expected checksum entry in `sums` for `asset_name`.
pub fn verify_asset_sha256(
    sums: &BTreeMap<String, String>,
    asset_name: &str,
    actual_hex: &str,
) -> Result<(), String> {
    let expected = sums
        .get(asset_name)
        .ok_or_else(|| format!("Asset '{asset_name}' not found in SHA256SUMS.txt"))?;
    let actual = actual_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || actual != *expected {
        return Err(format!(
            "SHA-256 mismatch for '{asset_name}': expected {expected}, got {actual}"
        ));
    }
    Ok(())
}

/// Transport abstraction so unit tests run 100% offline.
pub trait ReleaseTransport {
    fn get_https(&self, url: &str) -> Result<String, String>;
}

/// Production HTTPS GET transport using Windows built-in `winhttp.dll`,
/// strictly allowlisted to `api.github.com` / `github.com` release paths.
pub struct WinHttpTransport;

fn parse_allowlisted_https(url: &str) -> Result<(String, String), String> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .ok_or_else(|| "Only https:// URLs are allowed".to_string())?;
    let (host, path_part) = rest
        .split_once('/')
        .ok_or_else(|| "HTTPS URL missing path".to_string())?;
    let path = format!("/{path_part}");
    let allowed = (host == ALLOWED_API_HOST && path.starts_with(ALLOWED_API_PATH_PREFIX))
        || (host == ALLOWED_WEB_HOST && path.starts_with(ALLOWED_WEB_PATH_PREFIX));
    if !allowed {
        return Err(format!("URL host/path not allowlisted: {host}{path}"));
    }
    Ok((host.to_string(), path))
}

#[cfg(target_os = "windows")]
impl ReleaseTransport for WinHttpTransport {
    fn get_https(&self, url: &str) -> Result<String, String> {
        use std::ffi::c_void;
        use std::ptr;

        let (host, path) = parse_allowlisted_https(url)?;
        let ua_w: Vec<u16> = "atlas-updater/1.0\0".encode_utf16().collect();
        let host_w: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
        let path_w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let verb_w: Vec<u16> = "GET\0".encode_utf16().collect();
        let hdr_w: Vec<u16> =
            "Accept: application/vnd.github+json\r\nUser-Agent: atlas-updater\r\n\0"
                .encode_utf16()
                .collect();

        const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
        const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
        const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
        const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
        const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;

        #[link(name = "winhttp")]
        extern "system" {
            fn WinHttpOpen(
                psz_agent: *const u16,
                dw_access_type: u32,
                psz_proxy: *const u16,
                psz_proxy_bypass: *const u16,
                dw_flags: u32,
            ) -> *mut c_void;
            fn WinHttpConnect(
                h_session: *mut c_void,
                pswz_server_name: *const u16,
                n_server_port: u16,
                dw_reserved: u32,
            ) -> *mut c_void;
            fn WinHttpOpenRequest(
                h_connect: *mut c_void,
                pwsz_verb: *const u16,
                pwsz_object_name: *const u16,
                pwsz_version: *const u16,
                pwsz_referrer: *const u16,
                ppwsz_accept_types: *const *const u16,
                dw_flags: u32,
            ) -> *mut c_void;
            fn WinHttpSendRequest(
                h_request: *mut c_void,
                lpsz_headers: *const u16,
                dw_headers_length: u32,
                lp_optional: *const c_void,
                dw_optional_length: u32,
                dw_total_length: u32,
                dw_context: usize,
            ) -> i32;
            fn WinHttpReceiveResponse(h_request: *mut c_void, lp_reserved: *mut c_void) -> i32;
            fn WinHttpQueryHeaders(
                h_request: *mut c_void,
                dw_info_level: u32,
                pwsz_name: *const u16,
                lp_buffer: *mut c_void,
                lpdw_buffer_length: *mut u32,
                lpdw_index: *mut u32,
            ) -> i32;
            fn WinHttpReadData(
                h_request: *mut c_void,
                lp_buffer: *mut c_void,
                dw_number_of_bytes_to_read: u32,
                lpdw_number_of_bytes_read: *mut u32,
            ) -> i32;
            fn WinHttpSetTimeouts(
                h_internet: *mut c_void,
                n_resolve: i32,
                n_connect: i32,
                n_send: i32,
                n_receive: i32,
            ) -> i32;
            fn WinHttpCloseHandle(h_internet: *mut c_void) -> i32;
        }

        struct HttpHandle(*mut c_void);
        impl Drop for HttpHandle {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        let _ = WinHttpCloseHandle(self.0);
                    }
                }
            }
        }

        unsafe {
            let session = HttpHandle(WinHttpOpen(
                ua_w.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            ));
            if session.0.is_null() {
                return Err("WinHttpOpen failed".to_string());
            }
            let _ = WinHttpSetTimeouts(session.0, 5_000, 5_000, 5_000, 10_000);

            let conn = HttpHandle(WinHttpConnect(
                session.0,
                host_w.as_ptr(),
                INTERNET_DEFAULT_HTTPS_PORT,
                0,
            ));
            if conn.0.is_null() {
                return Err("WinHttpConnect failed".to_string());
            }

            let req = HttpHandle(WinHttpOpenRequest(
                conn.0,
                verb_w.as_ptr(),
                path_w.as_ptr(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                WINHTTP_FLAG_SECURE,
            ));
            if req.0.is_null() {
                return Err("WinHttpOpenRequest failed".to_string());
            }

            let hdr_len = (hdr_w.len().saturating_sub(1)) as u32;
            if WinHttpSendRequest(req.0, hdr_w.as_ptr(), hdr_len, ptr::null(), 0, 0, 0) == 0 {
                return Err(format!(
                    "WinHttpSendRequest failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            if WinHttpReceiveResponse(req.0, ptr::null_mut()) == 0 {
                return Err(format!(
                    "WinHttpReceiveResponse failed: {}",
                    std::io::Error::last_os_error()
                ));
            }

            let mut status_code: u32 = 0;
            let mut size = std::mem::size_of::<u32>() as u32;
            if WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&mut status_code as *mut u32).cast(),
                &mut size,
                ptr::null_mut(),
            ) == 0
            {
                return Err("WinHttpQueryHeaders status failed".to_string());
            }
            if !(200..300).contains(&status_code) {
                return Err(format!("GitHub returned HTTP {status_code}"));
            }

            let mut out = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let mut read: u32 = 0;
                if WinHttpReadData(
                    req.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut read,
                ) == 0
                {
                    return Err("WinHttpReadData failed".to_string());
                }
                if read == 0 {
                    break;
                }
                if out.len().saturating_add(read as usize) > MAX_HTTP_BODY_BYTES {
                    return Err("Update response exceeded 2 MiB safety limit".to_string());
                }
                out.extend_from_slice(&chunk[..read as usize]);
            }

            String::from_utf8(out).map_err(|e| format!("Invalid UTF-8 in update response: {e}"))
        }
    }
}

#[cfg(not(target_os = "windows"))]
impl ReleaseTransport for WinHttpTransport {
    fn get_https(&self, _url: &str) -> Result<String, String> {
        Err("WinHTTP update check is only supported on Windows".to_string())
    }
}

/// Verifies a Windows PE file's Authenticode signature via `WinVerifyTrust`.
/// Returns `Ok(true)` when the OS trusts the signature, `Ok(false)` when unsigned/untrusted.
#[cfg(target_os = "windows")]
pub fn verify_authenticode_signature(path: &Path) -> Result<bool, String> {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    if !path.is_file() {
        return Err(format!("File not found: {}", path.display()));
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(clippy::upper_case_acronyms)]
    struct GUID {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct WINTRUST_FILE_INFO {
        cb_struct: u32,
        pcwsz_file_path: *const u16,
        h_file: *mut c_void,
        pg_known_subject: *const GUID,
    }

    #[repr(C)]
    struct WINTRUST_DATA {
        cb_struct: u32,
        p_policy_callback_data: *mut c_void,
        p_sip_client_data: *mut c_void,
        dw_ui_choice: u32,
        fdw_revocation_checks: u32,
        dw_union_choice: u32,
        p_file: *const WINTRUST_FILE_INFO,
        dw_state_action: u32,
        h_wvt_state_data: *mut c_void,
        pwsz_url_reference: *const u16,
        dw_prov_flags: u32,
        dw_ui_context: u32,
        p_signature_settings: *mut c_void,
    }

    const WINTRUST_ACTION_GENERIC_VERIFY_V2: GUID = GUID {
        data1: 0x00AA_C56B,
        data2: 0xCD44,
        data3: 0x11D0,
        data4: [0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE],
    };
    const WTD_UI_NONE: u32 = 2;
    const WTD_REVOKE_WHOLECHAIN: u32 = 1;
    const WTD_CHOICE_FILE: u32 = 1;
    const WTD_STATEACTION_VERIFY: u32 = 1;
    const WTD_STATEACTION_CLOSE: u32 = 2;

    #[link(name = "wintrust")]
    extern "system" {
        fn WinVerifyTrust(
            hwnd: *mut c_void,
            pg_action_id: *const GUID,
            p_wvt_data: *mut c_void,
        ) -> i32;
    }

    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let file_info = WINTRUST_FILE_INFO {
        cb_struct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwsz_file_path: wide.as_ptr(),
        h_file: ptr::null_mut(),
        pg_known_subject: ptr::null(),
    };
    let mut data = WINTRUST_DATA {
        cb_struct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        p_policy_callback_data: ptr::null_mut(),
        p_sip_client_data: ptr::null_mut(),
        dw_ui_choice: WTD_UI_NONE,
        fdw_revocation_checks: WTD_REVOKE_WHOLECHAIN,
        dw_union_choice: WTD_CHOICE_FILE,
        p_file: &file_info,
        dw_state_action: WTD_STATEACTION_VERIFY,
        h_wvt_state_data: ptr::null_mut(),
        pwsz_url_reference: ptr::null(),
        dw_prov_flags: 0,
        dw_ui_context: 0,
        p_signature_settings: ptr::null_mut(),
    };

    let status = unsafe {
        WinVerifyTrust(
            ptr::null_mut(),
            &WINTRUST_ACTION_GENERIC_VERIFY_V2,
            (&mut data as *mut WINTRUST_DATA).cast(),
        )
    };
    data.dw_state_action = WTD_STATEACTION_CLOSE;
    unsafe {
        let _ = WinVerifyTrust(
            ptr::null_mut(),
            &WINTRUST_ACTION_GENERIC_VERIFY_V2,
            (&mut data as *mut WINTRUST_DATA).cast(),
        );
    }
    Ok(status == 0)
}

#[cfg(not(target_os = "windows"))]
pub fn verify_authenticode_signature(_path: &Path) -> Result<bool, String> {
    Err("Authenticode verification is only supported on Windows".to_string())
}

/// Checks GitHub Releases using `transport` and validates semver, release URL, and optional
/// `SHA256SUMS.txt` asset. Never downloads or executes binaries automatically.
pub fn check_for_updates_with_transport(
    current_version: &str,
    transport: &dyn ReleaseTransport,
) -> Result<UpdateCheckResult, String> {
    let cur = SemVer::parse(current_version)
        .ok_or_else(|| format!("Invalid current semver: '{current_version}'"))?;

    let body = transport.get_https(LATEST_RELEASE_API_URL)?;
    let doc: Value =
        serde_json::from_str(&body).map_err(|e| format!("Invalid GitHub release JSON: {e}"))?;

    let tag = doc
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "Release JSON missing tag_name".to_string())?;
    let latest =
        SemVer::parse(tag).ok_or_else(|| format!("Invalid release tag semver: '{tag}'"))?;
    let latest_version = format!("{}.{}.{}", latest.major, latest.minor, latest.patch);

    let html_url = doc
        .get("html_url")
        .and_then(Value::as_str)
        .ok_or_else(|| "Release JSON missing html_url".to_string())?;
    let release_url = validate_release_url(html_url)?;

    let published_at = doc
        .get("published_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let highlights = doc
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(2000)
        .collect::<String>();

    let mut sha256_sums = BTreeMap::new();
    if let Some(assets) = doc.get("assets").and_then(Value::as_array) {
        for asset in assets {
            let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
            if name.eq_ignore_ascii_case("SHA256SUMS.txt") {
                if let Some(dl_url) = asset.get("browser_download_url").and_then(Value::as_str) {
                    if let Ok(safe_dl) = validate_release_url(dl_url) {
                        if let Ok(sums_txt) = transport.get_https(&safe_dl) {
                            sha256_sums = parse_sha256sums(&sums_txt);
                        }
                    }
                }
                break;
            }
        }
    }

    Ok(UpdateCheckResult {
        current_version: current_version.trim().trim_start_matches('v').to_string(),
        latest_version,
        update_available: latest > cur,
        release_url,
        published_at,
        highlights,
        sha256_sums,
        authenticode_guidance: "Verify downloaded binary with `Get-FileHash -Algorithm SHA256` and `Get-AuthenticodeSignature` before replacing.".to_string(),
    })
}

/// Runs a manual-only update check against GitHub Releases via WinHTTP.
pub fn check_for_updates(current_version: &str) -> Result<UpdateCheckResult, String> {
    check_for_updates_with_transport(current_version, &WinHttpTransport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct MockTransport {
        responses: HashMap<String, String>,
    }

    impl ReleaseTransport for MockTransport {
        fn get_https(&self, url: &str) -> Result<String, String> {
            self.responses
                .get(url)
                .cloned()
                .ok_or_else(|| format!("Unexpected URL: {url}"))
        }
    }

    #[test]
    fn semver_comparison_and_url_allowlist() {
        assert!(SemVer::parse("v1.4.0").unwrap() > SemVer::parse("1.3.0").unwrap());
        assert!(SemVer::parse("1.3.0").unwrap() == SemVer::parse("v1.3.0").unwrap());
        assert!(SemVer::parse("1.2.9").unwrap() < SemVer::parse("1.3.0").unwrap());
        assert!(SemVer::parse("1.3").is_none());

        assert!(validate_release_url(
            "https://github.com/dark13b/Rust-PC-Cleaner/releases/tag/v1.4.0"
        )
        .is_ok());
        assert!(validate_release_url("https://evil.example.com/releases/tag/v9.9.9").is_err());
        assert!(validate_release_url(
            "http://github.com/dark13b/Rust-PC-Cleaner/releases/tag/v1.4.0"
        )
        .is_err());
        assert!(parse_allowlisted_https(
            "https://evil.example.com/repos/dark13b/Rust-PC-Cleaner/releases/latest"
        )
        .is_err());
    }

    #[test]
    fn sha256sums_parse_and_mismatch_detection() {
        let sum_a = "a".repeat(64);
        let sum_b = "b".repeat(64);
        let txt = format!("{sum_a}  atlas-windows-x64.exe\n{sum_b} *atlas-desktop-windows-x64.exe\n# comment\nbadline\n");
        let parsed = parse_sha256sums(&txt);
        assert_eq!(parsed.len(), 2);
        assert!(verify_asset_sha256(&parsed, "atlas-windows-x64.exe", &sum_a).is_ok());
        assert!(verify_asset_sha256(&parsed, "atlas-windows-x64.exe", &sum_b).is_err());
        assert!(verify_asset_sha256(&parsed, "missing.exe", &sum_a).is_err());
    }

    #[test]
    fn check_for_updates_rejects_untrusted_release_url_and_parses_valid() {
        let sum_a = "0123456789abcdef".repeat(4);
        let sums_url =
            "https://github.com/dark13b/Rust-PC-Cleaner/releases/download/v1.4.0/SHA256SUMS.txt";
        let mut responses = HashMap::new();
        responses.insert(
            LATEST_RELEASE_API_URL.to_string(),
            serde_json::json!({
                "tag_name": "v1.4.0",
                "html_url": "https://github.com/dark13b/Rust-PC-Cleaner/releases/tag/v1.4.0",
                "published_at": "2026-12-01T00:00:00Z",
                "body": "Signed release notes",
                "assets": [{ "name": "SHA256SUMS.txt", "browser_download_url": sums_url }]
            })
            .to_string(),
        );
        responses.insert(
            sums_url.to_string(),
            format!("{sum_a}  atlas-windows-x64.exe\n"),
        );

        let res = check_for_updates_with_transport("1.3.0", &MockTransport { responses }).unwrap();
        assert!(res.update_available);
        assert_eq!(res.latest_version, "1.4.0");
        assert_eq!(res.sha256_sums.get("atlas-windows-x64.exe"), Some(&sum_a));

        let mut evil = HashMap::new();
        evil.insert(
            LATEST_RELEASE_API_URL.to_string(),
            serde_json::json!({
                "tag_name": "v9.9.9",
                "html_url": "https://attacker.example/malware",
            })
            .to_string(),
        );
        assert!(
            check_for_updates_with_transport("1.3.0", &MockTransport { responses: evil }).is_err()
        );
    }
}
