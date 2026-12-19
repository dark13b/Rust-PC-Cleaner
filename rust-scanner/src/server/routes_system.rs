use super::AppState;
use crate::action::build_recycle_plan_for_paths_with_data_dir;
use crate::settings::load_settings;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
#[derive(Deserialize)]
pub(super) struct StartupToggleRequest {
    scope: String,
    name: String,
    enable: bool,
    confirmed: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct StartupUndoRequest {
    item_id: String,
    confirmed: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct UninstallLaunchRequest {
    hive: String,
    subkey: String,
    confirmed: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct LeftoverScanRequest {
    app_name: String,
    publisher: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct LeftoverPlanRequest {
    paths: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct RegExportRequest {
    hive: String,
    subkey: String,
}

#[derive(Deserialize)]
pub(super) struct RegRemoveRequest {
    hive: String,
    subkey: String,
    confirmed: Option<bool>,
}

pub(super) async fn api_startup_list() -> Json<Value> {
    let res = tokio::task::spawn_blocking(crate::startup::get_startup_overview).await;
    match res {
        Ok(overview) => Json(serde_json::to_value(overview).unwrap_or_else(|_| json!({}))),
        Err(_) => Json(json!({"error": "Failed to query startup entries"})),
    }
}

pub(super) async fn api_startup_toggle(
    State(state): State<Arc<AppState>>,
    Json(req): Json<StartupToggleRequest>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required to modify startup entries"})),
        );
    }
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::startup::toggle_startup_entry(&data_dir, &req.scope, &req.name, req.enable)
    })
    .await;
    match res {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({"ok": true}))),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Startup toggle task failed"})),
        ),
    }
}

pub(super) async fn api_startup_undo(
    State(state): State<Arc<AppState>>,
    Json(req): Json<StartupUndoRequest>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required to undo startup toggle"})),
        );
    }
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::startup::undo_startup_toggle(&data_dir, &req.item_id)
    })
    .await;
    match res {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({"ok": true}))),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Startup undo task failed"})),
        ),
    }
}

pub(super) async fn api_apps_uninstall(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UninstallLaunchRequest>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "Explicit user confirmation required to launch application uninstaller"}),
            ),
        );
    }
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::startup::launch_app_uninstall(&data_dir, &req.hive, &req.subkey)
    })
    .await;
    match res {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({"ok": true}))),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Uninstall launch task failed"})),
        ),
    }
}

pub(super) async fn api_apps_leftovers_scan(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LeftoverScanRequest>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::startup::scan_app_leftovers(&data_dir, &req.app_name, req.publisher.as_deref())
    })
    .await;
    match res {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({}))),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Leftover scan failed"})),
        ),
    }
}

pub(super) async fn api_apps_leftovers_plan(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LeftoverPlanRequest>,
) -> (StatusCode, Json<Value>) {
    if req.paths.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "No leftover paths provided"})),
        );
    }
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        build_recycle_plan_for_paths_with_data_dir(&req.paths, Some(&data_dir))
    })
    .await;
    match res {
        Ok((stored, body)) => {
            state
                .plans
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(stored);
            (StatusCode::OK, Json(body))
        }
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Leftover plan creation failed"})),
        ),
    }
}

pub(super) async fn api_apps_leftovers_reg_export(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RegExportRequest>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::startup::export_uninstall_key_reg_backup(&data_dir, &req.hive, &req.subkey)
    })
    .await;
    match res {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Registry backup export failed"})),
        ),
    }
}

pub(super) async fn api_apps_leftovers_reg_remove(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RegRemoveRequest>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required to remove registry key"})),
        );
    }
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::startup::remove_uninstall_key_with_backup(&data_dir, &req.hive, &req.subkey)
    })
    .await;
    match res {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({"ok": true}))),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Registry key removal failed"})),
        ),
    }
}

/// Normalizes a filesystem path for Windows Explorer / Shell APIs:
/// - converts `/` to `\`
/// - strips `\\?\UNC\` (to `\\`) and `\\?\` extended-length prefixes
/// - trims surrounding quotes/whitespace while preserving drive roots (`C:\`)
#[cfg(test)]
pub(crate) fn normalize_explorer_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').trim();
    let mut s = trimmed.replace('/', "\\");
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        s = format!(r"\\{}", rest);
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_string();
    }
    // Strip trailing backslashes except on drive roots like `C:\`
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

/// Builds the properly quoted raw argument string for `explorer.exe /select,"<path>"`.
/// Using `CommandExt::raw_arg` prevents Rust from quoting the entire `/select,...` token,
/// which causes Explorer to silently fall back to opening the Documents folder on paths with spaces.
#[cfg(test)]
pub(crate) fn build_explorer_select_raw_arg(normalized_path: &str) -> String {
    format!("/select,\"{}\"", normalized_path)
}

#[cfg(windows)]
fn open_in_windows_explorer(normalized: &str) -> Result<(), (StatusCode, String)> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    let p = Path::new(normalized);
    let meta = std::fs::symlink_metadata(p)
        .map_err(|_| (StatusCode::NOT_FOUND, "Path does not exist".to_string()))?;

    // Reject symlinks/NTFS junctions BEFORE checking is_dir/is_file to prevent
    // junction-to-UNC SMB redirection.
    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Refusing to open symlink or directory junction reparse point".to_string(),
        ));
    }

    // Canonicalize via Win32 GetFinalPathNameByHandleW and re-validate so intermediate
    // ancestor junctions pointing to UNC/device paths are also blocked.
    let canonical_buf = crate::safety::canonicalize_with_winapi(p)
        .map_err(|reason| (StatusCode::BAD_REQUEST, reason.message))?;
    let canonical_raw = canonical_buf.to_string_lossy().to_string();
    let canonical_local = super::validate_local_fs_path(&canonical_raw)
        .map_err(|msg| (StatusCode::BAD_REQUEST, msg))?;

    let wide: Vec<u16> = OsStr::new(&canonical_local)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    if meta.is_dir() {
        // Use native ShellExecuteW with explicit "explore" verb on a verified directory —
        // never builds an explorer.exe command line and never executes files.
        let verb: Vec<u16> = OsStr::new("explore")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let rc = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            )
        };
        if (rc as isize) > 32 {
            Ok(())
        } else {
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("ShellExecuteW explore failed (code {})", rc as isize),
            ))
        }
    } else if meta.is_file() {
        // Native Win32 Shell API `SHOpenFolderAndSelectItems` reveals the file in its parent
        // folder without ever spawning explorer.exe with raw command-line arguments.
        unsafe {
            let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let did_init = hr_init.is_ok();
            let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
            let res = if pidl.is_null() {
                Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "ILCreateFromPathW returned null".to_string(),
                ))
            } else {
                let hr = SHOpenFolderAndSelectItems(pidl, None, 0);
                ILFree(Some(pidl));
                hr.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
            };
            if did_init {
                CoUninitialize();
            }
            res
        }
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            "Refusing to open special or reparse filesystem entry".to_string(),
        ))
    }
}

#[cfg(not(windows))]
fn open_in_windows_explorer(normalized: &str) -> Result<(), (StatusCode, String)> {
    let p = Path::new(normalized);
    let meta = std::fs::symlink_metadata(p)
        .map_err(|_| (StatusCode::NOT_FOUND, "Path does not exist".to_string()))?;
    let target = if meta.is_file() {
        p.parent()
            .map(|parent| parent.to_string_lossy().to_string())
            .unwrap_or_else(|| normalized.to_string())
    } else if meta.is_dir() {
        normalized.to_string()
    } else {
        return Err((
            StatusCode::BAD_REQUEST,
            "Refusing to open special or symlink filesystem entry".to_string(),
        ));
    };
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(target_os = "macos"))]
    let cmd = "xdg-open";
    std::process::Command::new(cmd)
        .arg(&target)
        .spawn()
        .map(|_| ())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

pub(super) async fn api_open_folder(Json(payload): Json<Value>) -> (StatusCode, Json<Value>) {
    let raw = payload["path"].as_str().unwrap_or("");
    let target = match super::validate_local_fs_path(raw) {
        Ok(p) => p,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
        }
    };
    let open_target = target.clone();
    let res = tokio::task::spawn_blocking(move || open_in_windows_explorer(&open_target)).await;
    match res {
        Ok(Ok(())) => (
            StatusCode::OK,
            Json(json!({"opened": true, "path": target})),
        ),
        Ok(Err((code, e))) => (code, Json(json!({"error": e}))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

// ============================================================================
// Platform, Desktop Shell, BYO-LLM Advisor, and Android ADB Endpoints
// (#54, #56, #59, #61, #66, #67, #68)
// ============================================================================

pub(super) async fn api_platform_info() -> Json<Value> {
    let res = tokio::task::spawn_blocking(|| {
        let platform = crate::platform::current_platform();
        let desktop = crate::platform::desktop::detect_desktop_runtime();
        let context_menu = crate::platform::context_menu::context_menu_status();
        let native_cleaners = crate::platform::scan_current_platform_cleaners();
        json!({
            "platform": platform,
            "desktop_runtime": desktop,
            "context_menu": context_menu,
            "native_cleaners": native_cleaners,
        })
    })
    .await
    .unwrap_or_else(|_| json!({"error": "Failed to query platform info"}));
    Json(res)
}

pub(super) async fn api_platform_context_menu_get() -> Json<Value> {
    let res = tokio::task::spawn_blocking(|| {
        serde_json::to_value(crate::platform::context_menu::context_menu_status())
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    Json(res)
}

#[derive(Deserialize)]
pub(super) struct ContextMenuToggleReq {
    enabled: bool,
    confirmed: Option<bool>,
}

pub(super) async fn api_platform_context_menu_set(
    Json(req): Json<ContextMenuToggleReq>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "Explicit user confirmation required to modify Explorer context menu"}),
            ),
        );
    }
    let enabled = req.enabled;
    let res = tokio::task::spawn_blocking(move || {
        if enabled {
            match std::env::current_exe() {
                Ok(exe) => crate::platform::context_menu::register_context_menu(&exe),
                Err(e) => Err(format!("Failed to resolve executable path: {}", e)),
            }
        } else {
            crate::platform::context_menu::unregister_context_menu()
        }
    })
    .await;
    match res {
        Ok(Ok(status)) => (
            StatusCode::OK,
            Json(serde_json::to_value(status).unwrap_or_default()),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Context menu update task failed" })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct GrowthCheckReq {
    #[serde(default)]
    threshold_gb: Option<f64>,
    #[serde(default)]
    notify: bool,
}

pub(super) async fn api_platform_growth_check(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GrowthCheckReq>,
) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let base_url = format!("http://{}:{}", state.host, state.port);
    let state_for_nonce = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || {
        let settings = load_settings(&data_dir);
        let threshold = req
            .threshold_gb
            .unwrap_or(settings.tray_alert_threshold_gb as f64);
        let mut report =
            crate::platform::tray::evaluate_growth_alert(&data_dir, threshold, &base_url);
        let mut toast_error: Option<String> = None;
        if req.notify && report.triggered {
            let nonce = state_for_nonce.issue_notification_bootstrap_nonce();
            report.dashboard_url =
                crate::platform::tray::build_growth_dashboard_url(&base_url, Some(&nonce));
            if let Err(e) = crate::platform::tray::send_growth_toast(&report) {
                toast_error = Some(e);
            }
        }
        json!({
            "report": report,
            "toast_sent": req.notify && report.triggered && toast_error.is_none(),
            "toast_error": toast_error,
        })
    })
    .await
    .unwrap_or_else(|_| json!({"error": "Growth check task failed"}));
    Json(res)
}

pub(super) async fn api_ai_config_get(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let cfg = crate::ai_advisor::load_ai_config(&data_dir);
        serde_json::to_value(cfg).unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    Json(res)
}

pub(super) async fn api_ai_config_put(
    State(state): State<Arc<AppState>>,
    Json(update): Json<crate::ai_advisor::AiConfigUpdate>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || crate::ai_advisor::save_ai_config(&data_dir, &update))
        .await
    {
        Ok(Ok(cfg)) => (
            StatusCode::OK,
            Json(serde_json::to_value(cfg).unwrap_or_default()),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Failed to save AI config" })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct AiPreviewReq {
    paths: Vec<String>,
    #[serde(default)]
    question: Option<String>,
}

pub(super) async fn api_ai_preview(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AiPreviewReq>,
) -> (StatusCode, Json<Value>) {
    let dir = state.data_dir.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::ai_advisor::prepare_review(&dir, &req.paths, req.question.as_deref())
    })
    .await;
    let Ok(Ok((mut payload, consent))) = result else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Unable to prepare preview"})),
        );
    };
    let mut reviews = state.ai_reviews.lock().unwrap_or_else(|e| e.into_inner());
    reviews.retain(|_, c| !c.expired());
    if reviews.len() >= 64 {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error":"Too many pending previews"})),
        );
    }
    let id = super::generate_session_token();
    reviews.insert(id.clone(), consent);
    payload["preview_id"] = json!(id);
    payload["expires_in_secs"] = json!(900);
    (StatusCode::OK, Json(payload))
}

#[derive(Deserialize)]
pub(super) struct AiAnalyzeReq {
    paths: Vec<String>,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    confirmed_preview: bool,
    #[serde(default)]
    preview_id: String,
}

pub(super) async fn api_ai_analyze(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AiAnalyzeReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed_preview {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Confirm a fresh AI metadata preview"})),
        );
    }
    let data_dir = state.data_dir.clone();
    let review = state
        .ai_reviews
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&req.preview_id);
    if review.is_none() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Confirm a fresh AI metadata preview"})),
        );
    }
    let res = tokio::task::spawn_blocking(move || {
        crate::ai_advisor::analyze_with_llm(
            &data_dir,
            &req.paths,
            req.question.as_deref(),
            req.confirmed_preview,
            review,
        )
    })
    .await;

    match res {
        Ok(Ok(reply)) => (
            StatusCode::OK,
            Json(serde_json::to_value(reply).unwrap_or_default()),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("AI worker failed: {}", e) })),
        ),
    }
}

pub(super) async fn api_adb_devices() -> (StatusCode, Json<Value>) {
    match tokio::task::spawn_blocking(crate::adb::list_adb_devices).await {
        Ok(Ok(devices)) => (StatusCode::OK, Json(json!({ "devices": devices }))),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("ADB worker failed: {}", e) })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct AdbScanReq {
    serial: String,
}

pub(super) async fn api_adb_scan(Json(req): Json<AdbScanReq>) -> (StatusCode, Json<Value>) {
    match tokio::task::spawn_blocking(move || crate::adb::scan_android_storage(&req.serial)).await {
        Ok(Ok(report)) => (
            StatusCode::OK,
            Json(serde_json::to_value(report).unwrap_or_default()),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("ADB scan worker failed: {}", e) })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct AdbCleanReq {
    serial: String,
    paths: Vec<String>,
    #[serde(default, alias = "confirmed")]
    confirm: bool,
}

pub(super) async fn api_adb_clean(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AdbCleanReq>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        crate::adb::clean_android_paths_audited(&data_dir, &req.serial, &req.paths, req.confirm)
    })
    .await
    {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_default()),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("ADB clean worker failed: {}", e) })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct FileLocksRequest {
    path: String,
}

/// Read-only Windows Restart Manager file-lock query (`POST /api/system/file-locks`, #139).
pub(super) async fn api_system_file_locks(
    Json(req): Json<FileLocksRequest>,
) -> (StatusCode, Json<Value>) {
    let target = match super::validate_local_fs_path(&req.path) {
        Ok(p) => p,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg })));
        }
    };
    let path_for_task = target.clone();
    let locked_by = tokio::task::spawn_blocking(move || {
        crate::platform::file_locks::inspect_locking_processes(Path::new(&path_for_task))
    })
    .await
    .unwrap_or_default();
    (
        StatusCode::OK,
        Json(json!({ "path": target, "locked_by": locked_by })),
    )
}

/// Manual-only signed release update check (`POST /api/system/update-check`, #169).
pub(super) async fn api_system_update_check() -> (StatusCode, Json<Value>) {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let res = tokio::task::spawn_blocking(move || {
        crate::platform::update_checker::check_for_updates(&current)
    })
    .await;
    match res {
        Ok(Ok(info)) => (
            StatusCode::OK,
            Json(serde_json::to_value(info).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": msg }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Update check task failed: {e}") })),
        ),
    }
}
