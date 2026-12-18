use super::routes_actions::{resolve_plan_items_from_store, ExecutePlanRequest};
use super::AppState;
use crate::action::execute_plan_items_with_journal;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
#[derive(Deserialize)]
pub(super) struct CleanersScanQuery {
    category: Option<String>,
    min_age_days: Option<u64>,
}

#[derive(Deserialize)]
pub(super) struct CleanersPlanRequest {
    category: Option<String>,
    min_age_days: Option<u64>,
    #[serde(default)]
    scan_roots: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct CompressPreviewRequest {
    path: String,
    min_age_days: Option<u64>,
}

#[derive(Deserialize)]
pub(super) struct CompressUndoRequest {
    confirmed: Option<bool>,
    path: String,
}

pub(super) async fn api_cleaners_scan(Query(query): Query<CleanersScanQuery>) -> Json<Value> {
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

pub(super) async fn api_cleaners_plan(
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

pub(super) async fn api_cleaners_compress_preview(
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
                duplicate_proof: None,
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

pub(super) async fn api_cleaners_compress_execute(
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

pub(super) async fn api_cleaners_compress_undo(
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
