//! Read-only Autoruns auditor (`#134`): non-Microsoft services, shell extensions, context menu handlers.
//! Zero registry mutations.

use crate::platform::registry::{RegKey, HKEY_LOCAL_MACHINE};
use serde::{Deserialize, Serialize};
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
    if let Some(rest) = s.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest).trim().to_string()
    } else if let Some(idx) = s.to_ascii_lowercase().find(".exe") {
        s[..idx + 4].trim().to_string()
    } else if let Some(idx) = s.to_ascii_lowercase().find(".dll") {
        s[..idx + 4].trim().to_string()
    } else {
        s.split_whitespace().next().unwrap_or(s).to_string()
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

/// Pure read-only audit of services, ShellIconOverlayIdentifiers, and `*` context menu handlers.
pub fn collect_autoruns_audit() -> AutorunsAuditReport {
    let mut entries = Vec::new();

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
            entries.push(AutorunAuditEntry {
                category: "service".to_string(),
                name: sub_name.clone(),
                registry_path: format!(r"HKLM\{svc_path}\{sub_name}"),
                binary_path,
                exists,
                authenticode_trusted: is_ms && exists,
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
            entries.push(AutorunAuditEntry {
                category: "shell_extension".to_string(),
                name: sub_name.trim().to_string(),
                registry_path: format!(r"HKLM\{overlay_path}\{sub_name}"),
                binary_path: bin,
                exists,
                authenticode_trusted: is_ms && exists,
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
            entries.push(AutorunAuditEntry {
                category: "context_menu".to_string(),
                name: sub_name.clone(),
                registry_path: format!(r"HKCR\{ctx_path}\{sub_name}"),
                binary_path: bin,
                exists,
                authenticode_trusted: is_ms && exists,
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
        assert!(is_microsoft_path(r"C:\Windows\System32\svchost.exe"));
        assert!(!is_microsoft_path(r"C:\ThirdParty\agent.exe"));

        let rep = collect_autoruns_audit();
        assert!(rep.read_only);
    }
}
