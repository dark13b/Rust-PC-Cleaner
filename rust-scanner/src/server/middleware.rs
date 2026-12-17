use super::AppState;
use axum::extract::{Request, State};
use axum::http::{header, HeaderName, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::sync::Arc;
use subtle::ConstantTimeEq;

pub(super) const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024; // 1 MiB
pub(super) const ATLAS_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-atlas-token");
pub(super) const SEC_FETCH_SITE_HEADER: HeaderName = HeaderName::from_static("sec-fetch-site");
pub(super) fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).expect("OS CSPRNG unavailable for session token generation");
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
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

pub(super) async fn security_middleware(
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
