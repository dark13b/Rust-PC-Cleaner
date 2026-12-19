use super::middleware::ATLAS_TOKEN_HEADER;
use super::routes_data::should_run_full_rescan_all;
use super::tests::test_app;
use super::*;
use crate::index::VolumeIndex;
use crate::settings::{load_settings, save_settings};
use axum::body::Body;
use axum::http::{header, Method, Request as HttpRequest, StatusCode};
use chrono::Utc;
use http_body_util::BodyExt;
use std::fs;
use tower::ServiceExt;

#[tokio::test]
async fn raw_duplicate_and_repurposed_danger_plans_are_refused() {
    let (app, state) = test_app();
    let mut settings = load_settings(&state.data_dir);
    settings.danger_mode_enabled = true;
    settings.danger_mode_expires_at_unix = Some(
        crate::settings::current_unix_secs().saturating_add(crate::settings::DANGER_MODE_TTL_SECS),
    );
    save_settings(&state.data_dir, &settings).unwrap();

    // 1. Raw duplicate paths on /api/recycle -> 400
    let req_dup = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"confirmed": true, "group_hash": "fixture", "paths": []}).to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(req_dup).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // 2. Raw paths on /api/danger/delete -> 400 (must use /api/danger/plan)
    let req_raw_danger = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/danger/delete")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "confirmed": true,
                "challenge_code": "DELETE-00000000",
                "paths": ["C:\\Temp\\x.tmp"]
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(req_raw_danger).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // 3. Unknown plan_id on /api/danger/delete -> 404
    let req_unknown = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/danger/delete")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "confirmed": true,
                "challenge_code": "DELETE-00000000",
                "plan_id": "plan_00000000",
                "item_ids": ["REC-1"]
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.oneshot(req_unknown).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    let _ = fs::remove_dir_all(&state.data_dir);
}

#[test]
fn disk_throughput_delta_handles_normal_initial_zero_and_wraparound() {
    let mb = 1_048_576u64;
    // Initial sample (prev = None) -> (0.0, 0.0)
    assert_eq!(
        compute_disk_throughput_mb_s(None, Some((10 * mb, 5 * mb)), 1.0),
        (0.0, 0.0)
    );
    // Unavailable counter (curr = None) -> (0.0, 0.0)
    assert_eq!(
        compute_disk_throughput_mb_s(Some((10 * mb, 5 * mb)), None, 1.0),
        (0.0, 0.0)
    );
    // Zero / negative dt -> (0.0, 0.0)
    assert_eq!(
        compute_disk_throughput_mb_s(Some((0, 0)), Some((10 * mb, 5 * mb)), 0.0),
        (0.0, 0.0)
    );
    // Normal delta: 20 MB read, 10 MB write over 2.0s -> (10.0, 5.0) MB/s
    assert_eq!(
        compute_disk_throughput_mb_s(Some((100 * mb, 50 * mb)), Some((120 * mb, 60 * mb)), 2.0),
        (10.0, 5.0)
    );
    // Counter wraparound / reset (curr < prev) -> safely clamps to 0.0
    assert_eq!(
        compute_disk_throughput_mb_s(Some((500 * mb, 300 * mb)), Some((10 * mb, 5 * mb)), 1.0),
        (0.0, 0.0)
    );
}

#[tokio::test]
async fn storage_stream_broadcasts_folder_deltas_with_token_auth() {
    let data_dir =
        std::env::temp_dir().join(format!("atlas_sse_delta_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&data_dir);
    fs::create_dir_all(&data_dir).unwrap();

    let state = AppState::new_for_test("127.0.0.1".to_string(), 8742, data_dir.clone());
    let mut rx = state.storage_delta_tx.subscribe();
    let sent = broadcast_folder_deltas(
        &state.storage_delta_tx,
        vec![FolderSizeDelta {
            folder: r"C:\Work".to_string(),
            delta_bytes: 4096,
            new_total_bytes: 8192,
            files_delta: 1,
            timestamp: Utc::now().to_rfc3339(),
        }],
    );
    assert_eq!(sent, 1);
    let received = rx.recv().await.expect("delta received");
    assert_eq!(received.folder, r"C:\Work");
    assert_eq!(received.delta_bytes, 4096);

    let _ = fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn danger_mode_enforces_opt_in_phrase_protection_and_audit_log() {
    let work_dir =
        std::env::temp_dir().join(format!("atlas_danger_mode_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&work_dir);
    let data_dir = work_dir.join("atlas_data");
    fs::create_dir_all(&data_dir).unwrap();

    let victim = work_dir.join("oversized_temp.bin");
    fs::write(&victim, b"danger mode test payload").unwrap();
    let protected = work_dir.join("master.rvt");
    fs::write(&protected, b"synthetic BIM project").unwrap();

    let state = AppState::new_for_test("127.0.0.1".to_string(), 8742, data_dir.clone());
    let app = build_router(Arc::clone(&state));

    // 1. Disabled by default -> 403 FORBIDDEN on both /api/danger/plan and /api/danger/delete
    let disabled_plan = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/danger/plan")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"paths": [victim.to_string_lossy().to_string()]}).to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(disabled_plan).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert!(victim.exists());

    // 2. Enable Danger Mode explicitly in Settings
    let mut s = load_settings(&data_dir);
    s.danger_mode_enabled = true;
    s.danger_mode_expires_at_unix = Some(
        crate::settings::current_unix_secs().saturating_add(crate::settings::DANGER_MODE_TTL_SECS),
    );
    save_settings(&data_dir, &s).unwrap();

    // 3. Build Danger Plan #1 and test wrong challenge_code -> 400 and NEVER echoes expected code
    let plan1_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/danger/plan")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"paths": [victim.to_string_lossy().to_string()]}).to_string(),
        ))
        .unwrap();
    let plan1_resp = app.clone().oneshot(plan1_req).await.unwrap();
    assert_eq!(plan1_resp.status(), StatusCode::OK);
    let plan1_json: Value =
        serde_json::from_slice(&plan1_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let plan1_id = plan1_json["plan_id"].as_str().unwrap().to_string();
    let plan1_challenge = plan1_json["challenge_code"].as_str().unwrap().to_string();
    let plan1_item_id = plan1_json["items"][0]["id"].as_str().unwrap().to_string();

    let bad_phrase_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/danger/delete")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "confirmed": true,
                "plan_id": plan1_id,
                "item_ids": [plan1_item_id],
                "challenge_code": "DELETE-00000000"
            })
            .to_string(),
        ))
        .unwrap();
    let resp2 = app.clone().oneshot(bad_phrase_req).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::BAD_REQUEST);
    let err2_bytes = resp2.into_body().collect().await.unwrap().to_bytes();
    let err2_text = String::from_utf8_lossy(&err2_bytes);
    assert!(
        !err2_text.contains(&plan1_challenge),
        "400 error must NEVER leak expected challenge code: {err2_text}"
    );
    assert!(victim.exists());

    // 4. Build Danger Plan #2 with protected master.rvt + disposable victim, execute with valid challenge
    let plan2_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/danger/plan")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "paths": [protected.to_string_lossy(), victim.to_string_lossy()],
                "reason": "Exceeds Recycle Bin quota"
            })
            .to_string(),
        ))
        .unwrap();
    let plan2_resp = app.clone().oneshot(plan2_req).await.unwrap();
    assert_eq!(plan2_resp.status(), StatusCode::OK);
    let plan2_json: Value =
        serde_json::from_slice(&plan2_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let plan2_id = plan2_json["plan_id"].as_str().unwrap().to_string();
    let plan2_challenge = plan2_json["challenge_code"].as_str().unwrap().to_string();
    let plan2_item_ids: Vec<String> = plan2_json["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str().map(str::to_string))
        .collect();
    assert_eq!(plan2_item_ids.len(), 2);

    let ok_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/danger/delete")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "confirmed": true,
                "plan_id": plan2_id,
                "item_ids": plan2_item_ids,
                "challenge_code": plan2_challenge,
                "reason": "Exceeds Recycle Bin quota"
            })
            .to_string(),
        ))
        .unwrap();
    let resp3 = app.clone().oneshot(ok_req).await.unwrap();
    assert_eq!(resp3.status(), StatusCode::OK);
    let bytes3 = resp3.into_body().collect().await.unwrap().to_bytes();
    let json3: Value = serde_json::from_slice(&bytes3).unwrap();
    assert_eq!(json3["deleted_count"], 1);
    assert_eq!(json3["failed_count"], 1);
    assert_eq!(json3["irreversible"], true);
    assert!(!victim.exists());
    assert_eq!(fs::read(&protected).unwrap(), b"synthetic BIM project");

    // 5. Replaying the same plan_id must return 404 (single-use consumption)
    let replay_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/danger/delete")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "confirmed": true,
                "plan_id": plan2_id,
                "item_ids": plan2_item_ids,
                "challenge_code": plan2_challenge
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.oneshot(replay_req).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    // Verify journal.jsonl contains irreversible audit marker and reason
    let j_raw = fs::read_to_string(data_dir.join("journal.jsonl")).unwrap();
    assert!(j_raw.contains("\"action_kind\":\"permanent_delete\""));
    assert!(j_raw.contains("\"irreversible\":true"));
    assert!(j_raw.contains("Exceeds Recycle Bin quota"));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn rescan_all_gating_respects_advanced_mode_and_full_override() {
    assert!(!should_run_full_rescan_all(false, None));
    assert!(!should_run_full_rescan_all(false, Some(false)));
    assert!(should_run_full_rescan_all(false, Some(true)));
    assert!(should_run_full_rescan_all(true, None));
    assert!(should_run_full_rescan_all(true, Some(false)));
    assert!(should_run_full_rescan_all(true, Some(true)));
}

#[tokio::test]
async fn api_overview_returns_compact_first_paint_payload() {
    let (app, state) = test_app();
    fs::write(
        state.data_dir.join("summary.json"),
        json!({
            "generated_at": "2026-01-01T00:00:00Z",
            "machine_name": "TEST-PC",
            "kpis": { "total_capacity_gb": 500.0 }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        state.data_dir.join("storage.json"),
        json!({
            "generated_at": "2026-01-01T00:00:00Z",
            "summary": {
                "drives_scanned": 1,
                "total_capacity_gb": 500.0,
                "total_used_gb": 200.0,
                "total_free_gb": 300.0,
                "total_scanned_gb": 180.0,
                "total_files_inspected": 1234,
                "total_dirs_inspected": 56
            },
            "drives": [{ "drive": "C:\\", "total_gb": 500.0, "used_gb": 200.0, "free_gb": 300.0 }],
            "largest_files": [{ "path": "C:\\big.bin", "size_mb": 1024.0 }],
            "largest_dirs": [{ "path": "C:\\Games", "size_gb": 50.0 }]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        state.data_dir.join("duplicates.json"),
        json!({
            "generated_at": "2026-01-01T00:00:00Z",
            "summary": {
                "verified_groups_count": 12,
                "total_recoverable_bytes": 536_870_912u64,
                "duplicate_folder_groups_count": 3
            },
            "verified_groups": []
        })
        .to_string(),
    )
    .unwrap();

    let req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/overview")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(
        bytes.len() < 15_360,
        "overview payload should stay <15 KB, got {} bytes",
        bytes.len()
    );
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    for key in [
        "summary",
        "storage_summary",
        "duplicates_summary",
        "cleanup_summary",
        "hardware_summary",
        "os_summary",
        "security_summary",
        "performance_summary",
        "settings",
        "scan_state",
    ] {
        assert!(body.get(key).is_some(), "missing overview key '{}'", key);
    }
    assert_eq!(body["storage_summary"]["counts"]["drives"], 1);
    assert_eq!(body["storage_summary"]["counts"]["largest_files"], 1);
    assert_eq!(body["duplicates_summary"]["group_count"], 12);
    assert_eq!(
        body["duplicates_summary"]["total_wasted_bytes"],
        536_870_912u64
    );
    assert_eq!(body["settings"]["advanced_mode"], false);
    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn api_data_supports_pagination_filters_and_cache_invalidation() {
    let (app, state) = test_app();
    let storage_path = state.data_dir.join("storage.json");
    fs::write(
        &storage_path,
        json!({
            "generated_at": "2026-01-01T00:00:00Z",
            "summary": { "drives_scanned": 1 },
            "largest_files": [
                { "path": "C:\\Videos\\movie.mp4", "name": "movie.mp4", "ext": ".mp4", "size_mb": 800.0 },
                { "path": "C:\\Logs\\debug.log", "name": "debug.log", "ext": ".log", "size_mb": 50.0 },
                { "path": "C:\\Videos\\clip.mp4", "name": "clip.mp4", "ext": ".mp4", "size_mb": 200.0 }
            ],
            "largest_dirs": [
                { "path": "C:\\Videos", "size_mb": 1000.0 },
                { "path": "C:\\Logs", "size_mb": 50.0 }
            ]
        })
        .to_string(),
    )
    .unwrap();

    // 1. No query params -> full backward-compatible JSON + populates cache
    let req_full = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/data/storage")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp_full = app.clone().oneshot(req_full).await.unwrap();
    assert_eq!(resp_full.status(), StatusCode::OK);
    let full_json: Value =
        serde_json::from_slice(&resp_full.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(full_json["largest_files"].as_array().unwrap().len(), 3);
    assert!(state.dataset_cache.contains_key("storage"));

    // 2. Paginated + filtered query (ext=mp4, min_mb=100, sort=size_desc, limit=1, offset=1)
    let req_page = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/data/storage?ext=mp4&min_mb=100&sort=size_desc&offset=1&limit=1")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp_page = app.clone().oneshot(req_page).await.unwrap();
    assert_eq!(resp_page.status(), StatusCode::OK);
    let page_json: Value =
        serde_json::from_slice(&resp_page.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(page_json["total"], 2);
    assert_eq!(page_json["offset"], 1);
    assert_eq!(page_json["limit"], 1);
    assert_eq!(page_json["has_more"], false);
    assert_eq!(page_json["items"].as_array().unwrap().len(), 1);
    assert_eq!(page_json["items"][0]["name"], "clip.mp4");

    // 3. Section switch (largest_dirs) + substring search (q=vid)
    let req_sec = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/data/storage?section=largest_dirs&q=vid")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp_sec = app.clone().oneshot(req_sec).await.unwrap();
    let sec_json: Value =
        serde_json::from_slice(&resp_sec.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(sec_json["section"], "largest_dirs");
    assert_eq!(sec_json["total"], 1);
    assert_eq!(sec_json["items"][0]["path"], "C:\\Videos");

    // 4. Cache invalidation when storage.json changes on disk (e.g. after recycle/rescan)
    fs::write(
        &storage_path,
        json!({
            "generated_at": "2026-01-02T00:00:00Z",
            "summary": { "drives_scanned": 1 },
            "largest_files": [
                { "path": "C:\\Videos\\clip.mp4", "name": "clip.mp4", "ext": ".mp4", "size_mb": 200.0 }
            ],
            "largest_dirs": []
        })
        .to_string(),
    )
    .unwrap();
    let req_after = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/data/storage?limit=10")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp_after = app.oneshot(req_after).await.unwrap();
    let after_json: Value =
        serde_json::from_slice(&resp_after.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(after_json["generated_at"], "2026-01-02T00:00:00Z");
    assert_eq!(after_json["total"], 1);

    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn api_index_children_uses_volume_index_and_falls_back_to_live_fs() {
    let (app, state) = test_app();

    // 1. Live FS fallback when no VolumeIndex exists
    let live_dir = state.data_dir.join("live_probe");
    let sub_dir = live_dir.join("sub");
    fs::create_dir_all(&sub_dir).unwrap();
    fs::write(live_dir.join("small.txt"), vec![b'a'; 128]).unwrap();
    fs::write(live_dir.join("large.bin"), vec![b'b'; 4096]).unwrap();

    let encoded_live: String = live_dir
        .to_string_lossy()
        .bytes()
        .map(|byte| format!("%{byte:02X}"))
        .collect();
    let req_live = HttpRequest::builder()
        .method(Method::GET)
        .uri(format!(
            "/api/index/children?path={}&limit=10",
            encoded_live
        ))
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp_live = app.clone().oneshot(req_live).await.unwrap();
    assert_eq!(resp_live.status(), StatusCode::OK);
    let live_json: Value =
        serde_json::from_slice(&resp_live.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(live_json["source"], "live_fs");
    let live_children = live_json["children"].as_array().unwrap();
    assert_eq!(live_children.len(), 3);
    assert_eq!(live_children[0]["name"], "large.bin");
    assert_eq!(live_children[0]["size_bytes"], 4096);

    // 2. VolumeIndex LZ4 index backed query (aggregates subfolder sizes & sorts descending)
    let mut entries = crate::index::VolumeEntries::default();
    entries.insert(
        10u64,
        crate::index::IndexedEntry {
            frn: 10,
            parent_frn: 5,
            name: "Work".to_string(),
            path: r"Z:\Work".to_string(),
            is_dir: true,
            attributes: 0x10,
            allocated_size: 0,
            mtime: 1_700_000_000,
            ctime: 1_700_000_000,
            in_recycle_bin: false,
        },
    );
    entries.insert(
        11u64,
        crate::index::IndexedEntry {
            frn: 11,
            parent_frn: 10,
            name: "a.bin".to_string(),
            path: r"Z:\Work\Nested\a.bin".to_string(),
            is_dir: false,
            attributes: 0x20,
            allocated_size: 10_000_000,
            mtime: 1_700_000_100,
            ctime: 1_700_000_000,
            in_recycle_bin: false,
        },
    );
    entries.insert(
        12u64,
        crate::index::IndexedEntry {
            frn: 12,
            parent_frn: 5,
            name: "readme.txt".to_string(),
            path: r"Z:\readme.txt".to_string(),
            is_dir: false,
            attributes: 0x20,
            allocated_size: 2_000,
            mtime: 1_700_000_050,
            ctime: 1_700_000_000,
            in_recycle_bin: false,
        },
    );
    let vol = VolumeIndex {
        version: crate::index::INDEX_VERSION,
        volume_serial: 0x1234_5678,
        journal_id: 99,
        last_usn: 500,
        drive_root: r"Z:\".to_string(),
        updated_at_unix: 1_700_000_100,
        entries,
    };
    vol.save(&state.data_dir).unwrap();

    let req_idx = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/index/children?path=Z:%5C&limit=10")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp_idx = app.oneshot(req_idx).await.unwrap();
    assert_eq!(resp_idx.status(), StatusCode::OK);
    let idx_json: Value =
        serde_json::from_slice(&resp_idx.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(idx_json["source"], "volume_index");
    assert_eq!(idx_json["total"], 2);
    let idx_children = idx_json["children"].as_array().unwrap();
    assert_eq!(idx_children[0]["name"], "Work");
    assert_eq!(idx_children[0]["is_dir"], true);
    assert_eq!(idx_children[0]["size_bytes"], 10_000_000);
    assert_eq!(idx_children[0]["file_count"], 1);
    assert_eq!(idx_children[1]["name"], "readme.txt");
    assert_eq!(idx_children[1]["size_bytes"], 2_000);

    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn api_bundle_scope_simple_returns_only_simple_datasets() {
    let (app, state) = test_app();
    let req_simple = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/bundle?scope=simple")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp_simple = app.clone().oneshot(req_simple).await.unwrap();
    assert_eq!(resp_simple.status(), StatusCode::OK);
    let simple_json: Value =
        serde_json::from_slice(&resp_simple.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let simple_obj = simple_json.as_object().unwrap();
    assert_eq!(simple_obj.len(), SIMPLE_DATASETS.len());
    for ds in SIMPLE_DATASETS {
        assert!(
            simple_obj.contains_key(*ds),
            "missing simple dataset {}",
            ds
        );
    }
    assert!(!simple_obj.contains_key("git_repos"));
    assert!(!simple_obj.contains_key("tools_registry"));

    let req_all = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/bundle")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp_all = app.oneshot(req_all).await.unwrap();
    assert_eq!(resp_all.status(), StatusCode::OK);
    let all_json: Value =
        serde_json::from_slice(&resp_all.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(all_json.as_object().unwrap().len(), DATASETS.len());

    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn safety_explain_and_recycle_plan_expose_offending_path_and_hint() {
    let (app, state) = test_app();
    let scratch_root = std::env::temp_dir().join(format!(
        "atlas_explain_http_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let parent = scratch_root.join("work_parent");
    fs::create_dir_all(&parent).unwrap();
    let rvt = parent.join("tower.rvt");
    fs::write(&rvt, b"bim").unwrap();

    let explain_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/safety/explain")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(header::CONTENT_TYPE, "application/json")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::from(
            json!({ "path": parent.to_string_lossy() }).to_string(),
        ))
        .unwrap();
    let explain_resp = app.clone().oneshot(explain_req).await.unwrap();
    assert_eq!(explain_resp.status(), StatusCode::OK);
    let ej: Value =
        serde_json::from_slice(&explain_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(ej["blocked"], json!(true));
    assert_eq!(ej["block_code"], json!("protected_descendant"));
    assert!(ej["offending_path"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .ends_with("tower.rvt"));
    assert!(!ej["remediation_hint"].as_str().unwrap().is_empty());

    let plan_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/recycle/plan")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(header::CONTENT_TYPE, "application/json")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::from(
            json!({ "paths": [parent.to_string_lossy()] }).to_string(),
        ))
        .unwrap();
    let plan_resp = app.clone().oneshot(plan_req).await.unwrap();
    assert_eq!(plan_resp.status(), StatusCode::OK);
    let pj: Value =
        serde_json::from_slice(&plan_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let item = &pj["items"][0];
    assert_eq!(item["block_code"], json!("protected_descendant"));
    assert!(item["offending_path"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .ends_with("tower.rvt"));
    assert!(!item["remediation_hint"].as_str().unwrap().is_empty());

    // UNC paths must be rejected with 400
    let unc_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/safety/explain")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(header::CONTENT_TYPE, "application/json")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::from(
            json!({ "path": r"\\server\share\x" }).to_string(),
        ))
        .unwrap();
    let unc_resp = app.oneshot(unc_req).await.unwrap();
    assert_eq!(unc_resp.status(), StatusCode::BAD_REQUEST);

    let _ = fs::remove_dir_all(&scratch_root);
    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn portable_policy_export_import_strips_and_rejects_secrets_and_danger_mode() {
    let (app, state) = test_app();
    // Seed settings with danger_mode_enabled = true and ai_config.json with secret key
    let initial = crate::settings::AtlasSettings {
        exclusions: vec![r"D:\Keep".to_string()],
        min_project_age_days: 21,
        ignored_duplicate_groups: vec!["hash-1".to_string()],
        font_scale: 120,
        reduced_motion: true,
        danger_mode_enabled: true,
        danger_mode_expires_at_unix: Some(
            crate::settings::current_unix_secs()
                .saturating_add(crate::settings::DANGER_MODE_TTL_SECS),
        ),
        high_contrast: true,
        chart_palette: Some("okabe-ito".to_string()),
        language: Some("ar".to_string()),
        theme_mode: Some("dark".to_string()),
        saved_cleanup_profiles: vec![json!({"name": "Weekly Safe", "categories": ["windows"]})],
        ..Default::default()
    };
    crate::settings::save_settings(&state.data_dir, &initial).unwrap();
    fs::write(
        state.data_dir.join("ai_config.json"),
        json!({"ai_api_key": "sk-secret", "ai_endpoint": "https://example.invalid"}).to_string(),
    )
    .unwrap();

    let export_req = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/settings/policy-export")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let export_resp = app.clone().oneshot(export_req).await.unwrap();
    assert_eq!(export_resp.status(), StatusCode::OK);
    let exported: Value =
        serde_json::from_slice(&export_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(exported["schema"], json!("atlas-portable-policy/v1"));
    assert_eq!(exported["language"], json!("ar"));
    assert_eq!(exported["theme_mode"], json!("dark"));
    assert_eq!(exported["chart_palette"], json!("okabe-ito"));
    assert!(exported.get("danger_mode_enabled").is_none());
    assert!(exported.get("ai_api_key").is_none());
    assert!(exported.get("ai_endpoint").is_none());

    // Reject import containing forbidden fields
    for bad_body in [
        json!({ "policy": { "ai_api_key": "sk-bad" } }),
        json!({ "policy": { "ai_endpoint": "https://evil.invalid" } }),
        json!({ "policy": { "danger_mode_enabled": true } }),
        json!({ "danger_mode_enabled": false }),
    ] {
        let req = HttpRequest::builder()
            .method(Method::POST)
            .uri("/api/settings/policy-import")
            .header(header::HOST, "127.0.0.1:8742")
            .header(header::ORIGIN, "http://127.0.0.1:8742")
            .header(header::CONTENT_TYPE, "application/json")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .body(Body::from(bad_body.to_string()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let j: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(j["code"], json!("FORBIDDEN_POLICY_FIELD"));
    }

    // Round-trip import succeeds and strictly forces danger_mode_enabled = false
    let import_req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/settings/policy-import")
        .header(header::HOST, "127.0.0.1:8742")
        .header(header::ORIGIN, "http://127.0.0.1:8742")
        .header(header::CONTENT_TYPE, "application/json")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::from(json!({ "policy": exported }).to_string()))
        .unwrap();
    let import_resp = app.oneshot(import_req).await.unwrap();
    assert_eq!(import_resp.status(), StatusCode::OK);
    let ij: Value =
        serde_json::from_slice(&import_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(ij["ok"], json!(true));
    assert_eq!(ij["settings"]["danger_mode_enabled"], json!(false));
    assert_eq!(ij["settings"]["language"], json!("ar"));
    assert_eq!(ij["settings"]["theme_mode"], json!("dark"));
    assert_eq!(ij["settings"]["font_scale"], json!(120));
    assert_eq!(
        ij["settings"]["saved_cleanup_profiles"][0]["name"],
        json!("Weekly Safe")
    );

    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn danger_mode_requires_native_os_confirmation_sets_ttl_and_logs_journal() {
    let (app, state) = test_app();

    // 1. Declined OS prompt keeps danger_mode_enabled == false and logs danger_mode_denied.
    {
        let _guard = crate::platform::os_confirm::override_global_for_test(false);
        let req = HttpRequest::builder()
            .method(Method::PUT)
            .uri("/api/settings")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "danger_mode_enabled": true, "confirm_danger_mode": true }).to_string(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["code"], json!("DANGER_MODE_OS_CONFIRM_DENIED"));
        assert!(!load_settings(&state.data_dir).danger_mode_enabled);
    }

    // 2. Approved OS prompt sets 600s TTL and logs danger_mode_unlock.
    {
        let _guard = crate::platform::os_confirm::override_global_for_test(true);
        let req = HttpRequest::builder()
            .method(Method::PUT)
            .uri("/api/settings")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "danger_mode_enabled": true, "confirm_danger_mode": true }).to_string(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let saved = load_settings(&state.data_dir);
        assert!(saved.danger_mode_enabled);
        let exp = saved.danger_mode_expires_at_unix.expect("TTL must be set");
        let now = crate::settings::current_unix_secs();
        assert!(exp >= now && exp <= now + crate::settings::DANGER_MODE_TTL_SECS + 5);

        // 3. Subsequent PUT /api/settings with null or forged far-future expiry preserves the active TTL.
        let req_bypass = HttpRequest::builder()
            .method(Method::PUT)
            .uri("/api/settings")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "danger_mode_enabled": true,
                    "danger_mode_expires_at_unix": u64::MAX,
                    "font_scale": 110
                })
                .to_string(),
            ))
            .unwrap();
        let resp_bypass = app.clone().oneshot(req_bypass).await.unwrap();
        assert_eq!(resp_bypass.status(), StatusCode::OK);
        let after_bypass = load_settings(&state.data_dir);
        assert!(after_bypass.danger_mode_enabled);
        assert_eq!(after_bypass.danger_mode_expires_at_unix, Some(exp));

        let req_null = HttpRequest::builder()
            .method(Method::PUT)
            .uri("/api/settings")
            .header(header::HOST, "127.0.0.1:8742")
            .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "danger_mode_enabled": true,
                    "danger_mode_expires_at_unix": null
                })
                .to_string(),
            ))
            .unwrap();
        let resp_null = app.clone().oneshot(req_null).await.unwrap();
        assert_eq!(resp_null.status(), StatusCode::OK);
        let after_null = load_settings(&state.data_dir);
        assert_eq!(after_null.danger_mode_expires_at_unix, Some(exp));
    }

    let journal_txt = fs::read_to_string(state.data_dir.join(crate::journal::JOURNAL_FILENAME))
        .expect("journal.jsonl written");
    assert!(journal_txt.contains("danger_mode_denied"));
    assert!(journal_txt.contains("danger_mode_unlock"));

    let _ = fs::remove_dir_all(&state.data_dir);
}

#[tokio::test]
async fn cleaners_rules_packs_and_trust_store_endpoints_work() {
    let (app, state) = test_app();
    let req_list = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/cleaners/rules-packs")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req_list).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(body["packs"].is_array());

    // Reject invalid key hex on /api/cleaners/rules-trust
    let req_bad = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/cleaners/rules-trust")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "action": "trust", "pubkey_hex": "bad", "label": "X" }).to_string(),
        ))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(req_bad).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // Ensure scan_cleaners_with_data_dir / GET /api/cleaners/scan reads rules.d from state.data_dir.
    let rules_dir = state.data_dir.join("rules.d");
    fs::create_dir_all(&rules_dir).unwrap();
    let cache_dir = state.data_dir.join("portable_cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let sample_pack = format!(
        "[pack]\nname = \"portable-demo\"\ncategory = \"portable_demo\"\n\n[[rule]]\nid = \"PD-1\"\napp = \"Dummy\"\nsubcategory = \"dummy\"\npaths = [\"{}\"]\nmin_age_days = 0\nrisk = \"safe\"\naction = \"recycle\"\nreason = \"test\"\n",
        cache_dir.to_string_lossy().replace('\\', "\\\\")
    );
    fs::write(rules_dir.join("portable.toml"), sample_pack).unwrap();
    let req_scan = HttpRequest::builder()
        .method(Method::GET)
        .uri("/api/cleaners/scan?category=rules")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .body(Body::empty())
        .unwrap();
    let scan_resp = app.oneshot(req_scan).await.unwrap();
    assert_eq!(scan_resp.status(), StatusCode::OK);
    let scan_body: Value =
        serde_json::from_slice(&scan_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(
        scan_body["reports"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "expected rules scan to load pack from state.data_dir/rules.d, got {scan_body}"
    );

    let _ = fs::remove_dir_all(&state.data_dir);
}

#[cfg(target_os = "windows")]
#[tokio::test]
async fn file_locks_endpoint_and_inspect_path_report_locked_by() {
    use std::os::windows::fs::OpenOptionsExt;

    let (app, state) = test_app();
    let locked_file = state.data_dir.join("held_open.tmp");
    let handle = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .share_mode(0)
        .open(&locked_file)
        .unwrap();
    let path_str = locked_file.to_string_lossy().to_string();

    let req = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/system/file-locks")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "path": path_str }).to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let pid = std::process::id() as u64;
    assert!(
        body["locked_by"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["pid"].as_u64() == Some(pid)),
        "Expected PID {pid} in /api/system/file-locks response: {body}"
    );

    let req_inspect = HttpRequest::builder()
        .method(Method::POST)
        .uri("/api/inspect-path")
        .header(header::HOST, "127.0.0.1:8742")
        .header(&ATLAS_TOKEN_HEADER, state.session_token.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "path": path_str }).to_string()))
        .unwrap();
    let resp2 = app.oneshot(req_inspect).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let body2: Value =
        serde_json::from_slice(&resp2.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(body2["locked_by"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["pid"].as_u64() == Some(pid)));

    drop(handle);
    let _ = fs::remove_dir_all(&state.data_dir);
}
