use super::uninstaller::validate_uninstall_subkey;
use super::{RegBackupResult, RegBackupValue, RegRemoveResult, UninstallHive};
use crate::journal::{append_record, new_item_id, new_session_id, now_rfc3339, JournalRecord};
use crate::platform::registry::{
    RegKey, RegValue, KEY_READ, KEY_WRITE, REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ,
    REG_QWORD, REG_SZ,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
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

#[derive(Debug, PartialEq, Eq)]
struct LeafInventory {
    stamp: (u32, u32, u64),
    values: Vec<(String, RegValue)>,
}

fn collect_leaf_inventory(
    stamp: (u32, u32, u64),
    entries: impl IntoIterator<Item = io::Result<(String, RegValue)>>,
) -> Result<LeafInventory, String> {
    if stamp.0 != 0 {
        return Err(
            "Registry key contains child keys. A single-key backup is incomplete.".to_string(),
        );
    }
    let mut values: Vec<_> = entries
        .into_iter()
        .collect::<io::Result<_>>()
        .map_err(|e| format!("Registry value enumeration failed: {e}"))?;
    values.sort_by(|a, b| a.0.cmp(&b.0));
    if values.len() != stamp.1 as usize || values.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err("Registry values changed during inventory.".to_string());
    }
    for (name, raw) in &values {
        if name.contains(['\r', '\n', '\0']) {
            return Err(
                "Registry value name cannot be represented safely in a .reg file.".to_string(),
            );
        }
        if !matches!(
            raw.vtype,
            REG_SZ | REG_EXPAND_SZ | REG_BINARY | REG_DWORD | REG_MULTI_SZ | REG_QWORD
        ) {
            return Err(format!(
                "Registry value '{name}' has an unsupported type {}.",
                raw.vtype
            ));
        }
        // Refuse malformed integer widths. String values are written with their original
        // UTF-16 bytes and terminators rather than decoded with replacement.
        if (raw.vtype == REG_DWORD && raw.bytes.len() != 4)
            || (raw.vtype == REG_QWORD && raw.bytes.len() != 8)
            || (matches!(raw.vtype, REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ)
                && raw.bytes.len() % 2 != 0)
        {
            return Err(format!(
                "Registry value '{name}' has an invalid byte count."
            ));
        }
    }
    Ok(LeafInventory { stamp, values })
}

fn read_leaf_inventory(app_key: &RegKey) -> Result<LeafInventory, String> {
    let stamp = || {
        app_key
            .inventory_stamp()
            .map_err(|e| format!("Registry inventory could not be verified: {e}"))
    };
    let before = stamp()?;
    if before.0 != 0 {
        return Err(
            "Registry key contains child keys. A single-key backup is incomplete.".to_string(),
        );
    }
    let inventory = collect_leaf_inventory(before, app_key.enum_values())?;
    if stamp()? != before {
        return Err("Registry key changed during inventory.".to_string());
    }
    Ok(inventory)
}

fn format_inventory(full_key: &str, inventory: &LeafInventory) -> Result<String, String> {
    use std::fmt::Write as _;
    if full_key.contains(['[', ']', '\r', '\n', '\0']) {
        return Err("Registry key name cannot be represented safely in a .reg file.".to_string());
    }
    let mut output = format!("Windows Registry Editor Version 5.00\r\n\r\n[{full_key}]\r\n");
    for (name, value) in &inventory.values {
        if name.is_empty() {
            output.push('@');
        } else {
            let _ = write!(output, "\"{}\"", escape_reg_string(name));
        }
        // A typed hex record retains the exact registry type and value bytes.
        let _ = write!(output, "=hex({:x}):", value.vtype);
        for (i, byte) in value.bytes.iter().enumerate() {
            if i != 0 {
                output.push(',');
                if i % 20 == 0 {
                    output.push_str("\\\r\n  ");
                }
            }
            let _ = write!(output, "{byte:02x}");
        }
        output.push_str("\r\n");
    }
    output.push_str("\r\n");
    Ok(output)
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

fn open_uninstall_root(hive: &UninstallHive, flags: u32) -> Result<RegKey, String> {
    RegKey::predef(hive.hkey())
        .open_subkey_with_flags(hive.uninstall_subkey(), flags)
        .map_err(|e| format!("Could not open Uninstall root: {e}"))
}

fn read_uninstall_inventory(root: &RegKey, subkey: &str) -> Result<LeafInventory, String> {
    let app = root
        .open_subkey_with_flags(subkey, KEY_READ)
        .map_err(|e| format!("Uninstall key '{subkey}' could not be read: {e}"))?;
    read_leaf_inventory(&app)
}

fn write_verified_backup(
    data_dir: &Path,
    hive: &UninstallHive,
    subkey: &str,
    inventory: &LeafInventory,
) -> Result<(RegBackupResult, File), String> {
    let full_key_path = hive.full_key_path(subkey);
    let content = format_inventory(&full_key_path, inventory)?;
    let bytes: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain(content.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let backup_dir = data_dir.join("reg_backups");
    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("Failed to create reg_backups directory: {e}"))?;
    let filename = format!(
        "{}_{}_{}.reg",
        hive.as_str(),
        sanitize_filename_part(subkey),
        new_session_id()
    );
    let backup_path = backup_dir.join(filename);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(FILE_SHARE_READ)
        .open(&backup_path)
        .map_err(|e| format!("Failed to create a unique .reg backup: {e}"))?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("Failed to write and sync .reg backup: {e}"))?;
    if fs::read(&backup_path).map_err(|e| format!("Cannot read back .reg backup: {e}"))? != bytes {
        return Err("Read-back verification of .reg backup failed.".to_string());
    }
    let result = RegBackupResult {
        backup_path: backup_path.to_string_lossy().to_string(),
        full_key_path,
        content,
        value_count: inventory.values.len(),
    };
    Ok((result, file))
}

/// Exports a read-back-verified backup for one leaf Uninstall registry key.
pub fn export_uninstall_key_reg_backup(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<RegBackupResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{hive_str}'"))?;
    let subkey = validate_uninstall_subkey(subkey)?;
    let root = open_uninstall_root(&hive, KEY_READ)?;
    let inventory = read_uninstall_inventory(&root, subkey)?;
    write_verified_backup(data_dir, &hive, subkey, &inventory).map(|(backup, _file)| backup)
}

/// Removes a leaf only after reading its entire inventory and verifying a durable backup.
pub fn remove_uninstall_key_with_backup(
    data_dir: &Path,
    hive_str: &str,
    subkey: &str,
) -> Result<RegRemoveResult, String> {
    let hive = UninstallHive::parse(hive_str)
        .ok_or_else(|| format!("Invalid Uninstall hive '{hive_str}'"))?;
    let subkey = validate_uninstall_subkey(subkey)?;
    let root = open_uninstall_root(&hive, KEY_READ | KEY_WRITE)?;
    let inventory = read_uninstall_inventory(&root, subkey)?;
    let (backup, _backup_handle) = write_verified_backup(data_dir, &hive, subkey, &inventory)?;
    if read_uninstall_inventory(&root, subkey)? != inventory {
        return Err(
            "Registry key changed after backup. Review the current values before retrying."
                .to_string(),
        );
    }
    root.delete_leaf_subkey(subkey).map_err(|e| {
        format!(
            "Failed to delete Uninstall key '{}' (backup preserved at '{}'): {e}",
            backup.full_key_path, backup.backup_path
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

#[cfg(test)]
mod backup_tests {
    use super::*;

    #[test]
    fn leaf_backup_rejects_children_incomplete_inventory_and_unsupported_values() {
        assert!(collect_leaf_inventory((1, 0, 0), []).is_err());
        assert!(collect_leaf_inventory((0, 1, 0), []).is_err());
        assert!(
            collect_leaf_inventory((0, 1, 0), [Err(io::Error::other("enumeration failed"))])
                .is_err()
        );
        let value = RegValue {
            vtype: 6,
            bytes: vec![0, 1],
        };
        assert!(collect_leaf_inventory((0, 1, 0), [Ok(("Unknown".to_string(), value))]).is_err());
    }

    #[test]
    fn leaf_backup_keeps_default_unicode_and_binary_values_and_creates_unique_files() {
        let default = RegValue {
            vtype: REG_SZ,
            bytes: vec![0xa9, 0x03, 0, 0],
        };
        let binary = RegValue {
            vtype: REG_BINARY,
            bytes: vec![0, 0xff, 0xaa],
        };
        let inventory = collect_leaf_inventory(
            (0, 2, 0),
            [
                Ok((String::new(), default)),
                Ok(("Binary Ω".to_string(), binary)),
            ],
        )
        .unwrap();
        let data = std::env::temp_dir().join(new_session_id());
        let hive = UninstallHive::parse("HKCU").unwrap();
        let (one, handle_1) =
            write_verified_backup(&data, &hive, "Placeholder", &inventory).unwrap();
        let (two, handle_2) =
            write_verified_backup(&data, &hive, "Placeholder", &inventory).unwrap();
        assert_ne!(one.backup_path, two.backup_path);
        assert!(one.content.contains("@=hex(1):a9,03,00,00"));
        assert!(one.content.contains("\"Binary Ω\"=hex(3):00,ff,aa"));
        let bytes = fs::read(&one.backup_path).unwrap();
        assert_eq!(&bytes[..2], &[0xff, 0xfe]);
        let encoded: Vec<_> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(String::from_utf16(&encoded).unwrap(), one.content);
        drop((handle_1, handle_2));
        fs::remove_dir_all(&data).unwrap();
    }
}
