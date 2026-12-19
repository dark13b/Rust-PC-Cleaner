use super::AppState;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use subtle::ConstantTimeEq;

pub(super) const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024; // 1 MiB
pub(super) const ATLAS_TOKEN_HEADER: HeaderName = HeaderName::from_static("x-atlas-token");
pub(super) const ATLAS_INSTANCE_PROOF_HEADER: HeaderName =
    HeaderName::from_static("x-atlas-instance-proof");
pub(super) const SEC_FETCH_SITE_HEADER: HeaderName = HeaderName::from_static("sec-fetch-site");
pub(super) const SESSION_COOKIE_NAME: &str = "atlas_session";
pub(super) const OFFLINE_CSP: &str = "default-src 'self'; script-src 'self'; object-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

fn attach_security_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    if !headers.contains_key(header::CONTENT_SECURITY_POLICY) {
        headers.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(OFFLINE_CSP),
        );
    }
    if !headers.contains_key(header::X_CONTENT_TYPE_OPTIONS) {
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
    }
    if !headers.contains_key(header::X_FRAME_OPTIONS) {
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    }
    if !headers.contains_key(header::REFERRER_POLICY) {
        headers.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
    }
    resp
}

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

pub(super) fn is_allowed_host(host: &str, port: u16) -> bool {
    let ip_host = format!("127.0.0.1:{}", port);
    let local_host = format!("localhost:{}", port);
    if host == ip_host || host.eq_ignore_ascii_case(&local_host) {
        return true;
    }
    if port == 80 && (host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost")) {
        return true;
    }
    false
}

pub(super) fn is_allowed_origin(origin: &str, port: u16) -> bool {
    let ip_origin = format!("http://127.0.0.1:{}", port);
    let local_origin = format!("http://localhost:{}", port);
    if origin == ip_origin || origin.eq_ignore_ascii_case(&local_origin) {
        return true;
    }
    if port == 80
        && (origin == "http://127.0.0.1" || origin.eq_ignore_ascii_case("http://localhost"))
    {
        return true;
    }
    false
}

pub(super) fn token_matches(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

pub(super) fn compute_instance_proof(secret: &str, message: &str) -> String {
    let key = blake3::hash(secret.as_bytes());
    blake3::keyed_hash(key.as_bytes(), message.as_bytes())
        .to_hex()
        .to_string()
}

pub(super) fn has_valid_session_cookie(headers: &HeaderMap, expected_cookie: &str) -> bool {
    for val in headers.get_all(header::COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let trimmed = pair.trim();
            if let Some((name, value)) = trimmed.split_once('=') {
                if name.trim() == SESSION_COOKIE_NAME
                    && token_matches(value.trim(), expected_cookie)
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Selects the `<meta name="atlas-token">` value for `GET /` responses:
/// returns `session_token` ONLY when the request presents a valid HttpOnly `atlas_session` cookie,
/// never disclosing the token to unauthenticated `GET /` probes (API-01).
pub(crate) fn select_index_meta_token<'a>(headers: &HeaderMap, state: &'a AppState) -> &'a str {
    if has_valid_session_cookie(headers, &state.session_cookie) {
        state.session_token.as_str()
    } else {
        ""
    }
}

fn is_token_exempt_api_path(path: &str) -> bool {
    matches!(
        path,
        "/api/health" | "/api/auth/bootstrap" | "/api/auth/session" | "/api/auth/issue-bootstrap"
    )
}

pub(super) async fn security_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();
    let path = req.uri().path();
    let is_api = path.starts_with("/api/");

    // 1. Strict Host header check (prevents DNS rebinding)
    let host_ok = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| is_allowed_host(h, state.port))
        .unwrap_or(false);
    if !host_ok {
        return attach_security_headers(
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error": "Forbidden Host header"})),
            )
                .into_response(),
        );
    }

    // 2. Fetch-Metadata check:
    //    - Reject cross-site requests everywhere.
    //    - On /api/* routes, also reject same-site (e.g. another localhost port) and unknown values.
    let mut has_fetch_metadata = false;
    if let Some(sfs) = headers.get(&SEC_FETCH_SITE_HEADER) {
        has_fetch_metadata = true;
        let allowed = sfs
            .to_str()
            .map(|v| {
                let t = v.trim();
                if is_api {
                    t.eq_ignore_ascii_case("same-origin") || t.eq_ignore_ascii_case("none")
                } else {
                    !t.eq_ignore_ascii_case("cross-site")
                }
            })
            .unwrap_or(false);
        if !allowed {
            return attach_security_headers(
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error": "Cross-origin requests are forbidden"})),
                )
                    .into_response(),
            );
        }
    }

    // 3. Enforce loopback Origin header:
    //    - On any non-GET request: if Origin is present it must match our exact loopback origin;
    //      if Sec-Fetch-Site is present on /api/* (browser request), Origin must also be present.
    //    - On GET /api/* (except /api/health): if Origin is present it must match our loopback origin.
    let origin_header = headers.get(header::ORIGIN);
    if req.method() != Method::GET {
        if let Some(origin_val) = origin_header {
            let origin_ok = origin_val
                .to_str()
                .ok()
                .map(|o| is_allowed_origin(o, state.port))
                .unwrap_or(false);
            if !origin_ok {
                return attach_security_headers(
                    (
                        StatusCode::FORBIDDEN,
                        Json(json!({"error": "Forbidden Origin header"})),
                    )
                        .into_response(),
                );
            }
        } else if is_api && has_fetch_metadata {
            return attach_security_headers(
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error": "Missing Origin header on browser API mutation"})),
                )
                    .into_response(),
            );
        }
    } else if is_api && path != "/api/health" {
        if let Some(origin_val) = origin_header {
            let origin_ok = origin_val
                .to_str()
                .ok()
                .map(|o| is_allowed_origin(o, state.port))
                .unwrap_or(false);
            if !origin_ok {
                return attach_security_headers(
                    (
                        StatusCode::FORBIDDEN,
                        Json(json!({"error": "Forbidden Origin header"})),
                    )
                        .into_response(),
                );
            }
        }
    }

    // 4. Require per-launch session token on all /api/* routes except health and auth bootstrap routes
    if is_api && !is_token_exempt_api_path(path) {
        let token_ok = headers
            .get(&ATLAS_TOKEN_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(|t| token_matches(t, &state.session_token))
            .unwrap_or(false);
        if !token_ok {
            return attach_security_headers(
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "Missing or invalid session token"})),
                )
                    .into_response(),
            );
        }
    }

    attach_security_headers(next.run(req).await)
}

#[derive(Deserialize)]
pub(super) struct BootstrapRequest {
    nonce: String,
}

/// Exchanges a single-use, short-TTL launch nonce (delivered via `#atlas-bootstrap=<nonce>`)
/// for the `HttpOnly; SameSite=Strict` session cookie and the in-memory `X-Atlas-Token`.
pub(super) async fn api_auth_bootstrap(
    State(state): State<Arc<AppState>>,
    Json(req): Json<BootstrapRequest>,
) -> Response {
    let nonce = req.nonce.trim();
    if !state.consume_bootstrap_nonce(nonce) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"error": "Invalid or expired bootstrap nonce"})),
        )
            .into_response();
    }

    let cookie = format!(
        "{}={}; HttpOnly; SameSite=Strict; Path=/",
        SESSION_COOKIE_NAME, state.session_cookie
    );
    let mut resp = (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "token": state.session_token })),
    )
        .into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

/// Re-hydrates the in-memory `X-Atlas-Token` for an already-bootstrapped browser session
/// carrying the valid `HttpOnly` `atlas_session` cookie (supports reload / SPA navigation).
pub(super) async fn api_auth_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if !has_valid_session_cookie(&headers, &state.session_cookie) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"error": "No active ATLAS session"})),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "token": state.session_token })),
    )
        .into_response()
}

/// Authenticated by the user-private `instance.lock` secret (`X-Atlas-Instance-Proof: <ts>.<mac>`)
/// so a subsequent `atlas.exe` invocation focusing an already-running instance can obtain a
/// fresh single-use bootstrap nonce for the newly opened window/tab.
/// Disabled when running elevated (Administrator): Windows DPAPI binds secrets to the User SID,
/// not the integrity level, so a same-user medium-integrity process must never be allowed to mint
/// a bootstrap nonce for an elevated ATLAS server.
pub(super) async fn api_auth_issue_bootstrap(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if state.is_elevated_auth_lockdown() {
        return (
            StatusCode::FORBIDDEN,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "error": "Bootstrap nonce minting is disabled while ATLAS is running elevated"
            })),
        )
            .into_response();
    }

    let valid = headers
        .get(&ATLAS_INSTANCE_PROOF_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.trim().split_once('.'))
        .and_then(|(ts_str, mac)| {
            let ts = ts_str.parse::<u64>().ok()?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs();
            if now.abs_diff(ts) > 60 {
                return None;
            }
            let expected =
                compute_instance_proof(&state.instance_secret, &format!("issue-bootstrap:{ts}"));
            Some(token_matches(mac, &expected))
        })
        .unwrap_or(false);

    if !valid {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"error": "Invalid instance authentication proof"})),
        )
            .into_response();
    }

    let nonce = state.issue_bootstrap_nonce();
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "nonce": nonce })),
    )
        .into_response()
}
