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
async fn index_html_injects_session_token_meta_tag() {
    let (app, state) = test_app();
    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/")
        .header(header::HOST, "127.0.0.1:8742")
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8_lossy(&bytes);
    let expected_meta = format!(
        "<meta name=\"atlas-token\" content=\"{}\" />",
        state.session_token
    );
    assert!(
        html.contains(&expected_meta),
        "index.html should contain injected atlas-token meta tag"
    );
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
        "reduced_motion": true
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
