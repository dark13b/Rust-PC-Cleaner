use super::middleware::{ATLAS_TOKEN_HEADER, SEC_FETCH_SITE_HEADER};
use super::*;
use axum::body::Body;
use axum::http::{header, Method, Request as HttpRequest, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use tower::ServiceExt;
static SERVER_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) fn test_app() -> (Router, Arc<AppState>) {
    let seq = SERVER_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("atlas_server_test_{}_{}", std::process::id(), seq));
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::create_dir_all(&dir);
    let state = AppState::new_for_test("127.0.0.1".to_string(), 8742, dir);
    let router = build_router(Arc::clone(&state));
    (router, state)
}

#[tokio::test]
async fn foreign_origin_on_post_returns_403() {
    let (app, state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "https://evil.example")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"confirmed":true,"paths":["C:\\tmp\\x"]}"#))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());
}

#[tokio::test]
async fn sec_fetch_site_cross_site_returns_403() {
    let (app, state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/bundle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&SEC_FETCH_SITE_HEADER, "cross-site")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn bad_host_returns_403() {
    let (app, state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/bundle")
        .header(header::HOST, "evil.example:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn progress_is_authenticated_and_scoped_to_exact_operation() {
    let (app, state) = test_app();
    state.recycle_progress.insert(
        "plan-a".into(),
        crate::action::CleanupProgress {
            total: 4,
            checked: 4,
            processed: 2,
            failed: 1,
        },
    );
    let request = |id: &str, auth: bool| {
        let mut req = HttpRequest::builder()
            .uri(format!("/api/operations/{id}/progress"))
            .header(header::HOST, "127.0.0.1:8742");
        if auth {
            req = req.header(&ATLAS_TOKEN_HEADER, state.session_token.as_str());
        }
        req.body(Body::empty()).unwrap()
    };
    let denied = app.clone().oneshot(request("plan-a", false)).await.unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    for (id, expected) in [
        ("plan-b", serde_json::Value::Null),
        (
            "plan-a",
            serde_json::json!({"total":4,"checked":4,"processed":2,"failed":1}),
        ),
    ] {
        let res = app.clone().oneshot(request(id, true)).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            expected
        );
    }
}

#[tokio::test]
async fn missing_token_returns_401() {
    let (app, _state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/inspect-path")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"path":"C:\\"}"#))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn valid_token_and_same_origin_returns_200() {
    let (app, state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/verify-paths")
        .header(header::HOST, "localhost:8742")
        .header(header::ORIGIN, "http://localhost:8742")
        .header(&SEC_FETCH_SITE_HEADER, "same-origin")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"paths":[]}"#))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());
}

#[tokio::test]
async fn health_has_no_cors_header_even_with_foreign_origin() {
    let (app, _state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/health")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "https://evil.example")
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());
}

#[tokio::test]
async fn oversized_body_exceeding_1mb_is_rejected() {
    let (app, state) = test_app();
    let oversized = vec![b'a'; MAX_REQUEST_BODY_BYTES + 1024];
    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/verify-paths")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(oversized))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
#[cfg(feature = "dashboard-tests")]
async fn index_html_hides_token_unauthenticated_and_bootstraps_via_nonce_cookie() {
    let (app, state) = test_app();

    // 1. Unauthenticated GET / must NEVER disclose session_token
    let unauth_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/")
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::OK);
    let unauth_bytes = unauth_resp.into_body().collect().await.unwrap().to_bytes();
    let unauth_html = String::from_utf8_lossy(&unauth_bytes);
    assert!(
        !unauth_html.contains(&state.session_token),
        "unauthenticated GET / must never leak session_token"
    );
    assert!(unauth_html.contains("<meta name=\"atlas-token\" content=\"\" />"));

    // 2. Single-use bootstrap nonce exchanges for HttpOnly cookie + token
    let nonce = state.issue_bootstrap_nonce();
    let boot_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/bootstrap")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(&SEC_FETCH_SITE_HEADER, "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"nonce": nonce}).to_string()))
        .unwrap();
    let boot_resp = app.clone().oneshot(boot_req).await.unwrap();
    assert_eq!(boot_resp.status(), StatusCode::OK);
    let set_cookie = boot_resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("Set-Cookie header present")
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Strict"));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
    let boot_json: Value =
        serde_json::from_slice(&boot_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(boot_json["token"], state.session_token);

    // 3. Replaying the same bootstrap nonce must fail with 401
    let replay_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/bootstrap")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(&SEC_FETCH_SITE_HEADER, "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"nonce": nonce}).to_string()))
        .unwrap();
    let replay_resp = app.clone().oneshot(replay_req).await.unwrap();
    assert_eq!(replay_resp.status(), StatusCode::UNAUTHORIZED);

    // 4. Reloading GET / with the HttpOnly cookie injects session_token
    let authed_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::COOKIE, &cookie_pair)
        .body(Body::empty())
        .unwrap();
    let authed_resp = app.clone().oneshot(authed_req).await.unwrap();
    assert_eq!(authed_resp.status(), StatusCode::OK);
    let authed_bytes = authed_resp.into_body().collect().await.unwrap().to_bytes();
    let authed_html = String::from_utf8_lossy(&authed_bytes);
    let expected_meta = format!(
        "<meta name=\"atlas-token\" content=\"{}\" />",
        state.session_token
    );
    assert!(authed_html.contains(&expected_meta));

    // 5. POST /api/auth/session with valid cookie returns token; without cookie returns 401
    let sess_ok = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/session")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(header::COOKIE, &cookie_pair)
        .body(Body::empty())
        .unwrap();
    let sess_resp = app.clone().oneshot(sess_ok).await.unwrap();
    assert_eq!(sess_resp.status(), StatusCode::OK);

    let sess_no_cookie = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/session")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    let sess_fail = app.oneshot(sess_no_cookie).await.unwrap();
    assert_eq!(sess_fail.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[cfg(feature = "dashboard-tests")]
async fn index_html_sets_offline_csp_and_security_headers() {
    let (app, _state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/")
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let headers = resp.headers();
    let csp = headers
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|v| v.to_str().ok())
        .expect("content-security-policy header present");
    assert!(
        csp.contains("default-src 'self'"),
        "CSP should contain default-src 'self', got: {}",
        csp
    );
    assert!(
        csp.contains("frame-ancestors 'none'"),
        "CSP should contain frame-ancestors 'none', got: {}",
        csp
    );
    assert_eq!(
        headers
            .get(header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers
            .get(header::X_FRAME_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        headers
            .get(header::REFERRER_POLICY)
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
}

#[tokio::test]
async fn execute_with_forged_item_id_is_rejected() {
    let (app, state) = test_app();

    // Create a real server-side plan first
    let plan_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/section-prompt/plan")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"section":"projects","prompt":"clean"}"#))
        .unwrap();
    let plan_resp = app.clone().oneshot(plan_req).await.unwrap();
    assert_eq!(plan_resp.status(), StatusCode::OK);
    let plan_bytes = plan_resp.into_body().collect().await.unwrap().to_bytes();
    let plan_json: Value = serde_json::from_slice(&plan_bytes).unwrap();
    let plan_id = plan_json["plan_id"].as_str().expect("plan_id returned");

    // Attempt execute with a forged item_id
    let exec_body = json!({
        "confirmed": true,
        "plan_id": plan_id,
        "item_ids": ["FORGED-999"]
    });
    let exec_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/section-prompt/execute")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(exec_body.to_string()))
        .unwrap();
    let exec_resp = app.oneshot(exec_req).await.unwrap();
    assert_eq!(exec_resp.status(), StatusCode::BAD_REQUEST);
    let err_bytes = exec_resp.into_body().collect().await.unwrap().to_bytes();
    let err_json: Value = serde_json::from_slice(&err_bytes).unwrap();
    assert_eq!(err_json["code"], "FORGED_ITEM_ID", "{err_json}");
    assert!(err_json["error"].as_str().unwrap().contains("FORGED-999"));
}

#[tokio::test]
async fn recycle_rejects_deleting_last_copy_of_duplicate_group() {
    let (app, state) = test_app();
    let dup_dir = state.data_dir.join("dup_srv_test");
    let _ = fs::remove_dir_all(&dup_dir);
    fs::create_dir_all(&dup_dir).unwrap();

    let c1 = dup_dir.join("a.tmp");
    let c2 = dup_dir.join("b.tmp");
    fs::write(&c1, b"same").unwrap();
    fs::write(&c2, b"same").unwrap();

    crate::paths::atomic_write_json(
        &state.data_dir.join("duplicates.json"),
        &json!({
            "verified_groups": [{
                "hash_sha256": "cafebabe00112233",
                "files": [
                    { "name": "a.tmp", "path": c1.to_string_lossy() },
                    { "name": "b.tmp", "path": c2.to_string_lossy() }
                ]
            }]
        }),
    )
    .unwrap();

    let body = json!({
        "confirmed": true,
        "group_hash": "cafebabe00112233",
        "paths": [c1.to_string_lossy(), c2.to_string_lossy()]
    });
    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(c1.exists() && c2.exists());

    let _ = fs::remove_dir_all(&dup_dir);
}

#[tokio::test]
async fn recycle_rejects_raw_paths_without_plan_id_or_group_hash() {
    let (app, state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"confirmed":true,"paths":["C:\\tmp\\x"]}"#))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn storage_stream_emits_sse_status_and_delta_events() {
    let (app, state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/storage/stream")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ctype = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ctype.contains("text/event-stream"),
        "expected text/event-stream, got {}",
        ctype
    );

    // Broadcast a live folder delta and verify it arrives on the SSE stream
    let _ = state.storage_delta_tx.send(FolderSizeDelta {
        folder: r"C:\Work".to_string(),
        delta_bytes: 4096,
        new_total_bytes: 16384,
        files_delta: 1,
        timestamp: "2026-01-01T00:00:00Z".to_string(),
    });

    let mut body = resp.into_body();
    let frame1 = body.frame().await.unwrap().unwrap();
    let text1 = String::from_utf8_lossy(frame1.data_ref().unwrap()).to_string();
    assert!(text1.contains("event: status"), "got: {}", text1);
    assert!(text1.contains("storage_deltas"), "got: {}", text1);

    let frame2 = body.frame().await.unwrap().unwrap();
    let text2 = String::from_utf8_lossy(frame2.data_ref().unwrap()).to_string();
    assert!(text2.contains("event: delta"), "got: {}", text2);
    assert!(text2.contains("4096"), "got: {}", text2);
}

#[tokio::test]
async fn history_and_restore_end_to_end_via_http() {
    let (app, state) = test_app();
    let work_dir = std::env::temp_dir().join(format!("atlas_http_undo_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir).unwrap();

    let f1 = work_dir.join("e2e_one.txt");
    let b1 = b"HTTP E2E file one payload".to_vec();
    fs::write(&f1, &b1).unwrap();

    // 1. Plan recycle
    let plan_body = json!({
        "paths": [f1.to_string_lossy()]
    });
    let plan_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle/plan")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(plan_body.to_string()))
        .unwrap();
    let plan_resp = app.clone().oneshot(plan_req).await.unwrap();
    assert_eq!(plan_resp.status(), StatusCode::OK);
    let plan_json: Value =
        serde_json::from_slice(&plan_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let plan_id = plan_json["plan_id"].as_str().unwrap().to_string();
    let item_ids: Vec<String> = plan_json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str().map(str::to_string))
        .collect();
    assert_eq!(item_ids.len(), 1);

    // 2. Execute recycle
    let exec_body = json!({
        "confirmed": true,
        "plan_id": plan_id,
        "item_ids": item_ids
    });
    let exec_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(exec_body.to_string()))
        .unwrap();
    let exec_resp = app.clone().oneshot(exec_req).await.unwrap();
    assert_eq!(exec_resp.status(), StatusCode::OK);
    let exec_json: Value =
        serde_json::from_slice(&exec_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(exec_json["moved_count"].as_u64(), Some(1));
    assert!(!f1.exists());

    // 3. Query GET /api/history
    let hist_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/history?limit=10")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let hist_resp = app.clone().oneshot(hist_req).await.unwrap();
    assert_eq!(hist_resp.status(), StatusCode::OK);
    let hist_json: Value =
        serde_json::from_slice(&hist_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let session_id = hist_json["last_restorable_session_id"]
        .as_str()
        .expect("last_restorable_session_id present")
        .to_string();
    assert_eq!(hist_json["last_restorable_item_count"].as_u64(), Some(1));

    // 4. Restore via POST /api/restore
    let restore_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/restore")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"session_id": session_id}).to_string()))
        .unwrap();
    let restore_resp = app.oneshot(restore_req).await.unwrap();
    assert_eq!(restore_resp.status(), StatusCode::OK);
    let restore_json: Value =
        serde_json::from_slice(&restore_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(restore_json["restored_count"].as_u64(), Some(1));
    assert_eq!(restore_json["failed_count"].as_u64(), Some(0));

    assert_eq!(fs::read(&f1).unwrap(), b1);

    let _ = fs::remove_dir_all(&work_dir);
    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn settings_and_duplicate_ignore_endpoints_require_token_and_persist() {
    let (app, state) = test_app();

    // Missing token -> 401
    let unauth_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/settings")
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // PUT /api/settings with token -> 200 and persisted
    let put_body = json!({
        "exclusions": ["*.bak", "D:\\KeepThis"],
        "min_project_age_days": 21,
        "ignored_duplicate_groups": [],
        "font_scale": 125,
        "reduced_motion": true,
        "high_contrast": true,
        "chart_palette": "okabe-ito"
    });
    let put_req = HttpRequest::builder()
        .method(Method::PUT)
        .uri("/api/settings")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(put_body.to_string()))
        .unwrap();
    let put_resp = app.clone().oneshot(put_req).await.unwrap();
    assert_eq!(put_resp.status(), StatusCode::OK);
    let put_bytes = put_resp.into_body().collect().await.unwrap().to_bytes();
    let put_json: Value = serde_json::from_slice(&put_bytes).unwrap();
    assert_eq!(put_json["font_scale"], 125);
    assert_eq!(put_json["min_project_age_days"], 21);
    assert_eq!(put_json["high_contrast"], true);
    assert_eq!(put_json["chart_palette"], "okabe-ito");

    // POST /api/duplicates/ignore -> persists hash
    let ign_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/duplicates/ignore")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"hash_sha256":"abc12345"}"#))
        .unwrap();
    let ign_resp = app.clone().oneshot(ign_req).await.unwrap();
    assert_eq!(ign_resp.status(), StatusCode::OK);
    let ign_bytes = ign_resp.into_body().collect().await.unwrap().to_bytes();
    let ign_json: Value = serde_json::from_slice(&ign_bytes).unwrap();
    assert_eq!(ign_json["ignored_duplicate_groups"], json!(["abc12345"]));

    // GET /api/settings reflects both
    let get_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/settings")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let get_resp = app.oneshot(get_req).await.unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let get_bytes = get_resp.into_body().collect().await.unwrap().to_bytes();
    let get_json: Value = serde_json::from_slice(&get_bytes).unwrap();
    assert_eq!(get_json["font_scale"], 125);
    assert_eq!(get_json["high_contrast"], true);
    assert_eq!(get_json["chart_palette"], "okabe-ito");
    assert_eq!(get_json["ignored_duplicate_groups"], json!(["abc12345"]));
}

#[tokio::test]
async fn ws9_startup_and_leftovers_endpoints_enforce_auth_and_confirmation() {
    let (app, state) = test_app();

    // Missing token on GET /api/startup -> 401
    let unauth_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/startup")
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // Foreign Origin on POST /api/startup/toggle -> 403
    let foreign_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/startup/toggle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "https://evil.example")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            r#"{"scope":"HKCU","name":"Fake","enable":false}"#,
        ))
        .unwrap();
    let foreign_resp = app.clone().oneshot(foreign_req).await.unwrap();
    assert_eq!(foreign_resp.status(), StatusCode::FORBIDDEN);

    // POST /api/apps/leftovers/reg-remove without confirmed:true -> 400
    let unconfirmed_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/apps/leftovers/reg-remove")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"hive":"HKCU","subkey":"NonExistent"}"#))
        .unwrap();
    let unconfirmed_resp = app.clone().oneshot(unconfirmed_req).await.unwrap();
    assert_eq!(unconfirmed_resp.status(), StatusCode::BAD_REQUEST);

    // POST /api/apps/leftovers/reg-export with traversal subkey -> 400
    let bad_subkey_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/apps/leftovers/reg-export")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"hive":"HKCU","subkey":"..\\Run"}"#))
        .unwrap();
    let bad_subkey_resp = app.oneshot(bad_subkey_req).await.unwrap();
    assert_eq!(bad_subkey_resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn snapshots_diff_endpoint_requires_token_and_returns_growth() {
    let (app, state) = test_app();

    // Missing token -> 401
    let unauth_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/snapshots/diff?baseline=last_scan")
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // Invalid baseline -> 400
    let bad_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/snapshots/diff?baseline=invalid")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let bad_resp = app.clone().oneshot(bad_req).await.unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    // Write two temp snapshots into state.data_dir/snapshots/
    let now = Utc::now();
    let mb = 1024 * 1024u64;
    crate::snapshots::save_snapshot_from_entries(
        &state.data_dir,
        vec![
            (r"C:\".to_string(), 1000 * mb, 100),
            (r"C:\Users\Test\Downloads".to_string(), 200 * mb, 20),
        ],
        now - chrono::Duration::days(7),
    )
    .unwrap();
    crate::snapshots::save_snapshot_from_entries(
        &state.data_dir,
        vec![
            (r"C:\".to_string(), 1600 * mb, 130),
            (r"C:\Users\Test\Downloads".to_string(), 800 * mb, 50),
        ],
        now,
    )
    .unwrap();

    let ok_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/snapshots/diff?baseline=last_week")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let ok_resp = app.oneshot(ok_req).await.unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_bytes = ok_resp.into_body().collect().await.unwrap().to_bytes();
    let ok_json: Value = serde_json::from_slice(&ok_bytes).unwrap();
    assert_eq!(ok_json["available"], true);
    assert_eq!(ok_json["baseline"], "last_week");
    assert_eq!(ok_json["entries"][0]["path"], r"C:\Users\Test\Downloads");
    assert_eq!(ok_json["entries"][0]["delta_bytes"], 600 * mb);
}

#[tokio::test]
async fn cleaners_routes_enforce_auth_and_two_step_compress_flow() {
    let data_dir =
        std::env::temp_dir().join(format!("atlas_cleaners_route_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&data_dir);
    fs::create_dir_all(&data_dir).unwrap();

    let state = AppState::new_for_test("127.0.0.1".to_string(), 8742, data_dir.clone());
    let app = build_router(Arc::clone(&state));

    // 1. Missing token on /api/cleaners/scan -> 401
    let unauth_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/cleaners/scan?category=pro_apps")
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    let unauth_resp = app.clone().oneshot(unauth_req).await.unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Protected root rejected on /api/cleaners/compress/preview -> 400
    let prot_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/cleaners/compress/preview")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"path":"C:\\Windows"}"#))
        .unwrap();
    let prot_resp = app.clone().oneshot(prot_req).await.unwrap();
    assert_eq!(prot_resp.status(), StatusCode::BAD_REQUEST);

    // 3. Temp dir preview returns plan_id + command_preview
    let cold_dir = data_dir.join("cold_archive");
    fs::create_dir_all(&cold_dir).unwrap();
    fs::write(cold_dir.join("sample.txt"), "hello world\n".repeat(1000)).unwrap();

    let prev_body = json!({
        "path": cold_dir.to_string_lossy().to_string(),
        "min_age_days": 0
    });
    let prev_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/cleaners/compress/preview")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(prev_body.to_string()))
        .unwrap();
    let prev_resp = app.clone().oneshot(prev_req).await.unwrap();
    assert_eq!(prev_resp.status(), StatusCode::OK);
    let prev_bytes = prev_resp.into_body().collect().await.unwrap().to_bytes();
    let prev_json: Value = serde_json::from_slice(&prev_bytes).unwrap();
    let plan_id = prev_json["plan_id"].as_str().expect("plan_id").to_string();
    assert!(prev_json["preview"]["command_preview"]
        .as_str()
        .unwrap_or("")
        .contains("/EXE:LZX"));

    // 4. Execute without confirmed: true -> 400
    let unconf_body = json!({
        "confirmed": false,
        "plan_id": plan_id,
        "item_ids": ["CMP-1"]
    });
    let unconf_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/cleaners/compress/execute")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(unconf_body.to_string()))
        .unwrap();
    let unconf_resp = app.oneshot(unconf_req).await.unwrap();
    assert_eq!(unconf_resp.status(), StatusCode::BAD_REQUEST);

    let _ = fs::remove_dir_all(&data_dir);
}

#[test]
fn explorer_path_normalization_handles_spaces_slashes_and_verbatim_prefixes() {
    use super::routes_system::{build_explorer_select_raw_arg, normalize_explorer_path};

    assert_eq!(
        normalize_explorer_path(r"\\?\C:\Users\Sample User\Desktop\test.txt"),
        r"C:\Users\Sample User\Desktop\test.txt"
    );
    assert_eq!(
        normalize_explorer_path("D:/Example Projects/Demo App/dist/"),
        r"D:\Example Projects\Demo App\dist"
    );
    assert_eq!(normalize_explorer_path(r"C:\"), r"C:\");
    assert_eq!(
        normalize_explorer_path(r"\\?\UNC\server\share\file.txt"),
        r"\\server\share\file.txt"
    );
    assert_eq!(
        build_explorer_select_raw_arg(r"C:\Program Files\My App\file, 1.txt"),
        r#"/select,"C:\Program Files\My App\file, 1.txt""#
    );
}

#[tokio::test]
async fn middleware_blocks_same_site_api_and_missing_origin_on_browser_mutations() {
    let (app, state) = test_app();

    // Another localhost port sends Sec-Fetch-Site: same-site -> must be 403 on /api/*
    let same_site_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/overview")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&SEC_FETCH_SITE_HEADER, "same-site")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(same_site_req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    // Browser POST /api/* with Sec-Fetch-Site but missing Origin -> must be 403
    let missing_origin_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/verify-paths")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&SEC_FETCH_SITE_HEADER, "same-origin")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"paths":[]}"#))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(missing_origin_req)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Port 80 allows portless localhost Host and Origin
    assert!(middleware::is_allowed_host("localhost", 80));
    assert!(middleware::is_allowed_host("127.0.0.1", 80));
    assert!(middleware::is_allowed_origin("http://localhost", 80));
    assert!(!middleware::is_allowed_host("localhost", 8742));
}

#[tokio::test]
async fn health_challenge_and_issue_bootstrap_enforce_instance_hmac() {
    let (app, state) = test_app();
    let challenge = "deadbeef0123456789abcdef";
    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri(format!("/api/health?challenge={challenge}"))
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(
        body["proof"],
        compute_health_proof(state.instance_secret(), challenge)
    );

    // Forged instance proof must return 401
    let bad_issue = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/issue-bootstrap")
        .header(header::HOST, "127.0.0.1:8742")
        .header("x-atlas-instance-proof", "0.forged")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(bad_issue).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    // Valid instance proof returns a working bootstrap nonce
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let proof = compute_issue_bootstrap_proof(state.instance_secret(), ts);
    let ok_issue = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/issue-bootstrap")
        .header(header::HOST, "127.0.0.1:8742")
        .header("x-atlas-instance-proof", format!("{ts}.{proof}"))
        .body(Body::empty())
        .unwrap();
    let ok_resp = app.oneshot(ok_issue).await.unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_body: Value =
        serde_json::from_slice(&ok_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let nonce = ok_body["nonce"].as_str().expect("nonce string");
    assert!(state.consume_bootstrap_nonce(nonce));
}

#[tokio::test]
async fn mutating_system_endpoints_require_explicit_confirmed_flag() {
    let (app, state) = test_app();
    let cases = [
        (
            "/api/startup/toggle",
            r#"{"scope":"HKCU","name":"Fake","enable":false}"#,
        ),
        ("/api/startup/undo", r#"{"item_id":"it_1"}"#),
        (
            "/api/apps/uninstall",
            r#"{"hive":"HKCU","subkey":"FakeApp"}"#,
        ),
        ("/api/platform/context-menu", r#"{"enabled":true}"#),
    ];
    for (uri, payload) in cases {
        let req = HttpRequest::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "{uri} must require confirmed: true"
        );
    }
}

#[tokio::test]
async fn path_endpoints_reject_unc_device_and_quoted_paths_and_cleaners_reject_scan_roots() {
    let (app, state) = test_app();
    let bad_paths = [
        r"\\evil.example\share\file.txt",
        r"\\?\UNC\evil.example\share\file.txt",
        r"\\.\PhysicalDrive0",
        r"\\?\GLOBALROOT\Device\Harddisk0",
        "C:\\Users\\bad\"quote",
    ];
    for bad in bad_paths {
        for uri in ["/api/open-folder", "/api/inspect-path"] {
            let req = HttpRequest::builder()
                .method(Method::POST)
                .uri(uri)
                .header(header::HOST, "127.0.0.1:8742")
                .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"path": bad}).to_string()))
                .unwrap();
            assert_eq!(
                app.clone().oneshot(req).await.unwrap().status(),
                StatusCode::BAD_REQUEST,
                "{uri} must reject {bad}"
            );
        }
    }

    // /api/index/children rejects UNC path
    let idx_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/index/children?path=%5C%5Cevil.example%5Cshare")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(idx_req).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // /api/cleaners/plan rejects arbitrary client-supplied scan_roots
    let plan_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/cleaners/plan")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"category": "pro_apps", "scan_roots": ["C:\\"]}).to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(plan_req).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // PUT /api/settings requires confirm_danger_mode and confirm_clear_exclusions
    let enable_danger_no_confirm = HttpRequest::builder()
        .method(Method::PUT)
        .uri("/api/settings")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"danger_mode_enabled": true}).to_string()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(enable_danger_no_confirm)
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    let add_excl = HttpRequest::builder()
        .method(Method::PUT)
        .uri("/api/settings")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"exclusions": ["D:\\Keep"]}).to_string()))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(add_excl).await.unwrap().status(),
        StatusCode::OK
    );

    let clear_excl_no_confirm = HttpRequest::builder()
        .method(Method::PUT)
        .uri("/api/settings")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"exclusions": []}).to_string()))
        .unwrap();
    assert_eq!(
        app.oneshot(clear_excl_no_confirm).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn storage_stream_enforces_max_concurrent_sse_connections() {
    let (app, state) = test_app();
    let mut guards = Vec::new();
    for _ in 0..MAX_SSE_CONNECTIONS {
        guards.push(
            Arc::clone(&state.sse_permits)
                .try_acquire_owned()
                .expect("acquire SSE permit"),
        );
    }
    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/storage/stream")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    drop(guards);
}

#[tokio::test]
async fn issue_bootstrap_is_blocked_when_elevated_hr01() {
    let (app, state) = test_app();
    state
        .elevated_auth_lockdown
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let proof = compute_issue_bootstrap_proof(state.instance_secret(), ts);
    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/issue-bootstrap")
        .header(header::HOST, "127.0.0.1:8742")
        .header("x-atlas-instance-proof", format!("{ts}.{proof}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[cfg(windows)]
#[tokio::test]
async fn open_folder_rejects_ntfs_directory_junction_hr02() {
    let (app, state) = test_app();
    let target_dir = state.data_dir.join("real_target");
    let junction_dir = state.data_dir.join("junction_link");
    fs::create_dir_all(&target_dir).unwrap();

    let status = std::process::Command::new(crate::platform::resolve_system32_exe("cmd.exe"))
        .args([
            "/C",
            "mklink",
            "/J",
            &junction_dir.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .status()
        .expect("invoke mklink /J");
    assert!(status.success(), "mklink /J failed in test fixture");

    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/open-folder")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"path": junction_dir.to_string_lossy().to_string()}).to_string(),
        ))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let _ = std::process::Command::new(crate::platform::resolve_system32_exe("cmd.exe"))
        .args(["/C", "rmdir", &junction_dir.to_string_lossy()])
        .status();
    let _ = fs::remove_dir_all(&state.data_dir);
}

#[test]
fn unauthenticated_index_token_selector_never_discloses_session_token() {
    let (_app, state) = test_app();
    let empty_headers = axum::http::HeaderMap::new();
    assert_eq!(
        middleware::select_index_meta_token(&empty_headers, &state),
        "",
        "Unauthenticated GET / must NEVER disclose session_token"
    );

    let mut wrong_cookie = axum::http::HeaderMap::new();
    wrong_cookie.insert(
        header::COOKIE,
        axum::http::HeaderValue::from_static("atlas_session=wrongtoken"),
    );
    assert_eq!(
        middleware::select_index_meta_token(&wrong_cookie, &state),
        ""
    );

    let mut valid_cookie = axum::http::HeaderMap::new();
    valid_cookie.insert(
        header::COOKIE,
        axum::http::HeaderValue::from_str(&format!("atlas_session={}", state.session_cookie))
            .unwrap(),
    );
    assert_eq!(
        middleware::select_index_meta_token(&valid_cookie, &state),
        state.session_token.as_str()
    );
}

#[tokio::test]
async fn put_settings_fails_closed_on_corrupt_settings_json() {
    let (app, state) = test_app();
    fs::write(state.data_dir.join("settings.json"), b"{corrupt json").unwrap();

    let req = HttpRequest::builder()
        .method(Method::PUT)
        .uri("/api/settings")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"exclusions": []}).to_string()))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["code"], "CORRUPT_SETTINGS");
    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn scan_cancel_endpoint_requires_auth_sets_flag_and_status_exposes_last_error() {
    let (app, state) = test_app();

    // Unauthenticated -> 401
    let unauth = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/scan/cancel")
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(unauth).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    // Simulate active scan -> POST /api/scan/cancel flips scan_cancel + marks cancelled
    {
        let mut st = state.scan_state.lock().unwrap();
        st.running = true;
        st.category = Some("storage".to_string());
    }
    let cancel_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/scan/cancel")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let cancel_resp = app.clone().oneshot(cancel_req).await.unwrap();
    assert_eq!(cancel_resp.status(), StatusCode::OK);
    let cancel_json: Value =
        serde_json::from_slice(&cancel_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(cancel_json["cancelled"], true);
    assert!(state.scan_cancel.load(Ordering::Acquire));

    // Verify GET /api/rescan/status includes last_error field
    {
        let mut st = state.scan_state.lock().unwrap();
        st.running = false;
        st.last_exit_code = Some(130);
        st.last_error = Some("Scan cancelled by user".to_string());
    }
    let status_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/rescan/status")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let status_resp = app.oneshot(status_req).await.unwrap();
    assert_eq!(status_resp.status(), StatusCode::OK);
    let status_json: Value =
        serde_json::from_slice(&status_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(status_json["last_error"], "Scan cancelled by user");
    assert_eq!(status_json["cancelled"], true);
    let _ = fs::remove_dir_all(&state.data_dir);
}

#[cfg(windows)]
#[tokio::test]
async fn inspect_path_and_index_children_do_not_follow_junctions() {
    let (app, state) = test_app();
    let target_dir = state.data_dir.join("real_secret_dir");
    let junction_dir = state.data_dir.join("junc_inspect");
    fs::create_dir_all(&target_dir).unwrap();
    fs::write(target_dir.join("secret.txt"), b"must-not-leak").unwrap();

    let status = std::process::Command::new(crate::platform::resolve_system32_exe("cmd.exe"))
        .args([
            "/C",
            "mklink",
            "/J",
            &junction_dir.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .status()
        .expect("mklink /J");
    assert!(status.success());

    // 1. /api/inspect-path on junction must NOT traverse into target_dir
    let insp_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/inspect-path")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"path": junction_dir.to_string_lossy().to_string()}).to_string(),
        ))
        .unwrap();
    let insp_resp = app.clone().oneshot(insp_req).await.unwrap();
    assert_eq!(insp_resp.status(), StatusCode::OK);
    let insp_json: Value =
        serde_json::from_slice(&insp_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(insp_json["is_reparse_point"], true);
    assert_eq!(insp_json["is_dir"], false);
    assert_eq!(insp_json["children"].as_array().unwrap().len(), 0);

    // 2. /api/index/children on junction must return 400 BAD_REQUEST
    let encoded = junction_dir
        .to_string_lossy()
        .replace('\\', "%5C")
        .replace(':', "%3A");
    let idx_req = HttpRequest::builder()
        .method(Method::GET)
        .uri(format!("/api/index/children?path={encoded}"))
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let idx_resp = app.oneshot(idx_req).await.unwrap();
    assert_eq!(idx_resp.status(), StatusCode::BAD_REQUEST);

    let _ = std::process::Command::new(crate::platform::resolve_system32_exe("cmd.exe"))
        .args(["/C", "rmdir", &junction_dir.to_string_lossy()])
        .status();
    let _ = fs::remove_dir_all(&state.data_dir);
}

#[test]
fn cleaner_plan_eligibility_is_consistent_for_recycle_and_info_items() {
    use crate::action::PlannedItem;
    use routes_cleaners::is_cleaner_plan_item_actionable;

    let make = |kind: &str, blocked: Option<&str>| PlannedItem {
        id: "id".to_string(),
        kind: kind.to_string(),
        label: "lbl".to_string(),
        target: r"C:\tmp\a".to_string(),
        size_mb: 1.0,
        reason: "r".to_string(),
        risk: "safe".to_string(),
        category: "cat".to_string(),
        excluded_by_rule: false,
        exists_live: true,
        blocked_reason: blocked.map(str::to_string),
        block_code: None,
        offending_path: None,
        remediation_hint: None,
        snapshot_size_bytes: None,
        snapshot_mtime_secs: None,
        duplicate_proof: None,
    };

    assert!(is_cleaner_plan_item_actionable(&make("recycle_file", None)));
    assert!(is_cleaner_plan_item_actionable(&make("recycle_dir", None)));
    assert!(!is_cleaner_plan_item_actionable(&make("info", None)));
    assert!(!is_cleaner_plan_item_actionable(&make(
        "package_cache_cmd",
        None
    )));
    assert!(!is_cleaner_plan_item_actionable(&make(
        "recycle_file",
        Some("protected")
    )));
}

#[tokio::test]
async fn http_idempotent_replay_and_operations_status_endpoint() {
    let (app, state) = test_app();

    // Create a real temp file outside `state.data_dir` (ATLAS protects its own data_dir)
    let work_dir = std::env::temp_dir().join(format!(
        "atlas_idempotent_http_{}_{}",
        std::process::id(),
        crate::journal::new_item_id()
    ));
    fs::create_dir_all(&work_dir).unwrap();
    let sample = work_dir.join("ephemeral_retry.tmp");
    fs::write(&sample, b"retry me cleanly").unwrap();

    // 1. Build recycle plan
    let plan_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle/plan")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "paths": [sample.to_string_lossy()] }).to_string(),
        ))
        .unwrap();
    let plan_resp = app.clone().oneshot(plan_req).await.unwrap();
    assert_eq!(plan_resp.status(), StatusCode::OK);
    let plan_json: Value =
        serde_json::from_slice(&plan_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let plan_id = plan_json["plan_id"].as_str().expect("plan_id").to_string();
    let item_id = plan_json["items"][0]["id"]
        .as_str()
        .expect("item id")
        .to_string();

    // 2. First execution via POST /api/recycle succeeds and records durable operation outcome
    let exec_payload = json!({
        "confirmed": true,
        "plan_id": plan_id,
        "item_ids": [item_id],
    });
    let first_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(exec_payload.to_string()))
        .unwrap();
    let first_resp = app.clone().oneshot(first_req).await.unwrap();
    assert_eq!(first_resp.status(), StatusCode::OK);
    let first_json: Value =
        serde_json::from_slice(&first_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(first_json["succeeded"], 1, "{first_json}");
    assert_eq!(first_json["replayed"], false, "{first_json}");

    // 3. Retry the exact same POST /api/recycle with the same plan_id:
    //    MUST replay recorded outcome with 200 OK + replayed=true instead of 404 PLAN_NOT_FOUND!
    let retry_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(exec_payload.to_string()))
        .unwrap();
    let retry_resp = app.clone().oneshot(retry_req).await.unwrap();
    assert_eq!(retry_resp.status(), StatusCode::OK);
    let retry_json: Value =
        serde_json::from_slice(&retry_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(retry_json["replayed"], true, "{retry_json}");
    assert_eq!(retry_json["operation_state"], "completed", "{retry_json}");
    assert_eq!(retry_json["succeeded"], 1, "{retry_json}");
    assert_eq!(retry_json["moved_count"], 1, "{retry_json}");

    // 4. GET /api/operations/{id} requires auth (401 without token)
    let unauth_op_req = HttpRequest::builder()
        .method(Method::GET)
        .uri(format!("/api/operations/{plan_id}"))
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();
    let unauth_op_resp = app.clone().oneshot(unauth_op_req).await.unwrap();
    assert_eq!(unauth_op_resp.status(), StatusCode::UNAUTHORIZED);

    // 5. Authenticated GET /api/operations/{id} returns completed status + recorded result
    let op_req = HttpRequest::builder()
        .method(Method::GET)
        .uri(format!("/api/operations/{plan_id}"))
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let op_resp = app.clone().oneshot(op_req).await.unwrap();
    assert_eq!(op_resp.status(), StatusCode::OK);
    let op_json: Value =
        serde_json::from_slice(&op_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(op_json["operation_id"], plan_id);
    assert_eq!(op_json["state"], "completed");
    assert_eq!(op_json["result"]["succeeded"], 1);

    // 6. Unknown operation returns 404 OPERATION_NOT_FOUND
    let missing_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/operations/does_not_exist_123")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let missing_resp = app.clone().oneshot(missing_req).await.unwrap();
    assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);

    // 7. Section prompt execute replay also returns recorded outcome on retry
    let recorded_sec_id = "plan_sec_replay_test";
    let started = crate::action::receipts::record_operation_in_flight(
        &state.data_dir,
        recorded_sec_id,
        "cleanup_plan",
    )
    .unwrap();
    crate::action::receipts::record_operation_outcome(
        &state.data_dir,
        &started,
        crate::action::receipts::OperationState::Completed,
        Some(json!({"succeeded": 2, "failed": 0, "recycled_paths": []})),
        None,
    )
    .unwrap();
    let sec_retry_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/section-prompt/execute")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "confirmed": true,
                "plan_id": recorded_sec_id,
                "item_ids": ["item-1"],
            })
            .to_string(),
        ))
        .unwrap();
    let sec_retry_resp = app.oneshot(sec_retry_req).await.unwrap();
    assert_eq!(sec_retry_resp.status(), StatusCode::OK);
    let sec_retry_json: Value = serde_json::from_slice(
        &sec_retry_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(sec_retry_json["replayed"], true);
    assert_eq!(sec_retry_json["succeeded"], 2);

    // Clean up recycled file from Recycle Bin via journal restore so we leave no trash
    if let Some(sid) = first_json["session_id"].as_str() {
        let _ = crate::journal::restore_items(&state.data_dir, Some(sid), None);
    }
    let _ = fs::remove_dir_all(&work_dir);
    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn notification_bootstrap_nonce_has_extended_ttl_and_is_single_use() {
    let (app, state) = test_app();
    let notif_nonce = state.issue_notification_bootstrap_nonce();
    assert!(state.is_bootstrap_nonce_pending(&notif_nonce));

    // Verify stored expiry exceeds the 120s interactive TTL (15 minutes = 900s)
    {
        let nonces = state.bootstrap_nonces.lock().unwrap();
        let (issued, expires_at) = nonces.get(&notif_nonce).expect("nonce present");
        assert!(
            expires_at.saturating_duration_since(*issued) >= Duration::from_secs(15 * 60),
            "Notification nonce TTL must be at least 15 minutes"
        );
    }

    // Bootstrapping consumes the nonce once and rejects replay
    let req1 = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/bootstrap")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"nonce": notif_nonce}).to_string()))
        .unwrap();
    let resp1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);
    assert!(!state.is_bootstrap_nonce_pending(&notif_nonce));

    let req2 = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/auth/bootstrap")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"nonce": notif_nonce}).to_string()))
        .unwrap();
    let resp2 = app.oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::UNAUTHORIZED);

    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn strict_csp_and_frame_headers_enforced_across_spa_assets_and_api_routes() {
    let (app, state) = test_app();

    for (uri, with_token) in [
        ("/", false),
        ("/assets/nonexistent.js", false),
        ("/api/health", false),
        ("/api/settings", true),
        ("/api/settings", false),
    ] {
        let mut req_builder = HttpRequest::builder()
            .method(Method::GET)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8742");
        if with_token {
            req_builder = req_builder.header(&ATLAS_TOKEN_HEADER, state.session_token.as_str());
        }
        let resp = app
            .clone()
            .oneshot(req_builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let headers = resp.headers();
        let csp = headers
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_else(|| panic!("missing CSP header on {uri}"));
        assert!(csp.contains("script-src 'self'"), "CSP={csp}");
        assert!(csp.contains("object-src 'none'"), "CSP={csp}");
        assert!(csp.contains("base-uri 'none'"), "CSP={csp}");
        assert!(csp.contains("frame-ancestors 'none'"), "CSP={csp}");
        let script_src = csp
            .split(';')
            .map(str::trim)
            .find(|d| d.starts_with("script-src"))
            .unwrap();
        assert!(!script_src.contains("'unsafe-inline'"), "CSP={csp}");
        assert_eq!(
            headers
                .get(header::X_FRAME_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("DENY"),
            "missing X-Frame-Options: DENY on {uri}"
        );
        assert_eq!(
            headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff"),
            "missing nosniff on {uri}"
        );
    }

    let _ = fs::remove_dir_all(&state.data_dir);
}
