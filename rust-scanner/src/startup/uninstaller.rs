use super::{UninstallHive, UninstallLaunchResult};
use crate::journal::{append_record, new_item_id, new_session_id, now_rfc3339, JournalRecord};
use crate::platform::registry::{RegKey, KEY_READ};
use std::path::Path;
use std::process::Command;
// ============================================================================
// Uninstall launcher (visibly, NEVER silent)
// ============================================================================

pub fn validate_uninstall_subkey(subkey: &str) -> Result<&str, String> {
    let s = subkey.trim();
    if s.is_empty()
        || s.contains('\\')
        || s.contains('/')
        || s.contains('\0')
        || s == "."
        || s == ".."
    {
        return Err("Invalid Uninstall registry subkey name".to_string());
    }
    Ok(s)
}

/// Parses a Windows `UninstallString` into `(executable, args)` and strips any silent/quiet
/// flags so that uninstallers are NEVER run silently without the user seeing them.
pub fn parse_uninstall_command(raw: &str) -> Result<(String, Vec<String>, Vec<String>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("UninstallString is empty".to_string());
    }

    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in trimmed.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    if tokens.is_empty() {
        return Err("Could not parse executable from UninstallString".to_string());
    }

    // Handle unquoted paths with spaces like `C:\Program Files\App\uninstall.exe /arg`
    // if the first token does not look like a complete executable and a `.exe` token appears later.
    let (exe, raw_args) = if !trimmed.starts_with('"')
        && !tokens[0].to_ascii_lowercase().ends_with(".exe")
        && !tokens[0].eq_ignore_ascii_case("msiexec")
        && !tokens[0].eq_ignore_ascii_case("rundll32")
    {
        if let Some(exe_idx) = tokens
            .iter()
            .position(|t| t.to_ascii_lowercase().ends_with(".exe"))
        {
            let joined_exe = tokens[..=exe_idx].join(" ");
            let rest = tokens[exe_idx + 1..].to_vec();
            (joined_exe, rest)
        } else {
            (tokens[0].clone(), tokens[1..].to_vec())
        }
    } else {
        (tokens[0].clone(), tokens[1..].to_vec())
    };

    let mut clean_args = Vec::with_capacity(raw_args.len());
    let mut stripped = Vec::new();
    for arg in raw_args {
        let lower = arg.to_ascii_lowercase();
        let is_silent_flag = matches!(
            lower.as_str(),
            "/quiet"
                | "-quiet"
                | "--quiet"
                | "/qn"
                | "/qb!"
                | "/silent"
                | "-silent"
                | "--silent"
                | "/verysilent"
                | "-verysilent"
                | "--verysilent"
                | "/s"
                | "-s"
        );
        if is_silent_flag {
            stripped.push(arg);
        } else {
            clean_args.push(arg);
        }
    }

    Ok((exe, clean_args, stripped))
}

/// Looks up the app's `UninstallString` directly from the Windows Registry (never trusting
/// commands from the client) and launches it visibly for the user.
pub fn launch_app_uninstall(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<UninstallLaunchResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{}'", hive_str))?;
    let subkey = validate_uninstall_subkey(subkey)?;

    let root = RegKey::predef(hive.hkey());
    let uninstall_root = root
        .open_subkey_with_flags(hive.uninstall_subkey(), KEY_READ)
        .map_err(|e| format!("Could not open Uninstall registry root: {}", e))?;
    let app_key = uninstall_root
        .open_subkey_with_flags(subkey, KEY_READ)
        .map_err(|e| format!("Uninstall key '{}' not found: {}", subkey, e))?;

    let display_name: String = app_key
        .get_value("DisplayName")
        .unwrap_or_else(|_| subkey.to_string());
    // Deliberately read UninstallString (NEVER QuietUninstallString).
    let uninstall_str: String = app_key
        .get_value("UninstallString")
        .map_err(|_| format!("Application '{}' has no UninstallString", display_name))?;

    let (exe, args, stripped) = parse_uninstall_command(&uninstall_str)?;

    // Spawn visibly (deliberately NO CREATE_NO_WINDOW).
    Command::new(&exe)
        .args(&args)
        .spawn()
        .map_err(|e| format!("Failed to launch uninstaller '{}': {}", exe, e))?;

    let session_id = new_session_id();
    let item_id = new_item_id();
    let _ = append_record(
        data_dir,
        &JournalRecord {
            item_id: item_id.clone(),
            session_id: session_id.clone(),
            timestamp: now_rfc3339(),
            action_kind: "uninstall_launch".to_string(),
            original_path: hive.full_key_path(subkey),
            size: 0,
            mtime: None,
            plan_id: None,
            result: "ok".to_string(),
            error: None,
            restored_path: None,
            restored_item_id: None,
        },
    );

    Ok(UninstallLaunchResult {
        ok: true,
        display_name,
        executable: exe,
        args,
        stripped_silent_flags: stripped,
        session_id,
        item_id,
    })
}
