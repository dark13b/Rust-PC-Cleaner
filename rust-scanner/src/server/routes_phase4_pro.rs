//! Phase 4 Worker 2 read-only HTTP route (`GET /api/pro/cleaners-summary`).

use super::AppState;
use crate::cleaners::pro_apps::phase4_pro::build_pro_cleaners_summary;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SummaryQuery {
    min_age_days: Option<u64>,
}

pub(super) fn router() -> Router<Arc<AppState>> {
    Router::new().route("/api/pro/cleaners-summary", get(api_pro_cleaners_summary))
}

async fn api_pro_cleaners_summary(
    query: Result<Query<SummaryQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let min_age_days = match query {
        Ok(Query(q)) => q.min_age_days.unwrap_or(0).min(3650),
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("Invalid query parameters: {e}") })),
            )
                .into_response();
        }
    };
    match tokio::task::spawn_blocking(move || build_pro_cleaners_summary(min_age_days)).await {
        Ok(summary) => (StatusCode::OK, Json(summary)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Summary task failed: {e}") })),
        )
            .into_response(),
    }
}
