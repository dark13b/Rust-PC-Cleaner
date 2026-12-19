use super::middleware::{select_index_meta_token, OFFLINE_CSP};
use super::AppState;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use std::path::Path;
use std::sync::Arc;

include!(concat!(env!("OUT_DIR"), "/dashboard_assets.rs"));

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
        let token_for_meta = select_index_meta_token(&headers, &state);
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

    // #102: Enforce zero inline script bodies and zero inline on*= event handler attributes
    let lower = index.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(pos) = rest.find("<script") {
        let after_tag = &rest[pos..];
        let Some(gt) = after_tag.find('>') else {
            panic!("unclosed <script> tag in index.html");
        };
        let open_tag = &after_tag[..gt];
        assert!(
            open_tag.contains("src="),
            "inline <script> without src attribute forbidden: {open_tag}"
        );
        let body_start = &after_tag[gt + 1..];
        let Some(close_pos) = body_start.find("</script>") else {
            panic!("missing </script> in index.html");
        };
        assert!(
            body_start[..close_pos].trim().is_empty(),
            "inline <script> body content forbidden in index.html"
        );
        rest = &body_start[close_pos + "</script>".len()..];
    }

    let mut tag_scan = lower.as_str();
    while let Some(lt) = tag_scan.find('<') {
        let after_lt = &tag_scan[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            break;
        };
        let tag = &after_lt[..gt];
        for tok in tag.split_whitespace().skip(1) {
            if let Some((attr, _)) = tok.split_once('=') {
                let attr_clean = attr.trim_start_matches(['/', '"', '\'']);
                assert!(
                    !(attr_clean.starts_with("on")
                        && attr_clean.len() > 2
                        && attr_clean[2..].bytes().all(|b| b.is_ascii_alphabetic())),
                    "inline event handler attribute '{attr_clean}' forbidden in index.html"
                );
            }
        }
        tag_scan = &after_lt[gt + 1..];
    }
}
