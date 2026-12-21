//! Read-only Autoruns auditor (`#134`): non-Microsoft services, shell extensions, context menu handlers.
//! Zero registry mutations.

use crate::platform::registry::{RegKey, HKEY_LOCAL_MACHINE};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use windows_sys::Win32::System::Registry::HKEY_CLASSES_ROOT;

const MAX_ENTRIES: usize = 200;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutorunAuditEntry {
    pub category: String, // "service" | "shell_extension" | "context_menu"
    pub name: String,
    pub registry_path: String,
    pub binary_path: String,
    pub exists: bool,
    pub authenticode_trusted: bool,
    pub is_microsoft: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutorunsAuditReport {
    pub read_only: bool,
    pub entries: Vec<AutorunAuditEntry>,
}

fn extract_exe_path(raw: &str) -> String {
    let expanded = crate::platform::expand_env_strings_win(raw.trim());
    let s = expanded.trim();
    let extracted = if let Some(rest) = s.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest).trim().to_string()
    } else {
        let low = s.to_ascii_lowercase();
        let best = [".exe", ".dll", ".sys"]
            .into_iter()
            .filter_map(|ext| low.find(ext).map(|i| i + 4))
            .min();
        if let Some(end) = best {
            s[..end].trim().to_string()
        } else {
            s.split_whitespace().next().unwrap_or(s).to_string()
        }
    };
    let sys_root = std::env::var("SystemRoot")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| r"C:\Windows".to_string());
    let sys_root = sys_root.trim_end_matches(['\\', '/']);
    let stripped = extracted.strip_prefix(r"\??\").unwrap_or(&extracted).trim();
    let low = stripped.to_ascii_lowercase();
    if low.starts_with(r"\systemroot\") {
        format!(r"{sys_root}\{}", &stripped[12..])
    } else if low.starts_with(r"systemroot\") {
        format!(r"{sys_root}\{}", &stripped[11..])
    } else if low.starts_with(r"system32\") {
        format!(r"{sys_root}\System32\{}", &stripped[9..])
    } else if low.starts_with(r"syswow64\") {
        format!(r"{sys_root}\SysWOW64\{}", &stripped[9..])
    } else if low.starts_with(r"drivers\") {
        format!(r"{sys_root}\System32\drivers\{}", &stripped[8..])
    } else {
        stripped.to_string()
    }
}

fn is_microsoft_path(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    low.contains(r"\windows\system32\")
        || low.contains(r"\windows\syswow64\")
        || low.contains(r"\windows\servicing\")
        || low.contains(r"\program files\windows defender")
        || low.contains(r"\microsoft\")
}

fn verify_authenticode_offline(path: &str, cache: &mut HashMap<String, bool>) -> bool {
    let key = path.to_ascii_lowercase();
    if let Some(&cached) = cache.get(&key) {
        return cached;
    }
    let trusted = verify_authenticode_offline_uncached(path);
    cache.insert(key, trusted);
    trusted
}

#[cfg(target_os = "windows")]
fn verify_authenticode_offline_uncached(path: &str) -> bool {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct WinTrustFileInfo {
        cb_struct: u32,
        pcwsz_file_path: *const u16,
        h_file: *mut c_void,
        pg_known_subject: *const Guid,
    }

    #[repr(C)]
    struct WinTrustData {
        cb_struct: u32,
        p_policy_callback_data: *mut c_void,
        p_sip_client_data: *mut c_void,
        dw_ui_choice: u32,
        fdw_revocation_checks: u32,
        dw_union_choice: u32,
        p_file: *const WinTrustFileInfo,
        dw_state_action: u32,
        h_wvt_state_data: *mut c_void,
        pwsz_url_reference: *const u16,
        dw_prov_flags: u32,
        dw_ui_context: u32,
        p_signature_settings: *mut c_void,
    }

    #[link(name = "wintrust")]
    extern "system" {
        #[allow(clashing_extern_declarations)]
        fn WinVerifyTrust(
            hwnd: *mut c_void,
            pg_action_id: *const Guid,
            p_wvt_data: *mut c_void,
        ) -> i32;
    }

    // WINTRUST_ACTION_GENERIC_VERIFY_V2 {00AAC56B-CD44-11d0-8CC2-00C04FC295EE}
    const ACTION_GENERIC_VERIFY_V2: Guid = Guid {
        data1: 0x00AA_C56B,
        data2: 0xCD44,
        data3: 0x11D0,
        data4: [0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE],
    };
    const WTD_UI_NONE: u32 = 2;
    const WTD_REVOKE_NONE: u32 = 0;
    const WTD_CHOICE_FILE: u32 = 1;
    const WTD_STATEACTION_VERIFY: u32 = 1;
    const WTD_STATEACTION_CLOSE: u32 = 2;
    const WTD_CACHE_ONLY_URL_RETRIEVAL: u32 = 0x0000_1000;

    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => m,
        _ => return false,
    };
    let _ = meta;
    let wide: Vec<u16> = Path::new(path)
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let file_info = WinTrustFileInfo {
        cb_struct: std::mem::size_of::<WinTrustFileInfo>() as u32,
        pcwsz_file_path: wide.as_ptr(),
        h_file: ptr::null_mut(),
        pg_known_subject: ptr::null(),
    };
    let mut data = WinTrustData {
        cb_struct: std::mem::size_of::<WinTrustData>() as u32,
        p_policy_callback_data: ptr::null_mut(),
        p_sip_client_data: ptr::null_mut(),
        dw_ui_choice: WTD_UI_NONE,
        fdw_revocation_checks: WTD_REVOKE_NONE,
        dw_union_choice: WTD_CHOICE_FILE,
        p_file: &file_info,
        dw_state_action: WTD_STATEACTION_VERIFY,
        h_wvt_state_data: ptr::null_mut(),
        pwsz_url_reference: ptr::null(),
        dw_prov_flags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        dw_ui_context: 0,
        p_signature_settings: ptr::null_mut(),
    };
    let status = unsafe {
        WinVerifyTrust(
            ptr::null_mut(),
            &ACTION_GENERIC_VERIFY_V2,
            &mut data as *mut _ as *mut c_void,
        )
    };
    data.dw_state_action = WTD_STATEACTION_CLOSE;
    unsafe {
        let _ = WinVerifyTrust(
            ptr::null_mut(),
            &ACTION_GENERIC_VERIFY_V2,
            &mut data as *mut _ as *mut c_void,
        );
    }
    status == 0
}

#[cfg(not(target_os = "windows"))]
fn verify_authenticode_offline_uncached(_path: &str) -> bool {
    false
}

/// Pure read-only audit of services, ShellIconOverlayIdentifiers, and `*` context menu handlers.
pub fn collect_autoruns_audit() -> AutorunsAuditReport {
    let mut entries = Vec::new();
    let mut trust_cache: HashMap<String, bool> = HashMap::new();

    // 1. Services (HKLM\SYSTEM\CurrentControlSet\Services)
    let svc_path = r"SYSTEM\CurrentControlSet\Services";
    if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(svc_path) {
        for sub_name in key.enum_keys().flatten() {
            if entries.len() >= MAX_ENTRIES {
                break;
            }
            let Ok(sk) = key.open_subkey(&sub_name) else {
                continue;
            };
            let start: u32 = sk.get_value("Start").unwrap_or(4);
            // Only auto/demand services (skip disabled=4 and boot drivers=0)
            if !matches!(start, 2 | 3) {
                continue;
            }
            let Ok(img_raw) = sk.get_value::<String>("ImagePath") else {
                continue;
            };
            let binary_path = extract_exe_path(&img_raw);
            if binary_path.is_empty() {
                continue;
            }
            let is_ms = is_microsoft_path(&binary_path);
            let exists = Path::new(&binary_path).exists();
            let authenticode_trusted =
                exists && verify_authenticode_offline(&binary_path, &mut trust_cache);
            entries.push(AutorunAuditEntry {
                category: "service".to_string(),
                name: sub_name.clone(),
                registry_path: format!(r"HKLM\{svc_path}\{sub_name}"),
                binary_path,
                exists,
                authenticode_trusted,
                is_microsoft: is_ms,
            });
        }
    }

    // 2. Shell Icon Overlay Identifiers (HKLM)
    let overlay_path =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\ShellIconOverlayIdentifiers";
    if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(overlay_path) {
        for sub_name in key.enum_keys().flatten() {
            if entries.len() >= MAX_ENTRIES {
                break;
            }
            let Ok(sk) = key.open_subkey(&sub_name) else {
                continue;
            };
            let clsid: String = sk.get_value("").unwrap_or_default();
            let bin = if !clsid.is_empty() {
                RegKey::predef(HKEY_CLASSES_ROOT)
                    .open_subkey(&format!(r"CLSID\{clsid}\InprocServer32"))
                    .and_then(|ck| ck.get_value::<String>(""))
                    .map(|s| extract_exe_path(&s))
                    .unwrap_or(clsid)
            } else {
                String::new()
            };
            let is_ms = is_microsoft_path(&bin);
            let exists = !bin.is_empty() && Path::new(&bin).exists();
            let authenticode_trusted =
                exists && verify_authenticode_offline(&bin, &mut trust_cache);
            entries.push(AutorunAuditEntry {
                category: "shell_extension".to_string(),
                name: sub_name.trim().to_string(),
                registry_path: format!(r"HKLM\{overlay_path}\{sub_name}"),
                binary_path: bin,
                exists,
                authenticode_trusted,
                is_microsoft: is_ms,
            });
        }
    }

    // 3. Context Menu Handlers (HKCR\*\shellex\ContextMenuHandlers)
    let ctx_path = r"*\shellex\ContextMenuHandlers";
    if let Ok(key) = RegKey::predef(HKEY_CLASSES_ROOT).open_subkey(ctx_path) {
        for sub_name in key.enum_keys().flatten() {
            if entries.len() >= MAX_ENTRIES {
                break;
            }
            let Ok(sk) = key.open_subkey(&sub_name) else {
                continue;
            };
            let clsid: String = sk.get_value("").unwrap_or_default();
            let bin = if !clsid.is_empty() {
                RegKey::predef(HKEY_CLASSES_ROOT)
                    .open_subkey(&format!(r"CLSID\{clsid}\InprocServer32"))
                    .and_then(|ck| ck.get_value::<String>(""))
                    .map(|s| extract_exe_path(&s))
                    .unwrap_or(clsid)
            } else {
                String::new()
            };
            let is_ms = is_microsoft_path(&bin);
            let exists = !bin.is_empty() && Path::new(&bin).exists();
            let authenticode_trusted =
                exists && verify_authenticode_offline(&bin, &mut trust_cache);
            entries.push(AutorunAuditEntry {
                category: "context_menu".to_string(),
                name: sub_name.clone(),
                registry_path: format!(r"HKCR\{ctx_path}\{sub_name}"),
                binary_path: bin,
                exists,
                authenticode_trusted,
                is_microsoft: is_ms,
            });
        }
    }

    // Sort non-Microsoft and missing binaries to the top for fast triage.
    entries.sort_by(|a, b| {
        a.is_microsoft
            .cmp(&b.is_microsoft)
            .then_with(|| a.exists.cmp(&b.exists))
            .then_with(|| a.name.cmp(&b.name))
    });

    AutorunsAuditReport {
        read_only: true,
        entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_binary_paths_and_runs_read_only() {
        assert_eq!(
            extract_exe_path(r#""C:\Program Files\App\svc.exe" --flag"#),
            r"C:\Program Files\App\svc.exe"
        );
        assert_eq!(
            extract_exe_path(r"C:\Windows\System32\svchost.exe -k netsvcs"),
            r"C:\Windows\System32\svchost.exe"
        );
        let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let sys_root = sys_root.trim_end_matches(['\\', '/']);
        assert_eq!(
            extract_exe_path(r"\SystemRoot\System32\drivers\ntfs.sys"),
            format!(r"{sys_root}\System32\drivers\ntfs.sys")
        );
        assert_eq!(
            extract_exe_path(r"system32\svchost.exe -k netsvcs"),
            format!(r"{sys_root}\System32\svchost.exe")
        );
        assert_eq!(
            extract_exe_path(r"\??\C:\Windows\System32\drivers\acpi.sys"),
            r"C:\Windows\System32\drivers\acpi.sys"
        );
        assert_eq!(
            extract_exe_path(r"SystemRoot\System32\drivers\disk.sys"),
            format!(r"{sys_root}\System32\drivers\disk.sys")
        );
        assert_eq!(
            extract_exe_path(r"drivers\tcpip.sys"),
            format!(r"{sys_root}\System32\drivers\tcpip.sys")
        );
        assert!(is_microsoft_path(r"C:\Windows\System32\svchost.exe"));
        assert!(!is_microsoft_path(r"C:\ThirdParty\agent.exe"));

        let rep = collect_autoruns_audit();
        assert!(rep.read_only);

        // Unsigned temp file must never be reported as Authenticode-trusted, even under \microsoft\.
        // The CLI and server include this module in the same test process.
        // Give each test thread its own file while WinVerifyTrust holds it open.
        let dir = std::env::temp_dir().join(format!(
            "atlas_wvt_test_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let ms_fake = dir.join("microsoft").join("fake_unsigned.exe");
        std::fs::create_dir(ms_fake.parent().unwrap()).unwrap();
        std::fs::write(&ms_fake, b"not a signed pe binary").unwrap();
        let mut cache = HashMap::new();
        assert!(!verify_authenticode_offline(
            &ms_fake.to_string_lossy(),
            &mut cache
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
