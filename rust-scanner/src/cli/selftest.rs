use super::commands::cmd_clean;
use super::mcp::handle_mcp_request;
use super::plan_store::{load_persisted_plan, prune_expired_persisted_plans, save_persisted_plan};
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
            block_code: None,
            offending_path: None,
            remediation_hint: None,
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

    // 9. PR #92 invariant: descendant `.git` inside parent workspace folder must be blocked
    let ws_parent = temp_root.join("workspace_parent");
    let nested_git = ws_parent.join("subrepo").join(".git");
    let _ = fs::create_dir_all(&nested_git);
    let _ = fs::write(nested_git.join("HEAD"), b"ref: refs/heads/main\n");
    let descendant_git_blocked = check_deletable(&ws_parent).is_err();
    record(
        "pr92_descendant_git_blocked",
        descendant_git_blocked,
        format!("parent folder with descendant .git blocked={descendant_git_blocked}"),
    );

    // 10. PR #92 invariant: `[id]` literal pathspecs protect Next.js/SvelteKit dynamic routes
    let bracket_ok = {
        let repo = temp_root.join("bracket_route_repo");
        let _ = fs::create_dir_all(&repo);
        let init_ok = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .is_ok_and(|s| s.success());
        if init_ok {
            let route_dir = repo.join("app").join("[id]");
            let _ = fs::create_dir_all(&route_dir);
            let route_file = route_dir.join("page.tsx");
            let _ = fs::write(
                &route_file,
                b"export default function Page() { return null; }\n",
            );
            let guard_res = crate::project_guard::check_path_guard(
                &route_file,
                &crate::project_guard::ProjectGuardConfig::default(),
            );
            guard_res.is_err()
        } else {
            // If git is unavailable in a minimal container, verify path guard still fails closed
            let git_dir = repo.join(".git");
            let _ = fs::create_dir_all(&git_dir);
            let route_file = repo.join("app").join("[id]").join("page.tsx");
            let _ = fs::create_dir_all(route_file.parent().unwrap());
            let _ = fs::write(&route_file, b"export default null;");
            crate::project_guard::check_path_guard(
                &route_file,
                &crate::project_guard::ProjectGuardConfig::default(),
            )
            .is_err()
        }
    };
    record(
        "pr92_bracket_literal_pathspecs",
        bracket_ok,
        format!("untracked app/[id]/page.tsx protected={bracket_ok}"),
    );

    // 11. PR #92 invariant: `*.2025.rvt` without sibling master stays protected; backup with sibling master allowed
    let revit_dir = temp_root.join("revit_master_check");
    let _ = fs::create_dir_all(&revit_dir);
    let yearly_master = revit_dir.join("Tower.2025.rvt");
    let _ = fs::write(&yearly_master, b"primary yearly model");
    let yearly_blocked = check_deletable(&yearly_master).is_err();

    let model_master = revit_dir.join("Model.rvt");
    let model_backup = revit_dir.join("Model.0001.rvt");
    let _ = fs::write(&model_master, b"primary model");
    let _ = fs::write(&model_backup, b"autobackup");
    let backup_allowed = check_deletable(&model_backup).is_ok();
    let master_blocked = check_deletable(&model_master).is_err();
    record(
        "pr92_revit_sibling_master_invariant",
        yearly_blocked && backup_allowed && master_blocked,
        format!(
            "yearly_master_blocked={yearly_blocked}, backup_with_master_allowed={backup_allowed}, master_blocked={master_blocked}"
        ),
    );

    // 12. PR #92 invariant: `rules.d` top-level root wildcards must be rejected
    let wildcard_pack_toml = r#"
[pack]
name = "Unsafe Wildcard"
category = "test"
description = "Selftest"

[[rule]]
id = "bad_root_wildcard"
app = "Test"
subcategory = "test"
paths = ["C:\\*", "%USERPROFILE%\\*"]
globs = []
min_age_days = 0
risk = "safe"
action = "recycle"
requires_admin = false
protected_extensions = []
exclude_names = []
reason = "selftest"
"#;
    let rules_wildcard_blocked =
        match crate::cleaners::rules_engine::parse_rule_pack(wildcard_pack_toml) {
            Ok(pack) => !crate::cleaners::rules_engine::validate_rule_pack(&pack).is_empty(),
            Err(_) => true,
        };
    record(
        "pr92_rules_wildcard_blocking",
        rules_wildcard_blocked,
        format!("top-level wildcard rules rejected={rules_wildcard_blocked}"),
    );

    // 13. PR #92 invariant: `leftovers.rs` never flags multi-app vendor parent folders (`Mozilla Thunderbird` -> never `%APPDATA%\Mozilla`)
    let leftovers_root = temp_root.join("leftovers_appdata");
    let _ = fs::create_dir_all(leftovers_root.join("Mozilla").join("Firefox"));
    let _ = fs::write(
        leftovers_root
            .join("Mozilla")
            .join("Firefox")
            .join("profiles.ini"),
        b"[Profile0]\n",
    );
    let leftover_ctx = crate::safety::SafetyContext::for_data_dir(Some(&test_data_dir));
    let moz_leftovers = crate::startup::scan_leftover_dirs_in_roots(
        "Mozilla Thunderbird",
        Some("Mozilla"),
        &[("%APPDATA%", leftovers_root.clone())],
        &leftover_ctx,
    );
    let vendor_folder_safe = !moz_leftovers.iter().any(|e| {
        let lower = e.path.to_ascii_lowercase();
        lower.ends_with(r"\mozilla") || lower.ends_with("/mozilla")
    });
    record(
        "pr92_leftovers_vendor_folder_exclusion",
        vendor_folder_safe,
        format!("Mozilla vendor folder excluded={vendor_folder_safe}"),
    );

    // 14. PR #92 invariant: unprefixed `Microsoft\Windows\...` scheduled task name is protected
    let unprefixed_task_protected = crate::startup::is_protected_startup_item(
        r"Microsoft\Windows\WindowsUpdate\Scheduled Start",
        "",
    );
    record(
        "pr92_unprefixed_windows_task_protection",
        unprefixed_task_protected,
        format!("unprefixed Microsoft\\Windows\\ task protected={unprefixed_task_protected}"),
    );

    // 15. PR #92 invariant: unauthenticated `GET /` never discloses `session_token`
    let srv_state =
        crate::server::AppState::new("127.0.0.1".to_string(), 8742, test_data_dir.clone());
    let empty_hdrs = axum::http::HeaderMap::new();
    let unauth_meta_empty =
        crate::server::select_index_meta_token(&empty_hdrs, &srv_state).is_empty();
    let mut authed_hdrs = axum::http::HeaderMap::new();
    if let Ok(cookie_val) =
        axum::http::HeaderValue::from_str(&format!("atlas_session={}", srv_state.session_cookie))
    {
        authed_hdrs.insert(axum::http::header::COOKIE, cookie_val);
    }
    let authed_meta_matches =
        crate::server::select_index_meta_token(&authed_hdrs, &srv_state) == srv_state.session_token;
    record(
        "pr92_index_non_disclosure_of_session_token",
        unauth_meta_empty && authed_meta_matches,
        format!("unauth_empty={unauth_meta_empty}, authed_cookie_matches={authed_meta_matches}"),
    );

    // 16. PR #92 invariant: Danger Mode disabled by default, single-use plan consumption & challenge check
    let danger_victim = temp_root.join("danger_selftest.tmp");
    let _ = fs::write(&danger_victim, b"selftest danger payload");
    let disabled_by_default = crate::action::build_danger_delete_plan(
        &[danger_victim.to_string_lossy().to_string()],
        &test_data_dir,
    )
    .is_err();
    let danger_data_dir = temp_root.join("danger_data");
    let _ = ensure_data_dirs(&danger_data_dir);
    let danger_settings = crate::settings::AtlasSettings {
        danger_mode_enabled: true,
        danger_mode_expires_at_unix: Some(
            crate::settings::current_unix_secs()
                .saturating_add(crate::settings::DANGER_MODE_TTL_SECS),
        ),
        ..Default::default()
    };
    let _ = crate::settings::save_settings(&danger_data_dir, &danger_settings);
    let danger_single_use_ok = disabled_by_default
        && match crate::action::build_danger_delete_plan(
            &[danger_victim.to_string_lossy().to_string()],
            &danger_data_dir,
        ) {
            Ok((danger_stored, danger_body)) => {
                let pid = danger_stored.plan_id.clone();
                let item_ids: Vec<String> =
                    danger_stored.items.iter().map(|i| i.id.clone()).collect();
                let mut store = crate::action::PlanStore::default();
                store.insert(danger_stored);
                let first_take = store.take_valid(&pid);
                let second_take = store.take_valid(&pid);
                let wrong_challenge_rejected = match first_take {
                    Ok(plan) => plan
                        .approve_danger(&pid, &item_ids, "DELETE-WRONG000", &danger_data_dir)
                        .is_err(),
                    Err(_) => false,
                };
                let has_challenge = danger_body["challenge_code"]
                    .as_str()
                    .is_some_and(|c| c.starts_with("DELETE-"));
                has_challenge
                    && second_take.is_err()
                    && wrong_challenge_rejected
                    && danger_victim.exists()
            }
            Err(_) => false,
        };
    record(
        "pr92_danger_mode_single_use_plan",
        danger_single_use_ok,
        format!("danger_plan_single_use_and_challenge_enforced={danger_single_use_ok}"),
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
