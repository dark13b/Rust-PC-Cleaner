use super::routes_actions::{resolve_approval_from_store, ExecutePlanRequest};
use super::AppState;
use crate::action::{execute_approved_selection, PlanRoute};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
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
    selected_candidate_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(super) struct CompressPreviewRequest {
    path: String,
    min_age_days: Option<u64>,
    #[serde(default)]
    algorithm: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct CompressUndoRequest {
    confirmed: Option<bool>,
    path: String,
}

pub(super) async fn api_cleaners_scan(
    State(state): State<Arc<AppState>>,
    Query(query): Query<CleanersScanQuery>,
) -> (StatusCode, Json<Value>) {
    let opts = crate::cleaners::CleanerOptions {
        min_age_days: query.min_age_days,
        scan_roots: Vec::new(),
    };
    let cat = query.category;
    let data_dir = state.data_dir.clone();
    let report = tokio::task::spawn_blocking(move || {
        crate::cleaners::scan_cleaners_with_data_dir(cat.as_deref(), &opts, Some(&data_dir))
    })
    .await;
    match report {
        Ok(Ok(report)) => (StatusCode::OK, Json(json!(report))),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(json!({"error": message}))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Cleaners scan failed"})),
        ),
    }
}

/// Consistent eligibility check for cleaner plan items (delegates to shared `crate::action` helper).
pub(crate) fn is_cleaner_plan_item_actionable(item: &crate::action::PlannedItem) -> bool {
    crate::action::is_cleaner_plan_item_actionable(item)
}

pub(super) async fn api_cleaners_plan(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CleanersPlanRequest>,
) -> (StatusCode, Json<Value>) {
    if req.scan_roots.iter().any(|s| !s.trim().is_empty()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Custom scan_roots are not permitted via HTTP API"})),
        );
    }
    let opts = crate::cleaners::CleanerOptions {
        min_age_days: req.min_age_days,
        scan_roots: Vec::new(),
    };
    let cat = req.category;
    let selected = req.selected_candidate_ids;
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let (mut stored, mut body) =
            crate::cleaners::build_cleaner_plan(cat.as_deref(), &opts, Some(&data_dir))?;
        if let Some(selected) = selected {
            let ids: std::collections::HashSet<_> = selected.iter().collect();
            if ids.is_empty() || ids.len() != selected.len() {
                return Err("Send a nonempty selection of unique cleaner candidate IDs".to_string());
            }
            stored.items.retain(|item| ids.contains(&item.id));
            let returned: std::collections::HashSet<_> =
                stored.items.iter().map(|item| &item.id).collect();
            if returned != ids || returned.len() != stored.items.len() {
                return Err(
                    "Cleaner selection changed since the scan; scan again before reviewing"
                        .to_string(),
                );
            }
        }
        let actionable = stored
            .items
            .iter()
            .filter(|item| is_cleaner_plan_item_actionable(item))
            .count();
        let blocked = stored.items.len().saturating_sub(actionable);
        if let Some(obj) = body.as_object_mut() {
            obj.insert("plan_id".to_string(), json!(stored.plan_id));
            obj.insert(
                "expires_in_seconds".to_string(),
                json!(crate::action::PLAN_TTL.as_secs()),
            );
            obj.insert("executable_count".to_string(), json!(actionable));
            obj.insert("blocked_protected_count".to_string(), json!(blocked));
            obj.insert("items".to_string(), json!(stored.items));
        } else {
            body = json!({
                "plan_id": stored.plan_id,
                "expires_in_seconds": crate::action::PLAN_TTL.as_secs(),
                "executable_count": actionable,
                "blocked_protected_count": blocked,
                "items": stored.items,
            });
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
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(json!({"error": message}))),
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
    let algo = match crate::cleaners::compress::CompactAlgo::parse(
        req.algorithm.as_deref().unwrap_or("LZX"),
    ) {
        Ok(a) => a,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
        }
    };
    let path_str = match super::validate_local_fs_path(&req.path) {
        Ok(p) => p,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
        }
    };
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let preview = crate::cleaners::compress::preview_compress_with_algo(
            Path::new(&path_str),
            min_age,
            Some(&data_dir),
            algo,
        )?;
        let plan_id = crate::action::generate_plan_id();
        let algo_flag = algo.as_cli_flag();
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
                "NTFS {} compression via `{}` (reversible, zero data loss)",
                algo_flag, preview.command_preview
            ),
            risk: "safe".to_string(),
            category: format!("compress:ntfs_{}", algo_flag.to_ascii_lowercase()),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: None,
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        };
        let stored = crate::action::StoredPlan::new(
            plan_id.clone(),
            "cleaners:compress".to_string(),
            format!("compress {}", preview.canonical_path),
            vec![item.clone()],
            &crate::safety::SafetyContext::for_data_dir(Some(&data_dir)),
        );
        Ok::<_, crate::safety::BlockReason>((plan_id, item, preview, stored))
    })
    .await;

    match res {
        Ok(Ok((plan_id, item, preview, stored))) => {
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
                    "algorithm": preview.algorithm,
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
    let approval =
        match resolve_approval_from_store(&state, &req.plan_id, &req.item_ids, PlanRoute::Compress)
        {
            Ok(value) => value,
            Err(response) => return response,
        };
    let res = tokio::task::spawn_blocking(move || execute_approved_selection(approval))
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
    let path_str = match super::validate_local_fs_path(&req.path) {
        Ok(p) => p,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
        }
    };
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
pub(super) struct RulesTrustRequest {
    action: String,
    pubkey_hex: String,
    #[serde(default)]
    label: String,
}

/// Lists community rule packs with Ed25519 signature status and trust metadata (#94).
pub(super) async fn api_cleaners_rules_packs(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let packs = crate::cleaners::rules_engine::list_community_rule_packs(&data_dir);
        json!({ "packs": packs })
    })
    .await
    .unwrap_or_else(|_| json!({ "packs": [] }));
    Json(res)
}

/// Adds or revokes a user-trusted Ed25519 community rule-pack publisher key (#94).
pub(super) async fn api_cleaners_rules_trust(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RulesTrustRequest>,
) -> (StatusCode, Json<Value>) {
    let data_dir = state.data_dir.clone();
    let action = req.action.trim().to_ascii_lowercase();
    let pubkey_hex = req.pubkey_hex;
    let label = req.label;
    let res = tokio::task::spawn_blocking(move || match action.as_str() {
        "trust" => crate::cleaners::rule_signing::trust_publisher(&data_dir, &pubkey_hex, &label),
        "revoke" => crate::cleaners::rule_signing::revoke_publisher(&data_dir, &pubkey_hex),
        _ => Err("Invalid action; expected 'trust' or 'revoke'".to_string()),
    })
    .await;

    match res {
        Ok(Ok(publishers)) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "trusted_publishers": publishers })),
        ),
        Ok(Err(msg)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Failed to update trusted publishers store" })),
        ),
    }
}
