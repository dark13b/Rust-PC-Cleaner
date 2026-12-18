pub(crate) mod live_index;
mod middleware;
mod routes_actions;
mod routes_cleaners;
mod routes_data;
mod routes_search;
mod routes_system;
#[cfg(any(not(test), feature = "dashboard-tests"))]
mod spa;
mod telemetry;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_data;
mod volume_cache;

#[allow(unused_imports)]
pub(crate) use routes_data::load_dataset_cached;
pub use telemetry::{broadcast_folder_deltas, compute_disk_throughput_mb_s};

pub use live_index::spawn_usn_delta_producer;

use crate::action::PlanStore;
use crate::index::FolderSizeDelta;
use axum::extract::{DefaultBodyLimit, State};
use axum::middleware as axum_middleware;
use axum::routing::{get, post};
use axum::{Json, Router};
use dashmap::DashMap;
use middleware::{generate_session_token, security_middleware, MAX_REQUEST_BODY_BYTES};
use routes_actions::{
    api_danger_delete, api_duplicates_ignore, api_duplicates_unignore, api_get_settings,
    api_history, api_inspect_path, api_put_settings, api_recycle, api_recycle_plan, api_restore,
    api_section_prompt_execute, api_section_prompt_plan, api_snapshots_diff, api_verify_paths,
};
use routes_cleaners::{
    api_cleaners_compress_execute, api_cleaners_compress_preview, api_cleaners_compress_undo,
    api_cleaners_plan, api_cleaners_scan,
};
use routes_data::{
    api_bundle, api_data, api_index_children, api_overview, api_rescan_status, api_rescan_trigger,
};
use routes_system::{
    api_adb_clean, api_adb_devices, api_adb_scan, api_ai_analyze, api_ai_config_get,
    api_ai_config_put, api_ai_preview, api_apps_leftovers_plan, api_apps_leftovers_reg_export,
    api_apps_leftovers_reg_remove, api_apps_leftovers_scan, api_apps_uninstall, api_open_folder,
    api_platform_context_menu_get, api_platform_context_menu_set, api_platform_growth_check,
    api_platform_info, api_startup_list, api_startup_toggle, api_startup_undo,
};
use serde::Serialize;
use serde_json::{json, Value};
#[cfg(any(not(test), feature = "dashboard-tests"))]
use spa::serve_embedded_spa;

#[cfg(all(test, not(feature = "dashboard-tests")))]
async fn serve_embedded_spa() -> axum::http::StatusCode {
    axum::http::StatusCode::NOT_FOUND
}
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Networks, System};
use telemetry::{
    api_index_diagnostics, api_live_telemetry, api_storage_stream, sample_windows_disk_io_bytes,
    LiveTelemetryState,
};
use tokio::sync::broadcast;
pub const DATASETS: &[&str] = &[
    "summary",
    "system_inventory",
    "hardware_health",
    "performance",
    "storage",
    "duplicates",
    "forgotten_files",
    "projects",
    "unnecessary_files",
    "git_repos",
    "worktrees",
    "ai_workspaces",
    "dev_dependencies",
    "applications",
    "os_health",
    "security",
    "classification",
    "cleanup_plan",
    "tools_registry",
    "audit_history",
];

pub const SIMPLE_DATASETS: &[&str] = &[
    "summary",
    "storage",
    "duplicates",
    "cleanup_plan",
    "audit_history",
];

#[derive(Clone, Serialize, Default)]
pub struct ScanState {
    pub running: bool,
    pub category: Option<String>,
    pub started_at: Option<f64>,
    pub finished_at: Option<f64>,
    pub last_exit_code: Option<i32>,
    pub log_tail: Vec<String>,
}

pub struct AppState {
    ai_reviews: Mutex<std::collections::HashMap<String, crate::ai_advisor::PreviewConsent>>,
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub session_token: String,
    pub scan_state: Mutex<ScanState>,
    pub plans: Mutex<PlanStore>,
    pub storage_delta_tx: broadcast::Sender<FolderSizeDelta>,
    pub dataset_cache: DashMap<String, (SystemTime, u64, Arc<Value>)>,
    index_cache: Mutex<volume_cache::PersistedIndexCache>,
    search_state: Mutex<routes_search::SearchState>,
    pub(crate) volume_snapshots: live_index::VolumeSnapshots,
    telemetry: Mutex<LiveTelemetryState>,
}

impl AppState {
    pub fn new(host: String, port: u16, data_dir: PathBuf) -> Arc<Self> {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let networks = Networks::new_with_refreshed_list();
        let (storage_delta_tx, _) = broadcast::channel(256);
        Arc::new(Self {
            host,
            port,
            data_dir,
            session_token: generate_session_token(),
            ai_reviews: Mutex::default(),
            scan_state: Mutex::new(ScanState::default()),
            plans: Mutex::new(PlanStore::default()),
            storage_delta_tx,
            dataset_cache: DashMap::new(),
            index_cache: Mutex::default(),
            search_state: Mutex::default(),
            volume_snapshots: live_index::VolumeSnapshots::default(),
            telemetry: Mutex::new(LiveTelemetryState {
                sys,
                networks,
                last_disk_io: sample_windows_disk_io_bytes(),
                last_tick: Instant::now(),
            }),
        })
    }
    #[cfg(test)]
    pub(crate) fn new_for_test(host: String, port: u16, data_dir: PathBuf) -> Arc<Self> {
        let (storage_delta_tx, _) = broadcast::channel(256);
        Arc::new(Self {
            host,
            port,
            data_dir,
            session_token: generate_session_token(),
            ai_reviews: Mutex::default(),
            scan_state: Mutex::new(ScanState::default()),
            plans: Mutex::new(PlanStore::default()),
            storage_delta_tx,
            dataset_cache: DashMap::new(),
            index_cache: Mutex::default(),
            search_state: Mutex::default(),
            volume_snapshots: live_index::VolumeSnapshots::default(),
            telemetry: Mutex::new(LiveTelemetryState {
                sys: System::new(),
                networks: Networks::new(),
                last_disk_io: None,
                last_tick: Instant::now(),
            }),
        })
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/health", get(api_health))
        .route("/api/live-telemetry", get(api_live_telemetry))
        .route("/api/storage/stream", get(api_storage_stream))
        .route("/api/index/diagnostics", get(api_index_diagnostics))
        .route("/api/overview", get(api_overview))
        .route("/api/bundle", get(api_bundle))
        .route("/api/data/{name}", get(api_data))
        .route("/api/index/children", get(api_index_children))
        .route("/api/search", get(routes_search::api_search))
        .route("/api/rescan/status", get(api_rescan_status))
        .route("/api/rescan/{category}", post(api_rescan_trigger))
        .route("/api/inspect-path", post(api_inspect_path))
        .route("/api/verify-paths", post(api_verify_paths))
        .route("/api/recycle/plan", post(api_recycle_plan))
        .route("/api/recycle", post(api_recycle))
        .route("/api/danger/delete", post(api_danger_delete))
        .route("/api/section-prompt/plan", post(api_section_prompt_plan))
        .route(
            "/api/section-prompt/execute",
            post(api_section_prompt_execute),
        )
        .route("/api/cleaners/scan", get(api_cleaners_scan))
        .route("/api/cleaners/plan", post(api_cleaners_plan))
        .route(
            "/api/cleaners/compress/preview",
            post(api_cleaners_compress_preview),
        )
        .route(
            "/api/cleaners/compress/execute",
            post(api_cleaners_compress_execute),
        )
        .route(
            "/api/cleaners/compress/undo",
            post(api_cleaners_compress_undo),
        )
        .route("/api/history", get(api_history))
        .route("/api/restore", post(api_restore))
        .route("/api/snapshots/diff", get(api_snapshots_diff))
        .route("/api/open-folder", post(api_open_folder))
        .route("/api/settings", get(api_get_settings).put(api_put_settings))
        .route("/api/duplicates/ignore", post(api_duplicates_ignore))
        .route("/api/duplicates/unignore", post(api_duplicates_unignore))
        .route("/api/startup", get(api_startup_list))
        .route("/api/startup/toggle", post(api_startup_toggle))
        .route("/api/startup/undo", post(api_startup_undo))
        .route("/api/apps/uninstall", post(api_apps_uninstall))
        .route("/api/apps/leftovers/scan", post(api_apps_leftovers_scan))
        .route("/api/apps/leftovers/plan", post(api_apps_leftovers_plan))
        .route(
            "/api/apps/leftovers/reg-export",
            post(api_apps_leftovers_reg_export),
        )
        .route(
            "/api/apps/leftovers/reg-remove",
            post(api_apps_leftovers_reg_remove),
        )
        .route("/api/platform/info", get(api_platform_info))
        .route(
            "/api/platform/context-menu",
            get(api_platform_context_menu_get).post(api_platform_context_menu_set),
        )
        .route(
            "/api/platform/growth-check",
            post(api_platform_growth_check),
        )
        .route(
            "/api/ai/config",
            get(api_ai_config_get).put(api_ai_config_put),
        )
        .route("/api/ai/preview", post(api_ai_preview))
        .route("/api/ai/analyze", post(api_ai_analyze))
        .route("/api/adb/devices", get(api_adb_devices))
        .route("/api/adb/scan", post(api_adb_scan))
        .route("/api/adb/clean", post(api_adb_clean))
        .fallback(serve_embedded_spa)
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(axum_middleware::from_fn_with_state(
            Arc::clone(&state),
            security_middleware,
        ))
        .with_state(state)
}

pub(super) fn unix_now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub(super) fn round_dp(v: f64, dp: i32) -> f64 {
    let f = 10f64.powi(dp);
    (v * f).round() / f
}

async fn api_health(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "status": "ok",
        "host": state.host,
        "port": state.port,
    }))
}
