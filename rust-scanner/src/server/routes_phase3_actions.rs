#[path = "../startup/bulk_queue.rs"]
mod bulk_queue;

use super::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) fn router() -> Router<Arc<AppState>> {
    Router::new()
        // #105 Two-phase verified cold archive
        .route("/api/archive/copy-verify", post(api_archive_copy_verify))
        .route(
            "/api/archive/recycle-source",
            post(api_archive_recycle_source),
        )
        // #123 Native non-overwriting organizer
        .route("/api/organizer/plan", post(api_organizer_plan))
        .route("/api/organizer/execute", post(api_organizer_execute))
        // #124 Per-game LZX compression
        .route("/api/gaming/libraries", get(api_gaming_libraries))
        .route("/api/gaming/compress", post(api_gaming_compress))
        // #133 Bulk uninstall pre/post AppData snapshot diff
        .route(
            "/api/apps/bulk-uninstall/snapshot",
            post(api_bulk_uninstall_snapshot),
        )
        // #151 Unified Recovery Center
        .route("/api/recovery/overview", get(api_recovery_overview))
        .route(
            "/api/recovery/reconcile-receipt",
            post(api_recovery_reconcile_receipt),
        )
}

#[derive(Deserialize)]
struct ArchiveCopyVerifyReq {
    sources: Vec<String>,
    destination_root: String,
}

async fn api_archive_copy_verify(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ArchiveCopyVerifyReq>,
) -> (StatusCode, Json<Value>) {
    let dest = match super::validate_local_fs_path(&req.destination_root) {
        Ok(p) => p,
        Err(msg) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
    };
    let mut sources = Vec::with_capacity(req.sources.len());
    for raw in &req.sources {
        match super::validate_local_fs_path(raw) {
            Ok(p) => sources.push(p),
            Err(msg) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
        }
    }
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        crate::action::cold_archive::copy_and_verify(&data_dir, &sources, &dest)
    })
    .await
    {
        Ok(Ok(res)) => (
            StatusCode::OK,
            Json(serde_json::to_value(res).unwrap_or_else(|_| json!({ "ok": true }))),
        ),
        Ok(Err(msg)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": msg })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "Archive task failed" })),
        ),
    }
}

#[derive(Deserialize)]
struct ArchiveRecycleReq {
    archive_ticket_id: String,
    #[serde(default)]
    confirmed: bool,
}

async fn api_archive_recycle_source(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ArchiveRecycleReq>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let ticket_id = req.archive_ticket_id;
    let confirmed = req.confirmed;
    match tokio::task::spawn_blocking(move || {
        crate::action::cold_archive::recycle_verified_sources(&data_dir, &ticket_id, confirmed)
    })
    .await
    {
        Ok(Ok(res)) => (
            StatusCode::OK,
            Json(serde_json::to_value(res).unwrap_or_else(|_| json!({ "ok": true }))),
        ),
        Ok(Err(msg)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": msg })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "Archive recycle task failed" })),
        ),
    }
}

#[derive(Deserialize)]
struct OrganizerPlanReq {
    root: String,
    mode: String,
}

async fn api_organizer_plan(
    State(state): State<Arc<AppState>>,
    Json(req): Json<OrganizerPlanReq>,
) -> (StatusCode, Json<Value>) {
    let root = match super::validate_local_fs_path(&req.root) {
        Ok(p) => PathBuf::from(p),
        Err(msg) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
    };
    let mode = req.mode;
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        crate::action::organizer_exec::build_organizer_plan(&root, &mode, &data_dir)
    })
    .await
    {
        Ok(Ok((stored, resp))) => {
            state
                .plans
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(stored);
            (
                StatusCode::OK,
                Json(serde_json::to_value(resp).unwrap_or_else(|_| json!({}))),
            )
        }
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Organizer plan task failed" })),
        ),
    }
}

#[derive(Deserialize)]
struct OrganizerExecuteReq {
    plan_id: String,
    item_ids: Vec<String>,
    #[serde(default)]
    confirmed: bool,
}

async fn api_organizer_execute(
    State(state): State<Arc<AppState>>,
    Json(req): Json<OrganizerExecuteReq>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let plan_id = req.plan_id;
    let item_ids = req.item_ids;
    let confirmed = req.confirmed;
    match tokio::task::spawn_blocking(move || {
        crate::action::organizer_exec::execute_organizer_plan(
            &data_dir, &plan_id, &item_ids, confirmed,
        )
    })
    .await
    {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)),
        Ok(Err(msg)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": msg })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "Organizer execute task failed" })),
        ),
    }
}

async fn api_gaming_libraries() -> Json<Value> {
    let games = tokio::task::spawn_blocking(
        crate::cleaners::compress::game_compress::discover_game_libraries,
    )
    .await
    .unwrap_or_default();
    Json(json!({ "games": games }))
}

#[derive(Deserialize)]
struct GamingCompressReq {
    install_dir: String,
    #[serde(default)]
    undo: bool,
    #[serde(default)]
    confirmed: bool,
}

async fn api_gaming_compress(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GamingCompressReq>,
) -> (StatusCode, Json<Value>) {
    let dir = match super::validate_local_fs_path(&req.install_dir) {
        Ok(p) => PathBuf::from(p),
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": msg })),
            )
        }
    };
    let data_dir = state.data_dir.clone();
    let undo = req.undo;
    let confirmed = req.confirmed;
    match tokio::task::spawn_blocking(move || {
        crate::cleaners::compress::game_compress::compress_or_undo_game(
            &dir,
            undo,
            confirmed,
            Some(&data_dir),
        )
    })
    .await
    {
        Ok(Ok(res)) => (
            StatusCode::OK,
            Json(serde_json::to_value(res).unwrap_or_else(|_| json!({ "ok": true }))),
        ),
        Ok(Err(reason)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "code": reason.code, "error": reason.message })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "Game compression task failed" })),
        ),
    }
}

#[derive(Deserialize)]
struct BulkSnapshotReq {
    phase: String,
    snapshot_id: Option<String>,
    #[serde(default)]
    app_names: Vec<String>,
}

async fn api_bulk_uninstall_snapshot(
    State(state): State<Arc<AppState>>,
    Json(req): Json<BulkSnapshotReq>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let phase = req.phase;
    let snapshot_id = req.snapshot_id;
    let app_names = req.app_names;
    match tokio::task::spawn_blocking(move || {
        bulk_queue::handle_bulk_snapshot(&data_dir, &phase, snapshot_id.as_deref(), &app_names)
    })
    .await
    {
        Ok(Ok(res)) => (
            StatusCode::OK,
            Json(serde_json::to_value(res).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Bulk uninstall snapshot task failed" })),
        ),
    }
}

async fn api_recovery_overview(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let overview = tokio::task::spawn_blocking(move || {
        crate::action::recovery_center::build_recovery_overview(&data_dir)
    })
    .await
    .unwrap_or_else(|_| crate::action::recovery_center::RecoveryOverview {
        drives: Vec::new(),
        items: Vec::new(),
        active_receipts: Vec::new(),
    });
    Json(serde_json::to_value(overview).unwrap_or_else(|_| json!({})))
}

#[derive(Deserialize)]
struct ReconcileReceiptReq {
    operation_id: String,
    #[serde(default)]
    confirmed: bool,
}

async fn api_recovery_reconcile_receipt(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReconcileReceiptReq>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let op_id = req.operation_id;
    let confirmed = req.confirmed;
    match tokio::task::spawn_blocking(move || {
        crate::action::recovery_center::reconcile_receipt(&data_dir, &op_id, confirmed)
    })
    .await
    {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)),
        Ok(Err(msg)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": msg })),
        ),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "Receipt reconciliation task failed" })),
        ),
    }
}
