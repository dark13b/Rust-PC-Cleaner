//! Phase 5 HTTP API routes (`/api/phase5/*`).
//!
//! All routes are mounted behind `security_middleware` (`127.0.0.1` loopback +
//! `X-Atlas-Token`, zero CORS), wiring all 15 Phase 5 QoL features end-to-end.

use super::{validate_local_fs_path, AppState};
use crate::action::delete_on_reboot::{list_scheduled_reboot_deletions, schedule_delete_on_reboot};
use crate::action::duplicate_proof::verify_duplicate_group_paranoia;
use crate::action::hardlink_dedup::{execute_hardlink_dedup, undo_hardlink_dedup};
use crate::action::quarantine::{
    list_quarantine_entries, purge_expired_quarantine, quarantine_paths, restore_quarantine_by_id,
    DEFAULT_TTL_DAYS,
};
use crate::ai_advisor::{
    build_space_story, probe_local_ollama_status, query_local_ollama_only, LOCAL_OLLAMA_BASE,
};
use crate::cleaners::audio_dups::scan_similar_audio;
use crate::cleaners::compress::game_compress::compress_or_undo_game_with_algo;
use crate::cleaners::compress::{
    estimate_shannon_entropy, execute_compress_with_algo, format_compress_command_with_algo,
    format_decompress_command, preview_compress_with_algo, undo_compress, CompactAlgo,
    DEFAULT_COMPRESS_MIN_AGE_DAYS,
};
use crate::cleaners::hygiene::scan_corrupt_and_bad_extensions;
use crate::cleaners::phase5_storage::{
    audit_vss_shadow_storage, build_wsl_vhdx_workflow, execute_wsl_set_sparse,
};
use crate::cleaners::privacy_blueprints::{
    apply_privacy_blueprint, list_privacy_blueprints, revert_privacy_blueprint,
};
use crate::cleaners::sqlite_vacuum::{execute_sqlite_vacuum, scan_sqlite_vacuum_candidates};
use crate::cleaners::winapp2_import::import_winapp2_ini;
use crate::collectors::package_audit::{audit_installed_packages, build_winget_export_json};
use crate::paths::safe_read_json;
use crate::platform::context_menu::{
    locks_context_menu_status, register_locks_context_menu, unregister_locks_context_menu,
};
use crate::platform::uninstall_sentinel::{
    check_now as sentinel_check_now, sentinel_status, start_sentinel, stop_sentinel,
};
use crate::settings_profile::{export_profile_toml, import_profile_toml};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) fn router() -> Router<Arc<AppState>> {
    Router::new()
        // Track A (Features 1–7) live endpoints
        .route("/api/phase5/duplicates/hardlink", post(api_hardlink_dedup))
        .route(
            "/api/phase5/duplicates/hardlink-undo",
            post(api_hardlink_undo),
        )
        .route(
            "/api/phase5/duplicates/verify-bytes",
            post(api_verify_bytes),
        )
        .route("/api/phase5/hygiene/corrupt-scan", post(api_corrupt_scan))
        .route("/api/phase5/audio/similar-scan", post(api_audio_similar))
        .route(
            "/api/phase5/compress/entropy-preview",
            post(api_compress_entropy),
        )
        .route("/api/phase5/compress/execute", post(api_compress_execute))
        .route(
            "/api/phase5/cleaners/winapp2-import",
            post(api_winapp2_import),
        )
        .route(
            "/api/phase5/cleaners/sqlite-vacuum/scan",
            get(api_sqlite_vacuum_scan),
        )
        .route(
            "/api/phase5/cleaners/sqlite-vacuum/execute",
            post(api_sqlite_vacuum_exec),
        )
        // Track B (Features 8–15) live endpoints
        .route("/api/phase5/quarantine", get(api_quarantine_list))
        .route("/api/phase5/quarantine/stage", post(api_quarantine_stage))
        .route(
            "/api/phase5/quarantine/restore",
            post(api_quarantine_restore),
        )
        .route(
            "/api/phase5/quarantine/purge-expired",
            post(api_quarantine_purge),
        )
        .route("/api/phase5/storage/vss-wsl", get(api_storage_vss_wsl))
        .route(
            "/api/phase5/storage/wsl-shrink",
            post(api_storage_wsl_shrink),
        )
        .route("/api/phase5/sentinel/status", get(api_sentinel_status))
        .route("/api/phase5/sentinel/toggle", post(api_sentinel_toggle))
        .route(
            "/api/phase5/sentinel/check-now",
            post(api_sentinel_check_now),
        )
        .route("/api/phase5/privacy/blueprints", get(api_privacy_list))
        .route("/api/phase5/privacy/apply", post(api_privacy_apply))
        .route("/api/phase5/privacy/revert", post(api_privacy_revert))
        .route("/api/phase5/packages/audit", get(api_packages_audit))
        .route("/api/phase5/profile/export", get(api_profile_export))
        .route("/api/phase5/profile/import", post(api_profile_import))
        .route("/api/phase5/plan/export-ps1", post(api_plan_export_ps1))
        .route("/api/phase5/reboot-delete", get(api_reboot_delete_list))
        .route(
            "/api/phase5/reboot-delete/queue",
            post(api_reboot_delete_queue),
        )
        .route(
            "/api/phase5/context-menu/locks",
            get(api_context_menu_locks_get).post(api_context_menu_locks_set),
        )
        .route("/api/phase5/space-story", get(api_space_story))
        .route("/api/phase5/ai/ollama-status", get(api_ollama_status))
        .route("/api/phase5/ai/ollama-audit", post(api_ollama_audit))
        .route("/api/phase5/adb/corpses", post(api_adb_corpses))
}

fn unix_to_rfc3339(secs: u64) -> String {
    DateTime::<Utc>::from_timestamp(secs as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_default()
}

// ============================================================================
// Track A Endpoints (Features 1–7)
// ============================================================================

fn default_user_roots(subdirs: &[&str]) -> Vec<PathBuf> {
    let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return Vec::new();
    };
    subdirs
        .iter()
        .map(|sub| profile.join(sub))
        .filter(|p| p.is_dir())
        .collect()
}

#[derive(Deserialize)]
struct HardlinkReq {
    survivor_path: String,
    #[serde(default)]
    duplicate_paths: Vec<String>,
    #[serde(default)]
    verify_bytes: bool,
    #[serde(default = "default_true")]
    dry_run: bool,
    #[serde(default)]
    confirmed: bool,
}

fn default_true() -> bool {
    true
}

async fn api_hardlink_dedup(
    State(state): State<Arc<AppState>>,
    Json(req): Json<HardlinkReq>,
) -> (StatusCode, Json<Value>) {
    let survivor = match validate_local_fs_path(&req.survivor_path) {
        Ok(clean) => PathBuf::from(clean),
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    let mut duplicates = Vec::with_capacity(req.duplicate_paths.len());
    for p in &req.duplicate_paths {
        match validate_local_fs_path(p) {
            Ok(clean) => duplicates.push(PathBuf::from(clean)),
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        }
    }
    let effective_dry_run = req.dry_run || !req.confirmed;
    let verify_bytes = req.verify_bytes;
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        execute_hardlink_dedup(
            &survivor,
            &duplicates,
            verify_bytes,
            effective_dry_run,
            Some(&data_dir),
        )
    })
    .await
    {
        Ok(Ok(report)) => (StatusCode::OK, Json(json!(report))),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Hardlink dedup task failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct HardlinkUndoReq {
    path: String,
    #[serde(default)]
    confirmed: bool,
}

async fn api_hardlink_undo(
    State(state): State<Arc<AppState>>,
    Json(req): Json<HardlinkUndoReq>,
) -> (StatusCode, Json<Value>) {
    let path = match validate_local_fs_path(&req.path) {
        Ok(clean) => PathBuf::from(clean),
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation (confirmed: true) required" })),
        );
    }
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || undo_hardlink_dedup(&path, Some(&data_dir))).await {
        Ok(Ok(res)) => (StatusCode::OK, Json(json!(res))),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Hardlink undo task failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct PathsReq {
    #[serde(default)]
    paths: Vec<String>,
}

async fn api_verify_bytes(Json(req): Json<PathsReq>) -> (StatusCode, Json<Value>) {
    let mut valid_paths = Vec::with_capacity(req.paths.len());
    for p in &req.paths {
        match validate_local_fs_path(p) {
            Ok(clean) => valid_paths.push(PathBuf::from(clean)),
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        }
    }
    match tokio::task::spawn_blocking(move || verify_duplicate_group_paranoia(&valid_paths)).await {
        Ok(Ok(report)) => (StatusCode::OK, Json(json!(report))),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Byte verification task failed: {e}") })),
        ),
    }
}

#[derive(Deserialize, Default)]
struct ScanRootsReq {
    #[serde(default)]
    roots: Option<Vec<String>>,
    min_age_days: Option<u64>,
}

async fn api_corrupt_scan(req: Option<Json<ScanRootsReq>>) -> (StatusCode, Json<Value>) {
    let body = req.map(|Json(v)| v).unwrap_or_default();
    let roots = match body.roots {
        Some(raw) if !raw.is_empty() => {
            let mut out = Vec::with_capacity(raw.len());
            for p in &raw {
                match validate_local_fs_path(p) {
                    Ok(clean) => out.push(PathBuf::from(clean)),
                    Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
                }
            }
            out
        }
        _ => default_user_roots(&["Downloads", "Documents", "Pictures", "Music", "Videos"]),
    };
    let min_age_days = body.min_age_days.unwrap_or(0);
    match tokio::task::spawn_blocking(move || scan_corrupt_and_bad_extensions(&roots, min_age_days))
        .await
    {
        Ok(report) => (StatusCode::OK, Json(json!(report))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Corrupt files scan failed: {e}") })),
        ),
    }
}

async fn api_audio_similar(req: Option<Json<ScanRootsReq>>) -> (StatusCode, Json<Value>) {
    let body = req.map(|Json(v)| v).unwrap_or_default();
    let roots = match body.roots {
        Some(raw) if !raw.is_empty() => {
            let mut out = Vec::with_capacity(raw.len());
            for p in &raw {
                match validate_local_fs_path(p) {
                    Ok(clean) => out.push(PathBuf::from(clean)),
                    Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
                }
            }
            out
        }
        _ => default_user_roots(&["Music", "Downloads"]),
    };
    let min_age_days = body.min_age_days.unwrap_or(0);
    match tokio::task::spawn_blocking(move || scan_similar_audio(&roots, min_age_days)).await {
        Ok(report) => (StatusCode::OK, Json(json!(report))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Similar audio scan failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct CompressEntropyReq {
    path: String,
    algorithm: Option<String>,
    min_age_days: Option<u64>,
}

async fn api_compress_entropy(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CompressEntropyReq>,
) -> (StatusCode, Json<Value>) {
    let path = match validate_local_fs_path(&req.path) {
        Ok(clean) => PathBuf::from(clean),
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    let algo = match CompactAlgo::parse(req.algorithm.as_deref().unwrap_or("LZX")) {
        Ok(a) => a,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    let min_age_days = req.min_age_days.unwrap_or(DEFAULT_COMPRESS_MIN_AGE_DAYS);
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        match preview_compress_with_algo(&path, min_age_days, Some(&data_dir), algo) {
            Ok(pv) => {
                let ent = pv
                    .entropy
                    .unwrap_or_else(|| estimate_shannon_entropy(&path));
                json!({
                    "path": pv.canonical_path,
                    "algorithm": algo.as_cli_flag(),
                    "entropy_bits_per_byte": ent.entropy_bits_per_byte,
                    "predicted_ratio": ent.predicted_ratio,
                    "recommended_algo": ent.recommended_algo,
                    "compressible": ent.compressible,
                    "sampled_bytes": ent.sampled_bytes,
                    "logical_bytes": pv.logical_bytes,
                    "estimated_saved_bytes": pv.estimated_saved_bytes,
                    "command_preview": pv.command_preview,
                    "undo_command_preview": pv.undo_command_preview,
                })
            }
            Err(_) => {
                let ent = estimate_shannon_entropy(&path);
                let cmd = format_compress_command_with_algo(&path, algo);
                let undo_cmd = format_decompress_command(&path);
                let est_saved = if ent.compressible {
                    ((ent.sampled_bytes as f64) * (1.0 - ent.predicted_ratio).max(0.0)).round()
                        as u64
                } else {
                    0
                };
                json!({
                    "path": path.to_string_lossy(),
                    "algorithm": algo.as_cli_flag(),
                    "entropy_bits_per_byte": ent.entropy_bits_per_byte,
                    "predicted_ratio": ent.predicted_ratio,
                    "recommended_algo": ent.recommended_algo,
                    "compressible": ent.compressible,
                    "sampled_bytes": ent.sampled_bytes,
                    "logical_bytes": ent.sampled_bytes,
                    "estimated_saved_bytes": est_saved,
                    "command_preview": cmd,
                    "undo_command_preview": undo_cmd,
                })
            }
        }
    })
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Entropy preview task failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct CompressExecuteReq {
    path: String,
    algorithm: Option<String>,
    #[serde(default)]
    is_game: bool,
    #[serde(default)]
    undo: bool,
    #[serde(default)]
    confirmed: bool,
    #[serde(default)]
    plan_id: Option<String>,
}

async fn api_compress_execute(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CompressExecuteReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation (confirmed: true) required" })),
        );
    }
    let path = match validate_local_fs_path(&req.path) {
        Ok(clean) => PathBuf::from(clean),
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    let mut algo = match CompactAlgo::parse(req.algorithm.as_deref().unwrap_or("LZX")) {
        Ok(a) => a,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    let bound_plan_id = req.plan_id.clone();
    if let Some(ref pid) = bound_plan_id {
        if !req.undo && !req.is_game {
            let mut plans = state.plans.lock().unwrap_or_else(|e| e.into_inner());
            let Some(plan) = plans.get_valid(pid) else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(
                        json!({ "error": "Compression plan not found or expired; build a new preview" }),
                    ),
                );
            };
            let Some(item) = plan.items.iter().find(|i| i.kind == "compress_folder") else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "Stored plan is not a folder compression preview" })),
                );
            };
            let req_norm = crate::safety::normalize_path_lower(&path.to_string_lossy());
            let plan_norm = crate::safety::normalize_path_lower(&item.target);
            if req_norm != plan_norm {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(
                        json!({ "error": "Target path does not match the reviewed compression preview" }),
                    ),
                );
            }
            let Some(plan_algo_str) = item.category.strip_prefix("compress:ntfs_") else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(
                        json!({ "error": "Stored compression plan is missing an explicit algorithm; build a new preview" }),
                    ),
                );
            };
            let Ok(plan_algo) = CompactAlgo::parse(plan_algo_str) else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(
                        json!({ "error": format!("Stored compression plan has invalid algorithm '{plan_algo_str}'; build a new preview") }),
                    ),
                );
            };
            if req.algorithm.is_some() && plan_algo != algo {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!(
                        "Algorithm '{}' does not match reviewed preview algorithm '{}'",
                        algo.as_cli_flag(),
                        plan_algo.as_cli_flag()
                    ) })),
                );
            }
            algo = plan_algo;
            let _ = plans.take_valid(pid);
        }
    }
    let is_game = req.is_game;
    let undo = req.undo;
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || -> Result<Value, String> {
        if is_game {
            let res = compress_or_undo_game_with_algo(&path, undo, true, Some(&data_dir), algo)
                .map_err(|b| b.message)?;
            Ok(json!({
                "ok": res.ok,
                "algorithm": algo.as_cli_flag(),
                "path": res.install_dir,
                "measured_saved_bytes": res.measured_saved_bytes,
                "measured_saved_mb": res.measured_saved_mb,
                "command": if undo { res.undo_command_preview } else { res.command_preview },
                "session_id": res.session_id,
                "message": res.message,
            }))
        } else if undo {
            let res = undo_compress(&path, Some(&data_dir)).map_err(|b| b.message)?;
            Ok(json!({
                "ok": res.ok,
                "unchanged": res.unchanged,
                "algorithm": algo.as_cli_flag(),
                "path": res.path,
                "measured_saved_bytes": res.measured_saved_bytes,
                "measured_saved_mb": res.measured_saved_mb,
                "command": res.command,
                "session_id": res.session_id,
                "message": res.message,
            }))
        } else {
            let res =
                execute_compress_with_algo(&path, Some(&data_dir), bound_plan_id.as_deref(), algo)
                    .map_err(|b| b.message)?;
            Ok(json!({
                "ok": res.ok,
                "unchanged": res.unchanged,
                "algorithm": algo.as_cli_flag(),
                "path": res.path,
                "measured_saved_bytes": res.measured_saved_bytes,
                "measured_saved_mb": res.measured_saved_mb,
                "command": res.command,
                "session_id": res.session_id,
                "message": res.message,
            }))
        }
    })
    .await
    {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Compression execution task failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct Winapp2ImportReq {
    ini_content: String,
    pack_name: Option<String>,
    #[serde(default = "default_true")]
    dry_run: bool,
    #[serde(default)]
    confirmed: bool,
}

async fn api_winapp2_import(
    State(state): State<Arc<AppState>>,
    Json(req): Json<Winapp2ImportReq>,
) -> (StatusCode, Json<Value>) {
    let effective_dry_run = req.dry_run || !req.confirmed;
    let pack_name = req
        .pack_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "winapp2_imported".to_string());
    let ini_content = req.ini_content;
    let save_dir = if effective_dry_run {
        None
    } else {
        Some(state.data_dir.clone())
    };
    match tokio::task::spawn_blocking(move || {
        import_winapp2_ini(&ini_content, &pack_name, save_dir.as_deref())
    })
    .await
    {
        Ok(Ok(report)) => (StatusCode::OK, Json(json!(report))),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("winapp2 import task failed: {e}") })),
        ),
    }
}

async fn api_sqlite_vacuum_scan() -> (StatusCode, Json<Value>) {
    match tokio::task::spawn_blocking(scan_sqlite_vacuum_candidates).await {
        Ok(report) => (StatusCode::OK, Json(json!(report))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("SQLite vacuum scan failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct SqliteVacuumExecReq {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default = "default_true")]
    dry_run: bool,
    #[serde(default)]
    confirmed: bool,
}

async fn api_sqlite_vacuum_exec(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SqliteVacuumExecReq>,
) -> (StatusCode, Json<Value>) {
    let mut valid_paths = Vec::with_capacity(req.paths.len());
    for p in &req.paths {
        match validate_local_fs_path(p) {
            Ok(clean) => valid_paths.push(PathBuf::from(clean)),
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        }
    }
    let effective_dry_run = req.dry_run || !req.confirmed;
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        execute_sqlite_vacuum(&valid_paths, effective_dry_run, Some(&data_dir))
    })
    .await
    {
        Ok(report) => (StatusCode::OK, Json(json!(report))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("SQLite vacuum execution failed: {e}") })),
        ),
    }
}

// ============================================================================
// Feature 8: Quarantine Vault with TTL
// ============================================================================

async fn api_quarantine_list(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let listing = tokio::task::spawn_blocking(move || list_quarantine_entries(&data_dir, None))
        .await
        .unwrap_or_else(|_| crate::action::quarantine::QuarantineListing {
            now_unix: 0,
            active: Vec::new(),
            expired: Vec::new(),
            total_active_bytes: 0,
            total_expired_bytes: 0,
        });
    let expired_count = listing.expired.len();
    let map_item = |it: &crate::action::quarantine::QuarantineItem, expired: bool| {
        json!({
            "item_id": it.item_id,
            "session_id": it.session_id,
            "original_path": it.original_path,
            "quarantine_path": it.vault_path,
            "volume": it.volume_root,
            "size_bytes": it.size_bytes,
            "quarantined_at": unix_to_rfc3339(it.quarantined_at_unix),
            "expires_at": unix_to_rfc3339(it.expires_at_unix),
            "ttl_days": it.ttl_days,
            "expired": expired,
            "restorable": !it.restored,
        })
    };
    let mut items = Vec::with_capacity(listing.active.len() + listing.expired.len());
    for it in &listing.active {
        items.push(map_item(it, false));
    }
    for it in &listing.expired {
        items.push(map_item(it, true));
    }
    Json(json!({
        "total_items": items.len(),
        "total_bytes": listing.total_active_bytes.saturating_add(listing.total_expired_bytes),
        "expired_count": expired_count,
        "default_ttl_days": DEFAULT_TTL_DAYS,
        "items": items,
    }))
}

#[derive(Deserialize)]
struct QuarantineStageReq {
    paths: Vec<String>,
    ttl_days: Option<u64>,
    #[serde(default)]
    confirmed: bool,
}

async fn api_quarantine_stage(
    State(state): State<Arc<AppState>>,
    Json(req): Json<QuarantineStageReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation (confirmed: true) required" })),
        );
    }
    let mut valid_paths = Vec::with_capacity(req.paths.len());
    for p in &req.paths {
        match validate_local_fs_path(p) {
            Ok(clean) => valid_paths.push(PathBuf::from(clean)),
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        }
    }
    let requested_count = valid_paths.len();
    let ttl = req.ttl_days.unwrap_or(DEFAULT_TTL_DAYS);
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || quarantine_paths(&data_dir, &valid_paths, ttl, None))
        .await
    {
        Ok(Ok(out)) => {
            let staged_bytes: u64 = out.moved.iter().map(|i| i.size_bytes).sum();
            let all_succeeded =
                out.errors.is_empty() && (requested_count == 0 || !out.moved.is_empty());
            (
                StatusCode::OK,
                Json(json!({
                    "ok": all_succeeded,
                    "session_id": out.session_id,
                    "staged_count": out.moved.len(),
                    "staged_bytes": staged_bytes,
                    "items": out.moved,
                    "skipped": out.skipped,
                    "errors": out.errors,
                })),
            )
        }
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Quarantine task failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct QuarantineRestoreReq {
    item_ids: Vec<String>,
    #[serde(default)]
    confirmed: bool,
}

async fn api_quarantine_restore(
    State(state): State<Arc<AppState>>,
    Json(req): Json<QuarantineRestoreReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation (confirmed: true) required" })),
        );
    }
    let requested_count = req.item_ids.len();
    let data_dir = state.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut restored_count = 0usize;
        let mut errors = Vec::new();
        for id in req.item_ids {
            match restore_quarantine_by_id(&data_dir, &id) {
                Ok(_) => restored_count += 1,
                Err(e) => errors.push(format!("{id}: {e}")),
            }
        }
        (restored_count, errors)
    })
    .await;
    match res {
        Ok((restored_count, errors)) => (
            StatusCode::OK,
            Json(json!({
                "ok": errors.is_empty() && (requested_count == 0 || restored_count > 0),
                "restored_count": restored_count,
                "errors": errors,
            })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Restore task failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct ConfirmOnlyReq {
    #[serde(default)]
    confirmed: bool,
}

async fn api_quarantine_purge(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ConfirmOnlyReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation (confirmed: true) required" })),
        );
    }
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || purge_expired_quarantine(&data_dir, true, None)).await
    {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(json!({
                "ok": out.ok,
                "purged_count": out.purged_count,
                "freed_bytes": out.freed_bytes,
                "errors": out.errors,
            })),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Purge task failed: {e}") })),
        ),
    }
}

// ============================================================================
// Feature 9: VSS Shadow Storage & WSL2 .vhdx Shrink
// ============================================================================

async fn api_storage_vss_wsl() -> Json<Value> {
    let res = tokio::task::spawn_blocking(|| {
        let vss = audit_vss_shadow_storage();
        let wsl = build_wsl_vhdx_workflow(None);
        let volumes: Vec<Value> = vss
            .entries
            .iter()
            .map(|e| {
                json!({
                    "volume": e.for_volume,
                    "used_bytes": e.used_bytes.unwrap_or(0),
                    "allocated_bytes": e.allocated_bytes.unwrap_or(0),
                    "max_bytes": e.max_bytes,
                    "recommended_command": e.preview_command,
                })
            })
            .collect();
        let wsl_vhdx: Vec<Value> = wsl
            .items
            .iter()
            .map(|w| {
                let size_bytes = (w.size_mb.parse::<f64>().unwrap_or(0.0) * 1_048_576.0) as u64;
                json!({
                    "distro": w.distro,
                    "path": w.path,
                    "size_bytes": size_bytes,
                    "allocated_bytes": size_bytes,
                    "is_running": false,
                    "sparse_command_preview": format!("wsl --manage {} --set-sparse true", w.distro),
                    "compact_command_preview": format!("Optimize-VHD -Path \"{}\" -Mode Full", w.path),
                })
            })
            .collect();
        json!({
            "is_elevated": crate::mft::is_elevated(),
            "vss": {
                "available": vss.raw_error.is_none() || !vss.entries.is_empty(),
                "requires_elevation": vss.requires_admin,
                "volumes": volumes,
                "note": vss.raw_error.unwrap_or_else(|| "Read-only VSS audit complete.".to_string()),
            },
            "wsl_vhdx": wsl_vhdx,
        })
    })
    .await;
    Json(res.unwrap_or_else(|_| json!({ "error": "VSS/WSL audit failed" })))
}

#[derive(Deserialize)]
struct WslShrinkReq {
    distro: String,
    path: String,
    mode: String,
    #[serde(default = "default_true")]
    dry_run: bool,
    #[serde(default)]
    confirmed: bool,
}

async fn api_storage_wsl_shrink(Json(req): Json<WslShrinkReq>) -> (StatusCode, Json<Value>) {
    if let Err(e) = validate_local_fs_path(&req.path) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e })));
    }
    if let Err(e) = crate::cleaners::phase5_storage::validate_wsl_distro_name(&req.distro) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e })));
    }
    let effective_confirm = req.confirmed && !req.dry_run && req.mode == "set_sparse";
    let before_bytes = std::fs::symlink_metadata(&req.path)
        .map(|m| m.len())
        .unwrap_or(0);
    if req.mode == "compact_check" {
        let preview = format!("Optimize-VHD -Path \"{}\" -Mode Full", req.path);
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "dry_run": true,
                "command_preview": preview,
                "before_bytes": before_bytes,
                "after_bytes": before_bytes,
                "saved_bytes": 0,
                "message": "Run `wsl --shutdown` then the previewed Optimize-VHD command in Admin PowerShell.",
            })),
        );
    }
    match tokio::task::spawn_blocking(move || {
        execute_wsl_set_sparse(&req.distro, effective_confirm)
    })
    .await
    {
        Ok(Ok(out)) => {
            let after_bytes = std::fs::symlink_metadata(&req.path)
                .map(|m| m.len())
                .unwrap_or(before_bytes);
            (
                StatusCode::OK,
                Json(json!({
                    "ok": out.ok,
                    "dry_run": out.dry_run,
                    "command_preview": out.command,
                    "before_bytes": before_bytes,
                    "after_bytes": after_bytes,
                    "saved_bytes": before_bytes.saturating_sub(after_bytes),
                    "message": out.output,
                })),
            )
        }
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("WSL task failed: {e}") })),
        ),
    }
}

// ============================================================================
// Feature 10: Uninstall Sentinel
// ============================================================================

async fn api_sentinel_status() -> Json<Value> {
    let st = sentinel_status();
    Json(serde_json::to_value(st).unwrap_or_else(|_| json!({})))
}

#[derive(Deserialize)]
struct SentinelToggleReq {
    enabled: bool,
    #[serde(default)]
    confirmed: bool,
}

async fn api_sentinel_toggle(Json(req): Json<SentinelToggleReq>) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation required to toggle Uninstall Sentinel" })),
        );
    }
    let st = if req.enabled {
        start_sentinel()
    } else {
        stop_sentinel()
    };
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "enabled": st.enabled,
            "tracked_apps_count": st.tracked_apps_count,
        })),
    )
}

async fn api_sentinel_check_now() -> Json<Value> {
    let (new_events, events) = tokio::task::spawn_blocking(sentinel_check_now)
        .await
        .unwrap_or_default();
    Json(json!({
        "ok": true,
        "new_events": new_events,
        "events": events,
    }))
}

// ============================================================================
// Feature 11: Reversible Privacy Blueprints
// ============================================================================

async fn api_privacy_list(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let blueprints = tokio::task::spawn_blocking(move || list_privacy_blueprints(&data_dir))
        .await
        .unwrap_or_default();
    Json(json!({ "blueprints": blueprints }))
}

#[derive(Deserialize)]
struct PrivacyReq {
    blueprint_id: String,
    #[serde(default)]
    confirmed: bool,
}

async fn api_privacy_apply(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PrivacyReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation required" })),
        );
    }
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        apply_privacy_blueprint(&data_dir, &req.blueprint_id, true)
    })
    .await
    {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Privacy apply failed: {e}") })),
        ),
    }
}

async fn api_privacy_revert(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PrivacyReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation required" })),
        );
    }
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        revert_privacy_blueprint(&data_dir, &req.blueprint_id, true)
    })
    .await
    {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Privacy revert failed: {e}") })),
        ),
    }
}

// ============================================================================
// Feature 12: Package Audit & WinGet Bundle + Profile TOML
// ============================================================================

async fn api_packages_audit() -> Json<Value> {
    let res = tokio::task::spawn_blocking(|| {
        let rep = audit_installed_packages();
        let winget_bundle = build_winget_export_json(&rep);
        let all_managers = ["winget", "scoop", "choco", "pip", "npm", "cargo"];
        let managers: Vec<Value> = all_managers
            .iter()
            .map(|mgr| {
                let pkgs: Vec<Value> = rep
                    .packages
                    .iter()
                    .filter(|p| p.manager == *mgr)
                    .map(|p| {
                        json!({
                            "name": p.name,
                            "id": p.id,
                            "version": p.version.clone().unwrap_or_default(),
                            "source": p.manager,
                        })
                    })
                    .collect();
                let available = rep.managers_found.iter().any(|m| m == mgr);
                json!({
                    "manager": mgr,
                    "available": available,
                    "package_count": pkgs.len(),
                    "packages": pkgs,
                })
            })
            .collect();
        json!({
            "generated_at": rep.generated_at,
            "managers": managers,
            "winget_bundle_json": winget_bundle,
        })
    })
    .await;
    Json(res.unwrap_or_else(|_| json!({ "error": "Package audit failed" })))
}

async fn api_profile_export(State(state): State<Arc<AppState>>) -> Json<Value> {
    let toml = export_profile_toml(&state.data_dir);
    Json(json!({
        "format": "atlas-profile-v1",
        "filename": "atlas-profile.toml",
        "toml": toml,
    }))
}

#[derive(Deserialize)]
struct ProfileImportReq {
    toml: String,
    #[serde(default)]
    confirmed: bool,
}

async fn api_profile_import(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ProfileImportReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation required to import profile" })),
        );
    }
    match import_profile_toml(&state.data_dir, &req.toml) {
        Ok(settings) => {
            let count = settings.exclusions.len();
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "settings": settings,
                    "imported_exclusions_count": count,
                })),
            )
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

// ============================================================================
// Feature 13: Export PowerShell Plan + Delete-on-Reboot + Context Menu Locks
// ============================================================================

#[derive(Deserialize, Default)]
struct ExportPs1Req {
    plan_id: Option<String>,
    #[serde(default)]
    paths: Option<Vec<String>>,
}

fn validate_export_ps1_inputs(
    plan_id: Option<&str>,
    supplied_paths: &[String],
) -> Result<(), &'static str> {
    if plan_id.is_some() && !supplied_paths.is_empty() {
        return Err(
            "Provide either plan_id or paths, not both, when exporting a PowerShell cleanup script.",
        );
    }
    Ok(())
}

async fn api_plan_export_ps1(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExportPs1Req>,
) -> (StatusCode, Json<Value>) {
    let supplied_paths = req.paths.unwrap_or_default();
    if let Err(msg) = validate_export_ps1_inputs(req.plan_id.as_deref(), &supplied_paths) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": msg })),
        );
    }

    let mut target_paths = Vec::new();
    let mut total_bytes = 0u64;
    let safety_ctx = crate::safety::SafetyContext::for_data_dir(Some(&state.data_dir));

    if let Some(ref pid) = req.plan_id {
        let plan_items = {
            let mut plans = state.plans.lock().unwrap_or_else(|e| e.into_inner());
            plans.get_valid(pid).map(|p| p.items.clone())
        };
        let Some(items) = plan_items else {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": format!("Plan '{}' not found or expired; build a new preview before exporting.", pid)
                })),
            );
        };
        let mut skipped_non_recycle = 0usize;
        for it in &items {
            if !crate::action::is_cleaner_plan_item_actionable(it) {
                if it.kind != "info" && it.blocked_reason.is_none() {
                    skipped_non_recycle += 1;
                }
                continue;
            }
            let pb = PathBuf::from(&it.target);
            if crate::safety::check_deletable_with_context(&pb, &safety_ctx).is_ok() {
                target_paths.push(it.target.clone());
                total_bytes = total_bytes.saturating_add(
                    it.snapshot_size_bytes
                        .unwrap_or((it.size_mb * 1_048_576.0) as u64),
                );
            }
        }
        if target_paths.is_empty() && skipped_non_recycle > 0 {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": "Plan contains only non-recycle actions (such as compression or git cleanup) which cannot be exported as a Recycle Bin PowerShell script."
                })),
            );
        }
    }
    for p in &supplied_paths {
        match validate_local_fs_path(p) {
            Ok(clean) => {
                let pb = PathBuf::from(&clean);
                if let Err(reason) = crate::safety::check_deletable_with_context(&pb, &safety_ctx) {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(
                            json!({ "error": format!("Blocked protected path '{}': {}", clean, reason.message) }),
                        ),
                    );
                }
                if let Ok(m) = std::fs::symlink_metadata(&clean) {
                    total_bytes = total_bytes.saturating_add(m.len());
                }
                target_paths.push(clean);
            }
            Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        }
    }

    // Fallback when neither plan_id nor paths were supplied (e.g. `{}` from HistoryAndUndo):
    // collect safe/low-risk actionable paths from `<data_dir>/cleanup_plan.json`.
    if req.plan_id.is_none() && supplied_paths.is_empty() {
        if let Some(plan_json) = safe_read_json(&state.data_dir.join("cleanup_plan.json")) {
            if let Some(actions) = plan_json.get("actions").and_then(Value::as_array) {
                for act in actions {
                    let risk = act
                        .get("risk")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !matches!(risk.as_str(), "safe" | "low") {
                        continue;
                    }
                    let Some(raw) = act
                        .get("path")
                        .or_else(|| act.get("target"))
                        .and_then(Value::as_str)
                    else {
                        continue;
                    };
                    if let Ok(clean) = validate_local_fs_path(raw) {
                        let pb = PathBuf::from(&clean);
                        if crate::safety::check_deletable_with_context(&pb, &safety_ctx).is_ok() {
                            if let Ok(m) = std::fs::symlink_metadata(&clean) {
                                total_bytes = total_bytes.saturating_add(m.len());
                            }
                            target_paths.push(clean);
                        }
                    }
                }
            }
        }
    }

    if target_paths.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "No eligible recycle targets available to export. Build and review a cleanup plan with concrete file/folder targets first."
            })),
        );
    }

    let script = crate::cli::render_plan_powershell(&target_paths);
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "filename": "atlas-cleanup-plan.ps1",
            "item_count": target_paths.len(),
            "total_bytes": total_bytes,
            "script": script,
        })),
    )
}

async fn api_reboot_delete_list(State(state): State<Arc<AppState>>) -> Json<Value> {
    let items = list_scheduled_reboot_deletions(&state.data_dir);
    Json(json!({
        "requires_elevation": !crate::mft::is_elevated(),
        "queued_items": items,
    }))
}

#[derive(Deserialize)]
struct RebootDeleteReq {
    path: String,
    #[serde(default)]
    confirmed: bool,
}

async fn api_reboot_delete_queue(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RebootDeleteReq>,
) -> (StatusCode, Json<Value>) {
    let clean = match validate_local_fs_path(&req.path) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    };
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation required" })),
        );
    }
    let data_dir = state.data_dir.clone();
    match tokio::task::spawn_blocking(move || {
        schedule_delete_on_reboot(
            &data_dir,
            &PathBuf::from(&clean),
            true,
            "locked temp/cache file",
        )
    })
    .await
    {
        Ok(Ok(entry)) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "path": entry.path,
                "requires_elevation": !crate::mft::is_elevated(),
                "session_id": entry.session_id,
                "message": "Scheduled for removal on next Windows reboot.",
            })),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Delete-on-reboot failed: {e}") })),
        ),
    }
}

async fn api_context_menu_locks_get() -> Json<Value> {
    Json(serde_json::to_value(locks_context_menu_status()).unwrap_or_else(|_| json!({})))
}

#[derive(Deserialize)]
struct ContextMenuToggleReq {
    enabled: bool,
    #[serde(default)]
    confirmed: bool,
}

async fn api_context_menu_locks_set(
    Json(req): Json<ContextMenuToggleReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation required" })),
        );
    }
    let res = if req.enabled {
        match std::env::current_exe() {
            Ok(exe) => register_locks_context_menu(&exe),
            Err(e) => Err(format!("Cannot resolve ATLAS executable path: {e}")),
        }
    } else {
        unregister_locks_context_menu()
    };
    match res {
        Ok(st) => (
            StatusCode::OK,
            Json(serde_json::to_value(st).unwrap_or_else(|_| json!({}))),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
    }
}

// ============================================================================
// Feature 15: Space Story + Local Ollama Auditor + ADB CorpseFinder
// ============================================================================

async fn api_space_story(State(state): State<Arc<AppState>>) -> Json<Value> {
    let storage = safe_read_json(&state.data_dir.join("storage.json"));
    let dups = safe_read_json(&state.data_dir.join("duplicates.json"));
    let story = build_space_story(storage.as_ref(), dups.as_ref());
    Json(serde_json::to_value(story).unwrap_or_else(|_| json!({})))
}

async fn api_ollama_status() -> Json<Value> {
    let st = tokio::task::spawn_blocking(probe_local_ollama_status)
        .await
        .unwrap_or(crate::ai_advisor::OllamaLocalStatus {
            available: false,
            endpoint: LOCAL_OLLAMA_BASE.to_string(),
            models: Vec::new(),
            local_only: true,
        });
    Json(serde_json::to_value(st).unwrap_or_else(|_| json!({})))
}

#[derive(Deserialize)]
struct OllamaAuditReq {
    model: Option<String>,
    question: Option<String>,
    #[serde(default)]
    confirmed: bool,
}

async fn api_ollama_audit(
    State(state): State<Arc<AppState>>,
    Json(req): Json<OllamaAuditReq>,
) -> (StatusCode, Json<Value>) {
    if !req.confirmed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Explicit confirmation required before querying local Ollama" })),
        );
    }
    let storage = safe_read_json(&state.data_dir.join("storage.json"));
    let dups = safe_read_json(&state.data_dir.join("duplicates.json"));
    let story = build_space_story(storage.as_ref(), dups.as_ref());
    let prompt = format!(
        "Local storage summary (metadata only, no file contents):\n{}\n{}\n\nUser question: {}",
        story.headline,
        story.summary_sentences.join(" "),
        req.question
            .as_deref()
            .unwrap_or("Suggest a safe dry-run cleanup priority order.")
    );
    let model = req.model.unwrap_or_else(|| "llama3.2".to_string());
    let endpoint = format!("{LOCAL_OLLAMA_BASE}/api/chat");
    match tokio::task::spawn_blocking(move || {
        query_local_ollama_only(&endpoint, &model, &prompt, true)
    })
    .await
    {
        Ok(Ok(out)) => (
            StatusCode::OK,
            Json(serde_json::to_value(out).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Local Ollama task failed: {e}") })),
        ),
    }
}

#[derive(Deserialize)]
struct AdbCorpsesReq {
    serial: String,
}

async fn api_adb_corpses(Json(req): Json<AdbCorpsesReq>) -> (StatusCode, Json<Value>) {
    match tokio::task::spawn_blocking(move || crate::adb::scan_android_corpses(&req.serial)).await {
        Ok(Ok(rep)) => (
            StatusCode::OK,
            Json(serde_json::to_value(rep).unwrap_or_else(|_| json!({}))),
        ),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("ADB CorpseFinder task failed: {e}") })),
        ),
    }
}

#[cfg(test)]
mod a05_a12_tests {
    use super::*;

    #[test]
    fn export_ps1_rejects_mixed_plan_id_and_paths() {
        assert!(
            validate_export_ps1_inputs(Some("plan_1"), &[r"C:\Temp\a.tmp".to_string()]).is_err()
        );
        assert!(validate_export_ps1_inputs(Some("plan_1"), &[]).is_ok());
        assert!(validate_export_ps1_inputs(None, &[r"C:\Temp\a.tmp".to_string()]).is_ok());
        assert!(validate_export_ps1_inputs(None, &[]).is_ok());
    }
}
