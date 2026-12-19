use super::models::UiPrefs;
use atlas_scanner::ai_advisor::{
    build_metadata_preview, save_ai_config, AiConfig, AiConfigUpdate, LlmProvider, MetadataPreview,
};
use atlas_scanner::paths::{atomic_write_json, safe_read_json};
use atlas_scanner::platform::context_menu::{
    context_menu_status, register_context_menu, unregister_context_menu, ContextMenuStatus,
};
use atlas_scanner::platform::tray::{evaluate_growth_alert, GrowthAlertReport};
use atlas_scanner::settings::{
    ignore_duplicate_group, load_settings, save_settings, unignore_duplicate_group, AtlasSettings,
};
use serde_json::{json, Value};
use std::path::Path;

const UI_PREFS_FILENAME: &str = "ui_prefs.json";
const SETTINGS_FILENAME: &str = "settings.json";

/// Reads `settings.json["language"]` without requiring a compile-time field on
/// `AtlasSettings` (keeps `desktop-gpui` decoupled across parallel branches).
/// Falls back to `ui_prefs.lang` when absent or empty.
pub fn load_persisted_lang_code(data_dir: &Path, ui_prefs: &UiPrefs) -> String {
    if let Some(code) = safe_read_json(&data_dir.join(SETTINGS_FILENAME))
        .and_then(|v| {
            v.get("language")
                .and_then(Value::as_str)
                .map(str::trim)
                .map(str::to_string)
        })
        .filter(|s| !s.is_empty())
    {
        return code;
    }
    ui_prefs.lang.clone()
}

/// Persists `"language"` into `<data_dir>/settings.json` while preserving all existing fields.
pub fn save_persisted_lang_code(data_dir: &Path, lang_code: &str) -> Result<(), String> {
    let settings_path = data_dir.join(SETTINGS_FILENAME);
    let mut doc = safe_read_json(&settings_path)
        .filter(Value::is_object)
        .or_else(|| serde_json::to_value(load_settings(data_dir)).ok())
        .unwrap_or_else(|| json!({}));
    if let Some(obj) = doc.as_object_mut() {
        obj.insert("language".to_string(), json!(lang_code));
        obj.entry("policy_version".to_string())
            .or_insert_with(|| json!(1));
    }
    atomic_write_json(&settings_path, &doc)
        .map_err(|e| format!("Failed to write settings.json language: {e}"))
}

pub fn persist_settings(data_dir: &Path, settings: AtlasSettings) -> Result<AtlasSettings, String> {
    // Preserve `language` written via JSON helper so saving unrelated settings never drops it.
    let existing_lang = safe_read_json(&data_dir.join(SETTINGS_FILENAME))
        .and_then(|v| {
            v.get("language")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .filter(|s| !s.trim().is_empty());
    let saved = save_settings(data_dir, &settings)?;
    if let Some(lang) = existing_lang {
        let _ = save_persisted_lang_code(data_dir, &lang);
    }
    Ok(saved)
}

pub fn ignore_dup_group(data_dir: &Path, hash: &str) -> Result<AtlasSettings, String> {
    ignore_duplicate_group(data_dir, hash)
}

pub fn unignore_dup_group(data_dir: &Path, hash: &str) -> Result<AtlasSettings, String> {
    unignore_duplicate_group(data_dir, hash)
}

pub fn load_ui_prefs(data_dir: &Path) -> UiPrefs {
    safe_read_json(&data_dir.join(UI_PREFS_FILENAME))
        .and_then(|v| serde_json::from_value::<UiPrefs>(v).ok())
        .unwrap_or_default()
}

pub fn save_ui_prefs(data_dir: &Path, prefs: &UiPrefs) -> Result<UiPrefs, String> {
    let mut clean = prefs.clone();
    clean.favorites.truncate(200);
    let val = serde_json::to_value(&clean)
        .map_err(|e| format!("Failed to serialize ui_prefs.json: {e}"))?;
    atomic_write_json(&data_dir.join(UI_PREFS_FILENAME), &val)
        .map_err(|e| format!("Failed to write ui_prefs.json: {e}"))?;
    Ok(clean)
}

pub fn get_context_menu_status() -> ContextMenuStatus {
    context_menu_status()
}

pub fn enable_explorer_context_menu() -> Result<ContextMenuStatus, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve current executable path: {e}"))?;
    register_context_menu(&exe)
}

pub fn disable_explorer_context_menu() -> Result<ContextMenuStatus, String> {
    unregister_context_menu()
}

pub fn run_growth_check_now(
    data_dir: &Path,
    threshold_gb: u32,
    server_url: Option<&str>,
) -> GrowthAlertReport {
    let base_url = server_url.unwrap_or("http://127.0.0.1:8742");
    evaluate_growth_alert(data_dir, threshold_gb as f64, base_url)
}

pub fn toggle_ai_advisor(
    data_dir: &Path,
    enabled: bool,
    provider: LlmProvider,
) -> Result<AiConfig, String> {
    let update = AiConfigUpdate {
        enabled,
        provider,
        endpoint: None,
        model: None,
        api_key: None,
    };
    save_ai_config(data_dir, &update)
}

pub fn generate_ai_metadata_preview(paths: &[String]) -> MetadataPreview {
    build_metadata_preview(
        paths,
        Some("Explain these largest folders and recommend safe dry-run cleanup steps."),
    )
}

/// Checks whether the current Windows process holds an elevated Administrator token.
#[cfg(target_os = "windows")]
pub fn is_process_elevated() -> bool {
    use std::ffi::c_void;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION_CLASS: u32 = 20;

    #[repr(C)]
    struct TokenElevation {
        token_is_elevated: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process_handle: *mut c_void,
            desired_access: u32,
            token_handle: *mut *mut c_void,
        ) -> i32;
        fn GetTokenInformation(
            token_handle: *mut c_void,
            token_information_class: u32,
            token_information: *mut c_void,
            token_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    unsafe {
        let mut token: *mut c_void = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 || token.is_null() {
            return false;
        }
        let mut elevation = TokenElevation {
            token_is_elevated: 0,
        };
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TOKEN_ELEVATION_CLASS,
            (&mut elevation as *mut TokenElevation).cast::<c_void>(),
            std::mem::size_of::<TokenElevation>() as u32,
            &mut ret_len,
        );
        let _ = CloseHandle(token);
        ok != 0 && elevation.token_is_elevated != 0
    }
}

#[cfg(not(target_os = "windows"))]
pub fn is_process_elevated() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("atlas_gpui_settings_{tag}_{nanos}"));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn language_sync_reads_and_preserves_settings_json_language() {
        let dir = unique_temp_dir("lang_sync");
        let prefs = UiPrefs {
            lang: "en".to_string(),
            ..UiPrefs::default()
        };
        assert_eq!(load_persisted_lang_code(&dir, &prefs), "en");

        // Write Arabic into settings.json; load_persisted_lang_code must prefer it over ui_prefs.
        save_persisted_lang_code(&dir, "ar").expect("save ar");
        assert_eq!(load_persisted_lang_code(&dir, &prefs), "ar");

        // Saving unrelated settings (exclusions) must preserve `"language"`.
        let mut settings = load_settings(&dir);
        settings.exclusions = vec![r"D:\Keep".to_string()];
        let saved = persist_settings(&dir, settings).expect("persist settings");
        assert_eq!(saved.exclusions, vec![r"D:\Keep".to_string()]);
        assert_eq!(load_persisted_lang_code(&dir, &prefs), "ar");

        // Switching to Japanese updates settings.json without losing exclusions.
        save_persisted_lang_code(&dir, "ja").expect("save ja");
        assert_eq!(load_persisted_lang_code(&dir, &prefs), "ja");
        let reloaded = load_settings(&dir);
        assert_eq!(reloaded.exclusions, vec![r"D:\Keep".to_string()]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
