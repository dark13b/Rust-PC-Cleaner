use crate::action::{build_section_plan, execute_plan_items, recycle_paths, PlannedItem};
use crate::collectors::{
    collect_classify_and_plan, collect_git_and_dev, collect_software_and_security,
    collect_system_full, collect_tools_registry, query_nvidia_smi_live,
};
use crate::paths::safe_read_json;
use crate::scanner::run_storage_scan;
use crate::sync::sync_after_recycle;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Request, State};
use axum::http::{header, HeaderName, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use rust_embed::RustEmbed;
use serde::Serialize;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use sysinfo::{Networks, System};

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
    last_tick: Instant,
}

pub struct AppState {
    pub host: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub session_token: String,
    pub scan_state: Mutex<ScanState>,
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
        Arc::new(Self {
            host,
            port,
            data_dir,
            session_token: generate_session_token(),
            scan_state: Mutex::new(ScanState::default()),
            telemetry: Mutex::new(LiveTelemetryState {
                sys,
                networks,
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
        .route("/api/bundle", get(api_bundle))
        .route("/api/data/{name}", get(api_data))
        .route("/api/rescan/status", get(api_rescan_status))
        .route("/api/rescan/{category}", post(api_rescan_trigger))
        .route("/api/inspect-path", post(api_inspect_path))
        .route("/api/verify-paths", post(api_verify_paths))
        .route("/api/recycle", post(api_recycle))
        .route("/api/section-prompt/plan", post(api_section_prompt_plan))
        .route(
            "/api/section-prompt/execute",
            post(api_section_prompt_execute),
        )
        .route("/api/open-folder", post(api_open_folder))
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
            "disk_read_mb_s": 0.0,
            "disk_write_mb_s": 0.0,
            "net_recv_mb_s": recv_mb_s,
            "net_sent_mb_s": sent_mb_s,
            "gpu": gpu,
        })
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(res)
}

async fn api_bundle(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let bundle = tokio::task::spawn_blocking(move || {
        let mut map = serde_json::Map::with_capacity(DATASETS.len());
        for ds in DATASETS {
            let fp = data_dir.join(format!("{}.json", ds));
            let val = safe_read_json(&fp).unwrap_or_else(|| json!({}));
            map.insert((*ds).to_string(), val);
        }
        Value::Object(map)
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(bundle)
}

async fn api_data(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    let clean = name.trim_matches('/');
    if !DATASETS.contains(&clean) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Unknown dataset"})),
        );
    }
    let fp = state.data_dir.join(format!("{}.json", clean));
    match safe_read_json(&fp) {
        Some(v) => (StatusCode::OK, Json(v)),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Dataset not yet generated"})),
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

async fn api_rescan_trigger(
    State(state): State<Arc<AppState>>,
    AxumPath(category): AxumPath<String>,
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
        st.log_tail = vec![format!("Starting native Rust read-only rescan: {}...", cat)];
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
            "all" => collect_tools_registry(&data_dir, &push_log)
                .and_then(|_| collect_system_full(&data_dir, &push_log))
                .and_then(|_| run_storage_scan(&data_dir, push_log))
                .and_then(|_| collect_git_and_dev(&data_dir, &push_log))
                .and_then(|_| collect_software_and_security(&data_dir, &push_log))
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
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
        Json(json!({"started": true, "category": cat})),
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

async fn api_recycle(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Value>,
) -> (StatusCode, Json<Value>) {
    if payload["confirmed"].as_bool() != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required"})),
        );
    }
    let paths: Vec<String> = payload["paths"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(100)
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if paths.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "No paths provided"})),
        );
    }

    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut out = recycle_paths(&paths);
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

    (StatusCode::OK, Json(res))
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

    let res = tokio::task::spawn_blocking(move || build_section_plan(&data_dir, &section, &prompt))
        .await
        .unwrap_or_else(|_| json!({"error": "Planner failed"}));
    Json(res)
}

async fn api_section_prompt_execute(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Value>,
) -> (StatusCode, Json<Value>) {
    if payload["confirmed"].as_bool() != Some(true) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Explicit user confirmation required"})),
        );
    }
    let items: Vec<PlannedItem> = match serde_json::from_value(payload["items"].clone()) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": "Invalid or missing items"})),
            )
        }
    };
    if items.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "No items selected"})),
        );
    }

    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut exec_res = execute_plan_items(items);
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

async fn serve_embedded_spa(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let req_path = uri.path().trim_start_matches('/');
    let candidate = if req_path.is_empty() {
        "index.html"
    } else {
        req_path
    };

    if candidate != "index.html" {
        if let Some(asset) = DashboardAssets::get(candidate) {
            let mime = mime_guess::from_path(candidate)
                .first_or_octet_stream()
                .to_string();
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_app() -> (Router, Arc<AppState>) {
        let dir = std::env::temp_dir().join(format!("atlas_server_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let state = AppState::new("127.0.0.1".to_string(), 8742, dir);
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
}
