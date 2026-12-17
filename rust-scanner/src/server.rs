use crate::action::{
    build_recycle_plan_for_paths_with_data_dir, build_section_plan_with_store,
    execute_plan_items_with_journal, expected_danger_confirmation_phrase,
    permanent_delete_paths_with_journal, recycle_paths_with_journal,
    validate_duplicate_group_recycle, verify_danger_confirmation_phrase, PlanStore,
};
use crate::collectors::{
    collect_classify_and_plan, collect_git_and_dev, collect_software_and_security,
    collect_system_full, collect_tools_registry, query_nvidia_smi_live,
};
use crate::index::{FolderSizeDelta, VolumeIndex};
use crate::mft;
use crate::paths::safe_read_json;
use crate::scanner::run_storage_scan;
use crate::settings::{
    ignore_duplicate_group, load_settings, save_settings, unignore_duplicate_group, AtlasSettings,
};
use crate::sync::sync_after_recycle;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderName, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use futures_core::Stream;
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use sysinfo::{Networks, System};
use tokio::sync::{broadcast, mpsc};

const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024; // 1 MiB
const ATLAS_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-atlas-token");
const SEC_FETCH_SITE_HEADER: HeaderName = HeaderName::from_static("sec-fetch-site");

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

#[derive(RustEmbed)]
#[folder = "../dashboard/dist"]
struct DashboardAssets;

#[derive(Clone, Serialize, Default)]
pub struct ScanState {
    pub running: bool,
    pub category: Option<String>,
    pub started_at: Option<f64>,
    pub finished_at: Option<f64>,
    pub last_exit_code: Option<i32>,
    pub log_tail: Vec<String>,
}

struct LiveTelemetryState {
    sys: System,
    networks: Networks,
    last_disk_io: Option<(u64, u64)>,
    last_tick: Instant,
}

/// Samples cumulative Windows physical-disk `(bytes_read, bytes_written)` via
/// `IOCTL_DISK_PERFORMANCE` across `\\.\PhysicalDrive0..15` (unprivileged, WMI-free).
#[cfg(windows)]
fn sample_windows_disk_io_bytes() -> Option<(u64, u64)> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Ioctl::{DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE};
    use windows_sys::Win32::System::IO::DeviceIoControl;

    let mut total_read: u64 = 0;
    let mut total_written: u64 = 0;
    let mut any_ok = false;
    let mut consecutive_misses = 0u8;

    for idx in 0..16u32 {
        let dev = format!(r"\\.\PhysicalDrive{}", idx);
        let wide: Vec<u16> = OsStr::new(&dev)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0, // metadata/IOCTL query without requiring admin write access
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            consecutive_misses += 1;
            if consecutive_misses >= 4 {
                break;
            }
            continue;
        }
        consecutive_misses = 0;

        let mut perf: DISK_PERFORMANCE = unsafe { std::mem::zeroed() };
        let mut bytes_returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_DISK_PERFORMANCE,
                std::ptr::null(),
                0,
                (&mut perf as *mut DISK_PERFORMANCE).cast(),
                std::mem::size_of::<DISK_PERFORMANCE>() as u32,
                &mut bytes_returned,
                std::ptr::null_mut(),
            )
        };
        unsafe { CloseHandle(handle) };

        if ok != 0 {
            any_ok = true;
            if perf.BytesRead > 0 {
                total_read = total_read.saturating_add(perf.BytesRead as u64);
            }
            if perf.BytesWritten > 0 {
                total_written = total_written.saturating_add(perf.BytesWritten as u64);
            }
        }
    }

    if any_ok {
        Some((total_read, total_written))
    } else {
        None
    }
}

#[cfg(not(windows))]
fn sample_windows_disk_io_bytes() -> Option<(u64, u64)> {
    None
}

/// Computes `(disk_read_mb_s, disk_write_mb_s)` from consecutive cumulative byte counters.
/// Safely returns `(0.0, 0.0)` on initial sample, missing counters, non-positive interval,
/// or counter wraparound/reset (`curr < prev`).
pub fn compute_disk_throughput_mb_s(
    prev: Option<(u64, u64)>,
    curr: Option<(u64, u64)>,
    dt_secs: f64,
) -> (f64, f64) {
    if !dt_secs.is_finite() || dt_secs <= 0.0 {
        return (0.0, 0.0);
    }
    let (Some((pr, pw)), Some((cr, cw))) = (prev, curr) else {
        return (0.0, 0.0);
    };
    let dr = cr.saturating_sub(pr);
    let dw = cw.saturating_sub(pw);
    let read_mb_s = round_dp((dr as f64) / 1_048_576.0 / dt_secs, 3).max(0.0);
    let write_mb_s = round_dp((dw as f64) / 1_048_576.0 / dt_secs, 3).max(0.0);
    (read_mb_s, write_mb_s)
}

pub struct AppState {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub session_token: String,
    pub scan_state: Mutex<ScanState>,
    pub plans: Mutex<PlanStore>,
    pub storage_delta_tx: broadcast::Sender<FolderSizeDelta>,
    pub dataset_cache: DashMap<String, (SystemTime, u64, Arc<Value>)>,
    index_cache: DashMap<PathBuf, (SystemTime, u64, Arc<VolumeIndex>)>,
    telemetry: Mutex<LiveTelemetryState>,
}

fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("OS CSPRNG unavailable for session token generation");
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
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
            scan_state: Mutex::new(ScanState::default()),
            plans: Mutex::new(PlanStore::default()),
            storage_delta_tx,
            dataset_cache: DashMap::new(),
            index_cache: DashMap::new(),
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
            scan_state: Mutex::new(ScanState::default()),
            plans: Mutex::new(PlanStore::default()),
            storage_delta_tx,
            dataset_cache: DashMap::new(),
            index_cache: DashMap::new(),
            telemetry: Mutex::new(LiveTelemetryState {
                sys: System::new(),
                networks: Networks::new(),
                last_disk_io: None,
                last_tick: Instant::now(),
            }),
        })
    }
}

fn is_allowed_host(host: &str, port: u16) -> bool {
    let ip_host = format!("127.0.0.1:{}", port);
    let local_host = format!("localhost:{}", port);
    host == ip_host || host.eq_ignore_ascii_case(&local_host)
}

fn is_allowed_origin(origin: &str, port: u16) -> bool {
    let ip_origin = format!("http://127.0.0.1:{}", port);
    let local_origin = format!("http://localhost:{}", port);
    origin == ip_origin || origin.eq_ignore_ascii_case(&local_origin)
}

fn token_matches(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

async fn security_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();

    // 1. Strict Host header check (prevents DNS rebinding)
    let host_ok = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| is_allowed_host(h, state.port))
        .unwrap_or(false);
    if !host_ok {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Forbidden Host header"})),
        )
            .into_response();
    }

    // 2. Reject cross-site Sec-Fetch-Site requests
    if let Some(sfs) = headers.get(&SEC_FETCH_SITE_HEADER) {
        let is_cross_site = sfs
            .to_str()
            .map(|v| v.trim().eq_ignore_ascii_case("cross-site"))
            .unwrap_or(true);
        if is_cross_site {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({"error": "Cross-site requests are forbidden"})),
            )
                .into_response();
        }
    }

    // 3. Reject non-GET requests with a foreign Origin header
    if req.method() != Method::GET {
        if let Some(origin_val) = headers.get(header::ORIGIN) {
            let origin_ok = origin_val
                .to_str()
                .ok()
                .map(|o| is_allowed_origin(o, state.port))
                .unwrap_or(false);
            if !origin_ok {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error": "Forbidden Origin header"})),
                )
                    .into_response();
            }
        }
    }

    // 4. Require per-launch session token on all /api/* routes except /api/health
    let path = req.uri().path();
    if path.starts_with("/api/") && path != "/api/health" {
        let token_ok = headers
            .get(&ATLAS_TOKEN_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(|t| token_matches(t, &state.session_token))
            .unwrap_or(false);
        if !token_ok {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "Missing or invalid session token"})),
            )
                .into_response();
        }
    }

    next.run(req).await
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/health", get(api_health))
        .route("/api/live-telemetry", get(api_live_telemetry))
        .route("/api/storage/stream", get(api_storage_stream))
        .route("/api/overview", get(api_overview))
        .route("/api/bundle", get(api_bundle))
        .route("/api/data/{name}", get(api_data))
        .route("/api/index/children", get(api_index_children))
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
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            security_middleware,
        ))
        .with_state(state)
}

fn unix_now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn round_dp(v: f64, dp: i32) -> f64 {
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

struct MpscSseStream(mpsc::Receiver<Result<Event, Infallible>>);

impl Stream for MpscSseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

/// Broadcasts incremental folder deltas to all subscribed `/api/storage/stream` SSE clients.
pub fn broadcast_folder_deltas(
    tx: &broadcast::Sender<FolderSizeDelta>,
    deltas: Vec<FolderSizeDelta>,
) -> usize {
    let mut sent = 0usize;
    for delta in deltas {
        if tx.send(delta).is_ok() {
            sent += 1;
        }
    }
    sent
}

/// Spawns a background NTFS USN Journal delta producer that polls fixed NTFS volumes
/// and broadcasts live `FolderSizeDelta` updates to `/api/storage/stream`.
/// Returns `None` (graceful degradation) when not running elevated.
pub fn spawn_usn_delta_producer(state: Arc<AppState>) -> Option<tokio::task::JoinHandle<()>> {
    if !mft::is_elevated() {
        return None;
    }

    Some(tokio::spawn(async move {
        struct WatchedVolume {
            drive: String,
            index: VolumeIndex,
        }

        let data_dir = state.data_dir.clone();
        let mut watched: Vec<WatchedVolume> = tokio::task::spawn_blocking(move || {
            let mut vols = Vec::new();
            for letter in b'C'..=b'Z' {
                let drive = format!("{}:\\", letter as char);
                let Ok(vol) = mft::query_volume_info(&drive) else {
                    continue;
                };
                if !vol.is_ntfs {
                    continue;
                }
                let Ok(journal) = mft::query_usn_journal(&drive) else {
                    continue;
                };
                let index = VolumeIndex::load(&data_dir, vol.volume_serial, journal.journal_id)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| VolumeIndex {
                        version: 1,
                        volume_serial: vol.volume_serial,
                        journal_id: journal.journal_id,
                        last_usn: journal.next_usn,
                        drive_root: vol.root_path.clone(),
                        updated_at_unix: mft::unix_now_secs(),
                        entries: std::collections::HashMap::new(),
                    });
                vols.push(WatchedVolume { drive, index });
            }
            vols
        })
        .await
        .unwrap_or_default();

        if watched.is_empty() {
            return;
        }

        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(2));
        loop {
            ticker.tick().await;
            if state.storage_delta_tx.receiver_count() == 0 {
                continue;
            }

            let polled = tokio::task::spawn_blocking(move || {
                let mut out_deltas: Vec<FolderSizeDelta> = Vec::new();
                let mut surviving = Vec::with_capacity(watched.len());
                for mut w in watched {
                    match mft::read_usn_deltas(
                        &w.drive,
                        w.index.journal_id,
                        w.index.last_usn,
                        mft::DEFAULT_MAX_USN_DELTAS,
                    ) {
                        Ok((deltas, new_usn)) => {
                            if !deltas.is_empty() {
                                let summary = w.index.apply_deltas(
                                    &deltas,
                                    new_usn,
                                    mft::resolve_file_metadata,
                                );
                                out_deltas.extend(summary.folder_deltas);
                            } else if new_usn > w.index.last_usn {
                                w.index.last_usn = new_usn;
                            }
                            surviving.push(w);
                        }
                        Err(mft::MftError::JournalChanged | mft::MftError::DeltasTooLarge(_)) => {
                            if let Ok(j) = mft::query_usn_journal(&w.drive) {
                                w.index.journal_id = j.journal_id;
                                w.index.last_usn = j.next_usn;
                                surviving.push(w);
                            }
                        }
                        Err(
                            mft::MftError::NotElevated
                            | mft::MftError::NotNtfs(_)
                            | mft::MftError::JournalNotActive,
                        ) => {
                            // Gracefully drop volume if USN is unavailable
                        }
                        Err(_) => {
                            surviving.push(w);
                        }
                    }
                }
                (surviving, out_deltas)
            })
            .await;

            match polled {
                Ok((surviving, deltas)) => {
                    watched = surviving;
                    if !deltas.is_empty() {
                        broadcast_folder_deltas(&state.storage_delta_tx, deltas);
                    }
                    if watched.is_empty() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }))
}

/// WS12 #9: Live treemap SSE stream (`/api/storage/stream`), protected by WS1
/// token, Host, and Origin/Sec-Fetch-Site middleware.
async fn api_storage_stream(
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    let mut delta_rx = state.storage_delta_tx.subscribe();
    let usn_active = mft::is_elevated();

    let init_payload = json!({
        "usn_active": usn_active,
        "stream": "storage_deltas",
        "timestamp": Utc::now().to_rfc3339(),
    });
    let _ = tx.try_send(Ok(Event::default()
        .event("status")
        .data(init_payload.to_string())));

    tokio::spawn(async move {
        loop {
            match delta_rx.recv().await {
                Ok(delta) => {
                    if let Ok(payload) = serde_json::to_string(&delta) {
                        if tx
                            .send(Ok(Event::default().event("delta").data(payload)))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    Sse::new(MpscSseStream(rx)).keep_alive(KeepAlive::default())
}

async fn api_live_telemetry(State(state): State<Arc<AppState>>) -> Json<Value> {
    let res = tokio::task::spawn_blocking(move || {
        let mut tel = state.telemetry.lock().unwrap_or_else(|e| e.into_inner());
        let dt = tel.last_tick.elapsed().as_secs_f64().max(0.2);
        tel.sys.refresh_cpu_usage();
        tel.sys.refresh_memory();
        tel.networks.refresh(true);
        tel.last_tick = Instant::now();

        let cpu_pct = round_dp(tel.sys.global_cpu_usage() as f64, 1);
        let ram_used = tel.sys.used_memory();
        let ram_total = tel.sys.total_memory().max(1);
        let ram_pct = round_dp((ram_used as f64) / (ram_total as f64) * 100.0, 1);
        let swap_used = tel.sys.used_swap();
        let swap_total = tel.sys.total_swap();
        let swap_pct = if swap_total > 0 {
            round_dp((swap_used as f64) / (swap_total as f64) * 100.0, 1)
        } else {
            0.0
        };

        let curr_disk_io = sample_windows_disk_io_bytes();
        let (disk_read_mb_s, disk_write_mb_s) =
            compute_disk_throughput_mb_s(tel.last_disk_io, curr_disk_io, dt);
        tel.last_disk_io = curr_disk_io;

        let (net_rx, net_tx): (u64, u64) =
            tel.networks.iter().fold((0u64, 0u64), |(rx, tx), (_, d)| {
                (rx + d.received(), tx + d.transmitted())
            });

        let recv_mb_s = round_dp((net_rx as f64) / 1_048_576.0 / dt, 3).max(0.0);
        let sent_mb_s = round_dp((net_tx as f64) / 1_048_576.0 / dt, 3).max(0.0);

        drop(tel);
        let gpu = query_nvidia_smi_live();

        json!({
            "timestamp": Utc::now().to_rfc3339(),
            "cpu_percent": cpu_pct,
            "ram_percent": ram_pct,
            "ram_used_gb": round_dp((ram_used as f64) / 1_073_741_824.0, 2),
            "ram_total_gb": round_dp((ram_total as f64) / 1_073_741_824.0, 2),
            "swap_percent": swap_pct,
            "disk_read_mb_s": disk_read_mb_s,
            "disk_write_mb_s": disk_write_mb_s,
            "net_recv_mb_s": recv_mb_s,
            "net_sent_mb_s": sent_mb_s,
            "gpu": gpu,
        })
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(res)
}

/// Loads `<data_dir>/<name>.json` through `AppState::dataset_cache`, automatically
/// invalidating and re-parsing whenever the file's `(mtime, size)` changes on disk.
pub(crate) fn load_dataset_cached(state: &AppState, name: &str) -> Option<Arc<Value>> {
    let fp = state.data_dir.join(format!("{}.json", name));
    let Ok(meta) = fs::metadata(&fp) else {
        state.dataset_cache.remove(name);
        return None;
    };
    let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
    let size = meta.len();

    if let Some(entry) = state.dataset_cache.get(name) {
        if entry.0 == mtime && entry.1 == size {
            return Some(Arc::clone(&entry.2));
        }
    }

    match safe_read_json(&fp) {
        Some(val) => {
            let arc = Arc::new(val);
            state
                .dataset_cache
                .insert(name.to_string(), (mtime, size, Arc::clone(&arc)));
            Some(arc)
        }
        None => {
            state.dataset_cache.remove(name);
            None
        }
    }
}

fn load_volume_index_for_path_cached(state: &AppState, target_path: &str) -> Option<Arc<VolumeIndex>> {
    let files = VolumeIndex::list_index_files(&state.data_dir);
    for fp in files {
        let Ok(meta) = fs::metadata(&fp) else {
            state.index_cache.remove(&fp);
            continue;
        };
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        let size = meta.len();

        let cached = state.index_cache.get(&fp).and_then(|e| {
            if e.0 == mtime && e.1 == size {
                Some(Arc::clone(&e.2))
            } else {
                None
            }
        });

        let idx = match cached {
            Some(arc) => arc,
            None => match VolumeIndex::load_from_file(&fp) {
                Ok(loaded) => {
                    let arc = Arc::new(loaded);
                    state
                        .index_cache
                        .insert(fp.clone(), (mtime, size, Arc::clone(&arc)));
                    arc
                }
                Err(_) => {
                    state.index_cache.remove(&fp);
                    continue;
                }
            },
        };

        if idx.covers_path(target_path) {
            return Some(idx);
        }
    }
    None
}

async fn api_overview(State(state): State<Arc<AppState>>) -> Json<Value> {
    let st = Arc::clone(&state);
    let overview = tokio::task::spawn_blocking(move || {
        let summary = load_dataset_cached(&st, "summary")
            .map(|v| (*v).clone())
            .unwrap_or_else(|| json!({}));

        let storage = load_dataset_cached(&st, "storage");
        let storage_summary = match storage.as_deref() {
            Some(s) => {
                let sum = s.get("summary").cloned().unwrap_or_else(|| json!({}));
                let drives = s.get("drives").cloned().unwrap_or_else(|| json!([]));
                let drives_count = drives.as_array().map(|a| a.len()).unwrap_or(0);
                let largest_files_count = s
                    .get("largest_files")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                let largest_dirs_count = s
                    .get("largest_dirs")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                json!({
                    "generated_at": s.get("generated_at").cloned().unwrap_or(Value::Null),
                    "summary": sum,
                    "drives": drives,
                    "totals": {
                        "total_capacity_gb": sum.get("total_capacity_gb").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        "total_used_gb": sum.get("total_used_gb").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        "total_free_gb": sum.get("total_free_gb").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        "total_scanned_gb": sum.get("total_scanned_gb").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    },
                    "counts": {
                        "drives": drives_count,
                        "files": sum.get("total_files_inspected").and_then(|v| v.as_u64()).unwrap_or(0),
                        "dirs": sum.get("total_dirs_inspected").and_then(|v| v.as_u64()).unwrap_or(0),
                        "largest_files": largest_files_count,
                        "largest_dirs": largest_dirs_count,
                    },
                })
            }
            None => json!({
                "generated_at": Value::Null,
                "summary": {},
                "drives": [],
                "totals": {
                    "total_capacity_gb": 0.0,
                    "total_used_gb": 0.0,
                    "total_free_gb": 0.0,
                    "total_scanned_gb": 0.0,
                },
                "counts": {
                    "drives": 0,
                    "files": 0,
                    "dirs": 0,
                    "largest_files": 0,
                    "largest_dirs": 0,
                },
            }),
        };

        let duplicates = load_dataset_cached(&st, "duplicates");
        let duplicates_summary = match duplicates.as_deref() {
            Some(d) => {
                let sum = d.get("summary").cloned().unwrap_or_else(|| json!({}));
                let group_count = sum
                    .get("verified_groups_count")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_else(|| {
                        d.get("verified_groups")
                            .and_then(|v| v.as_array())
                            .map(|a| a.len() as u64)
                            .unwrap_or(0)
                    });
                let total_wasted_bytes = sum
                    .get("total_recoverable_bytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let folder_groups = sum
                    .get("duplicate_folder_groups_count")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                json!({
                    "generated_at": d.get("generated_at").cloned().unwrap_or(Value::Null),
                    "summary": sum,
                    "group_count": group_count,
                    "total_wasted_bytes": total_wasted_bytes,
                    "total_wasted_gb": round_dp((total_wasted_bytes as f64) / 1_073_741_824.0, 2),
                    "duplicate_folder_groups_count": folder_groups,
                })
            }
            None => json!({
                "generated_at": Value::Null,
                "summary": {},
                "group_count": 0,
                "total_wasted_bytes": 0,
                "total_wasted_gb": 0.0,
                "duplicate_folder_groups_count": 0,
            }),
        };

        let cleanup_plan = load_dataset_cached(&st, "cleanup_plan");
        let cleanup_summary = match cleanup_plan.as_deref() {
            Some(c) => json!({
                "generated_at": c.get("generated_at").cloned().unwrap_or(Value::Null),
                "totals": c.get("totals").cloned().unwrap_or_else(|| json!({})),
                "actions_count": c.get("actions").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "totals": {},
                "actions_count": 0,
            }),
        };

        let hardware = load_dataset_cached(&st, "hardware_health");
        let hardware_summary = match hardware.as_deref() {
            Some(h) => json!({
                "generated_at": h.get("generated_at").cloned().unwrap_or(Value::Null),
                "cpu_temperature_c": h.get("cpu_temperature_c").cloned().unwrap_or(Value::Null),
                "cpu_temp_status": h.get("cpu_temp_status").cloned().unwrap_or(Value::Null),
                "whea_errors_30d": h.get("whea_errors_30d").and_then(|v| v.as_u64()).unwrap_or(0),
                "issues_count": h.get("issues").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
                "gpus_count": h.get("gpus_nvidia").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
                "disks_count": h.get("disks_smart").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "cpu_temperature_c": Value::Null,
                "cpu_temp_status": Value::Null,
                "whea_errors_30d": 0,
                "issues_count": 0,
                "gpus_count": 0,
                "disks_count": 0,
            }),
        };

        let os_health = load_dataset_cached(&st, "os_health");
        let os_summary = match os_health.as_deref() {
            Some(o) => json!({
                "generated_at": o.get("generated_at").cloned().unwrap_or(Value::Null),
                "summary": o.get("summary").cloned().unwrap_or_else(|| json!({})),
                "issues_count": o.get("issues").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "summary": {},
                "issues_count": 0,
            }),
        };

        let security = load_dataset_cached(&st, "security");
        let security_summary = match security.as_deref() {
            Some(sec) => json!({
                "generated_at": sec.get("generated_at").cloned().unwrap_or(Value::Null),
                "summary": sec.get("summary").cloned().unwrap_or_else(|| json!({})),
                "issues_count": sec.get("issues").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "summary": {},
                "issues_count": 0,
            }),
        };

        let performance = load_dataset_cached(&st, "performance");
        let performance_summary = match performance.as_deref() {
            Some(p) => json!({
                "generated_at": p.get("generated_at").cloned().unwrap_or(Value::Null),
                "averages": p.get("averages").cloned().unwrap_or_else(|| json!({})),
                "total_processes": p.get("total_processes").and_then(|v| v.as_u64()).unwrap_or(0),
                "bottlenecks_count": p.get("bottlenecks").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "averages": {},
                "total_processes": 0,
                "bottlenecks_count": 0,
            }),
        };

        let settings = load_settings(&st.data_dir);
        let scan_state = st
            .scan_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        json!({
            "summary": summary,
            "storage_summary": storage_summary,
            "duplicates_summary": duplicates_summary,
            "cleanup_summary": cleanup_summary,
            "hardware_summary": hardware_summary,
            "os_summary": os_summary,
            "security_summary": security_summary,
            "performance_summary": performance_summary,
            "settings": settings,
            "scan_state": scan_state,
        })
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(overview)
}

#[derive(Deserialize, Default)]
struct BundleQuery {
    scope: Option<String>,
}

async fn api_bundle(
    State(state): State<Arc<AppState>>,
    Query(query): Query<BundleQuery>,
) -> Json<Value> {
    let st = Arc::clone(&state);
    let simple_only = query
        .scope
        .as_deref()
        .map(|s| s.trim().eq_ignore_ascii_case("simple"))
        .unwrap_or(false);
    let bundle = tokio::task::spawn_blocking(move || {
        let targets: &[&str] = if simple_only {
            SIMPLE_DATASETS
        } else {
            DATASETS
        };
        let mut map = serde_json::Map::with_capacity(targets.len());
        for ds in targets {
            let val = load_dataset_cached(&st, ds)
                .map(|arc| (*arc).clone())
                .unwrap_or_else(|| json!({}));
            map.insert((*ds).to_string(), val);
        }
        Value::Object(map)
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(bundle)
}

#[derive(Deserialize, Default)]
struct DatasetQuery {
    offset: Option<usize>,
    limit: Option<usize>,
    q: Option<String>,
    sort: Option<String>,
    min_mb: Option<f64>,
    ext: Option<String>,
    section: Option<String>,
}

impl DatasetQuery {
    fn has_query_params(&self) -> bool {
        self.offset.is_some()
            || self.limit.is_some()
            || self.q.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.sort.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.min_mb.is_some()
            || self.ext.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self
                .section
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }
}

fn resolve_dataset_array_field<'a>(
    dataset: &str,
    data: &'a Value,
    requested_section: Option<&str>,
) -> (&'a str, Vec<Value>) {
    if let Some(sec) = requested_section.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(obj) = data.as_object() {
            if let Some((k, arr)) = obj.get_key_value(sec).and_then(|(k, v)| Some((k, v.as_array()?))) {
                return (k.as_str(), arr.clone());
            }
        }
    }

    let default_key = match dataset {
        "storage" => "largest_files",
        "duplicates" => "verified_groups",
        "forgotten_files" => "large_forgotten_files",
        "projects" => "assets_by_type",
        "applications" => "applications",
        "git_repos" => "repositories",
        "worktrees" => "worktrees",
        "ai_workspaces" => "workspaces",
        "dev_dependencies" => "environments",
        "cleanup_plan" => "actions",
        "classification" => "items",
        "tools_registry" => "tools",
        "audit_history" => "snapshots",
        "security" | "os_health" | "hardware_health" => "issues",
        "performance" => "top_ram_processes",
        _ => "",
    };

    if let Some(obj) = data.as_object() {
        if !default_key.is_empty() {
            if let Some((k, arr)) = obj
                .get_key_value(default_key)
                .and_then(|(k, v)| Some((k, v.as_array()?)))
            {
                return (k.as_str(), arr.clone());
            }
        }
        // Fallback: first array property in the dataset object
        for (k, v) in obj {
            if let Some(arr) = v.as_array() {
                return (k.as_str(), arr.clone());
            }
        }
    }

    ("items", Vec::new())
}

fn extract_item_size_mb(item: &Value) -> f64 {
    for key in [
        "size_mb",
        "mb",
        "total_mb",
        "recoverable_mb",
        "wasted_mb",
        "secondary_storage_mb",
        "ram_mb",
    ] {
        if let Some(v) = item.get(key).and_then(|x| x.as_f64()) {
            return v;
        }
    }
    for key in [
        "bytes",
        "size_bytes",
        "allocated_size",
        "recoverable_bytes",
        "total_bytes",
        "size",
    ] {
        if let Some(v) = item.get(key).and_then(|x| x.as_f64()) {
            return v / 1_048_576.0;
        }
    }
    for key in ["size_gb", "gb", "total_gb", "recoverable_gb"] {
        if let Some(v) = item.get(key).and_then(|x| x.as_f64()) {
            return v * 1024.0;
        }
    }
    0.0
}

fn extract_item_name(item: &Value) -> String {
    for key in ["name", "path", "title", "label", "repo", "folder", "ext"] {
        if let Some(s) = item.get(key).and_then(|x| x.as_str()) {
            return s.to_lowercase();
        }
    }
    String::new()
}

fn item_matches_query(item: &Value, q_lower: &str) -> bool {
    for key in [
        "path",
        "name",
        "title",
        "label",
        "publisher",
        "ext",
        "category",
        "repo",
        "branch",
        "folder",
        "hash",
        "tool",
        "reason",
    ] {
        if let Some(s) = item.get(key).and_then(|x| x.as_str()) {
            if s.to_lowercase().contains(q_lower) {
                return true;
            }
        }
    }
    if let Some(files) = item.get("files").and_then(|x| x.as_array()) {
        for f in files {
            if let Some(p) = f.as_str() {
                if p.to_lowercase().contains(q_lower) {
                    return true;
                }
            } else if let Some(p) = f.get("path").and_then(|x| x.as_str()) {
                if p.to_lowercase().contains(q_lower) {
                    return true;
                }
            }
        }
    }
    if let Some(folders) = item.get("folders").and_then(|x| x.as_array()) {
        for f in folders {
            if let Some(p) = f.as_str() {
                if p.to_lowercase().contains(q_lower) {
                    return true;
                }
            }
        }
    }
    false
}

fn item_matches_ext(item: &Value, ext_norm: &str) -> bool {
    if let Some(e) = item.get("ext").and_then(|x| x.as_str()) {
        if e.trim().trim_start_matches('.').eq_ignore_ascii_case(ext_norm) {
            return true;
        }
    }
    for key in ["path", "name"] {
        if let Some(s) = item.get(key).and_then(|x| x.as_str()) {
            if let Some(found_ext) = Path::new(s).extension().and_then(|x| x.to_str()) {
                if found_ext.eq_ignore_ascii_case(ext_norm) {
                    return true;
                }
            }
        }
    }
    false
}

async fn api_data(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<DatasetQuery>,
) -> (StatusCode, Json<Value>) {
    let clean = name.trim_matches('/').to_string();
    if !DATASETS.contains(&clean.as_str()) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Unknown dataset"})),
        );
    }

    let st = Arc::clone(&state);
    let clean_for_load = clean.clone();
    let loaded = tokio::task::spawn_blocking(move || load_dataset_cached(&st, &clean_for_load))
        .await
        .ok()
        .flatten();

    let Some(data) = loaded else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Dataset not yet generated"})),
        );
    };

    if !query.has_query_params() {
        return (StatusCode::OK, Json((*data).clone()));
    }

    let (section_name, mut items) =
        resolve_dataset_array_field(&clean, &data, query.section.as_deref());

    if let Some(q) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let q_lower = q.to_lowercase();
        items.retain(|it| item_matches_query(it, &q_lower));
    }

    if let Some(min_mb) = query.min_mb.filter(|v| v.is_finite() && *v > 0.0) {
        items.retain(|it| extract_item_size_mb(it) >= min_mb);
    }

    if let Some(ext) = query
        .ext
        .as_deref()
        .map(|s| s.trim().trim_start_matches('.'))
        .filter(|s| !s.is_empty())
    {
        items.retain(|it| item_matches_ext(it, ext));
    }

    if let Some(sort) = query
        .sort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match sort.to_lowercase().as_str() {
            "size" | "size_desc" => items.sort_by(|a, b| {
                extract_item_size_mb(b)
                    .partial_cmp(&extract_item_size_mb(a))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            "size_asc" => items.sort_by(|a, b| {
                extract_item_size_mb(a)
                    .partial_cmp(&extract_item_size_mb(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            "name" | "name_asc" => items.sort_by(|a, b| extract_item_name(a).cmp(&extract_item_name(b))),
            "name_desc" => items.sort_by(|a, b| extract_item_name(b).cmp(&extract_item_name(a))),
            "age" | "age_desc" => items.sort_by(|a, b| {
                b.get("age_days")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0)
                    .cmp(&a.get("age_days").and_then(|x| x.as_u64()).unwrap_or(0))
            }),
            "age_asc" => items.sort_by(|a, b| {
                a.get("age_days")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0)
                    .cmp(&b.get("age_days").and_then(|x| x.as_u64()).unwrap_or(0))
            }),
            "mtime_desc" => items.sort_by(|a, b| {
                b.get("mtime")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .cmp(a.get("mtime").and_then(|x| x.as_str()).unwrap_or(""))
            }),
            "mtime_asc" => items.sort_by(|a, b| {
                a.get("mtime")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .cmp(b.get("mtime").and_then(|x| x.as_str()).unwrap_or(""))
            }),
            _ => {}
        }
    }

    let total = items.len();
    let offset = query.offset.unwrap_or(0);
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let page: Vec<Value> = items.into_iter().skip(offset).take(limit).collect();
    let has_more = offset.saturating_add(page.len()) < total;

    (
        StatusCode::OK,
        Json(json!({
            "dataset": clean,
            "section": section_name,
            "generated_at": data.get("generated_at").cloned().unwrap_or(Value::Null),
            "summary": data.get("summary").cloned().unwrap_or(Value::Null),
            "total": total,
            "offset": offset,
            "limit": limit,
            "has_more": has_more,
            "items": page,
        })),
    )
}

#[derive(Deserialize)]
struct IndexChildrenQuery {
    path: String,
    limit: Option<usize>,
}

async fn api_index_children(
    State(state): State<Arc<AppState>>,
    Query(query): Query<IndexChildrenQuery>,
) -> (StatusCode, Json<Value>) {
    let target = query.path.trim().to_string();
    if target.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Missing path query parameter"})),
        );
    }
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let st = Arc::clone(&state);

    let result = tokio::task::spawn_blocking(move || {
        // 1. Try cached VolumeIndex LZ4 index first
        if let Some(idx) = load_volume_index_for_path_cached(&st, &target) {
            let (total, entries) = idx.list_direct_children(&target, limit);
            if total > 0 {
                let children: Vec<Value> = entries
                    .into_iter()
                    .map(|e| {
                        let mtime_iso = if e.mtime > 0 {
                            DateTime::<Utc>::from_timestamp(e.mtime as i64, 0)
                                .map(|dt| dt.to_rfc3339())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        };
                        json!({
                            "name": e.name,
                            "path": e.path,
                            "is_dir": e.is_dir,
                            "size_bytes": e.size_bytes,
                            "size_mb": round_dp((e.size_bytes as f64) / 1_048_576.0, 2),
                            "file_count": e.file_count,
                            "mtime": mtime_iso,
                        })
                    })
                    .collect();
                return Ok(json!({
                    "path": target,
                    "source": "volume_index",
                    "total": total,
                    "limit": limit,
                    "children": children,
                }));
            }
        }

        // 2. Fallback to live filesystem directory inspection
        let p = Path::new(&target);
        if !p.exists() || !p.is_dir() {
            return Err((
                StatusCode::NOT_FOUND,
                json!({"error": "Directory not found", "path": target}),
            ));
        }

        let mut raw_children: Vec<(u64, bool, String, Value)> = Vec::new();
        let rd = match fs::read_dir(p) {
            Ok(r) => r,
            Err(e) => {
                return Err((
                    StatusCode::FORBIDDEN,
                    json!({"error": e.to_string(), "path": target}),
                ));
            }
        };

        for entry in rd.flatten().take(2000) {
            let Ok(em) = entry.metadata() else {
                continue;
            };
            let is_dir = em.is_dir();
            let size_bytes = if is_dir { 0 } else { em.len() };
            let name = entry.file_name().to_string_lossy().to_string();
            let child_path = entry.path().to_string_lossy().to_string();
            let mtime = system_time_to_iso(em.modified());
            let name_lower = name.to_lowercase();
            raw_children.push((
                size_bytes,
                is_dir,
                name_lower,
                json!({
                    "name": name,
                    "path": child_path,
                    "is_dir": is_dir,
                    "size_bytes": size_bytes,
                    "size_mb": round_dp((size_bytes as f64) / 1_048_576.0, 2),
                    "file_count": if is_dir { 0 } else { 1 },
                    "mtime": mtime,
                }),
            ));
        }

        raw_children.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        let total = raw_children.len();
        let children: Vec<Value> = raw_children
            .into_iter()
            .take(limit)
            .map(|(_, _, _, v)| v)
            .collect();

        Ok(json!({
            "path": target,
            "source": "live_fs",
            "total": total,
            "limit": limit,
            "children": children,
        }))
    })
    .await;

    match result {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)),
        Ok(Err((code, err_val))) => (code, Json(err_val)),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to inspect directory children"})),
        ),
    }
}

async fn api_rescan_status(State(state): State<Arc<AppState>>) -> Json<ScanState> {
    let snapshot = state
        .scan_state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    Json(snapshot)
}

#[derive(Deserialize, Default)]
struct RescanTriggerQuery {
    full: Option<bool>,
}

fn should_run_full_rescan_all(advanced_mode: bool, full_override: Option<bool>) -> bool {
    full_override.unwrap_or(false) || advanced_mode
}

async fn api_rescan_trigger(
    State(state): State<Arc<AppState>>,
    AxumPath(category): AxumPath<String>,
    Query(query): Query<RescanTriggerQuery>,
) -> (StatusCode, Json<Value>) {
    let cat = category.trim_matches('/').to_string();
    let allowed = [
        "all", "tools", "system", "storage", "git", "software", "classify",
    ];
    if !allowed.contains(&cat.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("Invalid category: {}", cat)})),
        );
    }

    let settings = load_settings(&state.data_dir);
    let run_full_all = should_run_full_rescan_all(settings.advanced_mode, query.full);
    let scope = if cat == "all" && !run_full_all {
        "simple"
    } else {
        "full"
    };

    {
        let mut st = state.scan_state.lock().unwrap_or_else(|e| e.into_inner());
        if st.running {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "A scan is already in progress",
                    "state": st.clone(),
                })),
            );
        }
        st.running = true;
        st.category = Some(cat.clone());
        st.started_at = Some(unix_now_f64());
        st.finished_at = None;
        st.last_exit_code = None;
        st.log_tail = vec![format!(
            "Starting native Rust read-only rescan: {} ({} scope)...",
            cat, scope
        )];
    }

    let bg_state = Arc::clone(&state);
    let bg_cat = cat.clone();
    tokio::task::spawn_blocking(move || {
        let push_log = |msg: String| {
            let mut st = bg_state
                .scan_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            st.log_tail.push(msg);
            if st.log_tail.len() > 40 {
                let drain = st.log_tail.len() - 40;
                st.log_tail.drain(0..drain);
            }
        };

        let data_dir = bg_state.data_dir.clone();
        let res: Result<(), String> = match bg_cat.as_str() {
            "tools" => collect_tools_registry(&data_dir, &push_log),
            "system" => collect_system_full(&data_dir, &push_log)
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "storage" => run_storage_scan(&data_dir, push_log)
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "git" => collect_git_and_dev(&data_dir, &push_log)
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "software" => collect_software_and_security(&data_dir, &push_log)
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "classify" => collect_classify_and_plan(&data_dir, &push_log),
            "all" => {
                if run_full_all {
                    collect_tools_registry(&data_dir, &push_log)
                        .and_then(|_| collect_system_full(&data_dir, &push_log))
                        .and_then(|_| run_storage_scan(&data_dir, push_log))
                        .and_then(|_| collect_git_and_dev(&data_dir, &push_log))
                        .and_then(|_| collect_software_and_security(&data_dir, &push_log))
                        .and_then(|_| collect_classify_and_plan(&data_dir, &push_log))
                } else {
                    push_log(
                        "[RUST] Simple Mode rescan: running storage + classification (pass ?full=true or enable Advanced Mode for full telemetry)"
                            .to_string(),
                    );
                    run_storage_scan(&data_dir, push_log)
                        .and_then(|_| collect_classify_and_plan(&data_dir, &push_log))
                }
            }
            _ => Err("Invalid category".to_string()),
        };

        let rc = match res {
            Ok(()) => {
                push_log(format!("[OK] Rescan '{}' completed cleanly.", bg_cat));
                0
            }
            Err(e) => {
                push_log(format!("[ERROR] Rescan '{}' failed: {}", bg_cat, e));
                1
            }
        };

        let mut st = bg_state
            .scan_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        st.running = false;
        st.finished_at = Some(unix_now_f64());
        st.last_exit_code = Some(rc);
    });

    (
        StatusCode::OK,
        Json(json!({"started": true, "category": cat, "scope": scope})),
    )
}

fn system_time_to_iso(st: Result<SystemTime, std::io::Error>) -> String {
    st.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| DateTime::<Utc>::from_timestamp(d.as_secs() as i64, 0))
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

fn inspect_local_path(target: &str) -> Value {
    let p = Path::new(target);
    if !p.exists() {
        return json!({
            "path": target,
            "exists": false,
            "note": "File or folder no longer exists on disk (already deleted or moved).",
        });
    }
    let meta = match fs::metadata(p) {
        Ok(m) => m,
        Err(e) => return json!({"path": target, "exists": true, "error": e.to_string()}),
    };
    let is_dir = meta.is_dir();
    let mut children: Vec<Value> = Vec::new();
    if is_dir {
        if let Ok(rd) = fs::read_dir(p) {
            for entry in rd.flatten().take(80) {
                let Ok(em) = entry.metadata() else {
                    continue;
                };
                let c_is_dir = em.is_dir();
                children.push(json!({
                    "name": entry.file_name().to_string_lossy().to_string(),
                    "path": entry.path().to_string_lossy().to_string(),
                    "is_dir": c_is_dir,
                    "size_bytes": if c_is_dir { 0 } else { em.len() },
                    "mtime": system_time_to_iso(em.modified()),
                }));
            }
            children.sort_by(|a, b| {
                let ad = a["is_dir"].as_bool().unwrap_or(false);
                let bd = b["is_dir"].as_bool().unwrap_or(false);
                bd.cmp(&ad)
                    .then_with(|| {
                        b["size_bytes"]
                            .as_u64()
                            .unwrap_or(0)
                            .cmp(&a["size_bytes"].as_u64().unwrap_or(0))
                    })
                    .then_with(|| {
                        a["name"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .cmp(&b["name"].as_str().unwrap_or("").to_lowercase())
                    })
            });
            children.truncate(50);
        }
    }

    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| target.to_string());
    let parent = p
        .parent()
        .filter(|par| *par != p)
        .map(|par| par.to_string_lossy().to_string());

    json!({
        "path": target,
        "name": name,
        "parent": parent,
        "exists": true,
        "is_dir": is_dir,
        "size_bytes": meta.len(),
        "size_mb": round_dp((meta.len() as f64) / 1_048_576.0, 2),
        "mtime": system_time_to_iso(meta.modified()),
        "ctime": system_time_to_iso(meta.created()),
        "children": children,
    })
}

async fn api_inspect_path(Json(payload): Json<Value>) -> (StatusCode, Json<Value>) {
    let target = payload["path"].as_str().unwrap_or("").trim().to_string();
    if target.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Missing path"})),
        );
    }
    let res = tokio::task::spawn_blocking(move || inspect_local_path(&target))
        .await
        .unwrap_or_else(|_| json!({"error": "Inspect failed"}));
    (StatusCode::OK, Json(res))
}

async fn api_verify_paths(Json(payload): Json<Value>) -> Json<Value> {
    let paths: Vec<String> = payload["paths"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(200)
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let exists_map = tokio::task::spawn_blocking(move || {
        let mut map = serde_json::Map::with_capacity(paths.len());
        for p in paths {
            let ex = Path::new(&p).exists();
            map.insert(p, Value::Bool(ex));
        }
        Value::Object(map)
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(json!({"exists": exists_map}))
}

#[derive(Deserialize)]
struct RecyclePlanRequest {
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct ExecutePlanRequest {
    confirmed: Option<bool>,
    plan_id: String,
    item_ids: Vec<String>,
}

#[derive(Deserialize)]
struct RecycleRequest {
    confirmed: Option<bool>,
    plan_id: Option<String>,
    item_ids: Option<Vec<String>>,
    group_hash: Option<String>,
    paths: Option<Vec<String>>,
}

async fn api_recycle_plan(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RecyclePlanRequest>,
) -> (StatusCode, Json<Value>) {
    if req.paths.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "No paths provided"})),
        );
    }
    let paths = req.paths;
    let data_dir = state.data_dir.clone();
    let Ok((stored, body)) = tokio::task::spawn_blocking(move || {
        build_recycle_plan_for_paths_with_data_dir(&paths, Some(&data_dir))
    })
    .await
    else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to build recycle plan"})),
        );
    };

    state
        .plans
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(stored);

    (StatusCode::OK, Json(body))
}

fn resolve_plan_items_from_store(
    state: &Arc<AppState>,
    plan_id: &str,
    item_ids: &[String],
) -> Result<Vec<crate::action::PlannedItem>, (StatusCode, Json<Value>)> {
    if plan_id.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Missing plan_id"})),
        ));
    }
    if item_ids.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "No item_ids selected"})),
        ));
    }

    let stored = {
        let mut store = state.plans.lock().unwrap_or_else(|e| e.into_inner());
        store.get_valid(plan_id.trim())
    };
    let Some(plan) = stored else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(
                json!({"error": "Plan not found or expired (plans expire after 15 minutes); please re-plan"}),
            ),
        ));
    };

    let mut selected = Vec::with_capacity(item_ids.len());
    let mut seen = std::collections::HashSet::new();
    for raw_id in item_ids {
        let id = raw_id.trim();
        if !seen.insert(id.to_string()) {
            continue;
        }
        let Some(found) = plan.items.iter().find(|it| it.id == id) else {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(
                    json!({"error": format!("Unknown or forged item_id '{}' for plan '{}'", id, plan.plan_id)}),
                ),
            ));
        };
        selected.push(found.clone());
    }

    if selected.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "No valid items selected"})),
        ));
    }
    Ok(selected)
}

#[derive(Deserialize)]
struct DangerDeleteRequest {
    confirmed: Option<bool>,
    confirmation_phrase: Option<String>,
    paths: Option<Vec<String>>,
    plan_id: Option<String>,
    item_ids: Option<Vec<String>>,
    reason: Option<String>,
}

/// Issue #60: Strictly opt-in Danger Mode permanent deletion endpoint.
/// Disabled by default; requires explicit Settings unlock (`danger_mode_enabled: true`),
/// `confirmed: true`, and exact typed confirmation phrase `PERMANENT DELETE <count> FILES`.
/// Core OS/system/profile/Git-dirty protections remain enforced on every path.
async fn api_danger_delete(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DangerDeleteRequest>,
) -> (StatusCode, Json<Value>) {
    let settings = load_settings(&state.data_dir);
    if !settings.danger_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Danger Mode is disabled. Enable it explicitly in Settings before using permanent delete.",
                "code": "DANGER_MODE_DISABLED"
            })),
        );
    }

    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required"})),
        );
    }

    let plan_id_opt = req.plan_id.clone();
    let targets: Vec<String> = if let Some(ref pid) = req.plan_id {
        let item_ids = req.item_ids.unwrap_or_default();
        let items = match resolve_plan_items_from_store(&state, pid, &item_ids) {
            Ok(v) => v,
            Err(resp) => return resp,
        };
        items.into_iter().map(|i| i.target).collect()
    } else {
        req.paths
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect()
    };

    if targets.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "No target paths provided for permanent deletion"})),
        );
    }

    let typed = req.confirmation_phrase.as_deref().unwrap_or("");
    if !verify_danger_confirmation_phrase(typed, targets.len()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!(
                    "Invalid confirmation phrase. Type exactly: {}",
                    expected_danger_confirmation_phrase(targets.len())
                ),
                "expected_phrase": expected_danger_confirmation_phrase(targets.len()),
                "code": "INVALID_CONFIRMATION_PHRASE"
            })),
        );
    }

    let data_dir = state.data_dir.clone();
    let reason = req.reason;
    let res = tokio::task::spawn_blocking(move || {
        let mut out = permanent_delete_paths_with_journal(
            &targets,
            &data_dir,
            reason.as_deref(),
            plan_id_opt.as_deref(),
        );
        let deleted_ok: Vec<String> = out["results"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|e| e["ok"].as_bool() == Some(true))
                    .filter_map(|e| e["path"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if !deleted_ok.is_empty() {
            out["sync"] = sync_after_recycle(&deleted_ok, &data_dir);
        }
        out
    })
    .await
    .unwrap_or_else(|_| json!({"ok": false, "error": "Permanent delete task failed"}));

    (StatusCode::OK, Json(res))
}

async fn api_recycle(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RecycleRequest>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required"})),
        );
    }

    // Mode 1: Server-side plan execution `{confirmed: true, plan_id, item_ids}`
    if let Some(plan_id) = req.plan_id {
        let item_ids = req.item_ids.unwrap_or_default();
        let items = match resolve_plan_items_from_store(&state, &plan_id, &item_ids) {
            Ok(v) => v,
            Err(resp) => return resp,
        };

        let data_dir = state.data_dir.clone();
        let res = tokio::task::spawn_blocking(move || {
            let mut exec_res =
                execute_plan_items_with_journal(items, Some(&data_dir), Some(&plan_id));
            let recycled_ok: Vec<String> = exec_res["logs"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter(|e| e["ok"].as_bool() == Some(true))
                        .filter_map(|e| e["target"].as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if !recycled_ok.is_empty() {
                exec_res["sync"] = sync_after_recycle(&recycled_ok, &data_dir);
            }
            // Also provide recycle-modal compatible summary fields
            let moved_count = exec_res["succeeded"].as_u64().unwrap_or(0);
            let failed_count = exec_res["failed"].as_u64().unwrap_or(0);
            exec_res["moved_count"] = json!(moved_count);
            exec_res["failed_count"] = json!(failed_count);
            exec_res
        })
        .await
        .unwrap_or_else(|_| json!({"error": "Recycle execution failed"}));

        return (StatusCode::OK, Json(res));
    }

    // Mode 2: Duplicate group recycle `{confirmed: true, group_hash, paths}`
    // Enforces server-side that at least one verified copy in the group remains on disk.
    if let Some(group_hash) = req.group_hash {
        let req_paths = req.paths.unwrap_or_default();
        let data_dir = state.data_dir.clone();
        let validation = tokio::task::spawn_blocking(move || {
            validate_duplicate_group_recycle(&data_dir, &group_hash, &req_paths)
        })
        .await;

        let verified_paths = match validation {
            Ok(Ok(paths)) => paths,
            Ok(Err(msg)) => {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
            }
            Err(_) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": "Duplicate group validation failed"})),
                );
            }
        };

        let data_dir = state.data_dir.clone();
        let res = tokio::task::spawn_blocking(move || {
            let mut out = recycle_paths_with_journal(&verified_paths, Some(&data_dir), None);
            let recycled_ok: Vec<String> = out["results"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter(|r| r["ok"].as_bool() == Some(true))
                        .filter_map(|r| r["path"].as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if !recycled_ok.is_empty() {
                out["sync"] = sync_after_recycle(&recycled_ok, &data_dir);
            }
            out
        })
        .await
        .unwrap_or_else(|_| json!({"error": "Recycle execution failed"}));

        return (StatusCode::OK, Json(res));
    }

    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": "Direct path recycling is disabled. Provide {plan_id, item_ids} from a server plan or {group_hash, paths} for verified duplicates."
        })),
    )
}

#[derive(Deserialize)]
struct DuplicateIgnoreRequest {
    hash_sha256: String,
}

async fn api_get_settings(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let settings = tokio::task::spawn_blocking(move || load_settings(&data_dir))
        .await
        .unwrap_or_default();
    Json(serde_json::to_value(settings).unwrap_or_else(|_| json!({})))
}

async fn api_put_settings(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<AtlasSettings>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || save_settings(&data_dir, &payload)).await;
    match res {
        Ok(Ok(saved)) => (
            StatusCode::OK,
            Json(serde_json::to_value(saved).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to save settings"})),
        ),
    }
}

async fn api_duplicates_ignore(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DuplicateIgnoreRequest>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let res =
        tokio::task::spawn_blocking(move || ignore_duplicate_group(&data_dir, &req.hash_sha256))
            .await;
    match res {
        Ok(Ok(saved)) => (
            StatusCode::OK,
            Json(serde_json::to_value(saved).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to ignore duplicate group"})),
        ),
    }
}

async fn api_duplicates_unignore(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DuplicateIgnoreRequest>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let res =
        tokio::task::spawn_blocking(move || unignore_duplicate_group(&data_dir, &req.hash_sha256))
            .await;
    match res {
        Ok(Ok(saved)) => (
            StatusCode::OK,
            Json(serde_json::to_value(saved).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to unignore duplicate group"})),
        ),
    }
}

async fn api_section_prompt_plan(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Value>,
) -> Json<Value> {
    let section = payload["section"]
        .as_str()
        .unwrap_or("command")
        .trim()
        .to_string();
    let prompt = payload["prompt"].as_str().unwrap_or("").trim().to_string();
    let data_dir = state.data_dir.clone();

    let res = tokio::task::spawn_blocking(move || {
        build_section_plan_with_store(&data_dir, &section, &prompt)
    })
    .await;

    match res {
        Ok((stored, body)) => {
            state
                .plans
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(stored);
            Json(body)
        }
        Err(_) => Json(json!({"error": "Planner failed"})),
    }
}

async fn api_section_prompt_execute(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecutePlanRequest>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required"})),
        );
    }

    let items = match resolve_plan_items_from_store(&state, &req.plan_id, &req.item_ids) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let data_dir = state.data_dir.clone();
    let plan_id = req.plan_id.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut exec_res = execute_plan_items_with_journal(items, Some(&data_dir), Some(&plan_id));
        let recycled_ok: Vec<String> = exec_res["logs"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|e| e["ok"].as_bool() == Some(true))
                    .filter_map(|e| e["target"].as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if !recycled_ok.is_empty() {
            exec_res["sync"] = sync_after_recycle(&recycled_ok, &data_dir);
        }
        exec_res
    })
    .await
    .unwrap_or_else(|_| json!({"error": "Executor failed"}));

    (StatusCode::OK, Json(res))
}

#[derive(Deserialize)]
struct CleanersScanQuery {
    category: Option<String>,
    min_age_days: Option<u64>,
}

#[derive(Deserialize)]
struct CleanersPlanRequest {
    category: Option<String>,
    min_age_days: Option<u64>,
    #[serde(default)]
    scan_roots: Vec<String>,
}

#[derive(Deserialize)]
struct CompressPreviewRequest {
    path: String,
    min_age_days: Option<u64>,
}

#[derive(Deserialize)]
struct CompressUndoRequest {
    confirmed: Option<bool>,
    path: String,
}

async fn api_cleaners_scan(Query(query): Query<CleanersScanQuery>) -> Json<Value> {
    let opts = crate::cleaners::CleanerOptions {
        min_age_days: query.min_age_days,
        scan_roots: Vec::new(),
    };
    let cat = query.category;
    let res = tokio::task::spawn_blocking(move || {
        let report = crate::cleaners::scan_cleaners(cat.as_deref(), &opts);
        serde_json::to_value(report).unwrap_or_else(|_| json!({"error": "Serialization failed"}))
    })
    .await
    .unwrap_or_else(|_| json!({"error": "Cleaners scan failed"}));
    Json(res)
}

async fn api_cleaners_plan(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CleanersPlanRequest>,
) -> (StatusCode, Json<Value>) {
    let opts = crate::cleaners::CleanerOptions {
        min_age_days: req.min_age_days,
        scan_roots: req
            .scan_roots
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .collect(),
    };
    let cat = req.category;
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::cleaners::build_cleaner_plan(cat.as_deref(), &opts, Some(&data_dir))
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
            Json(json!({"error": "Failed to build cleaner plan"})),
        ),
    }
}

async fn api_cleaners_compress_preview(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CompressPreviewRequest>,
) -> (StatusCode, Json<Value>) {
    let min_age = req
        .min_age_days
        .unwrap_or(crate::cleaners::compress::DEFAULT_COMPRESS_MIN_AGE_DAYS);
    let path_str = req.path.trim().to_string();
    if path_str.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Missing folder path"})),
        );
    }
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::cleaners::compress::preview_compress(Path::new(&path_str), min_age, Some(&data_dir))
    })
    .await;

    match res {
        Ok(Ok(preview)) => {
            let plan_id = crate::action::generate_plan_id();
            let item = crate::action::PlannedItem {
                id: "CMP-1".to_string(),
                kind: "compress_folder".to_string(),
                label: Path::new(&preview.canonical_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| preview.canonical_path.clone()),
                target: preview.canonical_path.clone(),
                size_mb: preview.estimated_saved_mb,
                reason: format!(
                    "NTFS LZX compression via `{}` (reversible, zero data loss)",
                    preview.command_preview
                ),
                risk: "safe".to_string(),
                category: "compress:ntfs_lzx".to_string(),
                excluded_by_rule: false,
                exists_live: true,
                blocked_reason: None,
                snapshot_size_bytes: None,
                snapshot_mtime_secs: None,
            };
            let stored = crate::action::StoredPlan {
                plan_id: plan_id.clone(),
                section: "cleaners:compress".to_string(),
                prompt: format!("compress {}", preview.canonical_path),
                created_at: Instant::now(),
                items: vec![item.clone()],
            };
            state
                .plans
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(stored);

            (
                StatusCode::OK,
                Json(json!({
                    "plan_id": plan_id,
                    "expires_in_seconds": crate::action::PLAN_TTL.as_secs(),
                    "item_id": item.id,
                    "preview": preview,
                })),
            )
        }
        Ok(Err(reason)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": reason.message,
                "block_code": reason.code,
            })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Compression preview failed"})),
        ),
    }
}

async fn api_cleaners_compress_execute(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecutePlanRequest>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required"})),
        );
    }
    let items = match resolve_plan_items_from_store(&state, &req.plan_id, &req.item_ids) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if items.iter().any(|it| it.kind != "compress_folder") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Plan contains non-compression items"})),
        );
    }
    let data_dir = state.data_dir.clone();
    let plan_id = req.plan_id.clone();
    let res = tokio::task::spawn_blocking(move || {
        execute_plan_items_with_journal(items, Some(&data_dir), Some(&plan_id))
    })
    .await
    .unwrap_or_else(|_| json!({"error": "Compression execution failed"}));

    (StatusCode::OK, Json(res))
}

async fn api_cleaners_compress_undo(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CompressUndoRequest>,
) -> (StatusCode, Json<Value>) {
    if req.confirmed != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required"})),
        );
    }
    let path_str = req.path.trim().to_string();
    if path_str.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Missing folder path"})),
        );
    }
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::cleaners::compress::undo_compress(Path::new(&path_str), Some(&data_dir))
    })
    .await;

    match res {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({"ok": true}))),
        ),
        Ok(Err(reason)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": reason.message,
                "block_code": reason.code,
            })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Decompression failed"})),
        ),
    }
}

#[derive(Deserialize)]
struct HistoryQuery {
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct SnapshotsDiffQuery {
    baseline: Option<String>,
}

async fn api_snapshots_diff(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SnapshotsDiffQuery>,
) -> (StatusCode, Json<Value>) {
    let baseline = match crate::snapshots::DiffBaseline::parse(query.baseline.as_deref()) {
        Ok(b) => b,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
        }
    };
    let data_dir = state.data_dir.clone();
    let resp = tokio::task::spawn_blocking(move || {
        crate::snapshots::compute_snapshot_diff(&data_dir, baseline)
    })
    .await
    .map(|d| serde_json::to_value(d).unwrap_or_else(|_| json!({"error": "Serialization failed"})))
    .unwrap_or_else(|_| json!({"error": "Failed to compute snapshot diff"}));
    (StatusCode::OK, Json(resp))
}

#[derive(Deserialize)]
struct RestoreRequest {
    session_id: Option<String>,
    item_ids: Option<Vec<String>>,
}

async fn api_history(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HistoryQuery>,
) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let limit = query.limit;
    let resp = tokio::task::spawn_blocking(move || crate::journal::read_history(&data_dir, limit))
        .await
        .map(|h| {
            serde_json::to_value(h).unwrap_or_else(|_| json!({"error": "Serialization failed"}))
        })
        .unwrap_or_else(|_| json!({"error": "Failed to read history"}));
    Json(resp)
}

async fn api_restore(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RestoreRequest>,
) -> (StatusCode, Json<Value>) {
    let has_session = req
        .session_id
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_items = req.item_ids.as_ref().is_some_and(|v| !v.is_empty());
    if !has_session && !has_items {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Provide session_id or item_ids to restore"})),
        );
    }

    let data_dir = state.data_dir.clone();
    let session_id = req.session_id;
    let item_ids = req.item_ids;
    let res = tokio::task::spawn_blocking(move || {
        crate::journal::restore_items(&data_dir, session_id.as_deref(), item_ids.as_deref())
    })
    .await;

    match res {
        Ok(Ok(summary)) => (
            StatusCode::OK,
            Json(serde_json::to_value(summary).unwrap_or_else(|_| json!({"ok": true}))),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Restore execution failed"})),
        ),
    }
}

#[derive(Deserialize)]
struct StartupToggleRequest {
    scope: String,
    name: String,
    enable: bool,
}

#[derive(Deserialize)]
struct StartupUndoRequest {
    item_id: String,
}

#[derive(Deserialize)]
struct UninstallLaunchRequest {
    hive: String,
    subkey: String,
}

#[derive(Deserialize)]
struct LeftoverScanRequest {
    app_name: String,
    publisher: Option<String>,
}

#[derive(Deserialize)]
struct LeftoverPlanRequest {
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct RegExportRequest {
    hive: String,
    subkey: String,
}

#[derive(Deserialize)]
struct RegRemoveRequest {
    hive: String,
    subkey: String,
    confirmed: Option<bool>,
}

async fn api_startup_list() -> Json<Value> {
    let res = tokio::task::spawn_blocking(crate::startup::get_startup_overview).await;
    match res {
        Ok(overview) => Json(serde_json::to_value(overview).unwrap_or_else(|_| json!({}))),
        Err(_) => Json(json!({"error": "Failed to query startup entries"})),
    }
}

async fn api_startup_toggle(
    State(state): State<Arc<AppState>>,
    Json(req): Json<StartupToggleRequest>,
) -> (StatusCode, Json<Value>) {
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

async fn api_startup_undo(
    State(state): State<Arc<AppState>>,
    Json(req): Json<StartupUndoRequest>,
) -> (StatusCode, Json<Value>) {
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

async fn api_apps_uninstall(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UninstallLaunchRequest>,
) -> (StatusCode, Json<Value>) {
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

async fn api_apps_leftovers_scan(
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

async fn api_apps_leftovers_plan(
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

async fn api_apps_leftovers_reg_export(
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

async fn api_apps_leftovers_reg_remove(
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

async fn api_open_folder(Json(payload): Json<Value>) -> (StatusCode, Json<Value>) {
    let target = payload["path"].as_str().unwrap_or("").trim().to_string();
    let p = Path::new(&target);
    if target.is_empty() || !p.exists() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Path does not exist"})),
        );
    }
    let spawn_res = if p.is_file() {
        Command::new("explorer.exe")
            .arg(format!("/select,{}", target))
            .spawn()
    } else {
        Command::new("explorer.exe").arg(&target).spawn()
    };
    match spawn_res {
        Ok(_) => (
            StatusCode::OK,
            Json(json!({"opened": true, "path": target})),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        ),
    }
}

fn inject_atlas_token(html_bytes: &[u8], token: &str) -> String {
    let html = String::from_utf8_lossy(html_bytes);
    let meta_tag = format!("<meta name=\"atlas-token\" content=\"{}\" />", token);
    if html.contains("</head>") {
        html.replacen("</head>", &format!("    {}\n  </head>", meta_tag), 1)
    } else {
        format!("{}\n{}", meta_tag, html)
    }
}

fn content_type_for_path(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("txt") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

async fn serve_embedded_spa(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let req_path = uri.path().trim_start_matches('/');
    let candidate = if req_path.is_empty() {
        "index.html"
    } else {
        req_path
    };

    if candidate != "index.html" {
        if let Some(asset) = DashboardAssets::get(candidate) {
            let mime = content_type_for_path(candidate);
            return (
                StatusCode::OK,
                [(header::CONTENT_TYPE, mime)],
                asset.data.into_owned(),
            )
                .into_response();
        }
    }

    // Serve index.html (both for root and SPA fallback) with per-launch session token injected
    if let Some(index) = DashboardAssets::get("index.html") {
        let body = inject_atlas_token(&index.data, &state.session_token);
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
            ],
            body,
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(json!({"message": "ATLAS API running (dashboard assets not embedded)."})),
    )
        .into_response()
}

// ============================================================================
// Platform, Desktop Shell, BYO-LLM Advisor, and Android ADB Endpoints
// (#54, #56, #59, #61, #66, #67, #68)
// ============================================================================

async fn api_platform_info() -> Json<Value> {
    let platform = crate::platform::current_platform();
    let desktop = crate::platform::desktop::detect_desktop_runtime();
    let context_menu = crate::platform::context_menu::context_menu_status();
    let native_cleaners = crate::platform::scan_current_platform_cleaners();
    Json(json!({
        "platform": platform,
        "desktop_runtime": desktop,
        "context_menu": context_menu,
        "native_cleaners": native_cleaners,
    }))
}

async fn api_platform_context_menu_get() -> Json<Value> {
    Json(
        serde_json::to_value(crate::platform::context_menu::context_menu_status())
            .unwrap_or_default(),
    )
}

#[derive(Deserialize)]
struct ContextMenuToggleReq {
    enabled: bool,
}

async fn api_platform_context_menu_set(
    Json(req): Json<ContextMenuToggleReq>,
) -> (StatusCode, Json<Value>) {
    let res = if req.enabled {
        match std::env::current_exe() {
            Ok(exe) => crate::platform::context_menu::register_context_menu(&exe),
            Err(e) => Err(format!("Failed to resolve executable path: {}", e)),
        }
    } else {
        crate::platform::context_menu::unregister_context_menu()
    };
    match res {
        Ok(status) => (
            StatusCode::OK,
            Json(serde_json::to_value(status).unwrap_or_default()),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

#[derive(Deserialize)]
struct GrowthCheckReq {
    #[serde(default)]
    threshold_gb: Option<f64>,
    #[serde(default)]
    notify: bool,
}

async fn api_platform_growth_check(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GrowthCheckReq>,
) -> Json<Value> {
    let settings = load_settings(&state.data_dir);
    let threshold = req
        .threshold_gb
        .unwrap_or(settings.tray_alert_threshold_gb as f64);
    let base_url = format!("http://{}:{}", state.host, state.port);
    let report =
        crate::platform::tray::evaluate_growth_alert(&state.data_dir, threshold, &base_url);
    let mut toast_error: Option<String> = None;
    if req.notify && report.triggered {
        if let Err(e) = crate::platform::tray::send_growth_toast(&report) {
            toast_error = Some(e);
        }
    }
    Json(json!({
        "report": report,
        "toast_sent": req.notify && report.triggered && toast_error.is_none(),
        "toast_error": toast_error,
    }))
}

async fn api_ai_config_get(State(state): State<Arc<AppState>>) -> Json<Value> {
    let cfg = crate::ai_advisor::load_ai_config(&state.data_dir);
    Json(serde_json::to_value(cfg).unwrap_or_default())
}

async fn api_ai_config_put(
    State(state): State<Arc<AppState>>,
    Json(update): Json<crate::ai_advisor::AiConfigUpdate>,
) -> (StatusCode, Json<Value>) {
    match crate::ai_advisor::save_ai_config(&state.data_dir, &update) {
        Ok(cfg) => (
            StatusCode::OK,
            Json(serde_json::to_value(cfg).unwrap_or_default()),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

#[derive(Deserialize)]
struct AiPreviewReq {
    paths: Vec<String>,
    #[serde(default)]
    question: Option<String>,
}

async fn api_ai_preview(Json(req): Json<AiPreviewReq>) -> Json<Value> {
    let preview = crate::ai_advisor::build_metadata_preview(&req.paths, req.question.as_deref());
    Json(serde_json::to_value(preview).unwrap_or_default())
}

#[derive(Deserialize)]
struct AiAnalyzeReq {
    paths: Vec<String>,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    confirmed_preview: bool,
}

async fn api_ai_analyze(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AiAnalyzeReq>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::ai_advisor::analyze_with_llm(
            &data_dir,
            &req.paths,
            req.question.as_deref(),
            req.confirmed_preview,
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

async fn api_adb_devices() -> (StatusCode, Json<Value>) {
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
struct AdbScanReq {
    serial: String,
}

async fn api_adb_scan(Json(req): Json<AdbScanReq>) -> (StatusCode, Json<Value>) {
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
struct AdbCleanReq {
    serial: String,
    paths: Vec<String>,
    #[serde(default)]
    confirm: bool,
}

async fn api_adb_clean(Json(req): Json<AdbCleanReq>) -> (StatusCode, Json<Value>) {
    match tokio::task::spawn_blocking(move || {
        crate::adb::clean_android_paths(&req.serial, &req.paths, req.confirm)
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tower::ServiceExt;

    static SERVER_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn test_app() -> (Router, Arc<AppState>) {
        let seq = SERVER_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("atlas_server_test_{}_{}", std::process::id(), seq));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let state = AppState::new_for_test("127.0.0.1".to_string(), 8742, dir);
        let router = build_router(Arc::clone(&state));
        (router, state)
    }

    #[tokio::test]
    async fn foreign_origin_on_post_returns_403() {
        let (app, state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/recycle")
            .header(header::HOST, "127.0.0.1:8742")
            .header(header::ORIGIN, "https://evil.example")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"confirmed":true,"paths":["C:\\tmp\\x"]}"#))
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert!(resp
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none());
    }

    #[tokio::test]
    async fn sec_fetch_site_cross_site_returns_403() {
        let (app, state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/bundle")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&SEC_FETCH_SITE_HEADER, "cross-site")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn bad_host_returns_403() {
        let (app, state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/bundle")
            .header(header::HOST, "evil.example:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn missing_token_returns_401() {
        let (app, _state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/inspect-path")
            .header(header::HOST, "127.0.0.1:8742")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"path":"C:\\"}"#))
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn valid_token_and_same_origin_returns_200() {
        let (app, state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/verify-paths")
            .header(header::HOST, "localhost:8742")
            .header(header::ORIGIN, "http://localhost:8742")
            .header(&SEC_FETCH_SITE_HEADER, "same-origin")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"paths":[]}"#))
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none());
    }

    #[tokio::test]
    async fn health_has_no_cors_header_even_with_foreign_origin() {
        let (app, _state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/health")
            .header(header::HOST, "127.0.0.1:8742")
            .header(header::ORIGIN, "https://evil.example")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none());
    }

    #[tokio::test]
    async fn oversized_body_exceeding_1mb_is_rejected() {
        let (app, state) = test_app();
        let oversized = vec![b'a'; MAX_REQUEST_BODY_BYTES + 1024];
        let req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/verify-paths")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(oversized))
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn index_html_injects_session_token_meta_tag() {
        let (app, state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/")
            .header(header::HOST, "127.0.0.1:8742")
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let html = String::from_utf8_lossy(&bytes);
        let expected_meta = format!(
            "<meta name=\"atlas-token\" content=\"{}\" />",
            state.session_token
        );
        assert!(
            html.contains(&expected_meta),
            "index.html should contain injected atlas-token meta tag"
        );
    }

    #[tokio::test]
    async fn execute_with_forged_item_id_is_rejected() {
        let (app, state) = test_app();

        // Create a real server-side plan first
        let plan_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/section-prompt/plan")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"section":"projects","prompt":"clean"}"#))
            .unwrap();
        let plan_resp = app.clone().oneshot(plan_req).await.unwrap();
        assert_eq!(plan_resp.status(), StatusCode::OK);
        let plan_bytes = plan_resp.into_body().collect().await.unwrap().to_bytes();
        let plan_json: Value = serde_json::from_slice(&plan_bytes).unwrap();
        let plan_id = plan_json["plan_id"].as_str().expect("plan_id returned");

        // Attempt execute with a forged item_id
        let exec_body = json!({
            "confirmed": true,
            "plan_id": plan_id,
            "item_ids": ["FORGED-999"]
        });
        let exec_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/section-prompt/execute")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(exec_body.to_string()))
            .unwrap();
        let exec_resp = app.oneshot(exec_req).await.unwrap();
        assert_eq!(exec_resp.status(), StatusCode::BAD_REQUEST);
        let err_bytes = exec_resp.into_body().collect().await.unwrap().to_bytes();
        let err_json: Value = serde_json::from_slice(&err_bytes).unwrap();
        assert!(err_json["error"]
            .as_str()
            .unwrap_or("")
            .contains("forged item_id"));
    }

    #[tokio::test]
    async fn recycle_rejects_deleting_last_copy_of_duplicate_group() {
        let (app, state) = test_app();
        let dup_dir = state.data_dir.join("dup_srv_test");
        let _ = fs::remove_dir_all(&dup_dir);
        fs::create_dir_all(&dup_dir).unwrap();

        let c1 = dup_dir.join("a.tmp");
        let c2 = dup_dir.join("b.tmp");
        fs::write(&c1, b"same").unwrap();
        fs::write(&c2, b"same").unwrap();

        crate::paths::atomic_write_json(
            &state.data_dir.join("duplicates.json"),
            &json!({
                "verified_groups": [{
                    "hash_sha256": "cafebabe00112233",
                    "files": [
                        { "name": "a.tmp", "path": c1.to_string_lossy() },
                        { "name": "b.tmp", "path": c2.to_string_lossy() }
                    ]
                }]
            }),
        )
        .unwrap();

        let body = json!({
            "confirmed": true,
            "group_hash": "cafebabe00112233",
            "paths": [c1.to_string_lossy(), c2.to_string_lossy()]
        });
        let req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/recycle")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(c1.exists() && c2.exists());

        let _ = fs::remove_dir_all(&dup_dir);
    }

    #[tokio::test]
    async fn recycle_rejects_raw_paths_without_plan_id_or_group_hash() {
        let (app, state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/recycle")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"confirmed":true,"paths":["C:\\tmp\\x"]}"#))
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn storage_stream_emits_sse_status_and_delta_events() {
        let (app, state) = test_app();
        let req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/storage/stream")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();

        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let ctype = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            ctype.contains("text/event-stream"),
            "expected text/event-stream, got {}",
            ctype
        );

        // Broadcast a live folder delta and verify it arrives on the SSE stream
        let _ = state.storage_delta_tx.send(FolderSizeDelta {
            folder: r"C:\Work".to_string(),
            delta_bytes: 4096,
            new_total_bytes: 16384,
            files_delta: 1,
            timestamp: "2026-01-01T00:00:00Z".to_string(),
        });

        let mut body = resp.into_body();
        let frame1 = body.frame().await.unwrap().unwrap();
        let text1 = String::from_utf8_lossy(frame1.data_ref().unwrap()).to_string();
        assert!(text1.contains("event: status"), "got: {}", text1);
        assert!(text1.contains("storage_deltas"), "got: {}", text1);

        let frame2 = body.frame().await.unwrap().unwrap();
        let text2 = String::from_utf8_lossy(frame2.data_ref().unwrap()).to_string();
        assert!(text2.contains("event: delta"), "got: {}", text2);
        assert!(text2.contains("4096"), "got: {}", text2);
    }

    #[tokio::test]
    async fn history_and_restore_end_to_end_via_http() {
        let (app, state) = test_app();
        let work_dir =
            std::env::temp_dir().join(format!("atlas_http_undo_e2e_{}", std::process::id()));
        let _ = fs::remove_dir_all(&work_dir);
        fs::create_dir_all(&work_dir).unwrap();

        let f1 = work_dir.join("e2e_one.txt");
        let b1 = b"HTTP E2E file one payload".to_vec();
        fs::write(&f1, &b1).unwrap();

        // 1. Plan recycle
        let plan_body = json!({
            "paths": [f1.to_string_lossy()]
        });
        let plan_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/recycle/plan")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(plan_body.to_string()))
            .unwrap();
        let plan_resp = app.clone().oneshot(plan_req).await.unwrap();
        assert_eq!(plan_resp.status(), StatusCode::OK);
        let plan_json: Value =
            serde_json::from_slice(&plan_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let plan_id = plan_json["plan_id"].as_str().unwrap().to_string();
        let item_ids: Vec<String> = plan_json["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["id"].as_str().map(str::to_string))
            .collect();
        assert_eq!(item_ids.len(), 1);

        // 2. Execute recycle
        let exec_body = json!({
            "confirmed": true,
            "plan_id": plan_id,
            "item_ids": item_ids
        });
        let exec_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/recycle")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(exec_body.to_string()))
            .unwrap();
        let exec_resp = app.clone().oneshot(exec_req).await.unwrap();
        assert_eq!(exec_resp.status(), StatusCode::OK);
        let exec_json: Value =
            serde_json::from_slice(&exec_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(exec_json["moved_count"].as_u64(), Some(1));
        assert!(!f1.exists());

        // 3. Query GET /api/history
        let hist_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/history?limit=10")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let hist_resp = app.clone().oneshot(hist_req).await.unwrap();
        assert_eq!(hist_resp.status(), StatusCode::OK);
        let hist_json: Value =
            serde_json::from_slice(&hist_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let session_id = hist_json["last_restorable_session_id"]
            .as_str()
            .expect("last_restorable_session_id present")
            .to_string();
        assert_eq!(hist_json["last_restorable_item_count"].as_u64(), Some(1));

        // 4. Restore via POST /api/restore
        let restore_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/restore")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"session_id": session_id}).to_string()))
            .unwrap();
        let restore_resp = app.oneshot(restore_req).await.unwrap();
        assert_eq!(restore_resp.status(), StatusCode::OK);
        let restore_json: Value =
            serde_json::from_slice(&restore_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(restore_json["restored_count"].as_u64(), Some(1));
        assert_eq!(restore_json["failed_count"].as_u64(), Some(0));

        assert_eq!(fs::read(&f1).unwrap(), b1);

        let _ = fs::remove_dir_all(&work_dir);
        let _ = fs::remove_dir_all(&state.data_dir);
    }

    #[tokio::test]
    async fn settings_and_duplicate_ignore_endpoints_require_token_and_persist() {
        let (app, state) = test_app();

        // Missing token -> 401
        let unauth_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/settings")
            .header(header::HOST, "127.0.0.1:8742")
            .body(Body::empty())
            .unwrap();
        let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // PUT /api/settings with token -> 200 and persisted
        let put_body = json!({
            "exclusions": ["*.bak", "D:\\KeepThis"],
            "min_project_age_days": 21,
            "ignored_duplicate_groups": [],
            "font_scale": 125,
            "reduced_motion": true
        });
        let put_req = HttpRequest::builder()
            .method(Method::PUT)
            .uri("/api/settings")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(put_body.to_string()))
            .unwrap();
        let put_resp = app.clone().oneshot(put_req).await.unwrap();
        assert_eq!(put_resp.status(), StatusCode::OK);
        let put_bytes = put_resp.into_body().collect().await.unwrap().to_bytes();
        let put_json: Value = serde_json::from_slice(&put_bytes).unwrap();
        assert_eq!(put_json["font_scale"], 125);
        assert_eq!(put_json["min_project_age_days"], 21);

        // POST /api/duplicates/ignore -> persists hash
        let ign_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/duplicates/ignore")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"hash_sha256":"abc12345"}"#))
            .unwrap();
        let ign_resp = app.clone().oneshot(ign_req).await.unwrap();
        assert_eq!(ign_resp.status(), StatusCode::OK);
        let ign_bytes = ign_resp.into_body().collect().await.unwrap().to_bytes();
        let ign_json: Value = serde_json::from_slice(&ign_bytes).unwrap();
        assert_eq!(ign_json["ignored_duplicate_groups"], json!(["abc12345"]));

        // GET /api/settings reflects both
        let get_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/settings")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let get_resp = app.oneshot(get_req).await.unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let get_bytes = get_resp.into_body().collect().await.unwrap().to_bytes();
        let get_json: Value = serde_json::from_slice(&get_bytes).unwrap();
        assert_eq!(get_json["font_scale"], 125);
        assert_eq!(get_json["ignored_duplicate_groups"], json!(["abc12345"]));
    }

    #[tokio::test]
    async fn ws9_startup_and_leftovers_endpoints_enforce_auth_and_confirmation() {
        let (app, state) = test_app();

        // Missing token on GET /api/startup -> 401
        let unauth_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/startup")
            .header(header::HOST, "127.0.0.1:8742")
            .body(Body::empty())
            .unwrap();
        let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // Foreign Origin on POST /api/startup/toggle -> 403
        let foreign_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/startup/toggle")
            .header(header::HOST, "127.0.0.1:8742")
            .header(header::ORIGIN, "https://evil.example")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"scope":"HKCU","name":"Fake","enable":false}"#,
            ))
            .unwrap();
        let foreign_resp = app.clone().oneshot(foreign_req).await.unwrap();
        assert_eq!(foreign_resp.status(), StatusCode::FORBIDDEN);

        // POST /api/apps/leftovers/reg-remove without confirmed:true -> 400
        let unconfirmed_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/apps/leftovers/reg-remove")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"hive":"HKCU","subkey":"NonExistent"}"#))
            .unwrap();
        let unconfirmed_resp = app.clone().oneshot(unconfirmed_req).await.unwrap();
        assert_eq!(unconfirmed_resp.status(), StatusCode::BAD_REQUEST);

        // POST /api/apps/leftovers/reg-export with traversal subkey -> 400
        let bad_subkey_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/apps/leftovers/reg-export")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"hive":"HKCU","subkey":"..\\Run"}"#))
            .unwrap();
        let bad_subkey_resp = app.oneshot(bad_subkey_req).await.unwrap();
        assert_eq!(bad_subkey_resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn snapshots_diff_endpoint_requires_token_and_returns_growth() {
        let (app, state) = test_app();

        // Missing token -> 401
        let unauth_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/snapshots/diff?baseline=last_scan")
            .header(header::HOST, "127.0.0.1:8742")
            .body(Body::empty())
            .unwrap();
        let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // Invalid baseline -> 400
        let bad_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/snapshots/diff?baseline=invalid")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let bad_resp = app.clone().oneshot(bad_req).await.unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // Write two temp snapshots into state.data_dir/snapshots/
        let now = Utc::now();
        let mb = 1024 * 1024u64;
        crate::snapshots::save_snapshot_from_entries(
            &state.data_dir,
            vec![
                (r"C:\".to_string(), 1000 * mb, 100),
                (r"C:\Users\Test\Downloads".to_string(), 200 * mb, 20),
            ],
            now - chrono::Duration::days(7),
        )
        .unwrap();
        crate::snapshots::save_snapshot_from_entries(
            &state.data_dir,
            vec![
                (r"C:\".to_string(), 1600 * mb, 130),
                (r"C:\Users\Test\Downloads".to_string(), 800 * mb, 50),
            ],
            now,
        )
        .unwrap();

        let ok_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/snapshots/diff?baseline=last_week")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let ok_resp = app.oneshot(ok_req).await.unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let ok_bytes = ok_resp.into_body().collect().await.unwrap().to_bytes();
        let ok_json: Value = serde_json::from_slice(&ok_bytes).unwrap();
        assert_eq!(ok_json["available"], true);
        assert_eq!(ok_json["baseline"], "last_week");
        assert_eq!(ok_json["entries"][0]["path"], r"C:\Users\Test\Downloads");
        assert_eq!(ok_json["entries"][0]["delta_bytes"], 600 * mb);
    }

    #[tokio::test]
    async fn cleaners_routes_enforce_auth_and_two_step_compress_flow() {
        let data_dir =
            std::env::temp_dir().join(format!("atlas_cleaners_route_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&data_dir);
        fs::create_dir_all(&data_dir).unwrap();

        let state = AppState::new_for_test("127.0.0.1".to_string(), 8742, data_dir.clone());
        let app = build_router(Arc::clone(&state));

        // 1. Missing token on /api/cleaners/scan -> 401
        let unauth_req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/cleaners/scan?category=pro_apps")
            .header(header::HOST, "127.0.0.1:8742")
            .body(Body::empty())
            .unwrap();
        let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // 2. Protected root rejected on /api/cleaners/compress/preview -> 400
        let prot_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/cleaners/compress/preview")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"path":"C:\\Windows"}"#))
            .unwrap();
        let prot_resp = app.clone().oneshot(prot_req).await.unwrap();
        assert_eq!(prot_resp.status(), StatusCode::BAD_REQUEST);

        // 3. Temp dir preview returns plan_id + command_preview
        let cold_dir = data_dir.join("cold_archive");
        fs::create_dir_all(&cold_dir).unwrap();
        fs::write(cold_dir.join("sample.txt"), "hello world\n".repeat(1000)).unwrap();

        let prev_body = json!({
            "path": cold_dir.to_string_lossy().to_string(),
            "min_age_days": 0
        });
        let prev_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/cleaners/compress/preview")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(prev_body.to_string()))
            .unwrap();
        let prev_resp = app.clone().oneshot(prev_req).await.unwrap();
        assert_eq!(prev_resp.status(), StatusCode::OK);
        let prev_bytes = prev_resp.into_body().collect().await.unwrap().to_bytes();
        let prev_json: Value = serde_json::from_slice(&prev_bytes).unwrap();
        let plan_id = prev_json["plan_id"].as_str().expect("plan_id").to_string();
        assert!(prev_json["preview"]["command_preview"]
            .as_str()
            .unwrap_or("")
            .contains("/EXE:LZX"));

        // 4. Execute without confirmed: true -> 400
        let unconf_body = json!({
            "confirmed": false,
            "plan_id": plan_id,
            "item_ids": ["CMP-1"]
        });
        let unconf_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/cleaners/compress/execute")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(unconf_body.to_string()))
            .unwrap();
        let unconf_resp = app.oneshot(unconf_req).await.unwrap();
        assert_eq!(unconf_resp.status(), StatusCode::BAD_REQUEST);

        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn disk_throughput_delta_handles_normal_initial_zero_and_wraparound() {
        let mb = 1_048_576u64;
        // Initial sample (prev = None) -> (0.0, 0.0)
        assert_eq!(
            compute_disk_throughput_mb_s(None, Some((10 * mb, 5 * mb)), 1.0),
            (0.0, 0.0)
        );
        // Unavailable counter (curr = None) -> (0.0, 0.0)
        assert_eq!(
            compute_disk_throughput_mb_s(Some((10 * mb, 5 * mb)), None, 1.0),
            (0.0, 0.0)
        );
        // Zero / negative dt -> (0.0, 0.0)
        assert_eq!(
            compute_disk_throughput_mb_s(Some((0, 0)), Some((10 * mb, 5 * mb)), 0.0),
            (0.0, 0.0)
        );
        // Normal delta: 20 MB read, 10 MB write over 2.0s -> (10.0, 5.0) MB/s
        assert_eq!(
            compute_disk_throughput_mb_s(Some((100 * mb, 50 * mb)), Some((120 * mb, 60 * mb)), 2.0),
            (10.0, 5.0)
        );
        // Counter wraparound / reset (curr < prev) -> safely clamps to 0.0
        assert_eq!(
            compute_disk_throughput_mb_s(Some((500 * mb, 300 * mb)), Some((10 * mb, 5 * mb)), 1.0),
            (0.0, 0.0)
        );
    }

    #[tokio::test]
    async fn storage_stream_broadcasts_folder_deltas_with_token_auth() {
        let data_dir =
            std::env::temp_dir().join(format!("atlas_sse_delta_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&data_dir);
        fs::create_dir_all(&data_dir).unwrap();

        let state = AppState::new_for_test("127.0.0.1".to_string(), 8742, data_dir.clone());
        let mut rx = state.storage_delta_tx.subscribe();
        let sent = broadcast_folder_deltas(
            &state.storage_delta_tx,
            vec![FolderSizeDelta {
                folder: r"C:\Work".to_string(),
                delta_bytes: 4096,
                new_total_bytes: 8192,
                files_delta: 1,
                timestamp: Utc::now().to_rfc3339(),
            }],
        );
        assert_eq!(sent, 1);
        let received = rx.recv().await.expect("delta received");
        assert_eq!(received.folder, r"C:\Work");
        assert_eq!(received.delta_bytes, 4096);

        let _ = fs::remove_dir_all(&data_dir);
    }

    #[tokio::test]
    async fn danger_mode_enforces_opt_in_phrase_system_protection_and_audit_log() {
        let work_dir =
            std::env::temp_dir().join(format!("atlas_danger_mode_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&work_dir);
        let data_dir = work_dir.join("atlas_data");
        fs::create_dir_all(&data_dir).unwrap();

        let victim = work_dir.join("oversized_temp.bin");
        fs::write(&victim, b"danger mode test payload").unwrap();

        let state = AppState::new_for_test("127.0.0.1".to_string(), 8742, data_dir.clone());
        let app = build_router(Arc::clone(&state));

        // 1. Disabled by default -> 403 FORBIDDEN
        let disabled_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/danger/delete")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "confirmed": true,
                    "confirmation_phrase": "PERMANENT DELETE 1 FILES",
                    "paths": [victim.to_string_lossy().to_string()]
                })
                .to_string(),
            ))
            .unwrap();
        let resp1 = app.clone().oneshot(disabled_req).await.unwrap();
        assert_eq!(resp1.status(), StatusCode::FORBIDDEN);
        assert!(victim.exists());

        // 2. Enable Danger Mode explicitly in Settings
        let mut s = load_settings(&data_dir);
        s.danger_mode_enabled = true;
        save_settings(&data_dir, &s).unwrap();

        // 3. Wrong typed phrase -> 400 BAD_REQUEST
        let bad_phrase_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/danger/delete")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "confirmed": true,
                    "confirmation_phrase": "delete it",
                    "paths": [victim.to_string_lossy().to_string()]
                })
                .to_string(),
            ))
            .unwrap();
        let resp2 = app.clone().oneshot(bad_phrase_req).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::BAD_REQUEST);
        assert!(victim.exists());

        // 4. Exact phrase with C:\Windows + temp file: C:\Windows MUST still be blocked,
        //    temp file deleted, and both logged in journal.jsonl with irreversible=true!
        let ok_req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/danger/delete")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "confirmed": true,
                    "confirmation_phrase": "PERMANENT DELETE 2 FILES",
                    "paths": [r"C:\Windows", victim.to_string_lossy().to_string()],
                    "reason": "Exceeds Recycle Bin quota"
                })
                .to_string(),
            ))
            .unwrap();
        let resp3 = app.oneshot(ok_req).await.unwrap();
        assert_eq!(resp3.status(), StatusCode::OK);
        let bytes3 = resp3.into_body().collect().await.unwrap().to_bytes();
        let json3: Value = serde_json::from_slice(&bytes3).unwrap();
        assert_eq!(json3["deleted_count"], 1);
        assert_eq!(json3["failed_count"], 1);
        assert_eq!(json3["irreversible"], true);
        assert!(!victim.exists());

        // Verify journal.jsonl contains irreversible audit marker and reason
        let j_raw = fs::read_to_string(data_dir.join("journal.jsonl")).unwrap();
        assert!(j_raw.contains("\"action_kind\":\"permanent_delete\""));
        assert!(j_raw.contains("\"irreversible\":true"));
        assert!(j_raw.contains("Exceeds Recycle Bin quota"));

        let _ = fs::remove_dir_all(&work_dir);
    }

    #[test]
    fn rescan_all_gating_respects_advanced_mode_and_full_override() {
        assert!(!should_run_full_rescan_all(false, None));
        assert!(!should_run_full_rescan_all(false, Some(false)));
        assert!(should_run_full_rescan_all(false, Some(true)));
        assert!(should_run_full_rescan_all(true, None));
        assert!(should_run_full_rescan_all(true, Some(false)));
        assert!(should_run_full_rescan_all(true, Some(true)));
    }

    #[tokio::test]
    async fn api_overview_returns_compact_first_paint_payload() {
        let (app, state) = test_app();
        fs::write(
            state.data_dir.join("summary.json"),
            json!({
                "generated_at": "2026-01-01T00:00:00Z",
                "machine_name": "TEST-PC",
                "kpis": { "total_capacity_gb": 500.0 }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            state.data_dir.join("storage.json"),
            json!({
                "generated_at": "2026-01-01T00:00:00Z",
                "summary": {
                    "drives_scanned": 1,
                    "total_capacity_gb": 500.0,
                    "total_used_gb": 200.0,
                    "total_free_gb": 300.0,
                    "total_scanned_gb": 180.0,
                    "total_files_inspected": 1234,
                    "total_dirs_inspected": 56
                },
                "drives": [{ "drive": "C:\\", "total_gb": 500.0, "used_gb": 200.0, "free_gb": 300.0 }],
                "largest_files": [{ "path": "C:\\big.bin", "size_mb": 1024.0 }],
                "largest_dirs": [{ "path": "C:\\Games", "size_gb": 50.0 }]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            state.data_dir.join("duplicates.json"),
            json!({
                "generated_at": "2026-01-01T00:00:00Z",
                "summary": {
                    "verified_groups_count": 12,
                    "total_recoverable_bytes": 536_870_912u64,
                    "duplicate_folder_groups_count": 3
                },
                "verified_groups": []
            })
            .to_string(),
        )
        .unwrap();

        let req = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/overview")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert!(
            bytes.len() < 15_360,
            "overview payload should stay <15 KB, got {} bytes",
            bytes.len()
        );
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        for key in [
            "summary",
            "storage_summary",
            "duplicates_summary",
            "cleanup_summary",
            "hardware_summary",
            "os_summary",
            "security_summary",
            "performance_summary",
            "settings",
            "scan_state",
        ] {
            assert!(body.get(key).is_some(), "missing overview key '{}'", key);
        }
        assert_eq!(body["storage_summary"]["counts"]["drives"], 1);
        assert_eq!(body["storage_summary"]["counts"]["largest_files"], 1);
        assert_eq!(body["duplicates_summary"]["group_count"], 12);
        assert_eq!(
            body["duplicates_summary"]["total_wasted_bytes"],
            536_870_912u64
        );
        assert_eq!(body["settings"]["advanced_mode"], false);
        let _ = fs::remove_dir_all(&state.data_dir);
    }

    #[tokio::test]
    async fn api_data_supports_pagination_filters_and_cache_invalidation() {
        let (app, state) = test_app();
        let storage_path = state.data_dir.join("storage.json");
        fs::write(
            &storage_path,
            json!({
                "generated_at": "2026-01-01T00:00:00Z",
                "summary": { "drives_scanned": 1 },
                "largest_files": [
                    { "path": "C:\\Videos\\movie.mp4", "name": "movie.mp4", "ext": ".mp4", "size_mb": 800.0 },
                    { "path": "C:\\Logs\\debug.log", "name": "debug.log", "ext": ".log", "size_mb": 50.0 },
                    { "path": "C:\\Videos\\clip.mp4", "name": "clip.mp4", "ext": ".mp4", "size_mb": 200.0 }
                ],
                "largest_dirs": [
                    { "path": "C:\\Videos", "size_mb": 1000.0 },
                    { "path": "C:\\Logs", "size_mb": 50.0 }
                ]
            })
            .to_string(),
        )
        .unwrap();

        // 1. No query params -> full backward-compatible JSON + populates cache
        let req_full = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/data/storage")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp_full = app.clone().oneshot(req_full).await.unwrap();
        assert_eq!(resp_full.status(), StatusCode::OK);
        let full_json: Value =
            serde_json::from_slice(&resp_full.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(full_json["largest_files"].as_array().unwrap().len(), 3);
        assert!(state.dataset_cache.contains_key("storage"));

        // 2. Paginated + filtered query (ext=mp4, min_mb=100, sort=size_desc, limit=1, offset=1)
        let req_page = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/data/storage?ext=mp4&min_mb=100&sort=size_desc&offset=1&limit=1")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp_page = app.clone().oneshot(req_page).await.unwrap();
        assert_eq!(resp_page.status(), StatusCode::OK);
        let page_json: Value =
            serde_json::from_slice(&resp_page.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(page_json["total"], 2);
        assert_eq!(page_json["offset"], 1);
        assert_eq!(page_json["limit"], 1);
        assert_eq!(page_json["has_more"], false);
        assert_eq!(page_json["items"].as_array().unwrap().len(), 1);
        assert_eq!(page_json["items"][0]["name"], "clip.mp4");

        // 3. Section switch (largest_dirs) + substring search (q=vid)
        let req_sec = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/data/storage?section=largest_dirs&q=vid")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp_sec = app.clone().oneshot(req_sec).await.unwrap();
        let sec_json: Value =
            serde_json::from_slice(&resp_sec.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(sec_json["section"], "largest_dirs");
        assert_eq!(sec_json["total"], 1);
        assert_eq!(sec_json["items"][0]["path"], "C:\\Videos");

        // 4. Cache invalidation when storage.json changes on disk (e.g. after recycle/rescan)
        fs::write(
            &storage_path,
            json!({
                "generated_at": "2026-01-02T00:00:00Z",
                "summary": { "drives_scanned": 1 },
                "largest_files": [
                    { "path": "C:\\Videos\\clip.mp4", "name": "clip.mp4", "ext": ".mp4", "size_mb": 200.0 }
                ],
                "largest_dirs": []
            })
            .to_string(),
        )
        .unwrap();
        let req_after = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/data/storage?limit=10")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp_after = app.oneshot(req_after).await.unwrap();
        let after_json: Value =
            serde_json::from_slice(&resp_after.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(after_json["generated_at"], "2026-01-02T00:00:00Z");
        assert_eq!(after_json["total"], 1);

        let _ = fs::remove_dir_all(&state.data_dir);
    }

    #[tokio::test]
    async fn api_index_children_uses_volume_index_and_falls_back_to_live_fs() {
        let (app, state) = test_app();

        // 1. Live FS fallback when no VolumeIndex exists
        let live_dir = state.data_dir.join("live_probe");
        let sub_dir = live_dir.join("sub");
        fs::create_dir_all(&sub_dir).unwrap();
        fs::write(live_dir.join("small.txt"), vec![b'a'; 128]).unwrap();
        fs::write(live_dir.join("large.bin"), vec![b'b'; 4096]).unwrap();

        let encoded_live = live_dir.to_string_lossy().replace('\\', "%5C");
        let req_live = HttpRequest::builder()
            .method(Method::GET)
            .uri(format!("/api/index/children?path={}&limit=10", encoded_live))
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp_live = app.clone().oneshot(req_live).await.unwrap();
        assert_eq!(resp_live.status(), StatusCode::OK);
        let live_json: Value =
            serde_json::from_slice(&resp_live.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(live_json["source"], "live_fs");
        let live_children = live_json["children"].as_array().unwrap();
        assert_eq!(live_children.len(), 3);
        assert_eq!(live_children[0]["name"], "large.bin");
        assert_eq!(live_children[0]["size_bytes"], 4096);

        // 2. VolumeIndex LZ4 index backed query (aggregates subfolder sizes & sorts descending)
        let mut entries = std::collections::HashMap::new();
        entries.insert(
            10u64,
            crate::index::IndexedEntry {
                frn: 10,
                parent_frn: 5,
                name: "Work".to_string(),
                path: r"Z:\Work".to_string(),
                is_dir: true,
                attributes: 0x10,
                allocated_size: 0,
                mtime: 1_700_000_000,
                ctime: 1_700_000_000,
                in_recycle_bin: false,
            },
        );
        entries.insert(
            11u64,
            crate::index::IndexedEntry {
                frn: 11,
                parent_frn: 10,
                name: "a.bin".to_string(),
                path: r"Z:\Work\Nested\a.bin".to_string(),
                is_dir: false,
                attributes: 0x20,
                allocated_size: 10_000_000,
                mtime: 1_700_000_100,
                ctime: 1_700_000_000,
                in_recycle_bin: false,
            },
        );
        entries.insert(
            12u64,
            crate::index::IndexedEntry {
                frn: 12,
                parent_frn: 5,
                name: "readme.txt".to_string(),
                path: r"Z:\readme.txt".to_string(),
                is_dir: false,
                attributes: 0x20,
                allocated_size: 2_000,
                mtime: 1_700_000_050,
                ctime: 1_700_000_000,
                in_recycle_bin: false,
            },
        );
        let vol = VolumeIndex {
            version: 1,
            volume_serial: 0x1234_5678,
            journal_id: 99,
            last_usn: 500,
            drive_root: r"Z:\".to_string(),
            updated_at_unix: 1_700_000_100,
            entries,
        };
        vol.save(&state.data_dir).unwrap();

        let req_idx = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/index/children?path=Z:%5C&limit=10")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp_idx = app.oneshot(req_idx).await.unwrap();
        assert_eq!(resp_idx.status(), StatusCode::OK);
        let idx_json: Value =
            serde_json::from_slice(&resp_idx.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(idx_json["source"], "volume_index");
        assert_eq!(idx_json["total"], 2);
        let idx_children = idx_json["children"].as_array().unwrap();
        assert_eq!(idx_children[0]["name"], "Work");
        assert_eq!(idx_children[0]["is_dir"], true);
        assert_eq!(idx_children[0]["size_bytes"], 10_000_000);
        assert_eq!(idx_children[0]["file_count"], 1);
        assert_eq!(idx_children[1]["name"], "readme.txt");
        assert_eq!(idx_children[1]["size_bytes"], 2_000);

        let _ = fs::remove_dir_all(&state.data_dir);
    }

    #[tokio::test]
    async fn api_bundle_scope_simple_returns_only_simple_datasets() {
        let (app, state) = test_app();
        let req_simple = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/bundle?scope=simple")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp_simple = app.clone().oneshot(req_simple).await.unwrap();
        assert_eq!(resp_simple.status(), StatusCode::OK);
        let simple_json: Value =
            serde_json::from_slice(&resp_simple.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let simple_obj = simple_json.as_object().unwrap();
        assert_eq!(simple_obj.len(), SIMPLE_DATASETS.len());
        for ds in SIMPLE_DATASETS {
            assert!(simple_obj.contains_key(*ds), "missing simple dataset {}", ds);
        }
        assert!(!simple_obj.contains_key("git_repos"));
        assert!(!simple_obj.contains_key("tools_registry"));

        let req_all = HttpRequest::builder()
            .method(Method::GET)
            .uri("/api/bundle")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::empty())
            .unwrap();
        let resp_all = app.oneshot(req_all).await.unwrap();
        assert_eq!(resp_all.status(), StatusCode::OK);
        let all_json: Value =
            serde_json::from_slice(&resp_all.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(all_json.as_object().unwrap().len(), DATASETS.len());

        let _ = fs::remove_dir_all(&state.data_dir);
    }
}
