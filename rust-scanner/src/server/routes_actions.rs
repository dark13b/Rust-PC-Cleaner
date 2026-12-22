use super::{round_dp, AppState};
use crate::action::{
    build_danger_delete_plan, build_duplicate_recycle_plan,
    build_recycle_plan_for_paths_with_data_dir, build_section_plan_with_store,
    execute_approved_danger_delete, execute_approved_selection, ApprovedSelection, PlanRoute,
    MAX_DANGER_PLAN_PATHS,
};
use crate::settings::{
    ignore_duplicate_group, load_settings, save_settings, unignore_duplicate_group, AtlasSettings,
};
use crate::sync::sync_after_recycle;
use axum::extract::{Path as AxumPath, Query, State};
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
    let p_win = crate::safety::to_win32_path(p);
    let meta = match fs::symlink_metadata(&p_win) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return json!({
                "path": target,
                "exists": false,
                "note": "File or folder no longer exists on disk (already deleted or moved).",
            });
        }
        Err(e) => return json!({"path": target, "exists": false, "error": e.to_string()}),
    };
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| target.to_string());
    let parent = p
        .parent()
        .filter(|par| *par != p)
        .map(|par| par.to_string_lossy().to_string());

    // Never follow symlinks, NTFS directory junctions, or cloud reparse points (#7 item 7).
    if crate::platform::is_reparse_or_symlink(&meta) {
        return json!({
            "path": target,
            "name": name,
            "parent": parent,
            "exists": true,
            "is_dir": false,
            "is_reparse_point": true,
            "size_bytes": 0,
            "size_mb": 0.0,
            "mtime": system_time_to_iso(meta.modified()),
            "ctime": system_time_to_iso(meta.created()),
            "note": "Symlink or reparse point (not followed for safety).",
            "children": [],
        });
    }

    let is_dir = meta.is_dir();
    let mut children: Vec<Value> = Vec::new();
    if is_dir {
        if let Ok(rd) = fs::read_dir(&p_win) {
            for entry in rd.flatten().take(80) {
                let child_path = p.join(entry.file_name());
                let Ok(em) = fs::symlink_metadata(crate::safety::to_win32_path(&child_path)) else {
                    continue;
                };
                if crate::platform::is_reparse_or_symlink(&em) {
                    children.push(json!({
                        "name": entry.file_name().to_string_lossy().to_string(),
                        "path": child_path.to_string_lossy().to_string(),
                        "is_dir": false,
                        "is_reparse_point": true,
                        "size_bytes": 0,
                        "mtime": system_time_to_iso(em.modified()),
                    }));
                    continue;
                }
                let c_is_dir = em.is_dir();
                children.push(json!({
                    "name": entry.file_name().to_string_lossy().to_string(),
                    "path": child_path.to_string_lossy().to_string(),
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

    let locked_by = if is_dir {
        Vec::new()
    } else {
        crate::platform::file_locks::inspect_locking_processes(p)
    };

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
        "locked_by": locked_by,
    })
}

pub(super) async fn api_inspect_path(Json(payload): Json<Value>) -> (StatusCode, Json<Value>) {
    let raw = payload["path"].as_str().unwrap_or("");
    let target = match super::validate_local_fs_path(raw) {
        Ok(p) => p,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
        }
    };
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
            // Never probe UNC/network or Win32 device paths (prevents outbound SMB/NTLM leak & thread hangs).
            let ex = super::validate_local_fs_path(&p)
                .map(|clean| crate::safety::to_win32_path(Path::new(&clean)).exists())
                .unwrap_or(false);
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
    group_hash: Option<String>,
    #[serde(default)]
    duplicate_only: bool,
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
    if req.paths.len() > 500 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Too many paths in a single recycle plan (max 500)"})),
        );
    }
    let paths = req.paths;
    let data_dir = state.data_dir.clone();
    let Ok((stored, body)) = tokio::task::spawn_blocking(move || {
        if req.duplicate_only || req.group_hash.is_some() {
            build_duplicate_recycle_plan(&data_dir, &paths, req.group_hash.as_deref())
        } else {
            build_recycle_plan_for_paths_with_data_dir(&paths, Some(&data_dir))
        }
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

pub(super) fn resolve_approval_from_store(
    state: &Arc<AppState>,
    plan_id: &str,
    item_ids: &[String],
    route: PlanRoute,
) -> Result<ApprovedSelection, (StatusCode, Json<Value>)> {
    let plan = state
        .plans
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take_valid(plan_id)
        .map_err(|msg| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({
                    "error": msg,
                    "code": "PLAN_NOT_FOUND"
                })),
            )
        })?;
    plan.approve(plan_id, item_ids, route, &state.data_dir)
        .map_err(|err| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": err.message, "code": err.code})),
            )
        })
}

#[derive(Deserialize)]
pub(super) struct DangerPlanRequest {
    paths: Vec<String>,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct DangerDeleteRequest {
    confirmed: Option<bool>,
    #[serde(default)]
    challenge_code: Option<String>,
    #[serde(default)]
    confirmation_phrase: Option<String>,
    paths: Option<Vec<String>>,
    plan_id: Option<String>,
    item_ids: Option<Vec<String>>,
    reason: Option<String>,
}

/// Two-step Danger Mode plan preview (`POST /api/danger/plan`).
/// Disabled by default; requires `danger_mode_enabled: true` in Settings.
/// Produces a server-side `StoredPlan` (`PlanRoute::DangerDelete`) with `PathEvidence`
/// and a CSPRNG random per-plan `challenge_code` (`DELETE-<8-HEX>`).
pub(super) async fn api_danger_plan(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DangerPlanRequest>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let settings = tokio::task::spawn_blocking(move || load_settings(&data_dir))
        .await
        .unwrap_or_default();
    if !settings.danger_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Danger Mode is disabled. Enable it explicitly in Settings before planning permanent delete.",
                "code": "DANGER_MODE_DISABLED"
            })),
        );
    }

    if req.paths.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "No target paths provided for permanent deletion"})),
        );
    }
    if req.paths.len() > MAX_DANGER_PLAN_PATHS {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("Danger Mode batches are capped at {} paths", MAX_DANGER_PLAN_PATHS)
            })),
        );
    }

    let mut clean_paths = Vec::with_capacity(req.paths.len());
    for raw in &req.paths {
        match super::validate_local_fs_path(raw) {
            Ok(p) => clean_paths.push(p),
            Err(msg) => {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
            }
        }
    }

    let data_dir = state.data_dir.clone();
    let reason = req.reason;
    let res = tokio::task::spawn_blocking(move || {
        let (stored, mut body) = build_danger_delete_plan(&clean_paths, &data_dir)?;
        if let Some(r) = reason {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("reason".to_string(), json!(r));
            }
        }
        Ok::<_, String>((stored, body))
    })
    .await;

    match res {
        Ok(Ok((stored, body))) => {
            state
                .plans
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(stored);
            (StatusCode::OK, Json(body))
        }
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({"error": msg}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to build Danger Mode plan"})),
        ),
    }
}

fn take_danger_plan_single_use(
    state: &AppState,
    plan_id: &str,
) -> Result<crate::action::StoredPlan, String> {
    let mut plans = state.plans.lock().unwrap_or_else(|e| e.into_inner());
    plans.take_valid(plan_id)
}

/// Issue #60 / API-02: Strictly opt-in two-step Danger Mode permanent deletion endpoint.
/// Requires `danger_mode_enabled: true`, `confirmed: true`, a server-issued `plan_id` from
/// `/api/danger/plan`, exact `item_ids`, and the plan's random `challenge_code`.
/// Consumes the plan atomically (single-use) and never echoes the expected challenge on error.
pub(super) async fn api_danger_delete(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DangerDeleteRequest>,
) -> (StatusCode, Json<Value>) {
    let data_dir_check = state.data_dir.clone();
    let settings = tokio::task::spawn_blocking(move || load_settings(&data_dir_check))
        .await
        .unwrap_or_default();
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

    if req.paths.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Preview target paths via /api/danger/plan before confirming permanent deletion."
            })),
        );
    }

    let Some(plan_id) = req
        .plan_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Provide {plan_id, item_ids, challenge_code} from /api/danger/plan."
            })),
        );
    };
    let item_ids = req.item_ids.unwrap_or_default();
    if item_ids.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Select at least one plan item for permanent deletion"})),
        );
    }

    let typed_challenge = req
        .challenge_code
        .as_deref()
        .or(req.confirmation_phrase.as_deref())
        .unwrap_or("")
        .trim()
        .to_string();

    let plan = match take_danger_plan_single_use(&state, &plan_id) {
        Ok(p) => p,
        Err(msg) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({
                    "error": msg,
                    "code": "PLAN_NOT_FOUND"
                })),
            );
        }
    };

    let data_dir = state.data_dir.clone();
    let reason = req.reason;
    let res = tokio::task::spawn_blocking(move || {
        let approval = match plan.approve_danger(&plan_id, &item_ids, &typed_challenge, &data_dir) {
            Ok(a) => a,
            Err(err) => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    json!({"error": err.message, "code": err.code}),
                ));
            }
        };
        let mut out = execute_approved_danger_delete(approval, reason.as_deref());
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
        Ok(out)
    })
    .await;

    match res {
        Ok(Ok(out)) => (StatusCode::OK, Json(out)),
        Ok(Err((code, err_body))) => (code, Json(err_body)),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"ok": false, "error": "Permanent delete task failed"})),
        ),
    }
}

/// Read-only operation status lookup (`GET /api/operations/{id}`) backed by durable
/// `<data_dir>/operation-results/` and `<data_dir>/execution-reservations/` records (#70).
pub(super) async fn api_operation_status(
    State(state): State<Arc<AppState>>,
    AxumPath(operation_id): AxumPath<String>,
) -> (StatusCode, Json<Value>) {
    let trimmed = operation_id.trim().to_string();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Invalid operation_id",
                "code": "INVALID_OPERATION_ID"
            })),
        );
    }
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::action::receipts::query_operation_status(&data_dir, &trimmed)
    })
    .await;

    match res {
        Ok(Some(record)) => (
            StatusCode::OK,
            Json(serde_json::to_value(record).unwrap_or_else(|_| json!({}))),
        ),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": "Operation not found",
                "code": "OPERATION_NOT_FOUND",
                "operation_id": operation_id.trim(),
            })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to query operation status"})),
        ),
    }
}

async fn lookup_idempotent_non_danger_replay(
    state: &Arc<AppState>,
    plan_id: &str,
) -> Option<Value> {
    let data_dir = state.data_dir.clone();
    let pid = plan_id.trim().to_string();
    tokio::task::spawn_blocking(move || {
        let status = crate::action::receipts::query_operation_status(&data_dir, &pid)?;
        // Never replay Danger Mode operations over `/api/recycle` or `/api/section-prompt/execute`.
        if status.operation_kind == "danger_delete" {
            return None;
        }
        crate::action::receipts::lookup_recorded_operation_result(&data_dir, &pid)
    })
    .await
    .ok()
    .flatten()
}

// Live counts contain no file names and never replace the persisted operation status.
pub(super) async fn api_recycle_progress(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Json<Option<crate::action::CleanupProgress>> {
    Json(state.recycle_progress.get(&id).map(|slot| *slot))
}

struct ActiveRecycle<'a>(&'a AppState, &'a str);

impl Drop for ActiveRecycle<'_> {
    fn drop(&mut self) {
        self.0.recycle_progress.remove(self.1);
    }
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

    if req.group_hash.is_some() || req.paths.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": "Preview the requested paths using /api/recycle/plan before confirming."}),
            ),
        );
    }

    // Server-side plan execution `{confirmed: true, plan_id, item_ids}`
    if let Some(plan_id) = req.plan_id {
        let item_ids = req.item_ids.unwrap_or_default();
        let approval =
            match resolve_approval_from_store(&state, &plan_id, &item_ids, PlanRoute::Recycle) {
                Ok(v) => v,
                Err((StatusCode::NOT_FOUND, err_resp)) => {
                    if let Some(mut recorded) =
                        lookup_idempotent_non_danger_replay(&state, &plan_id).await
                    {
                        if let Some(obj) = recorded.as_object_mut() {
                            if !obj.contains_key("moved_count") {
                                let moved =
                                    obj.get("succeeded").and_then(Value::as_u64).unwrap_or(0);
                                obj.insert("moved_count".to_string(), json!(moved));
                            }
                            if !obj.contains_key("failed_count") {
                                let failed = obj.get("failed").and_then(Value::as_u64).unwrap_or(0);
                                obj.insert("failed_count".to_string(), json!(failed));
                            }
                        }
                        return (StatusCode::OK, Json(recorded));
                    }
                    return (StatusCode::NOT_FOUND, err_resp);
                }
                Err(resp) => return resp,
            };

        let data_dir = state.data_dir.clone();
        let res = tokio::task::spawn_blocking(move || {
            let _active = ActiveRecycle(&state, &plan_id);
            let mut exec_res =
                crate::action::execute_approved_selection_with_progress(approval, &|progress| {
                    state.recycle_progress.insert(plan_id.clone(), progress);
                });
            let recycled_ok: Vec<String> = exec_res["recycled_paths"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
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

    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": "Provide {plan_id, item_ids} from a reviewed recycle plan."
        })),
    )
}

#[derive(Deserialize)]
pub(super) struct DuplicateIgnoreRequest {
    hash_sha256: String,
}

pub(super) async fn api_get_settings(
    State(state): State<Arc<AppState>>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || crate::settings::SafetyPolicy::load(&data_dir)).await
    {
        Ok(Ok(policy)) => (StatusCode::OK, Json(json!(policy.settings))),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(json!({"error": message}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to read safety settings"})),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct SettingsUpdateRequest {
    #[serde(flatten)]
    settings: AtlasSettings,
    #[serde(default)]
    confirm_danger_mode: bool,
    #[serde(default)]
    confirm_clear_exclusions: bool,
}

pub(super) async fn api_put_settings(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SettingsUpdateRequest>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        // Fail closed when existing settings.json is corrupt or unreadable (#7 item 14)
        // so corrupt policy can never silently bypass `confirm_clear_exclusions`.
        let existing = crate::settings::SafetyPolicy::load(&data_dir)
            .map_err(|e| {
                (
                    "CORRUPT_SETTINGS",
                    format!(
                        "Refusing to overwrite settings while existing settings.json is unreadable or corrupt: {e}"
                    ),
                )
            })?
            .settings;
        let mut next_settings = req.settings;
        let enabling_danger = !existing.danger_mode_enabled && next_settings.danger_mode_enabled;
        let clearing_exclusions =
            !existing.exclusions.is_empty() && next_settings.exclusions.is_empty();

        if enabling_danger && !req.confirm_danger_mode {
            return Err((
                "DANGER_MODE_CONFIRM_REQUIRED",
                "Enabling Danger Mode requires explicit confirm_danger_mode: true".to_string(),
            ));
        }
        if clearing_exclusions && !req.confirm_clear_exclusions {
            return Err((
                "EXCLUSIONS_CLEAR_CONFIRM_REQUIRED",
                "Clearing all exclusion rules requires explicit confirm_clear_exclusions: true"
                    .to_string(),
            ));
        }

        let log_security_event = |action_kind: &str, result: &str, err: Option<String>| {
            let _ = crate::journal::append_record(
                &data_dir,
                &crate::journal::JournalRecord {
                    item_id: crate::journal::new_item_id(),
                    session_id: crate::journal::new_session_id(),
                    timestamp: crate::journal::now_rfc3339(),
                    action_kind: action_kind.to_string(),
                    original_path: "settings.json".to_string(),
                    size: 0,
                    mtime: None,
                    plan_id: None,
                    result: result.to_string(),
                    error: err,
                    restored_path: None,
                    restored_item_id: None,
                },
            );
        };

        if enabling_danger {
            let approved = crate::platform::os_confirm::prompt_native_confirmation(
                "ATLAS — Enable Danger Mode?",
                "Danger Mode allows PERMANENT file deletion (bypassing the Recycle Bin) for 10 minutes.\n\nOnly click Yes if you initiated this request yourself.",
            );
            if !approved {
                log_security_event(
                    "danger_mode_denied",
                    "denied",
                    Some("Native OS confirmation declined".to_string()),
                );
                return Err((
                    "DANGER_MODE_OS_CONFIRM_DENIED",
                    "Danger Mode unlock was declined at the native OS confirmation prompt."
                        .to_string(),
                ));
            }
            next_settings.danger_mode_expires_at_unix = Some(
                crate::settings::current_unix_secs()
                    .saturating_add(crate::settings::DANGER_MODE_TTL_SECS),
            );
            log_security_event("danger_mode_unlock", "ok", None);
        } else if existing.danger_mode_enabled && next_settings.danger_mode_enabled {
            // Never let a subsequent PUT /api/settings extend or clear the active TTL.
            next_settings.danger_mode_expires_at_unix = existing.danger_mode_expires_at_unix;
        } else if !next_settings.danger_mode_enabled {
            next_settings.danger_mode_expires_at_unix = None;
        }

        if clearing_exclusions {
            let approved = crate::platform::os_confirm::prompt_native_confirmation(
                "ATLAS — Clear All Exclusions?",
                "You are about to remove ALL user protection exclusion rules.\n\nOnly click Yes if you initiated this request yourself.",
            );
            if !approved {
                return Err((
                    "EXCLUSIONS_CLEAR_OS_CONFIRM_DENIED",
                    "Clearing exclusions was declined at the native OS confirmation prompt."
                        .to_string(),
                ));
            }
            log_security_event("exclusions_wipe", "ok", None);
        }

        save_settings(&data_dir, &next_settings).map_err(|e| ("INVALID_SETTINGS", e))
    })
    .await;
    match res {
        Ok(Ok(saved)) => (
            StatusCode::OK,
            Json(serde_json::to_value(saved).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err((code, e))) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": e, "code": code})),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to save settings"})),
        ),
    }
}

pub(super) async fn api_safety_explain(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let raw = payload["path"].as_str().unwrap_or("");
    let target = match super::validate_local_fs_path(raw) {
        Ok(p) => p,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
        }
    };
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        crate::safety::explain_path_protection(Path::new(&target), Some(&data_dir))
    })
    .await
    .unwrap_or_else(|_| json!({"error": "Safety explain failed"}));
    (StatusCode::OK, Json(res))
}

pub(super) async fn api_settings_policy_export(
    State(state): State<Arc<AppState>>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || crate::settings::export_portable_policy(&data_dir))
        .await
    {
        Ok(Ok(bundle)) => (
            StatusCode::OK,
            Json(serde_json::to_value(bundle).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(json!({"error": message}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to export portable policy"})),
        ),
    }
}

pub(super) async fn api_settings_policy_import(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let merge_exclusions = payload
        .get("merge_exclusions")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let confirm_clear_exclusions = payload
        .get("confirm_clear_exclusions")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        crate::settings::import_portable_policy(
            &data_dir,
            &payload,
            merge_exclusions,
            confirm_clear_exclusions,
        )
    })
    .await
    {
        Ok(Ok(saved)) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "settings": saved })),
        ),
        Ok(Err((code, message))) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": message, "code": code })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Failed to import portable policy" })),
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
        Ok((_, body)) if body.get("error").is_some() => Json(body),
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

    let approval = match resolve_approval_from_store(
        &state,
        &req.plan_id,
        &req.item_ids,
        PlanRoute::Section,
    ) {
        Ok(v) => v,
        Err((StatusCode::NOT_FOUND, err_resp)) => {
            if let Some(recorded) = lookup_idempotent_non_danger_replay(&state, &req.plan_id).await
            {
                return (StatusCode::OK, Json(recorded));
            }
            return (StatusCode::NOT_FOUND, err_resp);
        }
        Err(resp) => return resp,
    };

    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut exec_res = execute_approved_selection(approval);
        let recycled_ok: Vec<String> = exec_res["recycled_paths"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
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
