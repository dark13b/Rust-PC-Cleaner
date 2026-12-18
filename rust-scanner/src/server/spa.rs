use super::middleware::has_valid_session_cookie;
use super::AppState;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use std::path::Path;
use std::sync::Arc;

include!(concat!(env!("OUT_DIR"), "/dashboard_assets.rs"));

const OFFLINE_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'";

fn inject_atlas_token(html_bytes: &[u8], token: &str) -> String {
    let html = String::from_utf8_lossy(html_bytes);
    let meta_tag = format!("<meta name=\"atlas-token\" content=\"{}\" />", token);
    if html.contains("</head>") {
        html.replacen("</head>", &format!("    {}\n  </head>", meta_tag), 1)
    } else {
        format!("{}\n{}", meta_tag, html)
    }
}

fn content_type_for_path(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("txt") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

pub(super) async fn serve_embedded_spa(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let req_path = uri.path().trim_start_matches('/');
    let candidate = if req_path.is_empty() {
        "index.html"
    } else {
        req_path
    };

    if candidate != "index.html" {
        if let Some(asset) = dashboard_asset(candidate) {
            let mime = content_type_for_path(candidate);
            return (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CONTENT_SECURITY_POLICY, OFFLINE_CSP),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::X_FRAME_OPTIONS, "DENY"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
                asset,
            )
                .into_response();
        }
    }

    // Serve index.html (root and SPA fallback). Only inject session_token when the request
    // already holds the valid HttpOnly atlas_session cookie (supports F5 reload while never
    // disclosing the session token to unauthenticated local GET / probes).
    if let Some(index) = dashboard_asset("index.html") {
        let token_for_meta = if has_valid_session_cookie(&headers, &state.session_cookie) {
            state.session_token.as_str()
        } else {
            ""
        };
        let body = inject_atlas_token(index, token_for_meta);
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                (header::CONTENT_SECURITY_POLICY, OFFLINE_CSP),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::X_FRAME_OPTIONS, "DENY"),
                (header::REFERRER_POLICY, "no-referrer"),
            ],
            body,
        )
            .into_response();
    }

    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

#[test]
fn index_html_references_real_bundled_assets() {
    let index = std::str::from_utf8(dashboard_asset("index.html").unwrap()).unwrap();
    let mut scripts = 0;
    for url in index.split('"').filter(|url| url.starts_with("/assets/")) {
        assert!(!dashboard_asset(&url[1..]).unwrap().is_empty(), "{url}");
        scripts += usize::from(url.ends_with(".js"));
    }
    assert!(scripts > 0);
    assert!(dashboard_asset("../index.html").is_none());
}
