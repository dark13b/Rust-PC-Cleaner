//! Windows Explorer Context Menu Integration (#56):
//! Registers/unregisters "Analyze Folder with ATLAS" strictly under HKCU
//! (`HKCU\Software\Classes\Directory\shell\ATLAS` and `Directory\Background\shell\ATLAS`)
//! requiring zero Administrator/UAC elevation and leaving zero leftover keys on unregister.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const CONTEXT_MENU_LABEL: &str = "Analyze Folder with ATLAS";
pub const DIRECTORY_SHELL_SUBKEY: &str = r"Software\Classes\Directory\shell\ATLAS";
pub const DIRECTORY_BG_SHELL_SUBKEY: &str = r"Software\Classes\Directory\Background\shell\ATLAS";

pub const LOCKS_CONTEXT_MENU_LABEL: &str = "Check File Locks with ATLAS";
pub const FILE_LOCKS_SHELL_SUBKEY: &str = r"Software\Classes\*\shell\ATLAS_Locks";
pub const DIR_LOCKS_SHELL_SUBKEY: &str = r"Software\Classes\Directory\shell\ATLAS_Locks";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextMenuStatus {
    pub supported: bool,
    pub registered: bool,
    pub registry_path: String,
    pub label: String,
}

/// Builds the safe quoted command string used by Explorer to invoke ATLAS scoped to a folder.
/// Appends `\.` inside the quoted placeholder (`"%1\."` / `"%V\."`) so drive roots like `C:\`
/// never end with `\"` (which Windows `CommandLineToArgvW` would parse as an escaped quote — SYS-16).
pub fn format_explorer_command(exe_path: &Path, placeholder: &str) -> String {
    format!(
        "\"{}\" --focus-path \"{}\\.\"",
        exe_path.to_string_lossy(),
        placeholder
    )
}

/// Builds the dashboard URL that focuses the Treemap / Storage view on `folder_path`.
pub fn build_focus_dashboard_url(base_url: &str, folder_path: &str) -> String {
    let encoded = percent_encode_query_component(folder_path);
    format!(
        "{}/?focus={}#storage",
        base_url.trim_end_matches('/'),
        encoded
    )
}

fn percent_encode_query_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for &b in s.as_bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{:02X}", b);
        }
    }
    out
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::*;
    use crate::platform::registry::{RegKey, HKEY_CURRENT_USER, KEY_READ};

    pub fn register_under(
        dir_subkey: &str,
        bg_subkey: &str,
        exe_path: &Path,
    ) -> Result<(), String> {
        if !exe_path.is_absolute() {
            return Err("Executable path must be absolute for Explorer registration".to_string());
        }
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let icon_val = format!("{},0", exe_path.to_string_lossy());

        for (subkey, placeholder) in [(dir_subkey, "%1"), (bg_subkey, "%V")] {
            let (key, _) = hkcu
                .create_subkey(subkey)
                .map_err(|e| format!("Failed to create HKCU\\{}: {}", subkey, e))?;
            key.set_value("", CONTEXT_MENU_LABEL)
                .map_err(|e| format!("Failed to set menu label: {}", e))?;
            key.set_value("Icon", &icon_val)
                .map_err(|e| format!("Failed to set menu icon: {}", e))?;

            let (cmd_key, _) = key
                .create_subkey("command")
                .map_err(|e| format!("Failed to create command subkey: {}", e))?;
            let cmd = format_explorer_command(exe_path, placeholder);
            cmd_key
                .set_value("", &cmd)
                .map_err(|e| format!("Failed to set menu command: {}", e))?;
        }
        Ok(())
    }

    pub fn unregister_under(dir_subkey: &str, bg_subkey: &str) -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for subkey in [dir_subkey, bg_subkey] {
            match hkcu.delete_subkey_all(subkey) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(format!("Failed to delete HKCU\\{}: {}", subkey, e));
                }
            }
        }
        Ok(())
    }

    pub fn register_locks_under(
        file_subkey: &str,
        dir_subkey: &str,
        exe_path: &Path,
    ) -> Result<(), String> {
        if !exe_path.is_absolute() {
            return Err("Executable path must be absolute for Explorer registration".to_string());
        }
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let icon_val = format!("{},0", exe_path.to_string_lossy());
        for (subkey, placeholder, is_dir) in
            [(file_subkey, "%1", false), (dir_subkey, "%1", true)]
        {
            let (key, _) = hkcu
                .create_subkey(subkey)
                .map_err(|e| format!("Failed to create HKCU\\{subkey}: {e}"))?;
            key.set_value("", LOCKS_CONTEXT_MENU_LABEL)
                .map_err(|e| format!("Failed to set locks menu label: {e}"))?;
            key.set_value("Icon", &icon_val)
                .map_err(|e| format!("Failed to set locks menu icon: {e}"))?;
            let (cmd_key, _) = key
                .create_subkey("command")
                .map_err(|e| format!("Failed to create command subkey: {e}"))?;
            let cmd = format_locks_command(exe_path, placeholder, is_dir);
            cmd_key
                .set_value("", &cmd)
                .map_err(|e| format!("Failed to set locks menu command: {e}"))?;
        }
        Ok(())
    }

    pub fn is_registered_under(dir_subkey: &str) -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        hkcu.open_subkey_with_flags(dir_subkey, KEY_READ).is_ok()
    }
}

/// Builds the quoted Explorer command for "Check File Locks with ATLAS".
/// Appends `\.` ONLY for directories (`is_directory == true`) so drive roots like `C:\`
/// never escape the closing quote, while regular files keep `"%1"` intact.
pub fn format_locks_command(exe_path: &Path, placeholder: &str, is_directory: bool) -> String {
    if is_directory {
        format!(
            "\"{}\" --check-locks \"{}\\.\"",
            exe_path.to_string_lossy(),
            placeholder
        )
    } else {
        format!(
            "\"{}\" --check-locks \"{}\"",
            exe_path.to_string_lossy(),
            placeholder
        )
    }
}

/// Registers the HKCU "Check File Locks with ATLAS" context menu entry on files and folders.
pub fn register_locks_context_menu(exe_path: &Path) -> Result<ContextMenuStatus, String> {
    #[cfg(target_os = "windows")]
    {
        win_impl::register_locks_under(FILE_LOCKS_SHELL_SUBKEY, DIR_LOCKS_SHELL_SUBKEY, exe_path)?;
        Ok(locks_context_menu_status())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe_path;
        Err("Windows Explorer context menu integration is only available on Windows".to_string())
    }
}

/// Removes the HKCU "Check File Locks with ATLAS" context menu entries.
pub fn unregister_locks_context_menu() -> Result<ContextMenuStatus, String> {
    #[cfg(target_os = "windows")]
    {
        win_impl::unregister_under(FILE_LOCKS_SHELL_SUBKEY, DIR_LOCKS_SHELL_SUBKEY)?;
        Ok(locks_context_menu_status())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Windows Explorer context menu integration is only available on Windows".to_string())
    }
}

/// Reports whether the HKCU "Check File Locks with ATLAS" menu entry is registered.
pub fn locks_context_menu_status() -> ContextMenuStatus {
    #[cfg(target_os = "windows")]
    {
        ContextMenuStatus {
            supported: true,
            registered: win_impl::is_registered_under(FILE_LOCKS_SHELL_SUBKEY),
            registry_path: format!("HKCU\\{}", FILE_LOCKS_SHELL_SUBKEY),
            label: LOCKS_CONTEXT_MENU_LABEL.to_string(),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        ContextMenuStatus {
            supported: false,
            registered: false,
            registry_path: String::new(),
            label: LOCKS_CONTEXT_MENU_LABEL.to_string(),
        }
    }
}

/// Registers the HKCU Windows Explorer right-click menu ("Analyze Folder with ATLAS").
pub fn register_context_menu(exe_path: &Path) -> Result<ContextMenuStatus, String> {
    #[cfg(target_os = "windows")]
    {
        win_impl::register_under(DIRECTORY_SHELL_SUBKEY, DIRECTORY_BG_SHELL_SUBKEY, exe_path)?;
        Ok(context_menu_status())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe_path;
        Err("Windows Explorer context menu integration is only available on Windows".to_string())
    }
}

/// Removes all HKCU Explorer context menu keys created by ATLAS (zero leftover keys).
pub fn unregister_context_menu() -> Result<ContextMenuStatus, String> {
    #[cfg(target_os = "windows")]
    {
        win_impl::unregister_under(DIRECTORY_SHELL_SUBKEY, DIRECTORY_BG_SHELL_SUBKEY)?;
        let _ = win_impl::unregister_under(FILE_LOCKS_SHELL_SUBKEY, DIR_LOCKS_SHELL_SUBKEY);
        Ok(context_menu_status())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Windows Explorer context menu integration is only available on Windows".to_string())
    }
}

/// Reports whether the HKCU Explorer context menu entry is currently registered.
pub fn context_menu_status() -> ContextMenuStatus {
    #[cfg(target_os = "windows")]
    {
        ContextMenuStatus {
            supported: true,
            registered: win_impl::is_registered_under(DIRECTORY_SHELL_SUBKEY),
            registry_path: format!("HKCU\\{}", DIRECTORY_SHELL_SUBKEY),
            label: CONTEXT_MENU_LABEL.to_string(),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        ContextMenuStatus {
            supported: false,
            registered: false,
            registry_path: String::new(),
            label: CONTEXT_MENU_LABEL.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn focus_url_encodes_windows_folder_path() {
        let url = build_focus_dashboard_url("http://127.0.0.1:8742", r"C:\Users\My Projects");
        assert!(url.starts_with("http://127.0.0.1:8742/?focus="));
        assert!(url.ends_with("#storage"));
        assert!(url.contains("%20"));
        assert!(url.contains("%5C"));
    }

    #[test]
    fn explorer_command_quotes_exe_and_placeholder() {
        let cmd = format_explorer_command(Path::new(r"C:\Program Files\ATLAS\atlas.exe"), "%1");
        assert_eq!(
            cmd,
            "\"C:\\Program Files\\ATLAS\\atlas.exe\" --focus-path \"%1\\.\""
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn hkcu_register_and_unregister_leaves_zero_leftover_keys() {
        use crate::platform::registry::{RegKey, HKEY_CURRENT_USER};
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let test_root = format!(
            r"Software\ATLAS_ContextMenu_Test_{}_{}",
            std::process::id(),
            nanos
        );
        let dir_key = format!(r"{}\Directory\shell\ATLAS", test_root);
        let bg_key = format!(r"{}\Directory\Background\shell\ATLAS", test_root);
        let fake_exe = PathBuf::from(r"C:\ATLAS\atlas.exe");

        assert!(!win_impl::is_registered_under(&dir_key));
        win_impl::register_under(&dir_key, &bg_key, &fake_exe)
            .expect("register under HKCU test root");
        assert!(win_impl::is_registered_under(&dir_key));
        assert!(win_impl::is_registered_under(&bg_key));

        win_impl::unregister_under(&dir_key, &bg_key).expect("unregister under HKCU test root");
        assert!(!win_impl::is_registered_under(&dir_key));
        assert!(!win_impl::is_registered_under(&bg_key));

        // Clean up temporary test parent key
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let _ = hkcu.delete_subkey_all(&test_root);
    }
}
