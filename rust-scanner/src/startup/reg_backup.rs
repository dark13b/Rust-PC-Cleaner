use super::uninstaller::validate_uninstall_subkey;
use super::{RegBackupResult, RegBackupValue, RegRemoveResult, UninstallHive};
use crate::journal::{append_record, new_item_id, new_session_id, now_rfc3339, JournalRecord};
use crate::platform::registry::{
    RegKey, RegValue, KEY_READ, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_QWORD,
    REG_SZ,
};
use chrono::Utc;
use std::fs;
use std::path::Path;
// ============================================================================
// .reg backup formatting, export, and opt-in per-key removal
// ============================================================================

fn escape_reg_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

fn format_hex_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect::<Vec<_>>()
        .join(",")
}

fn encode_utf16le_nul(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((s.len() + 1) * 2);
    for u in s.encode_utf16().chain(std::iter::once(0u16)) {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// Formats a Windows Registry Editor Version 5.00 `.reg` backup file for a single key and its values.
pub fn format_reg_backup(full_key_path: &str, values: &[(String, RegBackupValue)]) -> String {
    let mut out = String::new();
    out.push_str("Windows Registry Editor Version 5.00\r\n\r\n");
    out.push_str(&format!("[{}]\r\n", full_key_path));

    for (name, val) in values {
        let lhs = if name.is_empty() {
            "@".to_string()
        } else {
            format!("\"{}\"", escape_reg_string(name))
        };
        match val {
            RegBackupValue::Sz(s) => {
                out.push_str(&format!("{}=\"{}\"\r\n", lhs, escape_reg_string(s)));
            }
            RegBackupValue::ExpandSz(s) => {
                let bytes = encode_utf16le_nul(s);
                out.push_str(&format!("{}=hex(2):{}\r\n", lhs, format_hex_bytes(&bytes)));
            }
            RegBackupValue::Dword(d) => {
                out.push_str(&format!("{}=dword:{:08x}\r\n", lhs, d));
            }
            RegBackupValue::Qword(q) => {
                out.push_str(&format!(
                    "{}=hex(b):{}\r\n",
                    lhs,
                    format_hex_bytes(&q.to_le_bytes())
                ));
            }
            RegBackupValue::Binary(b) => {
                out.push_str(&format!("{}=hex:{}\r\n", lhs, format_hex_bytes(b)));
            }
            RegBackupValue::MultiSz(lines) => {
                let mut bytes = Vec::new();
                for line in lines {
                    bytes.extend_from_slice(&encode_utf16le_nul(line));
                }
                bytes.extend_from_slice(&[0u8, 0u8]);
                out.push_str(&format!("{}=hex(7):{}\r\n", lhs, format_hex_bytes(&bytes)));
            }
        }
    }
    out.push_str("\r\n");
    out
}

fn reg_value_to_backup(val: &RegValue) -> RegBackupValue {
    match val.vtype {
        REG_SZ => {
            let s = decode_utf16le_lossy(&val.bytes);
            RegBackupValue::Sz(s)
        }
        REG_EXPAND_SZ => {
            let s = decode_utf16le_lossy(&val.bytes);
            RegBackupValue::ExpandSz(s)
        }
        REG_DWORD if val.bytes.len() >= 4 => {
            let mut b = [0u8; 4];
            b.copy_from_slice(&val.bytes[..4]);
            RegBackupValue::Dword(u32::from_le_bytes(b))
        }
        REG_QWORD if val.bytes.len() >= 8 => {
            let mut b = [0u8; 8];
            b.copy_from_slice(&val.bytes[..8]);
            RegBackupValue::Qword(u64::from_le_bytes(b))
        }
        REG_MULTI_SZ => {
            let u16s: Vec<u16> = val
                .bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let parts: Vec<String> = u16s
                .split(|&u| u == 0)
                .filter(|slice| !slice.is_empty())
                .map(String::from_utf16_lossy)
                .collect();
            RegBackupValue::MultiSz(parts)
        }
        _ => RegBackupValue::Binary(val.bytes.clone()),
    }
}

fn decode_utf16le_lossy(bytes: &[u8]) -> String {
    let mut u16s: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    while u16s.last() == Some(&0) {
        u16s.pop();
    }
    String::from_utf16_lossy(&u16s)
}

fn sanitize_filename_part(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "uninstall_key".to_string()
    } else {
        cleaned
    }
}

/// Exports a `.reg` backup for a validated Uninstall registry subkey into `<data_dir>/reg_backups/`.
pub fn export_uninstall_key_reg_backup(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<RegBackupResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{}'", hive_str))?;
    let subkey = validate_uninstall_subkey(subkey)?;

    let root = RegKey::predef(hive.hkey());
    let uninstall_root = root
        .open_subkey_with_flags(hive.uninstall_subkey(), KEY_READ)
        .map_err(|e| format!("Could not open Uninstall root: {}", e))?;
    let app_key = uninstall_root
        .open_subkey_with_flags(subkey, KEY_READ)
        .map_err(|e| format!("Uninstall key '{}' not found: {}", subkey, e))?;

    let mut values: Vec<(String, RegBackupValue)> = Vec::new();
    for (vname, rval) in app_key.enum_values().flatten() {
        values.push((vname, reg_value_to_backup(&rval)));
    }
    values.sort_by_key(|a| a.0.to_lowercase());

    let full_key_path = hive.full_key_path(subkey);
    let content = format_reg_backup(&full_key_path, &values);

    let backup_dir = data_dir.join("reg_backups");
    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("Failed to create reg_backups directory: {}", e))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S");
    let filename = format!(
        "{}_{}_{}.reg",
        hive.as_str(),
        sanitize_filename_part(subkey),
        ts
    );
    let backup_path = backup_dir.join(filename);
    fs::write(&backup_path, content.as_bytes())
        .map_err(|e| format!("Failed to write .reg backup file: {}", e))?;

    Ok(RegBackupResult {
        backup_path: backup_path.to_string_lossy().to_string(),
        full_key_path,
        content,
        value_count: values.len(),
    })
}

/// Opt-in per-key removal of a validated Uninstall registry key.
/// ALWAYS exports a `.reg` backup to `<data_dir>/reg_backups/` FIRST and verifies it exists
/// on disk before removing the key. Records the removal in `journal.jsonl`.
pub fn remove_uninstall_key_with_backup(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<RegRemoveResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{}'", hive_str))?;
    let subkey = validate_uninstall_subkey(subkey)?;

    // Mandatory .reg backup BEFORE any removal (fail closed).
    let backup = export_uninstall_key_reg_backup(data_dir, hive.as_str(), subkey)?;
    if !Path::new(&backup.backup_path).is_file() {
        return Err(
            "Refused to remove registry key: .reg backup file verification failed".to_string(),
        );
    }

    let root = RegKey::predef(hive.hkey());
    let uninstall_root = root
        .open_subkey_with_flags(hive.uninstall_subkey(), KEY_WRITE)
        .map_err(|e| {
            format!(
                "Could not open Uninstall root for write (Administrator privileges may be required): {}",
                e
            )
        })?;
    uninstall_root.delete_subkey_all(subkey).map_err(|e| {
        format!(
            "Failed to delete Uninstall key '{}' (backup preserved at '{}'): {}",
            backup.full_key_path, backup.backup_path, e
        )
    })?;

    let session_id = new_session_id();
    let item_id = new_item_id();
    let _ = append_record(
        data_dir,
        &JournalRecord {
            item_id: item_id.clone(),
            session_id: session_id.clone(),
            timestamp: now_rfc3339(),
            action_kind: "registry_uninstall_key_remove".to_string(),
            original_path: backup.full_key_path.clone(),
            size: 0,
            mtime: None,
            plan_id: None,
            result: "ok".to_string(),
            error: None,
            restored_path: Some(backup.backup_path.clone()),
            restored_item_id: None,
        },
    );

    Ok(RegRemoveResult {
        ok: true,
        full_key_path: backup.full_key_path,
        backup_path: backup.backup_path,
        session_id,
        item_id,
    })
}
