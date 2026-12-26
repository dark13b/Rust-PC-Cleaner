pub mod ipc_pipe;
pub(crate) mod live_index;
mod middleware;
mod routes_actions;
mod routes_cleaners;
mod routes_data;
mod routes_phase3_actions;
mod routes_phase3_scan;
mod routes_phase4_dev;
mod routes_phase4_pro;
mod routes_phase5;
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

pub(crate) use middleware::select_index_meta_token;
#[allow(unused_imports)]
pub(crate) use routes_data::load_dataset_cached;
pub use telemetry::{broadcast_folder_deltas, compute_disk_throughput_mb_s};

pub use live_index::spawn_usn_delta_producer;

use crate::action::PlanStore;
use crate::index::FolderSizeDelta;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::middleware as axum_middleware;
use axum::routing::{get, post};
use axum::{Json, Router};
use dashmap::DashMap;
use middleware::{
    api_auth_bootstrap, api_auth_issue_bootstrap, api_auth_session, compute_instance_proof,
    generate_session_token, security_middleware, token_matches, MAX_REQUEST_BODY_BYTES,
};
use routes_actions::{
    api_danger_delete, api_danger_plan, api_duplicates_ignore, api_duplicates_unignore,
    api_get_settings, api_history, api_inspect_path, api_operation_status, api_put_settings,
    api_recycle, api_recycle_plan, api_restore, api_safety_explain, api_section_prompt_execute,
    api_section_prompt_plan, api_settings_policy_export, api_settings_policy_import,
    api_snapshots_diff, api_verify_paths,
};
use routes_cleaners::{
    api_cleaners_compress_execute, api_cleaners_compress_preview, api_cleaners_compress_undo,
    api_cleaners_plan, api_cleaners_rules_packs, api_cleaners_rules_trust, api_cleaners_scan,
};
use routes_data::{
    api_bundle, api_data, api_index_children, api_overview, api_rescan_status, api_rescan_trigger,
    api_scan_cancel,
};
use routes_system::{
    api_adb_clean, api_adb_devices, api_adb_scan, api_ai_analyze, api_ai_config_get,
    api_ai_config_put, api_ai_preview, api_apps_leftovers_plan, api_apps_leftovers_reg_export,
    api_apps_leftovers_reg_remove, api_apps_leftovers_scan, api_apps_uninstall, api_open_folder,
    api_platform_context_menu_get, api_platform_context_menu_set, api_platform_growth_check,
    api_platform_info, api_startup_list, api_startup_toggle, api_startup_undo,
    api_system_file_locks, api_system_update_check,
};
use serde::Serialize;
use serde_json::{json, Value};
#[cfg(any(not(test), feature = "dashboard-tests"))]
use spa::serve_embedded_spa;

#[cfg(all(test, not(feature = "dashboard-tests")))]
async fn serve_embedded_spa() -> axum::http::StatusCode {
    axum::http::StatusCode::NOT_FOUND
}
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Networks, System};
use telemetry::{
    api_index_diagnostics, api_live_telemetry, api_storage_stream, sample_windows_disk_io_bytes,
    LiveTelemetryState,
};
use tokio::sync::{broadcast, Semaphore};

const BOOTSTRAP_NONCE_TTL: Duration = Duration::from_secs(120);
const NOTIFICATION_BOOTSTRAP_NONCE_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_BOOTSTRAP_NONCES: usize = 32;
pub(super) const MAX_SSE_CONNECTIONS: usize = 16;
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
    pub last_error: Option<String>,
    pub cancelled: bool,
    pub log_tail: Vec<String>,
}

pub struct AppState {
    ai_reviews: Mutex<std::collections::HashMap<String, crate::ai_advisor::PreviewConsent>>,
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub session_token: String,
    pub(crate) session_cookie: String,
    pub(crate) instance_secret: String,
    pub(crate) elevated_auth_lockdown: AtomicBool,
    bootstrap_nonces: Mutex<HashMap<String, (Instant, Instant)>>,
    pub(super) sse_permits: Arc<Semaphore>,
    pub(super) telemetry_cache: Mutex<Option<(Instant, Value)>>,
    pub scan_state: Mutex<ScanState>,
    pub scan_cancel: Arc<AtomicBool>,
    pub plans: Mutex<PlanStore>,
    recycle_progress: DashMap<String, crate::action::CleanupProgress>,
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
            session_cookie: generate_session_token(),
            instance_secret: generate_session_token(),
            elevated_auth_lockdown: AtomicBool::new(crate::mft::is_elevated()),
            bootstrap_nonces: Mutex::default(),
            sse_permits: Arc::new(Semaphore::new(MAX_SSE_CONNECTIONS)),
            telemetry_cache: Mutex::default(),
            ai_reviews: Mutex::default(),
            scan_state: Mutex::new(ScanState::default()),
            scan_cancel: Arc::new(AtomicBool::new(false)),
            plans: Mutex::new(PlanStore::default()),
            recycle_progress: DashMap::new(),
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
            session_cookie: generate_session_token(),
            instance_secret: generate_session_token(),
            elevated_auth_lockdown: AtomicBool::new(false),
            bootstrap_nonces: Mutex::default(),
            sse_permits: Arc::new(Semaphore::new(MAX_SSE_CONNECTIONS)),
            telemetry_cache: Mutex::default(),
            ai_reviews: Mutex::default(),
            scan_state: Mutex::new(ScanState::default()),
            scan_cancel: Arc::new(AtomicBool::new(false)),
            plans: Mutex::new(PlanStore::default()),
            recycle_progress: DashMap::new(),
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

    pub fn instance_secret(&self) -> &str {
        &self.instance_secret
    }

    pub(crate) fn is_elevated_auth_lockdown(&self) -> bool {
        self.elevated_auth_lockdown.load(Ordering::Acquire)
    }

    fn issue_bootstrap_nonce_with_ttl(&self, ttl: Duration) -> String {
        let mut nonces = self
            .bootstrap_nonces
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        nonces.retain(|_, (_, expires_at)| *expires_at > now);
        while nonces.len() >= MAX_BOOTSTRAP_NONCES {
            if let Some(oldest_key) = nonces
                .iter()
                .min_by_key(|(_, (issued, _))| *issued)
                .map(|(k, _)| k.clone())
            {
                nonces.remove(&oldest_key);
            } else {
                break;
            }
        }
        let nonce = generate_session_token();
        nonces.insert(nonce.clone(), (now, now + ttl));
        nonce
    }

    pub fn issue_bootstrap_nonce(&self) -> String {
        self.issue_bootstrap_nonce_with_ttl(BOOTSTRAP_NONCE_TTL)
    }

    /// Issues a single-use bootstrap nonce with an extended 15-minute TTL for asynchronous
    /// Windows Action Center Toast notifications so users clicking a Toast >2 minutes after it
    /// fired still authenticate cleanly instead of hitting HTTP 401.
    pub fn issue_notification_bootstrap_nonce(&self) -> String {
        self.issue_bootstrap_nonce_with_ttl(NOTIFICATION_BOOTSTRAP_NONCE_TTL)
    }

    /// Returns true if `nonce` is still pending (issued, not yet expired, and not yet consumed).
    pub fn is_bootstrap_nonce_pending(&self, nonce: &str) -> bool {
        let nonces = self
            .bootstrap_nonces
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        nonces
            .iter()
            .any(|(k, (_, expires_at))| *expires_at > now && token_matches(nonce, k))
    }

    pub(crate) fn consume_bootstrap_nonce(&self, provided: &str) -> bool {
        if provided.len() != 64 || !provided.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let mut nonces = self
            .bootstrap_nonces
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        nonces.retain(|_, (_, expires_at)| *expires_at > now);
        let matched = nonces.keys().find(|k| token_matches(provided, k)).cloned();
        if let Some(key) = matched {
            nonces.remove(&key);
            true
        } else {
            false
        }
    }
}

pub fn compute_health_proof(instance_secret: &str, challenge: &str) -> String {
    compute_instance_proof(instance_secret, &format!("health:{challenge}"))
}

pub fn compute_issue_bootstrap_proof(instance_secret: &str, ts: u64) -> String {
    compute_instance_proof(instance_secret, &format!("issue-bootstrap:{ts}"))
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/health", get(api_health))
        .route("/api/auth/bootstrap", post(api_auth_bootstrap))
        .route("/api/auth/session", post(api_auth_session))
        .route("/api/auth/issue-bootstrap", post(api_auth_issue_bootstrap))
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
        .route("/api/scan/cancel", post(api_scan_cancel))
        .route("/api/rescan/cancel", post(api_scan_cancel))
        .route("/api/inspect-path", post(api_inspect_path))
        .route("/api/safety/explain", post(api_safety_explain))
        .route("/api/verify-paths", post(api_verify_paths))
        .route("/api/recycle/plan", post(api_recycle_plan))
        .route("/api/recycle", post(api_recycle))
        .route("/api/operations/{id}", get(api_operation_status))
        .route(
            "/api/operations/{id}/progress",
            get(routes_actions::api_recycle_progress),
        )
        .route("/api/danger/plan", post(api_danger_plan))
        .route("/api/danger/delete", post(api_danger_delete))
        .route("/api/section-prompt/plan", post(api_section_prompt_plan))
        .route(
            "/api/section-prompt/execute",
            post(api_section_prompt_execute),
        )
        .route("/api/cleaners/scan", get(api_cleaners_scan))
        .route("/api/cleaners/plan", post(api_cleaners_plan))
        .route("/api/cleaners/rules-packs", get(api_cleaners_rules_packs))
        .route("/api/cleaners/rules-trust", post(api_cleaners_rules_trust))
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
        .route(
            "/api/settings/policy-export",
            get(api_settings_policy_export),
        )
        .route(
            "/api/settings/policy-import",
            post(api_settings_policy_import),
        )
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
        .route("/api/system/file-locks", post(api_system_file_locks))
        .route("/api/system/update-check", post(api_system_update_check))
        .route(
            "/api/ai/config",
            get(api_ai_config_get).put(api_ai_config_put),
        )
        .route("/api/ai/preview", post(api_ai_preview))
        .route("/api/ai/analyze", post(api_ai_analyze))
        .route("/api/adb/devices", get(api_adb_devices))
        .route("/api/adb/scan", post(api_adb_scan))
        .route("/api/adb/clean", post(api_adb_clean))
        .merge(routes_phase3_scan::router())
        .merge(routes_phase3_actions::router())
        .merge(routes_phase4_dev::router())
        .merge(routes_phase4_pro::router())
        .merge(routes_phase5::router())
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

/// Validates that a client-supplied filesystem path is strictly a local absolute path,
/// rejecting UNC network shares (`\\server\share`, `\\?\UNC\...`), Win32 device paths
/// (`\\.\...`, `\\?\Volume...`, `\\?\GLOBALROOT...`), control characters, and embedded quotes.
pub(crate) fn validate_local_fs_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Missing path".to_string());
    }
    if trimmed.chars().any(|c| c.is_ascii_control() || c == '"') {
        return Err("Path contains invalid control or quote characters".to_string());
    }

    #[cfg(windows)]
    {
        let mut s = trimmed.replace('/', "\\");
        let upper = s.to_ascii_uppercase();
        if upper.starts_with(r"\\?\UNC\") {
            return Err("UNC and network paths are not permitted".to_string());
        }
        if s.starts_with(r"\\.\") {
            return Err("Device paths are not permitted".to_string());
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            let b = rest.as_bytes();
            if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
                s = rest.to_string();
            } else {
                return Err("Device and non-drive verbatim paths are not permitted".to_string());
            }
        } else if s.starts_with(r"\\") {
            return Err("UNC and network paths are not permitted".to_string());
        }

        let b = s.as_bytes();
        if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            s.push('\\');
        } else if !(b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\') {
            return Err("Path must be an absolute local drive path (e.g. C:\\...)".to_string());
        }

        if s.contains('?') {
            return Err("Path contains invalid wildcard characters".to_string());
        }

        while s.len() > 3 && s.ends_with('\\') {
            s.pop();
        }
        Ok(s)
    }

    #[cfg(not(windows))]
    {
        if !trimmed.starts_with('/') || trimmed.starts_with("//") {
            return Err("Path must be an absolute local path".to_string());
        }
        Ok(trimmed.to_string())
    }
}

#[derive(serde::Deserialize, Default)]
struct HealthQuery {
    challenge: Option<String>,
}

async fn api_health(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HealthQuery>,
) -> Json<Value> {
    let mut body = json!({
        "status": "ok",
        "host": state.host,
        "port": state.port,
    });
    if let Some(challenge) = query.challenge.as_deref().map(str::trim) {
        if !challenge.is_empty()
            && challenge.len() <= 128
            && challenge
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            body["proof"] = json!(compute_health_proof(&state.instance_secret, challenge));
        }
    }
    Json(body)
}
