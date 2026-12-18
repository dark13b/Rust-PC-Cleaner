use super::commands::cmd_clean;
use super::mcp::handle_mcp_request;
use super::plan_store::{
    load_persisted_plan, prune_expired_persisted_plans, save_persisted_plan,
};
use super::{
    CliEnvelope, CliError, CliOutcome, EXIT_BLOCKED, EXIT_ERROR, EXIT_OK, MCP_READONLY_TOOLS,
};
use crate::action::{PlannedItem, StoredPlan};
use crate::paths::ensure_data_dirs;
use crate::safety::{check_ai_agent_protection, check_deletable, check_path_syntactic};
use serde_json::{json, Value};
use std::env;
use std::fs;

/// Runs isolated temp-dir self-checks covering safety rules, protection checks, plan persistence,
/// dry-run default enforcement, JSON envelope contract, and MCP read-only tool surface.
/// Never touches any real user folder.
pub fn run_selftest() -> (bool, Value) {
    let mut rnd = [0u8; 16];
    let _ = getrandom::getrandom(&mut rnd);
    let hex: String = rnd.iter().map(|b| format!("{:02x}", b)).collect();
    let temp_root = env::temp_dir().join(format!("atlas_selftest_{}_{}", std::process::id(), hex));
    if fs::create_dir(&temp_root).is_err() {
        return (
            false,
            json!({
                "all_passed": false,
                "passed_count": 0,
                "total_checks": 1,
                "checks": [{
                    "name": "selftest_temp_dir",
                    "passed": false,
                    "detail": "Failed to create exclusive isolated temp directory"
                }]
            }),
        );
    }

    let mut checks: Vec<Value> = Vec::new();
    let mut all_passed = true;

    let mut record = |name: &str, passed: bool, detail: String| {
        if !passed {
            all_passed = false;
        }
        checks.push(json!({
            "name": name,
            "passed": passed,
            "detail": detail,
        }));
    };

    // 1. Protected roots syntactic check (never touches real profile)
    let root_blocked = check_path_syntactic("C:\\").is_some();
    let windows_blocked = check_path_syntactic("C:\\Windows\\System32").is_some();
    record(
        "safety_protected_roots",
        root_blocked && windows_blocked,
        format!(
            "C:\\ blocked={}, C:\\Windows\\System32 blocked={}",
            root_blocked, windows_blocked
        ),
    );

    // 2. AI-agent memory protection syntactic check
    let ai_blocked = check_ai_agent_protection(
        "c:\\users\\selftest\\.claude\\projects\\demo\\memory\\notes.md",
        Some("c:\\users\\selftest"),
    )
    .is_some();
    record(
        "safety_ai_agent_protection",
        ai_blocked,
        format!("~/.claude/.../memory blocked={}", ai_blocked),
    );

    // 3. Temp dir containing protected .rvt pro asset must be blocked
    let pro_dir = temp_root.join("bim_project");
    let _ = fs::create_dir_all(&pro_dir);
    let _ = fs::write(pro_dir.join("building.rvt"), b"dummy revit content");
    let pro_blocked = check_deletable(&pro_dir).is_err();
    record(
        "safety_pro_asset_dir_blocked",
        pro_blocked,
        format!("dir with .rvt blocked={}", pro_blocked),
    );

    // 4. Normal temp file is allowed by check_deletable
    let normal_file = temp_root.join("scratch_cache.tmp");
    let _ = fs::write(&normal_file, b"temporary test payload");
    let normal_ok = check_deletable(&normal_file).is_ok();
    record(
        "safety_normal_temp_file_allowed",
        normal_ok,
        format!("temp .tmp file allowed={}", normal_ok),
    );

    // 5. Plan store roundtrip + dry-run default never deletes
    let test_data_dir = temp_root.join("data");
    let _ = ensure_data_dirs(&test_data_dir);
    let plan_id = "plan_5e1f7e570001".to_string();
    let stored = StoredPlan::new(
        plan_id.clone(),
        "storage".to_string(),
        "selftest".to_string(),
        vec![PlannedItem {
            id: "item_1".to_string(),
            kind: "recycle_file".to_string(),
            label: "scratch_cache.tmp".to_string(),
            target: normal_file.to_string_lossy().to_string(),
            size_mb: 0.01,
            reason: "selftest".to_string(),
            risk: "safe".to_string(),
            category: "temp".to_string(),
            excluded_by_rule: false,
            exists_live: true,
            blocked_reason: None,
            snapshot_size_bytes: Some(22),
            snapshot_mtime_secs: None,
            duplicate_proof: None,
        }],
        &crate::safety::SafetyContext::for_data_dir(Some(&test_data_dir)),
    );
    let save_ok = save_persisted_plan(&test_data_dir, &stored).is_ok();
    let dry_outcome = cmd_clean(
        &test_data_dir,
        &plan_id,
        &["item_1".to_string()],
        false,
        true,
    );
    let file_still_exists = normal_file.exists();
    let forged_outcome = cmd_clean(
        &test_data_dir,
        &plan_id,
        &["forged_999".to_string()],
        false,
        true,
    );
    let plan_ok = save_ok
        && dry_outcome.exit_code == EXIT_OK
        && dry_outcome.envelope.data["dry_run"] == json!(true)
        && dry_outcome.envelope.data["applied"] == json!(false)
        && file_still_exists
        && forged_outcome.exit_code == EXIT_BLOCKED;
    record(
        "plan_and_dry_run_default",
        plan_ok,
        format!(
            "saved={}, dry_run_ok={}, file_untouched={}, forged_blocked={}",
            save_ok,
            dry_outcome.exit_code == EXIT_OK,
            file_still_exists,
            forged_outcome.exit_code == EXIT_BLOCKED
        ),
    );

    // 6. JSON envelope contract
    let ok_val = serde_json::to_value(CliEnvelope::ok(json!({"ping": 1}))).unwrap_or(Value::Null);
    let err_val = serde_json::to_value(CliEnvelope::err("E_TEST", "msg")).unwrap_or(Value::Null);
    let env_ok = ok_val.get("ok") == Some(&json!(true))
        && ok_val.get("error") == Some(&Value::Null)
        && err_val.get("ok") == Some(&json!(false))
        && err_val["error"]["code"] == json!("E_TEST")
        && err_val["error"]["message"] == json!("msg");
    record(
        "json_envelope_contract",
        env_ok,
        format!("envelope valid={}", env_ok),
    );

    // 7. MCP read-only surface check
    let list_resp = handle_mcp_request(
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        &test_data_dir,
    );
    let tool_names: Vec<String> = list_resp
        .as_ref()
        .and_then(|v| v["result"]["tools"].as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let expected: Vec<String> = MCP_READONLY_TOOLS.iter().map(|s| s.to_string()).collect();
    let mutate_resp = handle_mcp_request(
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "execute_cleanup", "arguments": {}}
        }),
        &test_data_dir,
    );
    let mutate_rejected = mutate_resp.as_ref().and_then(|v| v.get("error")).is_some();
    let mcp_ok = tool_names == expected && mutate_rejected;
    record(
        "mcp_readonly_surface",
        mcp_ok,
        format!(
            "tools={:?}, mutating_rejected={}",
            tool_names, mutate_rejected
        ),
    );

    // 8. Persisted plan integrity (MAC tampering rejected) & unrelated JSON preserved on prune
    let unrelated_json = test_data_dir.join("plans").join("user_notes.json");
    let _ = fs::write(&unrelated_json, br#"{"keep":"user_data"}"#);
    let _ = prune_expired_persisted_plans(&test_data_dir);
    let unrelated_preserved = unrelated_json.exists();

    let plan_file = test_data_dir.join("plans").join(format!("{plan_id}.json"));
    let tampered_rejected = if let Ok(raw) = fs::read_to_string(&plan_file) {
        let tampered = raw.replace("selftest", "tampered");
        let _ = fs::write(&plan_file, tampered);
        matches!(
            load_persisted_plan(&test_data_dir, &plan_id),
            Err((EXIT_BLOCKED, "PLAN_TAMPERED", _))
        )
    } else {
        false
    };
    record(
        "plan_store_integrity_and_safe_prune",
        unrelated_preserved && tampered_rejected,
        format!(
            "unrelated_preserved={}, tampered_rejected={}",
            unrelated_preserved, tampered_rejected
        ),
    );

    let _ = fs::remove_dir_all(&temp_root);

    let passed_count = checks
        .iter()
        .filter(|c| c["passed"].as_bool() == Some(true))
        .count();
    let report = json!({
        "all_passed": all_passed,
        "passed_count": passed_count,
        "total_checks": checks.len(),
        "checks": checks,
    });
    (all_passed, report)
}

pub(super) fn cmd_selftest(json_mode: bool) -> CliOutcome {
    let (all_passed, report) = run_selftest();
    let passed_count = report["passed_count"].as_u64().unwrap_or(0);
    let total_checks = report["total_checks"].as_u64().unwrap_or(0);
    let human = format!(
        "ATLAS selftest: {}/{} checks passed ({})",
        passed_count,
        total_checks,
        if all_passed { "PASS" } else { "FAIL" }
    );

    if all_passed {
        CliOutcome::ok(report, human, json_mode)
    } else {
        CliOutcome {
            exit_code: EXIT_ERROR,
            envelope: CliEnvelope {
                ok: false,
                data: report,
                error: Some(CliError {
                    code: "SELFTEST_FAILED".to_string(),
                    message: format!(
                        "Only {}/{} selftest checks passed",
                        passed_count, total_checks
                    ),
                }),
            },
            human_text: human,
            json_mode,
        }
    }
}
