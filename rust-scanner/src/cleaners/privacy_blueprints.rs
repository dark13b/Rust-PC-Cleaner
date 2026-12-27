//! Reversible Windows Privacy Blueprints (strictly non-destructive HKCU toggles).
//!
//! Curated per-user privacy toggles (zero UAC required, zero Defender tampering,
//! zero registry cleaner behavior):
//! - Advertising ID
//! - Start Menu app suggestions
//! - Tailored experiences with diagnostic data
//! - Content Delivery / Tips suggestions
//! - Windows Copilot policy
//! - Windows Recall / AI data analysis user policy
//!
//! - Every apply takes a mandatory `.reg` backup (via `startup::reg_backup::format_reg_backup`)
//!   + prior-state JSON snapshot under `<data_dir>/privacy-backups/` and journals both apply
//!     and 1-click Revert in `journal.jsonl`.

use crate::journal::{append_record, new_item_id, new_session_id, now_rfc3339, JournalRecord};
use crate::paths::{atomic_write_json, safe_read_json};
use crate::startup::{format_reg_backup, RegBackupValue};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlueprintDef {
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub subkey: &'static str,
    pub value_name: &'static str,
    pub recommended_value: u32,
}

pub const PRIVACY_BLUEPRINTS: &[BlueprintDef] = &[
    BlueprintDef {
        id: "advertising_id",
        title: "Disable Windows Advertising ID",
        category: "tracking",
        description:
            "Prevents apps from using your per-user advertising ID for cross-app ad tracking.",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
        value_name: "Enabled",
        recommended_value: 0,
    },
    BlueprintDef {
        id: "start_suggestions",
        title: "Disable Start Menu Recommendations",
        category: "suggestions",
        description: "Turns off promoted app suggestions in Windows Start Menu content delivery.",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        value_name: "SubscribedContent-338388Enabled",
        recommended_value: 0,
    },
    BlueprintDef {
        id: "tailored_experiences",
        title: "Disable Tailored Experiences",
        category: "tracking",
        description:
            "Stops Microsoft from using diagnostic data to offer personalized tips and ads.",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\Privacy",
        value_name: "TailoredExperiencesWithDiagnosticDataEnabled",
        recommended_value: 0,
    },
    BlueprintDef {
        id: "content_suggestions",
        title: "Disable Windows Tips & Suggestions",
        category: "suggestions",
        description:
            "Turns off soft-landing tips and feature nudges in the Content Delivery Manager.",
        subkey: r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager",
        value_name: "SoftLandingEnabled",
        recommended_value: 0,
    },
    BlueprintDef {
        id: "copilot_policy",
        title: "Disable Windows Copilot (Policy)",
        category: "ai_policies",
        description: "Sets per-user policy flag TurnOffWindowsCopilot=1. Reversible anytime.",
        subkey: r"Software\Policies\Microsoft\Windows\WindowsCopilot",
        value_name: "TurnOffWindowsCopilot",
        recommended_value: 1,
    },
    BlueprintDef {
        id: "recall_policy",
        title: "Disable Windows Recall AI Data Analysis",
        category: "ai_policies",
        description:
            "Sets per-user policy flag DisableAIDataAnalysis=1 to opt out of Recall snapshots.",
        subkey: r"Software\Policies\Microsoft\Windows\WindowsAI",
        value_name: "DisableAIDataAnalysis",
        recommended_value: 1,
    },
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrivacyBlueprintView {
    pub id: String,
    pub title: String,
    pub category: String,
    pub description: String,
    pub risk: String,
    pub requires_admin: bool,
    pub reg_path: String,
    pub value_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_value: Option<u32>,
    pub recommended_value: u32,
    pub is_applied: bool,
    pub has_backup: bool,
    pub can_revert: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
    pub code_preview: String,
    pub revert_preview: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BlueprintBackupState {
    id: String,
    full_key_path: String,
    value_name: String,
    previous_value: Option<u32>,
    reg_backup_path: String,
    applied_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrivacyApplyOutcome {
    pub ok: bool,
    pub blueprint_id: String,
    pub is_applied: bool,
    pub backup_path: String,
    pub session_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrivacyRevertOutcome {
    pub ok: bool,
    pub blueprint_id: String,
    pub is_applied: bool,
    pub restored_previous: bool,
    pub session_id: String,
}

fn full_key_path(def: &BlueprintDef) -> String {
    format!(r"HKEY_CURRENT_USER\{}", def.subkey)
}

pub fn format_blueprint_previews(def: &BlueprintDef, previous: Option<u32>) -> (String, String) {
    let full = full_key_path(def);
    let apply_reg = format_reg_backup(
        &full,
        &[(
            def.value_name.to_string(),
            RegBackupValue::Dword(def.recommended_value),
        )],
    );
    let revert_reg = match previous {
        Some(prev) => format_reg_backup(
            &full,
            &[(def.value_name.to_string(), RegBackupValue::Dword(prev))],
        ),
        None => format!(
            "Windows Registry Editor Version 5.00\r\n\r\n[{full}]\r\n\"{}\"=-\r\n\r\n",
            def.value_name
        ),
    };
    (apply_reg, revert_reg)
}

fn backup_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("privacy-backups")
}

fn backup_state_path(data_dir: &Path, id: &str) -> PathBuf {
    backup_dir(data_dir).join(format!("{id}.json"))
}

fn find_blueprint(id: &str) -> Result<&'static BlueprintDef, String> {
    let norm = id.trim().to_ascii_lowercase();
    PRIVACY_BLUEPRINTS
        .iter()
        .find(|b| b.id == norm)
        .ok_or_else(|| format!("Unknown privacy blueprint '{id}'"))
}

fn verify_audit_writable(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Audit data directory unavailable (fail-closed): {e}"))?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("journal.jsonl"))
        .map_err(|e| format!("Audit journal is not writable (fail-closed): {e}"))?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RegReadState {
    Present(u32),
    Absent,
    Error(String),
}

#[cfg(target_os = "windows")]
fn read_hkcu_dword_state(subkey: &str, value_name: &str) -> RegReadState {
    use crate::platform::registry::{RegKey, HKEY_CURRENT_USER, KEY_READ};
    let key = match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(subkey, KEY_READ) {
        Ok(k) => k,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RegReadState::Absent,
        Err(e) => return RegReadState::Error(format!("Failed to open HKCU\\{subkey}: {e}")),
    };
    match key.get_value::<u32>(value_name) {
        Ok(v) => RegReadState::Present(v),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => RegReadState::Absent,
        Err(e) => RegReadState::Error(format!(
            "Failed to read HKCU\\{subkey}\\{value_name}: {e}"
        )),
    }
}

#[cfg(not(target_os = "windows"))]
fn read_hkcu_dword_state(_subkey: &str, _value_name: &str) -> RegReadState {
    RegReadState::Absent
}

#[cfg(target_os = "windows")]
fn write_hkcu_dword(subkey: &str, value_name: &str, value: u32) -> Result<(), String> {
    use crate::platform::registry::{
        RegKey, RegValue, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD,
    };
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey_with_flags(subkey, KEY_SET_VALUE)
        .map_err(|e| format!("Failed to open/create HKCU\\{subkey}: {e}"))?;
    key.set_raw_value(
        value_name,
        &RegValue {
            bytes: value.to_le_bytes().to_vec(),
            vtype: REG_DWORD,
        },
    )
    .map_err(|e| format!("Failed to set {value_name}={value}: {e}"))
}

#[cfg(target_os = "windows")]
fn delete_hkcu_value(subkey: &str, value_name: &str) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    };
    let sub_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let val_w: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            sub_w.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "Failed to open HKCU\\{subkey} for revert (error {rc})"
        ));
    }
    let del_rc = unsafe { RegDeleteValueW(hkey, val_w.as_ptr()) };
    unsafe { RegCloseKey(hkey) };
    if del_rc != ERROR_SUCCESS && del_rc != ERROR_FILE_NOT_FOUND {
        return Err(format!(
            "Failed to delete value '{value_name}' (error {del_rc})"
        ));
    }
    Ok(())
}

/// Lists all curated HKCU privacy blueprints with live state, previews, and backup info.
pub fn list_privacy_blueprints(data_dir: &Path) -> Vec<PrivacyBlueprintView> {
    PRIVACY_BLUEPRINTS
        .iter()
        .map(|def| {
            let (current, read_error) = match read_hkcu_dword_state(def.subkey, def.value_name) {
                RegReadState::Present(v) => (Some(v), None),
                RegReadState::Absent => (None, None),
                RegReadState::Error(e) => (None, Some(e)),
            };
            let state: Option<BlueprintBackupState> =
                safe_read_json(&backup_state_path(data_dir, def.id))
                    .and_then(|v| serde_json::from_value(v).ok());
            // When a backup exists, preserve its exact recorded previous_value (including None = absent).
            // Never fall back to `current` via `.or(current)`, which would mask an absent original value (A25).
            let prev_for_preview = match &state {
                Some(s) => s.previous_value,
                None => current,
            };
            let (code_preview, revert_preview) = format_blueprint_previews(def, prev_for_preview);
            let has_backup = state.is_some();
            PrivacyBlueprintView {
                id: def.id.to_string(),
                title: def.title.to_string(),
                category: def.category.to_string(),
                description: def.description.to_string(),
                risk: "safe".to_string(),
                requires_admin: false,
                reg_path: full_key_path(def),
                value_name: def.value_name.to_string(),
                current_value: current,
                recommended_value: def.recommended_value,
                is_applied: current == Some(def.recommended_value),
                has_backup,
                can_revert: has_backup,
                read_error,
                backup_path: state.map(|s| s.reg_backup_path),
                code_preview,
                revert_preview,
            }
        })
        .collect()
}

fn write_mandatory_reg_backup(
    data_dir: &Path,
    def: &BlueprintDef,
    previous: Option<u32>,
) -> Result<String, String> {
    let bdir = backup_dir(data_dir);
    fs::create_dir_all(&bdir).map_err(|e| format!("Failed to create privacy-backups dir: {e}"))?;
    let (_, revert_content) = format_blueprint_previews(def, previous);
    let path = bdir.join(format!("{}_{}.reg", def.id, new_session_id()));
    fs::write(&path, revert_content.as_bytes())
        .map_err(|e| format!("Failed to write mandatory .reg backup: {e}"))?;
    Ok(path.to_string_lossy().to_string())
}

/// Applies a curated HKCU privacy blueprint after mandatory `.reg` backup & journal check.
pub fn apply_privacy_blueprint(
    data_dir: &Path,
    id: &str,
    confirmed: bool,
) -> Result<PrivacyApplyOutcome, String> {
    if !confirmed {
        return Err(
            "Explicit confirmation (confirmed: true) required to apply privacy blueprint"
                .to_string(),
        );
    }
    let def = find_blueprint(id)?;
    verify_audit_writable(data_dir)?;

    #[cfg(not(target_os = "windows"))]
    {
        let _ = def;
        return Err("Privacy blueprints are only supported on Windows".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        // Fail closed on registry read errors instead of misidentifying them as absent (A25).
        let prev = match read_hkcu_dword_state(def.subkey, def.value_name) {
            RegReadState::Present(v) => Some(v),
            RegReadState::Absent => None,
            RegReadState::Error(e) => {
                return Err(format!(
                    "Cannot safely back up original registry state for '{}': {e}",
                    def.id
                ));
            }
        };
        let reg_backup_path = write_mandatory_reg_backup(data_dir, def, prev)?;
        let state = BlueprintBackupState {
            id: def.id.to_string(),
            full_key_path: full_key_path(def),
            value_name: def.value_name.to_string(),
            previous_value: prev,
            reg_backup_path: reg_backup_path.clone(),
            applied_at: now_rfc3339(),
        };
        let state_val =
            serde_json::to_value(&state).map_err(|e| format!("Serialize backup state: {e}"))?;
        atomic_write_json(&backup_state_path(data_dir, def.id), &state_val)
            .map_err(|e| format!("Write privacy backup state: {e}"))?;

        write_hkcu_dword(def.subkey, def.value_name, def.recommended_value)?;

        let session_id = new_session_id();
        let _ = append_record(
            data_dir,
            &JournalRecord {
                item_id: new_item_id(),
                session_id: session_id.clone(),
                timestamp: now_rfc3339(),
                action_kind: "privacy_blueprint_apply".to_string(),
                original_path: format!("{}\\{}", full_key_path(def), def.value_name),
                size: 0,
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: Some(reg_backup_path.clone()),
                restored_item_id: None,
            },
        );
        Ok(PrivacyApplyOutcome {
            ok: true,
            blueprint_id: def.id.to_string(),
            is_applied: true,
            backup_path: reg_backup_path,
            session_id,
        })
    }
}

/// Reverts a privacy blueprint back to its exact previously backed-up value (or deletes it if absent).
pub fn revert_privacy_blueprint(
    data_dir: &Path,
    id: &str,
    confirmed: bool,
) -> Result<PrivacyRevertOutcome, String> {
    if !confirmed {
        return Err(
            "Explicit confirmation (confirmed: true) required to revert privacy blueprint"
                .to_string(),
        );
    }
    let def = find_blueprint(id)?;
    verify_audit_writable(data_dir)?;

    let state: BlueprintBackupState = safe_read_json(&backup_state_path(data_dir, def.id))
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or_else(|| {
            format!(
                "No backup snapshot found for privacy blueprint '{}'",
                def.id
            )
        })?;

    #[cfg(not(target_os = "windows"))]
    {
        let _ = state;
        return Err("Privacy blueprints are only supported on Windows".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        match state.previous_value {
            Some(prev) => write_hkcu_dword(def.subkey, def.value_name, prev)?,
            None => delete_hkcu_value(def.subkey, def.value_name)?,
        }
        let session_id = new_session_id();
        let _ = append_record(
            data_dir,
            &JournalRecord {
                item_id: new_item_id(),
                session_id: session_id.clone(),
                timestamp: now_rfc3339(),
                action_kind: "privacy_blueprint_revert".to_string(),
                original_path: format!("{}\\{}", full_key_path(def), def.value_name),
                size: 0,
                mtime: None,
                plan_id: None,
                result: "ok".to_string(),
                error: None,
                restored_path: Some(state.reg_backup_path.clone()),
                restored_item_id: None,
            },
        );
        Ok(PrivacyRevertOutcome {
            ok: true,
            blueprint_id: def.id.to_string(),
            is_applied: state.previous_value == Some(def.recommended_value),
            restored_previous: true,
            session_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_blueprints_are_hkcu_safe_with_reg_and_revert_previews() {
        for def in PRIVACY_BLUEPRINTS {
            let (apply_reg, revert_reg) = format_blueprint_previews(def, None);
            assert!(apply_reg.contains("HKEY_CURRENT_USER\\"));
            assert!(apply_reg.contains(def.value_name));
            assert!(revert_reg.contains(&format!("\"{}\"=-", def.value_name)));
        }
        let def = find_blueprint("advertising_id").unwrap();
        let (_, revert_with_prev) = format_blueprint_previews(def, Some(1));
        assert!(revert_with_prev.contains("\"Enabled\"=dword:00000001"));
    }

    #[test]
    fn apply_and_revert_require_confirmation_and_backup_writes_reg() {
        let root = std::env::temp_dir().join(format!(
            "atlas_privacy_test_{}_{}",
            std::process::id(),
            new_session_id()
        ));
        assert!(apply_privacy_blueprint(&root, "advertising_id", false).is_err());
        assert!(revert_privacy_blueprint(&root, "advertising_id", false).is_err());
        assert!(find_blueprint("nonexistent").is_err());

        let def = find_blueprint("copilot_policy").unwrap();
        let path = write_mandatory_reg_backup(&root, def, None).unwrap();
        assert!(path.contains("privacy-backups"));
        assert!(fs::read_to_string(&path)
            .unwrap()
            .contains("\"TurnOffWindowsCopilot\"=-"));
        assert_eq!(
            list_privacy_blueprints(&root).len(),
            PRIVACY_BLUEPRINTS.len()
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn backup_with_absent_previous_value_preserves_delete_revert_preview() {
        let root = std::env::temp_dir().join(format!(
            "atlas_privacy_prev_none_{}_{}",
            std::process::id(),
            new_session_id()
        ));
        let def = find_blueprint("advertising_id").unwrap();
        fs::create_dir_all(backup_dir(&root)).unwrap();
        let state = BlueprintBackupState {
            id: def.id.to_string(),
            full_key_path: full_key_path(def),
            value_name: def.value_name.to_string(),
            previous_value: None,
            reg_backup_path: backup_dir(&root)
                .join("advertising_id.reg")
                .to_string_lossy()
                .to_string(),
            applied_at: now_rfc3339(),
        };
        atomic_write_json(
            &backup_state_path(&root, def.id),
            &serde_json::to_value(&state).unwrap(),
        )
        .unwrap();

        let views = list_privacy_blueprints(&root);
        let adv = views.iter().find(|v| v.id == "advertising_id").unwrap();
        assert!(adv.has_backup && adv.can_revert);
        assert!(
            adv.revert_preview.contains("\"Enabled\"=-"),
            "revert_preview must delete value when backed-up previous_value was None, got: {}",
            adv.revert_preview
        );

        let _ = fs::remove_dir_all(&root);
    }
}
