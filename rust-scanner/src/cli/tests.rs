use super::commands::filter_plan_items_by_min_age;
use super::*;
use crate::action::{PlannedItem, StoredPlan};
use crate::paths::{atomic_write_json, ensure_data_dirs};
use serde_json::json;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn make_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = env::temp_dir().join(format!("{}_{}_{}", prefix, std::process::id(), nanos));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn s(items: &[&str]) -> Vec<String> {
    items.iter().map(|v| v.to_string()).collect()
}

#[test]
fn json_envelope_shape_ok_and_error() {
    let ok = CliEnvelope::ok(json!({"count": 3}));
    let ok_val = serde_json::to_value(&ok).expect("serialize ok");
    assert_eq!(ok_val["ok"], json!(true));
    assert_eq!(ok_val["data"], json!({"count": 3}));
    assert!(ok_val.get("error").is_some());
    assert!(ok_val["error"].is_null());

    let err = CliEnvelope::err("PLAN_NOT_FOUND", "Plan expired");
    let err_val = serde_json::to_value(&err).expect("serialize err");
    assert_eq!(err_val["ok"], json!(false));
    assert!(err_val.get("data").is_some());
    assert!(err_val["data"].is_null());
    assert_eq!(err_val["error"]["code"], json!("PLAN_NOT_FOUND"));
    assert_eq!(err_val["error"]["message"], json!("Plan expired"));
}

#[test]
fn cli_subcommand_parsing_all_commands() {
    assert!(!is_cli_invocation(&s(&[])));
    assert!(!is_cli_invocation(&s(&["--no-browser", "--port", "8742"])));
    assert!(!is_cli_invocation(&s(&["--bench", "C:\\"])));
    assert!(is_cli_invocation(&s(&["scan", "--json"])));
    assert!(is_cli_invocation(&s(&["--json", "status"])));
    assert!(is_cli_invocation(&s(&["mcp"])));

    let scan = parse_cli_args(&s(&["scan", "--json"])).expect("parse scan");
    assert_eq!(
        scan.command,
        CliCommand::Scan {
            category: "storage".to_string(),
            simple: false,
        }
    );
    assert!(scan.json);

    let plan = parse_cli_args(&s(&["plan", "duplicates", "older than 30 days", "--json"]))
        .expect("parse plan");
    assert_eq!(
        plan.command,
        CliCommand::Plan {
            section: "duplicates".to_string(),
            filter: "older than 30 days".to_string(),
            min_age_days: None,
            export_ps1: None,
        }
    );
    assert!(plan.json);

    let plan_age = parse_cli_args(&s(&["plan", "storage", "large files", "--min-age", "45"]))
        .expect("parse plan --min-age");
    assert_eq!(
        plan_age.command,
        CliCommand::Plan {
            section: "storage".to_string(),
            filter: "large files".to_string(),
            min_age_days: Some(45),
            export_ps1: None,
        }
    );

    let cleaners_scan = parse_cli_args(&s(&[
        "cleaners",
        "scan",
        "--category",
        "packages",
        "--min-age",
        "14",
        "--json",
    ]))
    .expect("parse cleaners scan");
    assert_eq!(
        cleaners_scan.command,
        CliCommand::CleanersScan {
            category: Some("packages".to_string()),
            min_age_days: Some(14),
        }
    );
    assert!(cleaners_scan.json);

    let cleaners_plan = parse_cli_args(&s(&["cleaners", "plan", "--category", "pro_apps"]))
        .expect("parse cleaners plan");
    assert_eq!(
        cleaners_plan.command,
        CliCommand::CleanersPlan {
            category: Some("pro_apps".to_string()),
            min_age_days: None,
        }
    );

    let comp = parse_cli_args(&s(&["completions", "powershell"])).expect("parse completions");
    assert_eq!(
        comp.command,
        CliCommand::Completions {
            shell: "powershell".to_string()
        }
    );

    let clean_dry = parse_cli_args(&s(&[
        "clean",
        "--plan",
        "plan_abcdef12",
        "--items",
        "id1,id2",
    ]))
    .expect("parse clean dry-run default");
    assert_eq!(
        clean_dry.command,
        CliCommand::Clean {
            plan_id: "plan_abcdef12".to_string(),
            item_ids: s(&["id1", "id2"]),
            apply: false,
            dry_run_explicit: false,
        }
    );

    let clean_apply = parse_cli_args(&s(&[
        "clean",
        "--plan",
        "plan_abcdef12",
        "--items",
        "id1",
        "--apply",
        "--json",
    ]))
    .expect("parse clean apply");
    assert_eq!(
        clean_apply.command,
        CliCommand::Clean {
            plan_id: "plan_abcdef12".to_string(),
            item_ids: s(&["id1"]),
            apply: true,
            dry_run_explicit: false,
        }
    );

    // Conflicting --dry-run and --apply must fail with EXIT_USAGE
    let conflict = parse_cli_args(&s(&[
        "clean",
        "--plan",
        "plan_abcdef12",
        "--items",
        "id1",
        "--dry-run",
        "--apply",
    ]));
    assert!(matches!(
        conflict,
        Err((EXIT_USAGE, "CONFLICTING_FLAGS", _, _))
    ));

    let hist = parse_cli_args(&s(&["history", "--limit", "10", "--json"])).expect("history");
    assert_eq!(hist.command, CliCommand::History { limit: Some(10) });

    let restore_last = parse_cli_args(&s(&["restore", "--last"])).expect("restore last");
    assert_eq!(
        restore_last.command,
        CliCommand::Restore {
            last: true,
            session_id: None
        }
    );

    let restore_ses =
        parse_cli_args(&s(&["restore", "--session", "ses_123"])).expect("restore session");
    assert_eq!(
        restore_ses.command,
        CliCommand::Restore {
            last: false,
            session_id: Some("ses_123".to_string())
        }
    );

    let status = parse_cli_args(&s(&["status", "--json"])).expect("status");
    assert_eq!(status.command, CliCommand::Status);
    assert!(status.json);

    let selftest = parse_cli_args(&s(&["selftest"])).expect("selftest");
    assert_eq!(selftest.command, CliCommand::Selftest);
}

#[test]
fn dry_run_default_never_deletes_without_apply() {
    let base = make_temp_dir("atlas_cli_dryrun");
    let data_dir = base.join("data");
    ensure_data_dirs(&data_dir).expect("dirs");

    let victim = base.join("temp_artifact.tmp");
    fs::write(&victim, b"do not delete during dry run").expect("write victim");

    let stored = StoredPlan::new(
        "plan_11223344aabb".to_string(),
        "storage".to_string(),
        "test".to_string(),
        vec![PlannedItem {
            id: "item_dry_1".to_string(),
            kind: "recycle_file".to_string(),
            label: "temp_artifact.tmp".to_string(),
            target: victim.to_string_lossy().to_string(),
            size_mb: 0.01,
            reason: "unit test".to_string(),
            risk: "safe".to_string(),
            category: "temp".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: Some(26),
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        }],
        &crate::safety::SafetyContext::for_data_dir(Some(&data_dir)),
    );
    save_persisted_plan(&data_dir, &stored).expect("save plan");

    // Run without --apply (default dry-run)
    let outcome = execute_cli_command(
        &CliCommand::Clean {
            plan_id: "plan_11223344aabb".to_string(),
            item_ids: s(&["item_dry_1"]),
            apply: false,
            dry_run_explicit: false,
        },
        &data_dir,
        true,
    );
    assert_eq!(outcome.exit_code, EXIT_OK);
    assert!(outcome.envelope.ok);
    assert_eq!(outcome.envelope.data["dry_run"], json!(true));
    assert_eq!(outcome.envelope.data["applied"], json!(false));
    assert_eq!(outcome.envelope.data["would_execute_count"], json!(1));
    assert!(victim.exists(), "Dry-run must NEVER delete files");

    // Forged item ID must be blocked
    let forged = execute_cli_command(
        &CliCommand::Clean {
            plan_id: "plan_11223344aabb".to_string(),
            item_ids: s(&["forged_id"]),
            apply: false,
            dry_run_explicit: false,
        },
        &data_dir,
        true,
    );
    assert_eq!(forged.exit_code, EXIT_BLOCKED);
    assert!(!forged.envelope.ok);
    assert_eq!(
        forged.envelope.error.as_ref().map(|e| e.code.as_str()),
        Some("FORGED_ITEM_ID")
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn mcp_tools_list_marks_local_plan_writes_and_rejects_execution() {
    let base = make_temp_dir("atlas_cli_mcp");
    let data_dir = base.join("data");
    ensure_data_dirs(&data_dir).expect("dirs");

    // Initialize
    let init = handle_mcp_request(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}),
        &data_dir,
    )
    .expect("init reply");
    assert_eq!(
        init["result"]["protocolVersion"],
        json!(MCP_PROTOCOL_VERSION)
    );

    // tools/list must return the inspection and planning tools
    let list = handle_mcp_request(
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        &data_dir,
    )
    .expect("list reply");
    let tools = list["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 10);
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        names,
        vec![
            "scan_summary",
            "top_folders",
            "duplicates",
            "plan_cleanup",
            "history",
            "cleaners_scan",
            "what_grew",
            "compare_snapshots",
            "explain_blocked_path",
            "storage_search"
        ]
    );
    for t in tools {
        let inspection = t["name"] != "plan_cleanup";
        assert_eq!(t["annotations"]["readOnlyHint"], json!(inspection));
        assert_eq!(t["annotations"]["idempotentHint"], json!(inspection));
        assert_eq!(t["annotations"]["destructiveHint"], json!(false));
    }

    // Reject mutating / unknown tools
    for forbidden in [
        "clean",
        "execute",
        "delete",
        "recycle",
        "restore",
        "apply_plan",
    ] {
        let resp = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 99,
                "method": "tools/call",
                "params": {"name": forbidden, "arguments": {}}
            }),
            &data_dir,
        )
        .expect("error reply");
        assert!(
            resp.get("error").is_some(),
            "MCP must reject mutating/unknown tool '{}'",
            forbidden
        );
        assert_eq!(resp["error"]["code"], json!(-32601));
    }

    // Call read-only plan_cleanup and verify it persists a plan_id without deleting anything
    let plan_call = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "plan_cleanup",
                "arguments": {
                    "section": "duplicates",
                    "filter": "older than 30 days"
                }
            }
        }),
        &data_dir,
    )
    .expect("plan_cleanup reply");
    assert!(plan_call.get("error").is_none());
    let plan_id = plan_call["result"]["structuredContent"]["plan_id"]
        .as_str()
        .expect("plan_id string");
    assert!(is_valid_plan_id(plan_id));
    assert!(load_persisted_plan(&data_dir, plan_id).is_ok());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn selftest_passes_cleanly() {
    let (passed, report) = run_selftest();
    assert!(passed, "selftest failed: {}", report);
    assert_eq!(report["all_passed"], json!(true));
    assert!(report["total_checks"].as_u64().unwrap_or(0) >= 7);
}

#[test]
fn completions_smoke_test_all_four_shells() {
    let data_dir = make_temp_dir("atlas_completions_smoke");
    for shell in ["powershell", "bash", "zsh", "fish"] {
        let outcome = execute_cli_command(
            &CliCommand::Completions {
                shell: shell.to_string(),
            },
            &data_dir,
            false,
        );
        assert_eq!(outcome.exit_code, EXIT_OK, "shell {} failed", shell);
        assert!(
            !outcome.human_text.trim().is_empty(),
            "shell {} produced empty output",
            shell
        );
        assert!(
            outcome.human_text.contains("cleaners")
                && outcome.human_text.contains("completions")
                && outcome.human_text.contains("min-age"),
            "shell {} missing expected subcommands/flags",
            shell
        );
    }
    let _ = fs::remove_dir_all(&data_dir);
}

#[test]
fn plan_min_age_filters_fresh_files_and_cleaners_plan_is_dry_run() {
    let base = make_temp_dir("atlas_plan_min_age");
    let data_dir = base.join("data");
    ensure_data_dirs(&data_dir).unwrap();

    let fresh = base.join("fresh.log");
    let old = base.join("old.log");
    fs::write(&fresh, b"fresh").unwrap();
    fs::write(&old, b"old").unwrap();

    // Set `old.log` mtime to 60 days ago
    let sixty_days_ago = SystemTime::now() - std::time::Duration::from_secs(60 * 86_400);
    fs::OpenOptions::new()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(sixty_days_ago)
        .unwrap();

    let mut items = vec![
        PlannedItem {
            id: "F1".to_string(),
            kind: "recycle_file".to_string(),
            label: "fresh.log".to_string(),
            target: fresh.to_string_lossy().to_string(),
            size_mb: 0.1,
            reason: "test".to_string(),
            risk: "safe".to_string(),
            category: "temp".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: Some(5),
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        },
        PlannedItem {
            id: "O1".to_string(),
            kind: "recycle_file".to_string(),
            label: "old.log".to_string(),
            target: old.to_string_lossy().to_string(),
            size_mb: 0.1,
            reason: "test".to_string(),
            risk: "safe".to_string(),
            category: "temp".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: Some(3),
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        },
    ];

    filter_plan_items_by_min_age(&mut items, 30);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "O1");

    // `atlas cleaners plan` must produce a dry-run persisted plan
    let cplan = execute_cli_command(
        &CliCommand::CleanersPlan {
            category: Some("pro_apps".to_string()),
            min_age_days: Some(30),
        },
        &data_dir,
        true,
    );
    assert_eq!(cplan.exit_code, EXIT_OK);
    assert_eq!(cplan.envelope.data["dry_run"], json!(true));
    assert!(cplan.envelope.data["plan_id"].as_str().is_some());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn mcp_resources_and_cleaners_what_grew_tools_are_readonly() {
    let base = make_temp_dir("atlas_mcp_resources");
    let data_dir = base.join("data");
    ensure_data_dirs(&data_dir).unwrap();
    atomic_write_json(&data_dir.join("summary.json"), &json!({"score": 95})).unwrap();
    atomic_write_json(&data_dir.join("storage.json"), &json!({"drives": []})).unwrap();

    // resources/list
    let rlist = handle_mcp_request(
        &json!({"jsonrpc": "2.0", "id": 10, "method": "resources/list"}),
        &data_dir,
    )
    .expect("resources/list");
    let uris: Vec<&str> = rlist["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["uri"].as_str())
        .collect();
    assert_eq!(
        uris,
        vec!["atlas://summary", "atlas://storage", "atlas://history"]
    );

    // resources/read for all 3 URIs
    for uri in ["atlas://summary", "atlas://storage", "atlas://history"] {
        let rread = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "resources/read",
                "params": { "uri": uri }
            }),
            &data_dir,
        )
        .expect("resources/read");
        assert!(rread.get("error").is_none(), "error reading {}", uri);
        let contents = rread["result"]["contents"].as_array().unwrap();
        assert_eq!(contents[0]["uri"], json!(uri));
        assert_eq!(contents[0]["mimeType"], json!("application/json"));
    }

    // Unknown resource URI -> JSON-RPC error
    let bad_uri = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "resources/read",
            "params": { "uri": "atlas://secret" }
        }),
        &data_dir,
    )
    .expect("bad uri error");
    assert!(bad_uri.get("error").is_some());

    // tools/call what_grew
    let wg = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": { "name": "what_grew", "arguments": { "baseline": "last_scan" } }
        }),
        &data_dir,
    )
    .expect("what_grew");
    assert!(wg.get("error").is_none());
    assert_eq!(
        wg["result"]["structuredContent"]["baseline"],
        json!("last_scan")
    );

    // tools/call cleaners_scan
    let cs = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": { "name": "cleaners_scan", "arguments": { "category": "pro_apps", "min_age_days": 30 } }
        }),
        &data_dir,
    )
    .expect("cleaners_scan");
    assert!(cs.get("error").is_none());
    assert!(cs["result"]["structuredContent"]["reports"].is_array());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn cli_scan_simple_flag_and_status_advanced_mode() {
    let s = |arr: &[&str]| arr.iter().map(|x| x.to_string()).collect::<Vec<_>>();

    let parsed = parse_cli_args(&s(&["scan", "--simple", "--json"])).expect("parse scan --simple");
    assert!(parsed.json);
    assert_eq!(
        parsed.command,
        CliCommand::Scan {
            category: "storage".to_string(),
            simple: true,
        }
    );

    let base = env::temp_dir().join(format!("atlas_cli_status_adv_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    // Default advanced_mode is false
    let out_default = execute_cli_command(&CliCommand::Status, &base, true);
    assert_eq!(out_default.exit_code, EXIT_OK);
    assert_eq!(out_default.envelope.data["advanced_mode"], json!(false));

    // Persisting advanced_mode = true is reflected in `atlas status --json`
    let mut settings = crate::settings::load_settings(&base);
    settings.advanced_mode = true;
    crate::settings::save_settings(&base, &settings).unwrap();
    let out_adv = execute_cli_command(&CliCommand::Status, &base, true);
    assert_eq!(out_adv.exit_code, EXIT_OK);
    assert_eq!(out_adv.envelope.data["advanced_mode"], json!(true));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn mcp_guides_match_discovery() {
    let tools = mcp_tools_schema();
    let resources = mcp_resources_schema();
    let names = |rows: &serde_json::Value, field: &str| {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|t| format!("`{}`", t[field].as_str().unwrap()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let expected = format!(
        "ATLAS exposes {}. Resources include {}.",
        names(&tools, "name"),
        names(&resources, "uri")
    );
    for guide in [
        include_str!("../../../README.md"),
        include_str!("../../../llms.txt"),
        include_str!("../../../docs/AGENTS.md"),
        include_str!("../../../docs/skills/atlas/SKILL.md"),
    ] {
        assert!(
            guide.contains(&expected),
            "Update the MCP contract to {expected}"
        );
    }
}

#[test]
fn mcp_compact_duplicates_keep_totals_and_reduce_bytes() {
    let dir = make_temp_dir("atlas-compact");
    let groups: Vec<_> = (0..25)
        .map(|i| {
            let files: Vec<_> = (0..5)
                .map(|j| json!({"path":format!("fixture/{i}/folder-{j}/project-artifact.ext")}))
                .collect();
            json!({"copies":5,"recoverable_bytes":100+i,"files":files})
        })
        .collect();
    atomic_write_json(
        &dir.join("duplicates.json"),
        &json!({"verified_groups":groups}),
    )
    .unwrap();
    let call = |args| {
        handle_mcp_request(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"duplicates","arguments":args}}),
            &dir,
        )
        .unwrap()
    };
    let full = call(json!({}));
    let small = call(json!({"compact":true}));
    assert!(small.to_string().len() * 2 < full.to_string().len());
    let result = &small["result"]["structuredContent"];
    assert_eq!(result["returned_count"], 25);
    assert_eq!(result["verified_groups"][24]["recoverable_bytes"], 124);
    assert_eq!(
        full["result"]["structuredContent"]["verified_groups"],
        json!(groups)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn persisted_plan_rejects_tampering_and_is_single_use_on_consume() {
    let base = make_temp_dir("atlas_plan_tamper_consume");
    let data_dir = base.join("data");
    ensure_data_dirs(&data_dir).unwrap();

    let victim = base.join("junk.tmp");
    fs::write(&victim, b"temp").unwrap();
    let stored = StoredPlan::new(
        "plan_aabbccdd1122".to_string(),
        "storage".to_string(),
        "test".to_string(),
        vec![PlannedItem {
            id: "item_1".to_string(),
            kind: "recycle_file".to_string(),
            label: "junk.tmp".to_string(),
            target: victim.to_string_lossy().to_string(),
            size_mb: 0.01,
            reason: "test".to_string(),
            risk: "safe".to_string(),
            category: "temp".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            block_code: None,
            offending_path: None,
            remediation_hint: None,
            snapshot_size_bytes: Some(4),
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        }],
        &crate::safety::SafetyContext::for_data_dir(Some(&data_dir)),
    );
    let path = save_persisted_plan(&data_dir, &stored).expect("save signed plan");
    assert!(load_persisted_plan(&data_dir, "plan_aabbccdd1122").is_ok());

    // Tamper with persisted JSON content -> must be rejected with PLAN_TAMPERED
    let original = fs::read_to_string(&path).unwrap();
    let tampered = original.replace("junk.tmp", "important.docx");
    fs::write(&path, &tampered).unwrap();
    assert!(matches!(
        load_persisted_plan(&data_dir, "plan_aabbccdd1122"),
        Err((EXIT_BLOCKED, "PLAN_TAMPERED", _))
    ));

    // Restore valid signed content -> consume_persisted_plan succeeds ONCE, second call fails
    fs::write(&path, &original).unwrap();
    assert!(consume_persisted_plan(&data_dir, "plan_aabbccdd1122").is_ok());
    assert!(!path.exists());
    assert!(matches!(
        consume_persisted_plan(&data_dir, "plan_aabbccdd1122"),
        Err((EXIT_NOT_FOUND, "PLAN_NOT_FOUND", _))
    ));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn prune_and_status_never_delete_unrelated_json_in_plans_dir() {
    let base = make_temp_dir("atlas_plan_safe_prune");
    let data_dir = base.join("data");
    let plans = data_dir.join("plans");
    fs::create_dir_all(&plans).unwrap();

    let unrelated = plans.join("architecture_notes.json");
    let invalid_non_atlas = plans.join("plan_deadbeef01.json");
    fs::write(&unrelated, br#"{"title":"do not delete"}"#).unwrap();
    fs::write(&invalid_non_atlas, br#"{"not":"an atlas plan"}"#).unwrap();

    assert_eq!(count_active_persisted_plans(&data_dir), 0);
    assert_eq!(prune_expired_persisted_plans(&data_dir), 0);
    assert!(unrelated.exists(), "unrelated JSON must never be deleted");
    assert!(
        invalid_non_atlas.exists(),
        "non-ATLAS JSON without schema marker must never be deleted"
    );

    let out = execute_cli_command(&CliCommand::Status, &data_dir, true);
    assert_eq!(out.exit_code, EXIT_OK);
    assert!(unrelated.exists());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn persisted_plan_store_caps_active_files_at_max() {
    let base = make_temp_dir("atlas_plan_cap");
    let data_dir = base.join("data");
    ensure_data_dirs(&data_dir).unwrap();
    let ctx = crate::safety::SafetyContext::for_data_dir(Some(&data_dir));

    for i in 0..(MAX_PERSISTED_PLANS + 8) {
        let plan_id = format!("plan_{:012x}", i + 1);
        let stored = StoredPlan::new(
            plan_id,
            "storage".to_string(),
            "cap".to_string(),
            vec![],
            &ctx,
        );
        save_persisted_plan(&data_dir, &stored).unwrap();
    }
    assert!(count_active_persisted_plans(&data_dir) <= MAX_PERSISTED_PLANS);
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn cli_parser_rejects_flag_value_for_data_dir_and_mcp_ignores_notifications() {
    let bad = parse_cli_args(&s(&["--data-dir", "--json", "status"]));
    assert!(matches!(bad, Err((EXIT_USAGE, "INVALID_ARGS", _, _))));

    let base = make_temp_dir("atlas_mcp_notif");
    // Any JSON-RPC 2.0 request without an `id` is a notification and must return None
    assert!(handle_mcp_request(&json!({"jsonrpc": "2.0", "method": "ping"}), &base).is_none());
    assert!(handle_mcp_request(
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        &base
    )
    .is_none());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn unknown_cli_flags_and_typos_route_to_cli_exit_2_and_data_dir_equals_works() {
    // Unknown typos/flags must route into CLI (exit code 2), never silently launch GUI server
    assert!(is_cli_invocation(&s(&["scna"])));
    assert!(is_cli_invocation(&s(&["--foo"])));
    assert!(is_cli_invocation(&s(&["--port", "8742", "--bogus"])));
    assert_eq!(run_cli_from_args(&s(&["scna"])), EXIT_USAGE);
    assert_eq!(run_cli_from_args(&s(&["--foo"])), EXIT_USAGE);

    // Known server/hook flags stay non-CLI
    assert!(!is_cli_invocation(&s(&[])));
    assert!(!is_cli_invocation(&s(&["--tray", "--browser"])));
    assert!(!is_cli_invocation(&s(&[
        "--gpui",
        "--focus-path",
        r"C:\Work"
    ])));
    assert!(!is_cli_invocation(&s(&["--register-context-menu"])));
    assert!(!is_cli_invocation(&s(&["--unregister-context-menu"])));
    assert!(!is_cli_invocation(&s(&["--adb-devices"])));
    assert!(!is_cli_invocation(&s(&["--adb-scan", "R58M123"])));
    assert!(!is_cli_invocation(&s(&["--data-dir=C:\\tmp\\atlas"])));

    // `--data-dir=<path>` works for CLI subcommands too
    assert!(is_cli_invocation(&s(&[
        "--data-dir=C:\\tmp\\atlas",
        "status"
    ])));
    let parsed = parse_cli_args(&s(&["--data-dir=C:\\tmp\\atlas", "status", "--json"]))
        .expect("parse --data-dir=<path>");
    assert_eq!(parsed.command, CliCommand::Status);
    assert_eq!(
        parsed.data_dir_override,
        Some(PathBuf::from(r"C:\tmp\atlas"))
    );

    // usage_text documents all server & CLI flags
    let help = usage_text();
    for expected in [
        "--tray",
        "--browser",
        "--gpui",
        "--focus-path",
        "--register-context-menu",
        "--unregister-context-menu",
        "--adb-devices",
        "--adb-scan",
        "rules verify",
        "--simple",
        "--data-dir=<PATH>",
    ] {
        assert!(help.contains(expected), "usage_text missing '{expected}'");
    }
}

#[test]
fn selftest_covers_pr92_security_invariants_in_temp_dir() {
    let (passed, report) = run_selftest();
    assert!(passed, "expanded selftest failed: {}", report);
    assert!(
        report["total_checks"].as_u64().unwrap_or(0) >= 16,
        "expected >= 16 checks, got {}",
        report
    );
}

#[test]
fn project_guard_literal_pathspecs_do_not_glob_match_bracket_siblings() {
    use std::process::Command;

    let base = make_temp_dir("atlas_literal_pathspec");
    let bare = base.join("origin.git");
    let repo = base.join("repo");
    fs::create_dir_all(&bare).unwrap();
    fs::create_dir_all(&repo).unwrap();

    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    git(&bare, &["init", "--bare", "-q"]);
    git(&repo, &["init", "-q"]);
    git(&repo, &["remote", "add", "origin", &bare.to_string_lossy()]);

    let bracket_dir = repo.join("app").join("[id]");
    let sibling_dir = repo.join("app").join("i");
    fs::create_dir_all(&bracket_dir).unwrap();
    fs::create_dir_all(&sibling_dir).unwrap();

    let clean_page = bracket_dir.join("page.tsx");
    fs::write(
        &clean_page,
        "export default function Page() { return 1; }\n",
    )
    .unwrap();
    git(
        &repo,
        &["--literal-pathspecs", "add", "--", "app/[id]/page.tsx"],
    );
    git(
        &repo,
        &[
            "-c",
            "user.email=test@atlas.local",
            "-c",
            "user.name=ATLAS Test",
            "commit",
            "-m",
            "init bracket route",
        ],
    );
    git(&repo, &["push", "-u", "origin", "HEAD"]);

    // Add an untracked sibling `app/i/page.tsx`. Without `--literal-pathspecs`, Git expands
    // `[id]` as a character class matching `i` and falsely treats `app/[id]/page.tsx` as dirty.
    fs::write(sibling_dir.join("page.tsx"), "untracked sibling\n").unwrap();

    let canonical_clean = crate::safety::canonicalize_with_winapi(&clean_page).unwrap();
    let cfg = crate::project_guard::ProjectGuardConfig::default();
    assert!(
        crate::project_guard::check_path_guard(&canonical_clean, &cfg).is_ok(),
        "Clean pushed app/[id]/page.tsx must be matched literally (not glob-matched to app/i/page.tsx)"
    );

    // Meanwhile an untracked file inside `app/[id]` MUST still be blocked.
    let untracked_bracket = bracket_dir.join("draft.tsx");
    fs::write(&untracked_bracket, "draft\n").unwrap();
    let canonical_untracked = crate::safety::canonicalize_with_winapi(&untracked_bracket).unwrap();
    assert!(
        crate::project_guard::check_path_guard(&canonical_untracked, &cfg).is_err(),
        "Untracked file inside app/[id] must still be blocked"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn bench_json_flag_emits_structured_envelope_in_either_order() {
    let dir = make_temp_dir("atlas_bench_json");
    fs::write(dir.join("a.bin"), b"hello world").unwrap();
    fs::write(dir.join("b.bin"), b"second file").unwrap();
    let dir_str = dir.to_string_lossy().to_string();

    assert!(!is_cli_invocation(&s(&["--bench", &dir_str])));
    assert!(is_cli_invocation(&s(&["--bench", &dir_str, "--json"])));
    assert!(is_cli_invocation(&s(&["--json", "--bench", &dir_str])));

    for argv in [
        s(&["--bench", &dir_str, "--json"]),
        s(&["--json", "--bench", &dir_str]),
    ] {
        let parsed = parse_cli_args(&argv).expect("parse --bench --json");
        assert!(parsed.json);
        let outcome = execute_cli_command(&parsed.command, &dir, parsed.json);
        assert_eq!(outcome.exit_code, 0);
        let v: serde_json::Value =
            serde_json::from_str(&outcome.envelope.to_json_pretty()).expect("valid json envelope");
        assert_eq!(v["ok"], json!(true));
        assert_eq!(v["data"]["target"], json!(dir_str));
        assert!(v["data"]["rayon"]["files"].as_u64().unwrap_or(0) >= 2);
        assert!(v["data"]["mft"]["status"]
            .as_str()
            .unwrap_or("")
            .starts_with("skipped"));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn verify_backup_detects_identical_mutation_missing_extra_and_size() {
    let root = make_temp_dir("atlas_verify_backup");
    let src = root.join("src");
    let dst = root.join("dst");
    fs::create_dir_all(src.join("nested")).unwrap();
    fs::create_dir_all(dst.join("nested")).unwrap();

    fs::write(src.join("root.txt"), b"abcdef").unwrap();
    fs::write(dst.join("root.txt"), b"abcdef").unwrap();
    fs::write(src.join("nested/data.bin"), b"0123456789").unwrap();
    fs::write(dst.join("nested/data.bin"), b"0123456789").unwrap();

    let parsed_ok = parse_cli_args(&s(&[
        "verify-backup",
        &src.to_string_lossy(),
        &dst.to_string_lossy(),
        "--json",
    ]))
    .unwrap();
    let ok_out = execute_cli_command(&parsed_ok.command, &root, true);
    assert_eq!(ok_out.exit_code, 0);
    assert_eq!(ok_out.envelope.data["bit_identical"], json!(true));
    assert_eq!(ok_out.envelope.data["verified_files"], json!(2));

    // 1-byte mutation
    fs::write(dst.join("nested/data.bin"), b"0123456788").unwrap();
    let mut_out = execute_cli_command(&parsed_ok.command, &root, true);
    assert_eq!(mut_out.exit_code, 1);
    assert!(!mut_out.envelope.ok);
    assert_eq!(
        mut_out.envelope.data["hash_mismatches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        mut_out.envelope.data["hash_mismatches"][0]["rel_path"],
        json!("nested/data.bin")
    );

    // missing, extra, and size mismatch
    fs::write(src.join("only_src.txt"), b"x").unwrap();
    fs::write(dst.join("only_dst.txt"), b"y").unwrap();
    fs::write(dst.join("root.txt"), b"abcdefg").unwrap();
    let diff_out = execute_cli_command(&parsed_ok.command, &root, true);
    assert_eq!(diff_out.exit_code, 1);
    assert_eq!(
        diff_out.envelope.data["missing_in_dst"],
        json!(["only_src.txt"])
    );
    assert_eq!(
        diff_out.envelope.data["extra_in_dst"],
        json!(["only_dst.txt"])
    );
    assert_eq!(
        diff_out.envelope.data["size_mismatches"][0]["rel_path"],
        json!("root.txt")
    );

    // Verify junction loop inside tree is skipped safely without hang
    let loop_dir = src.join("loop_junc");
    let _ = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &loop_dir.to_string_lossy(),
            &src.to_string_lossy(),
        ])
        .output();
    let loop_out = execute_cli_command(&parsed_ok.command, &root, true);
    assert_eq!(loop_out.exit_code, 1);
    if loop_dir.exists() {
        assert!(
            loop_out.envelope.data["skipped_reparse_points"]
                .as_u64()
                .unwrap_or(0)
                >= 1
        );
        let _ = fs::remove_dir(&loop_dir);
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn diff_directories_reports_added_removed_modified_and_merkle() {
    let root = make_temp_dir("atlas_diff_dirs");
    let a = root.join("dir_a");
    let b = root.join("dir_b");
    fs::create_dir_all(a.join("sub")).unwrap();
    fs::create_dir_all(b.join("sub")).unwrap();

    fs::write(a.join("same.txt"), b"same").unwrap();
    fs::write(b.join("same.txt"), b"same").unwrap();

    let parsed = parse_cli_args(&s(&[
        "diff",
        &a.to_string_lossy(),
        &b.to_string_lossy(),
        "--json",
    ]))
    .unwrap();
    let same_out = execute_cli_command(&parsed.command, &root, true);
    assert_eq!(same_out.exit_code, 0);
    assert_eq!(same_out.envelope.data["identical_trees"], json!(true));
    assert_eq!(
        same_out.envelope.data["dir_a_merkle"],
        same_out.envelope.data["dir_b_merkle"]
    );

    fs::write(a.join("removed.txt"), b"bye").unwrap();
    fs::write(b.join("added.txt"), b"hi").unwrap();
    fs::write(a.join("sub/mod.txt"), b"v1").unwrap();
    fs::write(b.join("sub/mod.txt"), b"v2").unwrap();

    let diff_out = execute_cli_command(&parsed.command, &root, true);
    assert_eq!(diff_out.exit_code, 0);
    assert_eq!(diff_out.envelope.data["identical_trees"], json!(false));
    assert_ne!(
        diff_out.envelope.data["dir_a_merkle"],
        diff_out.envelope.data["dir_b_merkle"]
    );
    assert_eq!(diff_out.envelope.data["identical_count"], json!(1));
    assert_eq!(diff_out.envelope.data["added"], json!(["added.txt"]));
    assert_eq!(diff_out.envelope.data["removed"], json!(["removed.txt"]));
    assert_eq!(
        diff_out.envelope.data["modified"][0]["rel_path"],
        json!("sub/mod.txt")
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rules_validate_and_test_authoring_kit() {
    let root = make_temp_dir("atlas_rules_kit");
    let bad_pack = root.join("bad.toml");
    fs::write(
        &bad_pack,
        "[pack]\nname = \"BadPack\"\ncategory = \"custom\"\n\n[[rule]]\nid = \"bad-root-wild\"\napp = \"Demo\"\nsubcategory = \"cache\"\npaths = [\"C:\\\\*\"]\nrisk = \"safe\"\naction = \"recycle\"\nreason = \"bad\"\n\n[[rule]]\nid = \"bad-known-folder\"\napp = \"Demo2\"\nsubcategory = \"cache\"\npaths = [\"%USERPROFILE%\\\\Documents\\\\*\"]\nrisk = \"safe\"\naction = \"recycle\"\nreason = \"bad2\"\n",
    )
    .unwrap();

    let parsed_bad = parse_cli_args(&s(&[
        "rules",
        "validate",
        &bad_pack.to_string_lossy(),
        "--json",
    ]))
    .unwrap();
    let bad_out = execute_cli_command(&parsed_bad.command, &root, true);
    assert_eq!(bad_out.exit_code, EXIT_BLOCKED);
    let errs = bad_out.envelope.data["errors"].as_array().unwrap();
    assert!(errs
        .iter()
        .any(|e| e["rule_id"] == "bad-root-wild" && e["line"] == 5));
    assert!(errs
        .iter()
        .any(|e| e["rule_id"] == "bad-known-folder" && e["line"] == 14));

    let fixture = root.join("fixture");
    let cache_dir = fixture.join("DemoApp").join("Cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let target_file = cache_dir.join("stale.tmp");
    fs::write(&target_file, b"cache bytes").unwrap();

    let good_pack = root.join("good.toml");
    fs::write(
        &good_pack,
        "[pack]\nname = \"GoodPack\"\ncategory = \"custom\"\n\n[[rule]]\nid = \"demo-cache\"\napp = \"DemoApp\"\nsubcategory = \"cache\"\npaths = [\"%LOCALAPPDATA%\\\\DemoApp\\\\Cache\"]\nmin_age_days = 0\nrisk = \"safe\"\naction = \"recycle\"\nreason = \"temp cache\"\n",
    )
    .unwrap();

    let parsed_test = parse_cli_args(&s(&[
        "rules",
        "test",
        &good_pack.to_string_lossy(),
        &format!("--dir={}", fixture.to_string_lossy()),
        "--json",
    ]))
    .unwrap();
    let test_out = execute_cli_command(&parsed_test.command, &root, true);
    assert_eq!(test_out.exit_code, 0);
    assert_eq!(test_out.envelope.data["ok"], json!(true));
    assert!(
        test_out.envelope.data["dry_run_report"]["item_count"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );
    assert!(
        target_file.exists(),
        "rules test must be strictly read-only"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn journal_verify_and_repair_cli_commands() {
    let root = make_temp_dir("atlas_journal_cli");
    let rec = crate::journal::JournalRecord {
        item_id: "i1".to_string(),
        session_id: "s1".to_string(),
        timestamp: "2026-01-01T00:00:00.000Z".to_string(),
        action_kind: "recycle_file".to_string(),
        original_path: r"C:\Temp\a.txt".to_string(),
        size: 10,
        mtime: None,
        plan_id: None,
        result: "ok".to_string(),
        error: None,
        restored_path: None,
        restored_item_id: None,
    };
    crate::journal::append_record(&root, &rec).unwrap();
    let mut rec2 = rec.clone();
    rec2.item_id = "i2".to_string();
    crate::journal::append_record(&root, &rec2).unwrap();

    let verify_parsed = parse_cli_args(&s(&["journal", "verify", "--json"])).unwrap();
    let verify_ok = execute_cli_command(&verify_parsed.command, &root, true);
    assert_eq!(verify_ok.exit_code, 0);
    assert_eq!(verify_ok.envelope.data["ok"], json!(true));
    assert_eq!(verify_ok.envelope.data["verified_count"], json!(2));

    // Corrupt line 2 and append a garbage line
    let jpath = crate::journal::journal_path(&root);
    let content = fs::read_to_string(&jpath).unwrap();
    let tampered = content.replace("i2", "i2_tampered") + "{truncated\n";
    fs::write(&jpath, tampered).unwrap();

    let verify_bad = execute_cli_command(&verify_parsed.command, &root, true);
    assert_eq!(verify_bad.exit_code, 1);
    assert_eq!(verify_bad.envelope.data["first_error_line"], json!(2));

    let repair_parsed = parse_cli_args(&s(&["journal", "repair", "--json"])).unwrap();
    let repair_out = execute_cli_command(&repair_parsed.command, &root, true);
    assert_eq!(repair_out.exit_code, 0);
    assert_eq!(repair_out.envelope.data["salvaged_count"], json!(2));
    assert_eq!(repair_out.envelope.data["quarantined_count"], json!(1));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn phase4_mcp_new_readonly_tools_and_unc_rejection() {
    let base = make_temp_dir("atlas_p4_mcp_new");
    let data_dir = base.join("data");
    ensure_data_dirs(&data_dir).expect("dirs");
    fs::write(
        data_dir.join("storage.json"),
        serde_json::json!({
            "generated_at": "2026-12-19T00:00:00Z",
            "largest_files": [
                {"path": "C:\\Work\\report.rvt", "name": "report.rvt", "bytes": 5000, "mtime": "2026-12-01T00:00:00Z"},
                {"path": "C:\\Temp\\big.iso", "name": "big.iso", "bytes": 9000, "mtime": "2026-12-01T00:00:00Z"}
            ],
            "largest_dirs": [
                {"path": "C:\\Work", "bytes": 12000}
            ]
        })
        .to_string(),
    )
    .unwrap();

    let cmp = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {"name": "compare_snapshots", "arguments": {"base": "last_scan", "target": "latest", "limit": 5}}
        }),
        &data_dir,
    )
    .unwrap();
    assert_eq!(cmp["result"]["isError"], json!(false));
    assert_eq!(
        cmp["result"]["structuredContent"]["baseline"],
        json!("last_scan")
    );

    for bad in [
        r"\\evilserver\share\file.txt",
        r"\\?\UNC\evilserver\share\file.txt",
        r"\\.\PhysicalDrive0",
        "",
    ] {
        let err = handle_mcp_request(
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {"name": "explain_blocked_path", "arguments": {"path": bad}}
            }),
            &data_dir,
        )
        .unwrap();
        assert_eq!(err["error"]["code"], json!(-32602), "must reject {bad}");
    }
    let blocked_file = base.join("model.rvt");
    fs::write(&blocked_file, b"revit").unwrap();
    let expl = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {"name": "explain_blocked_path", "arguments": {"path": blocked_file.to_string_lossy()}}
        }),
        &data_dir,
    )
    .unwrap();
    assert_eq!(expl["result"]["structuredContent"]["blocked"], json!(true));
    assert_eq!(
        expl["result"]["structuredContent"]["block_code"],
        json!("protected_pro_asset")
    );

    let srch = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {"name": "storage_search", "arguments": {"query": "ext:iso", "limit": 5}}
        }),
        &data_dir,
    )
    .unwrap();
    assert_eq!(
        srch["result"]["structuredContent"]["returned_count"],
        json!(1)
    );
    assert_eq!(
        srch["result"]["structuredContent"]["matches"][0]["name"],
        json!("big.iso")
    );

    let d = parse_cli_args(&s(&["digest", "--format", "html", "--toast"])).unwrap();
    assert!(
        matches!(d.command, CliCommand::Digest { ref format, toast: true, .. } if format == "html")
    );
    let a = parse_cli_args(&s(&["audit", "--format", "sarif", "--redact-paths"])).unwrap();
    assert!(
        matches!(a.command, CliCommand::Audit { ref format, redact_paths: true, .. } if format == "sarif")
    );

    let _ = fs::remove_dir_all(&base);
}
