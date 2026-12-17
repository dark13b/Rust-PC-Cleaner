use super::{round_dp, AppState};
use crate::action::{
    build_recycle_plan_for_paths_with_data_dir, build_section_plan_with_store,
    execute_plan_items_with_journal, expected_danger_confirmation_phrase,
    permanent_delete_paths_with_journal, recycle_paths_with_journal,
    validate_duplicate_group_recycle, verify_danger_confirmation_phrase,
};
use crate::settings::{
    ignore_duplicate_group, load_settings, save_settings, unignore_duplicate_group, AtlasSettings,
};
use crate::sync::sync_after_recycle;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
pub(super) fn system_time_to_iso(st: Result<SystemTime, std::io::Error>) -> String {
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

pub(super) async fn api_inspect_path(Json(payload): Json<Value>) -> (StatusCode, Json<Value>) {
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

pub(super) async fn api_verify_paths(Json(payload): Json<Value>) -> Json<Value> {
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
pub(super) struct RecyclePlanRequest {
    paths: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct ExecutePlanRequest {
    pub(super) confirmed: Option<bool>,
    pub(super) plan_id: String,
    pub(super) item_ids: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct RecycleRequest {
    confirmed: Option<bool>,
    plan_id: Option<String>,
    item_ids: Option<Vec<String>>,
    group_hash: Option<String>,
    paths: Option<Vec<String>>,
}

pub(super) async fn api_recycle_plan(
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

pub(super) fn resolve_plan_items_from_store(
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
pub(super) struct DangerDeleteRequest {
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
pub(super) async fn api_danger_delete(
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

pub(super) async fn api_recycle(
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
pub(super) struct DuplicateIgnoreRequest {
    hash_sha256: String,
}

pub(super) async fn api_get_settings(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let settings = tokio::task::spawn_blocking(move || load_settings(&data_dir))
        .await
        .unwrap_or_default();
    Json(serde_json::to_value(settings).unwrap_or_else(|_| json!({})))
}

pub(super) async fn api_put_settings(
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

pub(super) async fn api_duplicates_ignore(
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

pub(super) async fn api_duplicates_unignore(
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

pub(super) async fn api_section_prompt_plan(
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

pub(super) async fn api_section_prompt_execute(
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
pub(super) struct HistoryQuery {
    limit: Option<usize>,
}

#[derive(Deserialize)]
pub(super) struct SnapshotsDiffQuery {
    baseline: Option<String>,
}

pub(super) async fn api_snapshots_diff(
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
pub(super) struct RestoreRequest {
    session_id: Option<String>,
    item_ids: Option<Vec<String>>,
}

pub(super) async fn api_history(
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

pub(super) async fn api_restore(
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
