use crate::action::{build_section_plan, execute_plan_items, recycle_paths, PlannedItem};
use crate::collectors::{
    collect_classify_and_plan, collect_git_and_dev, collect_software_and_security,
    collect_system_full, collect_tools_registry, query_nvidia_smi_live,
};
use crate::paths::safe_read_json;
use crate::scanner::run_storage_scan;
use crate::sync::sync_after_recycle;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, Method, StatusCode, Uri};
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
use sysinfo::{Networks, System};
use tower_http::cors::{Any, CorsLayer};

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
    pub scan_state: Mutex<ScanState>,
    telemetry: Mutex<LiveTelemetryState>,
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
            scan_state: Mutex::new(ScanState::default()),
            telemetry: Mutex::new(LiveTelemetryState {
                sys,
                networks,
                last_tick: Instant::now(),
            }),
        })
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE]);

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
        .layer(cors)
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

        let (net_rx, net_tx): (u64, u64) = tel
            .networks
            .iter()
            .fold((0u64, 0u64), |(rx, tx), (_, d)| (rx + d.received(), tx + d.transmitted()));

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
        st.log_tail = vec![format!(
            "Starting native Rust read-only rescan: {}...",
            cat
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
            "storage" => run_storage_scan(&data_dir, &push_log)
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "git" => collect_git_and_dev(&data_dir, &push_log)
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "software" => collect_software_and_security(&data_dir, &push_log)
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "classify" => collect_classify_and_plan(&data_dir, &push_log),
            "all" => collect_tools_registry(&data_dir, &push_log)
                .and_then(|_| collect_system_full(&data_dir, &push_log))
                .and_then(|_| run_storage_scan(&data_dir, &push_log))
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

async fn serve_embedded_spa(uri: Uri) -> Response {
    let req_path = uri.path().trim_start_matches('/');
    let candidate = if req_path.is_empty() {
        "index.html"
    } else {
        req_path
    };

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

    // SPA fallback to index.html
    if let Some(index) = DashboardAssets::get("index.html") {
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8".to_string())],
            index.data.into_owned(),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(json!({"message": "ATLAS API running (dashboard assets not embedded)."})),
    )
        .into_response()
}
