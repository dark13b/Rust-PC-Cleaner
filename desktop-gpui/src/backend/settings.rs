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
    ignore_duplicate_group, save_settings, unignore_duplicate_group, AtlasSettings,
};
use std::path::Path;

const UI_PREFS_FILENAME: &str = "ui_prefs.json";

pub fn persist_settings(data_dir: &Path, settings: AtlasSettings) -> Result<AtlasSettings, String> {
    save_settings(data_dir, &settings)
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
