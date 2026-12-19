//! Phase 4 developer / local-AI read-only routes (`#113..#122`). No route accepts a path, root
//! or any other client-controlled filesystem input: every scan root is derived server-side.

use super::AppState;
use crate::cleaners::ai_models::{jan_model_roots, scan_ai_hub, AiModelRoots};
use crate::cleaners::dev_env::phase4_dev::{build_dev_audit, container_runtimes_report, DevRoots};
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

pub(super) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/dev/containers", get(api_dev_containers))
        .route("/api/ai/hub", get(api_ai_hub))
        .route("/api/dev/audit", get(api_dev_audit))
}

async fn api_dev_containers() -> Json<Value> {
    Json(
        tokio::task::spawn_blocking(container_runtimes_report)
            .await
            .unwrap_or_else(|_| json!({ "runtimes": [] })),
    )
}

async fn api_ai_hub() -> Json<Value> {
    let report = tokio::task::spawn_blocking(|| {
        let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from);
        let appdata = std::env::var_os("APPDATA").map(std::path::PathBuf::from);
        let jan = jan_model_roots(home.as_deref(), appdata.as_deref());
        serde_json::to_value(scan_ai_hub(&AiModelRoots::from_env(), &jan)).unwrap_or(Value::Null)
    })
    .await
    .unwrap_or(Value::Null);
    Json(if report.is_null() {
        json!({ "total_bytes": 0, "duplicate_waste_bytes": 0, "models": [] })
    } else {
        report
    })
}

/// `git_maintenance` comes from the cached collector output (`git_repos.json`) so the request
/// never spawns per-repo git processes.
fn cached_git_maintenance(data_dir: &Path) -> Value {
    crate::paths::safe_read_json(&data_dir.join("git_repos.json"))
        .map(|v| v["git_maintenance"].clone())
        .filter(Value::is_array)
        .unwrap_or_else(|| json!([]))
}

async fn api_dev_audit(State(state): State<Arc<AppState>>) -> Json<Value> {
    let data_dir = state.data_dir.clone();
    let audit = tokio::task::spawn_blocking(move || {
        build_dev_audit(&DevRoots::from_env(), cached_git_maintenance(&data_dir))
    })
    .await
    .unwrap_or(Value::Null);
    Json(audit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn containers_route_always_reports_both_runtimes_without_erroring() {
        let Json(v) = api_dev_containers().await;
        let runtimes = v["runtimes"].as_array().unwrap();
        assert_eq!(runtimes.len(), 2);
        for r in runtimes {
            assert!(r["daemon_running"].is_boolean());
            assert!(r["status_note"].is_string());
            assert!(r["volume_warning"]
                .as_str()
                .unwrap()
                .contains("volume prune"));
        }
    }

    #[test]
    fn git_maintenance_is_read_from_cached_dataset_only() {
        let dir = std::env::temp_dir().join(format!("atlas_p4route_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(cached_git_maintenance(&dir), json!([]));
        std::fs::write(
            dir.join("git_repos.json"),
            r#"{"git_maintenance":[{"repo_path":"C:\\r"}]}"#,
        )
        .unwrap();
        assert_eq!(cached_git_maintenance(&dir)[0]["repo_path"], "C:\\r");
        std::fs::write(dir.join("git_repos.json"), r#"{"git_maintenance":"nope"}"#).unwrap();
        assert_eq!(cached_git_maintenance(&dir), json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
