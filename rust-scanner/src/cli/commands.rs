use super::mcp::run_mcp_stdio;
use super::parser::{parse_cli_args, usage_text, CliCommand};
use super::plan_store::{
    consume_persisted_plan, count_active_persisted_plans, load_persisted_plan, save_persisted_plan,
};
use super::selftest::cmd_selftest;
use super::{
    CliEnvelope, CliError, CliOutcome, EXIT_BLOCKED, EXIT_ERROR, EXIT_NOT_FOUND, EXIT_PARTIAL,
    EXIT_USAGE,
};
use crate::action::{
    build_section_plan_with_minimum_age, execute_approved_selection, PlanRoute, PLAN_TTL,
};
use crate::cleaners::{build_cleaner_plan, scan_cleaners, CleanerOptions};
use crate::collectors::{
    collect_classify_and_plan, collect_git_and_dev, collect_git_and_dev_cancelable,
    collect_software_and_security, collect_system_full, collect_tools_registry,
};
use crate::journal;
use crate::mft;
use crate::paths::{
    ensure_writable_data_dir, is_portable_mode, resolve_data_dir_path, safe_read_json,
    set_portable_mode,
};
use crate::scanner::{run_storage_scan, run_storage_scan_with_cancel};
use crate::sync::sync_after_recycle;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Instant;

// ============================================================================
// Subcommand Implementations
// ============================================================================

pub fn run_cli_from_args(args: &[String]) -> i32 {
    let parsed = match parse_cli_args(args) {
        Ok(p) => p,
        Err((exit_code, code, msg, json_mode)) => {
            let outcome = CliOutcome::err(exit_code, code, msg, json_mode);
            outcome.print();
            return outcome.exit_code;
        }
    };

    if parsed.portable || is_portable_mode() {
        set_portable_mode(true);
    }

    let needs_writable_data_dir = !matches!(
        parsed.command,
        CliCommand::Help
            | CliCommand::Version
            | CliCommand::Completions { .. }
            | CliCommand::Bench { .. }
            | CliCommand::VerifyBackup { .. }
            | CliCommand::Diff { .. }
            | CliCommand::RulesVerify { .. }
            | CliCommand::RulesValidate { .. }
            | CliCommand::RulesTest { .. }
            | CliCommand::Digest { .. }
            | CliCommand::Audit { .. }
            | CliCommand::CheckLocks { .. }
    );

    let data_dir = match parsed.data_dir_override {
        Some(dir) => {
            if needs_writable_data_dir {
                if let Err(e) = ensure_writable_data_dir(&dir) {
                    let outcome = CliOutcome::err(
                        EXIT_ERROR,
                        "DATA_DIR_NOT_WRITABLE",
                        e.to_string(),
                        parsed.json,
                    );
                    outcome.print();
                    return outcome.exit_code;
                }
            }
            dir
        }
        None => {
            let dir = resolve_data_dir_path(parsed.portable);
            if needs_writable_data_dir {
                if let Err(e) = ensure_writable_data_dir(&dir) {
                    let outcome = CliOutcome::err(
                        EXIT_ERROR,
                        "DATA_DIR_NOT_WRITABLE",
                        e.to_string(),
                        parsed.json,
                    );
                    outcome.print();
                    return outcome.exit_code;
                }
            }
            dir
        }
    };

    if matches!(parsed.command, CliCommand::Mcp) {
        return run_mcp_stdio(&data_dir);
    }

    let outcome = execute_cli_command(&parsed.command, &data_dir, parsed.json);
    outcome.print();
    outcome.exit_code
}

pub fn execute_cli_command(cmd: &CliCommand, data_dir: &Path, json_mode: bool) -> CliOutcome {
    match cmd {
        CliCommand::RulesVerify { file } => {
            let rep = crate::cleaners::rules_engine::verify_rule_file(file);
            if rep.ok {
                let items_found = rep
                    .dry_run_report
                    .as_ref()
                    .map(|r| r.item_count)
                    .unwrap_or(0);
                let text = format!(
                    "OK: rule pack '{}' (category={}, {} rules, {} dry-run items)",
                    rep.pack_name, rep.category, rep.rule_count, items_found
                );
                CliOutcome::ok(json!(rep), text, json_mode)
            } else {
                let summary = format_rule_errors(&rep.errors);
                CliOutcome::err(EXIT_BLOCKED, "INVALID_RULE_PACK", summary, json_mode)
            }
        }
        CliCommand::RulesValidate { file } => {
            let rep = crate::cleaners::rules_engine::validate_rule_file_only(file);
            if rep.ok {
                let text = format!(
                    "OK: rule pack '{}' (category={}, {} rules) is valid",
                    rep.pack_name, rep.category, rep.rule_count
                );
                CliOutcome::ok(json!(rep), text, json_mode)
            } else {
                let summary = format_rule_errors(&rep.errors);
                CliOutcome {
                    exit_code: EXIT_BLOCKED,
                    envelope: CliEnvelope {
                        ok: false,
                        data: json!(rep),
                        error: Some(CliError {
                            code: "INVALID_RULE_PACK".to_string(),
                            message: summary.clone(),
                        }),
                    },
                    human_text: summary,
                    json_mode,
                }
            }
        }
        CliCommand::RulesTest { file, dir } => {
            match crate::cleaners::rules_engine::test_rule_file_in_dir(file, dir) {
                Err(msg) => CliOutcome::err(EXIT_NOT_FOUND, "FIXTURE_DIR_ERROR", msg, json_mode),
                Ok(rep) if rep.ok => {
                    let items_found = rep
                        .dry_run_report
                        .as_ref()
                        .map(|r| r.item_count)
                        .unwrap_or(0);
                    let text = format!(
                        "OK: rule pack '{}' matched {} fixture item(s) (read-only dry-run in '{}')",
                        rep.pack_name,
                        items_found,
                        dir.display()
                    );
                    CliOutcome::ok(json!(rep), text, json_mode)
                }
                Ok(rep) => {
                    let summary = format_rule_errors(&rep.errors);
                    CliOutcome {
                        exit_code: EXIT_BLOCKED,
                        envelope: CliEnvelope {
                            ok: false,
                            data: json!(rep),
                            error: Some(CliError {
                                code: "INVALID_RULE_PACK".to_string(),
                                message: summary.clone(),
                            }),
                        },
                        human_text: summary,
                        json_mode,
                    }
                }
            }
        }
        CliCommand::VerifyBackup { src, dst } => cmd_verify_backup(src, dst, json_mode),
        CliCommand::Diff { dir_a, dir_b } => cmd_diff(dir_a, dir_b, json_mode),
        CliCommand::Bench { target } => cmd_bench(target, json_mode),
        CliCommand::Digest {
            format,
            output,
            toast,
        } => {
            let report = super::audit_digest::build_digest_report(data_dir);
            let rendered = super::audit_digest::format_digest(&report, format);
            if let Some(ref out_path) = output {
                if let Err(e) = super::audit_digest::atomic_write_text(out_path, &rendered) {
                    return CliOutcome::err(EXIT_ERROR, "DIGEST_WRITE_FAILED", e, json_mode);
                }
            }
            if *toast {
                let _ = super::audit_digest::maybe_send_digest_toast(&report);
            }
            let data = if format == "json" {
                serde_json::from_str(&rendered).unwrap_or_else(|_| json!({}))
            } else {
                json!({
                    "format": format,
                    "output": output.as_ref().map(|p| p.to_string_lossy().to_string()),
                    "content": rendered,
                })
            };
            CliOutcome::ok(
                data,
                rendered,
                json_mode && format != "json" || (json_mode && output.is_some()),
            )
        }
        CliCommand::Audit {
            format,
            redact_paths,
            output,
        } => {
            let report = super::audit_digest::build_audit_report(data_dir, *redact_paths);
            let rendered = super::audit_digest::format_audit(&report, format);
            if let Some(ref out_path) = output {
                if let Err(e) = super::audit_digest::atomic_write_text(out_path, &rendered) {
                    return CliOutcome::err(EXIT_ERROR, "AUDIT_WRITE_FAILED", e, json_mode);
                }
            }
            let data = serde_json::from_str(&rendered).unwrap_or_else(|_| {
                json!({
                    "format": format,
                    "redacted": redact_paths,
                    "total_findings": report.total_findings,
                    "content": rendered,
                })
            });
            CliOutcome::ok(
                data,
                rendered,
                json_mode && format != "sarif" && format != "json"
                    || (json_mode && output.is_some()),
            )
        }
        CliCommand::Help => CliOutcome::ok(
            json!({
                "version": env!("CARGO_PKG_VERSION"),
                "usage": usage_text(),
            }),
            usage_text(),
            json_mode,
        ),
        CliCommand::Version => {
            let v = env!("CARGO_PKG_VERSION");
            CliOutcome::ok(json!({ "version": v }), format!("atlas {}", v), json_mode)
        }
        CliCommand::Scan { category, simple } => cmd_scan(data_dir, category, *simple, json_mode),
        CliCommand::Plan {
            section,
            filter,
            min_age_days,
            export_ps1,
        } => cmd_plan(
            data_dir,
            section,
            filter,
            *min_age_days,
            export_ps1.as_deref(),
            json_mode,
        ),
        CliCommand::Tui { path } => {
            let start = path
                .clone()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| data_dir.to_path_buf());
            match super::tui::run_tui(&start, data_dir) {
                Ok(()) => CliOutcome::ok(
                    json!({ "ok": true }),
                    "Exited ATLAS TUI.".to_string(),
                    json_mode,
                ),
                Err(e) => CliOutcome::err(EXIT_ERROR, "TUI_ERROR", e, json_mode),
            }
        }
        CliCommand::CheckLocks { path } => cmd_check_locks(path, json_mode),
        CliCommand::Clean {
            plan_id,
            item_ids,
            apply,
            ..
        } => cmd_clean(data_dir, plan_id, item_ids, *apply, json_mode),
        CliCommand::CleanersScan {
            category,
            min_age_days,
        } => cmd_cleaners_scan(category.as_deref(), *min_age_days, json_mode),
        CliCommand::CleanersPlan {
            category,
            min_age_days,
        } => cmd_cleaners_plan(data_dir, category.as_deref(), *min_age_days, json_mode),
        CliCommand::Completions { shell } => cmd_completions(shell, json_mode),
        CliCommand::History { limit } => cmd_history(data_dir, *limit, json_mode),
        CliCommand::JournalVerify => cmd_journal_verify(data_dir, json_mode),
        CliCommand::JournalRepair => cmd_journal_repair(data_dir, json_mode),
        CliCommand::Restore { last, session_id } => {
            cmd_restore(data_dir, *last, session_id.as_deref(), json_mode)
        }
        CliCommand::Status => cmd_status(data_dir, json_mode),
        CliCommand::Selftest => cmd_selftest(json_mode),
        CliCommand::Mcp => CliOutcome::err(
            EXIT_ERROR,
            "MCP_DIRECT_EXEC",
            "Use run_mcp_stdio() for `atlas mcp`",
            json_mode,
        ),
    }
}

fn format_rule_errors(errors: &[crate::cleaners::rules_engine::RuleValidationError]) -> String {
    errors
        .iter()
        .map(|e| match e.line {
            Some(ln) => format!("[{}.{}@line {}] {}", e.rule_id, e.field, ln, e.message),
            None => format!("[{}.{}] {}", e.rule_id, e.field, e.message),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn cmd_bench(target: &str, json_mode: bool) -> CliOutcome {
    let report = crate::scanner::benchmark_drive(target);
    let data = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
    CliOutcome::ok(data, report.format_report(), json_mode)
}

fn cmd_check_locks(path: &Path, json_mode: bool) -> CliOutcome {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches(r"\.");
    let target = Path::new(trimmed);
    let Ok(meta) = std::fs::symlink_metadata(crate::safety::to_win32_path(target)) else {
        return CliOutcome::err(
            EXIT_NOT_FOUND,
            "PATH_NOT_FOUND",
            format!("Path does not exist: '{}'", target.display()),
            json_mode,
        );
    };

    const MAX_DIR_LOCK_FILES: usize = 64;
    let mut inspected: Vec<(String, Vec<crate::platform::file_locks::LockingProcess>)> = Vec::new();
    let mut checked = 0usize;
    let mut truncated = false;
    if meta.is_dir() {
        let mut stack = vec![target.to_path_buf()];
        while let Some(dir) = stack.pop() {
            if checked >= MAX_DIR_LOCK_FILES {
                truncated = true;
                break;
            }
            let Ok(rd) = std::fs::read_dir(crate::safety::to_win32_path(&dir)) else {
                continue;
            };
            for entry in rd.flatten() {
                if checked >= MAX_DIR_LOCK_FILES {
                    truncated = true;
                    break;
                }
                let p = entry.path();
                let Ok(m) = std::fs::symlink_metadata(crate::safety::to_win32_path(&p)) else {
                    continue;
                };
                if crate::platform::is_reparse_or_symlink(&m) {
                    continue;
                }
                if m.is_dir() {
                    stack.push(p);
                } else {
                    checked += 1;
                    let locks = crate::platform::file_locks::inspect_locking_processes(&p);
                    if !locks.is_empty() {
                        inspected.push((p.to_string_lossy().to_string(), locks));
                    }
                }
            }
        }
    } else {
        checked = 1;
        let locks = crate::platform::file_locks::inspect_locking_processes(target);
        if !locks.is_empty() {
            inspected.push((target.to_string_lossy().to_string(), locks));
        }
    }

    let items: Vec<Value> = inspected
        .iter()
        .map(|(p, procs)| json!({ "path": p, "locked_by": procs }))
        .collect();
    let mut human = if inspected.is_empty() {
        format!("No active file locks detected for '{}'.", target.display())
    } else {
        let mut lines = vec![format!("Active file locks under '{}':", target.display())];
        for (p, procs) in &inspected {
            let names: Vec<String> = procs
                .iter()
                .map(|pr| format!("{} (PID {})", pr.app_name, pr.pid))
                .collect();
            lines.push(format!("  - {} -> {}", p, names.join(", ")));
        }
        lines.join("\n")
    };
    if truncated {
        human.push_str(&format!(
            "\nNote: Directory lock check stopped after inspecting {} files (limit reached).",
            MAX_DIR_LOCK_FILES
        ));
    }
    CliOutcome::ok(
        json!({
            "path": target.to_string_lossy(),
            "locked_count": items.len(),
            "inspected_files": checked,
            "truncated": truncated,
            "max_files": MAX_DIR_LOCK_FILES,
            "locks": items,
        }),
        human,
        json_mode,
    )
}

fn cmd_verify_backup(src: &Path, dst: &Path, json_mode: bool) -> CliOutcome {
    match crate::scanner::verify_backup_trees(src, dst) {
        Err(msg) => CliOutcome::err(EXIT_ERROR, "VERIFY_BACKUP_FAILED", msg, json_mode),
        Ok(report) => {
            let human = report.format_human();
            let data = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            if report.bit_identical {
                CliOutcome::ok(data, human, json_mode)
            } else {
                CliOutcome {
                    exit_code: EXIT_ERROR,
                    envelope: CliEnvelope {
                        ok: false,
                        data,
                        error: Some(CliError {
                            code: "BACKUP_MISMATCH".to_string(),
                            message: "Backup verification found differences or unreadable entries"
                                .to_string(),
                        }),
                    },
                    human_text: human,
                    json_mode,
                }
            }
        }
    }
}

fn cmd_diff(dir_a: &Path, dir_b: &Path, json_mode: bool) -> CliOutcome {
    match crate::scanner::diff_directories(dir_a, dir_b) {
        Err(msg) => CliOutcome::err(EXIT_NOT_FOUND, "DIFF_FAILED", msg, json_mode),
        Ok(report) => {
            let human = report.format_human();
            let data = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            CliOutcome::ok(data, human, json_mode)
        }
    }
}

fn cmd_scan(data_dir: &Path, category: &str, simple: bool, json_mode: bool) -> CliOutcome {
    let t0 = Instant::now();
    let log_cb = |line: String| {
        if json_mode {
            eprintln!("[atlas scan] {}", line);
        } else {
            println!("{}", line);
        }
    };

    let result: Result<(), String> = if simple {
        run_storage_scan(data_dir, log_cb)
            .and_then(|_| collect_classify_and_plan(data_dir, &log_cb))
    } else {
        match category {
            "storage" => run_storage_scan(data_dir, log_cb),
            "system" => collect_system_full(data_dir, &log_cb),
            "git" => collect_git_and_dev(data_dir, &log_cb),
            "software" => collect_software_and_security(data_dir, &log_cb),
            "classify" => collect_classify_and_plan(data_dir, &log_cb),
            "all" => {
                let perf_trace = crate::scanner::perf_trace_enabled();
                let run_timed =
                    |name: &str, f: &dyn Fn() -> Result<(), String>| -> Result<(), String> {
                        let tp = Instant::now();
                        let r = f();
                        if perf_trace {
                            log_cb(format!(
                                "[PERF] collector_phase={} wall={:.3}s",
                                name,
                                tp.elapsed().as_secs_f64()
                            ));
                        }
                        r
                    };

                // Phase 1: Run `system` concurrently with lightweight `software` + `tools` so
                // ambient CPU% sampling is unpolluted by the 20-thread storage walker and seed
                // `storage.json` initialization cannot race with `run_storage_scan`.
                let (sys_res, sw_res, tools_res) = std::thread::scope(|s| {
                    let h_sys =
                        s.spawn(|| run_timed("system", &|| collect_system_full(data_dir, &log_cb)));
                    let h_sw = s.spawn(|| {
                        run_timed("software", &|| {
                            collect_software_and_security(data_dir, &log_cb)
                        })
                    });
                    let h_tools = s.spawn(|| {
                        run_timed("tools", &|| collect_tools_registry(data_dir, &log_cb))
                    });
                    (
                        h_sys
                            .join()
                            .unwrap_or_else(|_| Err("system thread panicked".to_string())),
                        h_sw.join()
                            .unwrap_or_else(|_| Err("software thread panicked".to_string())),
                        h_tools
                            .join()
                            .unwrap_or_else(|_| Err("tools thread panicked".to_string())),
                    )
                });
                sys_res
                    .and(sw_res)
                    .and(tools_res)
                    .and_then(|_| {
                        // Phase 2: Run `storage` concurrently with `git` (`collect_git_and_dev`).
                        // RAII guard ensures sibling cancellation fires on both `Err` and panic (B01).
                        struct CancelOnExit<'a> {
                            flag: &'a std::sync::atomic::AtomicBool,
                            armed: bool,
                        }
                        impl Drop for CancelOnExit<'_> {
                            fn drop(&mut self) {
                                if self.armed {
                                    self.flag.store(true, std::sync::atomic::Ordering::Release);
                                }
                            }
                        }

                        let phase2_cancel =
                            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        let (st_res, git_res) = std::thread::scope(|s| {
                            let c_st = std::sync::Arc::clone(&phase2_cancel);
                            let h_st = s.spawn(move || {
                                let mut guard = CancelOnExit {
                                    flag: &c_st,
                                    armed: true,
                                };
                                let r = run_timed("storage", &|| {
                                    run_storage_scan_with_cancel(
                                        data_dir,
                                        Some(std::sync::Arc::clone(&c_st)),
                                        log_cb,
                                    )
                                });
                                if r.is_ok() {
                                    guard.armed = false;
                                }
                                r
                            });
                            let c_git = std::sync::Arc::clone(&phase2_cancel);
                            let h_git = s.spawn(move || {
                                let mut guard = CancelOnExit {
                                    flag: &c_git,
                                    armed: true,
                                };
                                let r = run_timed("git", &|| {
                                    collect_git_and_dev_cancelable(data_dir, Some(&c_git), &log_cb)
                                });
                                if r.is_ok() {
                                    guard.armed = false;
                                }
                                r
                            });
                            (
                                h_st.join()
                                    .unwrap_or_else(|_| Err("storage thread panicked".to_string())),
                                h_git
                                    .join()
                                    .unwrap_or_else(|_| Err("git thread panicked".to_string())),
                            )
                        });
                        match (st_res, git_res) {
                            (Ok(()), Ok(())) => Ok(()),
                            (Err(st_e), Err(git_e)) if st_e.contains("cancelled") => Err(git_e),
                            (Err(st_e), _) => Err(st_e),
                            (Ok(()), Err(git_e)) => Err(git_e),
                        }
                    })
                    .and_then(|_| {
                        // Phase 3: Final classification & cleanup plan from completed JSON datasets.
                        run_timed("classify", &|| collect_classify_and_plan(data_dir, &log_cb))
                    })
            }
            other => Err(format!("Unknown category '{}'", other)),
        }
    };

    if let Err(e) = result {
        return CliOutcome::err(EXIT_ERROR, "SCAN_FAILED", e, json_mode);
    }

    let elapsed_secs = (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    let storage_summary = safe_read_json(&data_dir.join("storage.json"))
        .and_then(|v| v.get("summary").cloned())
        .unwrap_or(Value::Null);
    let duplicates_summary = safe_read_json(&data_dir.join("duplicates.json"))
        .and_then(|v| v.get("summary").cloned())
        .unwrap_or(Value::Null);

    let scope = if simple { "simple" } else { "full" };
    let data = json!({
        "category": if simple { "simple" } else { category },
        "simple": simple,
        "scope": scope,
        "elapsed_secs": elapsed_secs,
        "data_dir": data_dir.to_string_lossy(),
        "storage_summary": storage_summary,
        "duplicates_summary": duplicates_summary,
    });
    let human = format!(
        "Scan complete (category: {}, scope: {}, elapsed: {:.2}s, data_dir: {})",
        if simple { "simple" } else { category },
        scope,
        elapsed_secs,
        data_dir.display()
    );
    CliOutcome::ok(data, human, json_mode)
}

#[cfg(test)]
pub(super) fn filter_plan_items_by_min_age(
    items: &mut Vec<crate::action::PlannedItem>,
    min_age_days: u64,
) {
    use super::plan_store::unix_now_secs;
    use std::{fs, time::UNIX_EPOCH};
    if min_age_days == 0 {
        return;
    }
    let cutoff = unix_now_secs().saturating_sub(min_age_days.saturating_mul(86_400));
    items.retain(|it| {
        let mtime = it.snapshot_mtime_secs.or_else(|| {
            fs::symlink_metadata(Path::new(&it.target))
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
        });
        match mtime {
            Some(mt) => mt <= cutoff,
            None => false,
        }
    });
}

/// Renders a Recycle-Bin-only PowerShell cleanup script (dry-run by default unless `-Apply` is passed).
/// Never emits `Remove-Item -Force` or permanent deletes.
pub fn render_plan_powershell(paths: &[String]) -> String {
    let mut out = String::new();
    out.push_str("# ATLAS Safe Cleanup Plan (Recycle Bin Only)\r\n");
    out.push_str(
        "# Dry-run by default. Pass -Apply to move listed items to the Windows Recycle Bin.\r\n",
    );
    out.push_str("param([switch]$Apply)\r\n");
    out.push_str("$ErrorActionPreference = 'Stop'\r\n");
    out.push_str("Add-Type -AssemblyName Microsoft.VisualBasic\r\n\r\n");
    out.push_str("$Targets = @(\r\n");
    for p in paths {
        let escaped = p.replace('\'', "''");
        out.push_str(&format!("    '{escaped}'\r\n"));
    }
    out.push_str(")\r\n\r\n");
    out.push_str("foreach ($item in $Targets) {\r\n");
    out.push_str("    if (-not (Test-Path -LiteralPath $item)) {\r\n");
    out.push_str("        Write-Host \"[SKIP missing] $item\"\r\n");
    out.push_str("        continue\r\n");
    out.push_str("    }\r\n");
    out.push_str("    if (-not $Apply) {\r\n");
    out.push_str("        Write-Host \"[DRY-RUN Recycle] $item\"\r\n");
    out.push_str("        continue\r\n");
    out.push_str("    }\r\n");
    out.push_str("    if (Test-Path -LiteralPath $item -PathType Container) {\r\n");
    out.push_str("        [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory($item, 'OnlyErrorDialogs', 'SendToRecycleBin')\r\n");
    out.push_str("    } else {\r\n");
    out.push_str("        [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($item, 'OnlyErrorDialogs', 'SendToRecycleBin')\r\n");
    out.push_str("    }\r\n");
    out.push_str("    Write-Host \"[RECYCLED] $item\"\r\n");
    out.push_str("}\r\n");
    out
}

fn cmd_plan(
    data_dir: &Path,
    section: &str,
    filter: &str,
    min_age_days: Option<u64>,
    export_ps1: Option<&Path>,
    json_mode: bool,
) -> CliOutcome {
    let effective_filter = filter;
    let (stored, mut response) =
        build_section_plan_with_minimum_age(data_dir, section, effective_filter, min_age_days);
    if let Some(message) = response["error"].as_str() {
        return CliOutcome::err(EXIT_USAGE, "INVALID_FILTER", message, json_mode);
    }
    if let Err(e) = save_persisted_plan(data_dir, &stored) {
        return CliOutcome::err(EXIT_ERROR, "PLAN_PERSIST_FAILED", e, json_mode);
    }

    let item_count = stored.items.len();
    let blocked_count = stored
        .items
        .iter()
        .filter(|i| i.blocked_reason.is_some())
        .count();
    let actionable_count = stored
        .items
        .iter()
        .filter(|i| i.kind != "info" && i.blocked_reason.is_none())
        .count();

    if let Some(obj) = response.as_object_mut() {
        obj.insert("expires_in_secs".to_string(), json!(PLAN_TTL.as_secs()));
        if let Some(days) = min_age_days {
            obj.insert("min_age_days".to_string(), json!(days));
        }
        obj.insert(
            "next_step".to_string(),
            json!(format!(
                "Review items, then run: atlas clean --plan {} --items <id1,id2> --apply",
                stored.plan_id
            )),
        );
    }

    let mut lines = vec![
        format!("Plan ID   : {}", stored.plan_id),
        format!("Section   : {}", section),
        format!("Filter    : {}", effective_filter),
        format!(
            "Items     : {} total ({} actionable, {} blocked)",
            item_count, actionable_count, blocked_count
        ),
        format!("Expires   : {}s", PLAN_TTL.as_secs()),
    ];
    for it in stored.items.iter().take(25) {
        let status = match &it.blocked_reason {
            Some(reason) => format!("BLOCKED ({})", reason),
            None => format!("{} | {:.2} MB", it.risk, it.size_mb),
        };
        lines.push(format!(
            "  - [{}] {} -> {} ({})",
            it.id, it.kind, it.target, status
        ));
    }
    if stored.items.len() > 25 {
        lines.push(format!(
            "  ... and {} more items (use --json to inspect all)",
            stored.items.len() - 25
        ));
    }
    lines.push(format!(
        "Dry-run preview: atlas clean --plan {} --items <id1,id2>",
        stored.plan_id
    ));
    lines.push(format!(
        "Apply (human confirm): atlas clean --plan {} --items <id1,id2> --apply",
        stored.plan_id
    ));

    if let Some(ps1_path) = export_ps1 {
        let actionable_paths: Vec<String> = stored
            .items
            .iter()
            .filter(|i| crate::action::is_cleaner_plan_item_actionable(i))
            .map(|i| i.target.clone())
            .collect();
        if actionable_paths.is_empty() {
            return CliOutcome::err(
                EXIT_ERROR,
                "PS1_EXPORT_EMPTY",
                "Plan contains no exportable recycle targets for PowerShell script generation.",
                json_mode,
            );
        }
        let script = render_plan_powershell(&actionable_paths);
        if let Err(e) = super::audit_digest::atomic_write_text(ps1_path, &script) {
            return CliOutcome::err(EXIT_ERROR, "PS1_EXPORT_FAILED", e, json_mode);
        }
        if let Some(obj) = response.as_object_mut() {
            obj.insert(
                "exported_ps1".to_string(),
                json!(ps1_path.to_string_lossy()),
            );
        }
    }

    CliOutcome::ok(response, lines.join("\n"), json_mode)
}

fn cmd_cleaners_scan(
    category: Option<&str>,
    min_age_days: Option<u64>,
    json_mode: bool,
) -> CliOutcome {
    let opts = CleanerOptions {
        min_age_days,
        scan_roots: Vec::new(),
    };
    let report = match scan_cleaners(category, &opts) {
        Ok(report) => report,
        Err(message) => return CliOutcome::err(EXIT_USAGE, "INVALID_CATEGORY", message, json_mode),
    };
    let data = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));

    let mut lines = vec![format!(
        "Cleaners scan: {} items across {} categories ({:.2} MB cleanable)",
        report.total_items,
        report.reports.len(),
        report.total_cleanable_mb
    )];
    for rep in &report.reports {
        lines.push(format!(
            "  - {:<14} {:>4} items | {:>8.2} MB (min_age={}d)",
            rep.cleaner, rep.item_count, rep.total_cleanable_mb, rep.min_age_days
        ));
    }
    lines.push("Dry-run only. Use `atlas cleaners plan [--category ...] [--min-age ...]` to generate a confirmable plan.".to_string());

    CliOutcome::ok(data, lines.join("\n"), json_mode)
}

fn cmd_cleaners_plan(
    data_dir: &Path,
    category: Option<&str>,
    min_age_days: Option<u64>,
    json_mode: bool,
) -> CliOutcome {
    let opts = CleanerOptions {
        min_age_days,
        scan_roots: Vec::new(),
    };
    let (stored, mut response) = match build_cleaner_plan(category, &opts, Some(data_dir)) {
        Ok(result) => result,
        Err(message) => return CliOutcome::err(EXIT_USAGE, "INVALID_CATEGORY", message, json_mode),
    };
    if let Err(e) = save_persisted_plan(data_dir, &stored) {
        return CliOutcome::err(EXIT_ERROR, "PLAN_PERSIST_FAILED", e, json_mode);
    }

    let actionable = stored
        .items
        .iter()
        .filter(|i| i.kind != "info" && i.blocked_reason.is_none())
        .count();
    let blocked = stored
        .items
        .iter()
        .filter(|i| i.blocked_reason.is_some())
        .count();

    if let Some(obj) = response.as_object_mut() {
        obj.insert("dry_run".to_string(), json!(true));
        obj.insert("expires_in_secs".to_string(), json!(PLAN_TTL.as_secs()));
        obj.insert(
            "next_step".to_string(),
            json!(format!(
                "Review items, then run: atlas clean --plan {} --items <id1,id2> --apply",
                stored.plan_id
            )),
        );
    }

    let mut lines = vec![
        format!("Plan ID   : {}", stored.plan_id),
        format!("Category  : {}", category.unwrap_or("all")),
        format!(
            "Items     : {} total ({} actionable, {} blocked)",
            stored.items.len(),
            actionable,
            blocked
        ),
        format!("Expires   : {}s", PLAN_TTL.as_secs()),
    ];
    for it in stored.items.iter().take(25) {
        let status = match &it.blocked_reason {
            Some(r) => format!("BLOCKED ({})", r),
            None => format!("{} | {:.2} MB", it.risk, it.size_mb),
        };
        lines.push(format!(
            "  - [{}] {} -> {} ({})",
            it.id, it.kind, it.target, status
        ));
    }
    lines.push(format!(
        "Dry-run preview: atlas clean --plan {} --items <id1,id2>",
        stored.plan_id
    ));
    lines.push(format!(
        "Apply (human confirm): atlas clean --plan {} --items <id1,id2> --apply",
        stored.plan_id
    ));

    CliOutcome::ok(response, lines.join("\n"), json_mode)
}

/// Generates shell completion scripts for PowerShell, Bash, Zsh, or Fish covering all
/// current ATLAS subcommands and flags.
pub fn generate_completions(shell: &str) -> Result<String, String> {
    match shell.trim().to_lowercase().as_str() {
        "powershell" => Ok(r#"# ATLAS PowerShell completion — add to $PROFILE:
# atlas completions powershell | Out-String | Invoke-Expression
Register-ArgumentCompleter -Native -CommandName 'atlas' -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $subcommands = @('scan', 'plan', 'clean', 'cleaners', 'completions', 'history', 'restore', 'status', 'selftest', 'mcp', 'help')
    $globalFlags = @('--json', '--portable', '--data-dir', '--port', '--no-browser', '--bench', '--help', '--version')
    $tokens = $commandAst.ToString().Split(' ', [System.StringSplitOptions]::RemoveEmptyEntries)
    $candidates = if ($tokens.Count -le 2 -and -not $wordToComplete.StartsWith('-')) {
        $subcommands
    } else {
        switch ($tokens[1]) {
            'scan' { @('--category', 'storage', 'system', 'git', 'software', 'classify', 'all') + $globalFlags }
            'plan' { @('--min-age', 'duplicates', 'storage', 'forgotten_files', 'unnecessary_files', 'projects', 'git_repos', 'worktrees') + $globalFlags }
            'clean' { @('--plan', '--items', '--dry-run', '--apply') + $globalFlags }
            'cleaners' { @('scan', 'plan', '--category', '--min-age', 'windows', 'packages', 'ai_models', 'pro_apps', 'compress') + $globalFlags }
            'completions' { @('powershell', 'bash', 'zsh', 'fish') }
            'history' { @('--limit') + $globalFlags }
            'restore' { @('--last', '--session') + $globalFlags }
            default { $subcommands + $globalFlags }
        }
    }
    $candidates | Where-Object { $_ -like "$wordToComplete*" } | ForEach-Object {
        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
    }
}
"#
        .to_string()),
        "bash" => Ok(r#"# ATLAS Bash completion — add to ~/.bashrc:
# eval "$(atlas completions bash)"
_atlas_completions() {
    local cur prev subcmd
    COMPREPLY=()
    cur="${COMP_WORDS[COMP_CWORD]}"
    prev="${COMP_WORDS[COMP_CWORD-1]}"
    subcmd="${COMP_WORDS[1]}"
    local subcommands="scan plan clean cleaners completions history restore status selftest mcp help"
    local global_flags="--json --portable --data-dir --port --no-browser --bench --help --version"

    if [[ ${COMP_CWORD} -eq 1 ]]; then
        COMPREPLY=( $(compgen -W "${subcommands} ${global_flags}" -- "${cur}") )
        return 0
    fi

    case "${subcmd}" in
        scan)
            COMPREPLY=( $(compgen -W "--category storage system git software classify all ${global_flags}" -- "${cur}") )
            ;;
        plan)
            COMPREPLY=( $(compgen -W "--min-age duplicates storage forgotten_files unnecessary_files projects git_repos worktrees ${global_flags}" -- "${cur}") )
            ;;
        clean)
            COMPREPLY=( $(compgen -W "--plan --items --dry-run --apply ${global_flags}" -- "${cur}") )
            ;;
        cleaners)
            COMPREPLY=( $(compgen -W "scan plan --category --min-age windows packages ai_models pro_apps compress ${global_flags}" -- "${cur}") )
            ;;
        completions)
            COMPREPLY=( $(compgen -W "powershell bash zsh fish" -- "${cur}") )
            ;;
        history)
            COMPREPLY=( $(compgen -W "--limit ${global_flags}" -- "${cur}") )
            ;;
        restore)
            COMPREPLY=( $(compgen -W "--last --session ${global_flags}" -- "${cur}") )
            ;;
        *)
            COMPREPLY=( $(compgen -W "${global_flags}" -- "${cur}") )
            ;;
    esac
}
complete -F _atlas_completions atlas
"#
        .to_string()),
        "zsh" => Ok(r#"#compdef atlas
# ATLAS Zsh completion — add to ~/.zshrc:
# eval "$(atlas completions zsh)"
_atlas() {
    local -a subcommands
    subcommands=(
        'scan:Run an ATLAS audit scan'
        'plan:Build a dry-run cleanup plan'
        'clean:Preview or apply a cleanup plan'
        'cleaners:Scan or plan specialized cleaners'
        'completions:Generate shell completion scripts'
        'history:Show cleanup and restore journal history'
        'restore:Restore recycled items from a session'
        'status:Show ATLAS status and dataset freshness'
        'selftest:Run isolated safety self-checks'
        'mcp:Start read-only JSON-RPC MCP server over stdio'
        'help:Show usage information'
    )
    _arguments -C \
        '--json[Emit structured JSON envelope]' \
        '--portable[Store data next to atlas.exe]' \
        '--data-dir[Override data directory]:dir:_files -/' \
        '--port[Server port]:port:' \
        '--no-browser[Do not auto-open browser]' \
        '1:command:->cmds' \
        '*::arg:->args'

    case "$state" in
        cmds)
            _describe 'command' subcommands
            ;;
        args)
            case "$words[1]" in
                scan) _arguments '--category[Scan category]:cat:(storage system git software classify all)' ;;
                plan) _arguments '--min-age[Minimum file age in days]:days:' ;;
                clean) _arguments '--plan[Plan ID]:id:' '--items[Comma-separated item IDs]:ids:' '--dry-run[Preview only]' '--apply[Move confirmed items to Recycle Bin]' ;;
                cleaners) _arguments '1:action:(scan plan)' '--category[Cleaner category]:cat:(windows packages ai_models pro_apps compress)' '--min-age[Minimum age in days]:days:' ;;
                completions) _arguments '1:shell:(powershell bash zsh fish)' ;;
                history) _arguments '--limit[Maximum sessions]:n:' ;;
                restore) _arguments '--last[Restore last session]' '--session[Session ID]:id:' ;;
            esac
            ;;
    esac
}
compdef _atlas atlas
"#
        .to_string()),
        "fish" => Ok(r#"# ATLAS Fish completion — save to ~/.config/fish/completions/atlas.fish:
# atlas completions fish > ~/.config/fish/completions/atlas.fish
set -l atlas_cmds scan plan clean cleaners completions history restore status selftest mcp help
complete -c atlas -f
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "scan" -d "Run an ATLAS audit scan"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "plan" -d "Build a dry-run cleanup plan"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "clean" -d "Preview or apply a cleanup plan"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "cleaners" -d "Scan or plan specialized cleaners"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "completions" -d "Generate shell completion scripts"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "history" -d "Show cleanup journal history"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "restore" -d "Restore recycled items"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "status" -d "Show ATLAS status"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "selftest" -d "Run safety self-checks"
complete -c atlas -n "not __fish_seen_subcommand_from $atlas_cmds" -a "mcp" -d "Start read-only MCP server"
complete -c atlas -l json -d "Emit structured JSON envelope"
complete -c atlas -l portable -d "Use portable data directory next to atlas.exe"
complete -c atlas -l data-dir -r -d "Override ATLAS data directory"
complete -c atlas -n "__fish_seen_subcommand_from scan" -l category -xa "storage system git software classify all"
complete -c atlas -n "__fish_seen_subcommand_from plan" -l min-age -r -d "Minimum age in days"
complete -c atlas -n "__fish_seen_subcommand_from clean" -l plan -r -d "Plan ID"
complete -c atlas -n "__fish_seen_subcommand_from clean" -l items -r -d "Comma-separated item IDs"
complete -c atlas -n "__fish_seen_subcommand_from clean" -l dry-run -d "Preview only"
complete -c atlas -n "__fish_seen_subcommand_from clean" -l apply -d "Apply confirmed plan to Recycle Bin"
complete -c atlas -n "__fish_seen_subcommand_from cleaners" -a "scan plan"
complete -c atlas -n "__fish_seen_subcommand_from cleaners" -l category -xa "windows packages ai_models pro_apps compress"
complete -c atlas -n "__fish_seen_subcommand_from cleaners" -l min-age -r -d "Minimum age in days"
complete -c atlas -n "__fish_seen_subcommand_from completions" -a "powershell bash zsh fish"
complete -c atlas -n "__fish_seen_subcommand_from history" -l limit -r -d "Maximum sessions"
complete -c atlas -n "__fish_seen_subcommand_from restore" -l last -d "Restore last restorable session"
complete -c atlas -n "__fish_seen_subcommand_from restore" -l session -r -d "Restore specific session ID"
"#
        .to_string()),
        other => Err(format!(
            "Unsupported shell '{}'. Expected: powershell, bash, zsh, fish",
            other
        )),
    }
}

fn cmd_completions(shell: &str, json_mode: bool) -> CliOutcome {
    match generate_completions(shell) {
        Ok(script) => CliOutcome::ok(
            json!({
                "shell": shell,
                "script": script,
            }),
            script,
            json_mode,
        ),
        Err(msg) => CliOutcome::err(EXIT_USAGE, "INVALID_SHELL", msg, json_mode),
    }
}

pub(super) fn cmd_clean(
    data_dir: &Path,
    plan_id: &str,
    item_ids: &[String],
    apply: bool,
    json_mode: bool,
) -> CliOutcome {
    let persisted = if apply {
        match consume_persisted_plan(data_dir, plan_id) {
            Ok(p) => p,
            Err((exit_code, code, msg)) => return CliOutcome::err(exit_code, code, msg, json_mode),
        }
    } else {
        match load_persisted_plan(data_dir, plan_id) {
            Ok(p) => p,
            Err((exit_code, code, msg)) => return CliOutcome::err(exit_code, code, msg, json_mode),
        }
    };

    let Some(stored) = persisted.into_stored_plan() else {
        return CliOutcome::err(
            EXIT_NOT_FOUND,
            "PLAN_EXPIRED",
            format!(
                "Plan '{}' expired or predates the current system boot; re-run `atlas plan`",
                plan_id
            ),
            json_mode,
        );
    };
    let approval = match stored.approve(plan_id, item_ids, PlanRoute::Cli, data_dir) {
        Ok(approval) => approval,
        Err(err) => return CliOutcome::err(EXIT_BLOCKED, err.code, err.message, json_mode),
    };

    if !apply {
        let selected = match approval.preview() {
            Ok(items) => items,
            Err(err) => return CliOutcome::err(EXIT_BLOCKED, err.code, err.message, json_mode),
        };
        let mut preview_items = Vec::with_capacity(selected.len());
        let mut would_execute = 0usize;
        let mut blocked = 0usize;
        let mut estimated_mb = 0.0f64;

        for it in &selected {
            let live_block = it.blocked_reason.clone();

            if live_block.is_some() {
                blocked += 1;
            } else if it.kind != "info" {
                would_execute += 1;
                estimated_mb += it.size_mb;
            }

            preview_items.push(json!({
                "id": it.id,
                "kind": it.kind,
                "target": it.target,
                "size_mb": it.size_mb,
                "risk": it.risk,
                "would_execute": live_block.is_none() && it.kind != "info",
                "blocked_reason": live_block,
                "block_code": it.block_code,
                "offending_path": it.offending_path,
                "remediation_hint": it.remediation_hint,
            }));
        }

        let data = json!({
            "plan_id": plan_id,
            "dry_run": true,
            "applied": false,
            "selected_count": selected.len(),
            "would_execute_count": would_execute,
            "blocked_count": blocked,
            "estimated_freed_mb": (estimated_mb * 100.0).round() / 100.0,
            "items": preview_items,
            "message": "Dry-run only: no files were modified. Pass --apply to move confirmed items to the Recycle Bin.",
        });
        let human = format!(
            "DRY-RUN (no changes made): plan={} selected={} would_execute={} blocked={} est_freed={:.2} MB\nPass --apply to execute.",
            plan_id,
            selected.len(),
            would_execute,
            blocked,
            estimated_mb
        );
        return CliOutcome::ok(data, human, json_mode);
    }

    // Apply mode: execute through the exact same journaled/TOCTOU-verified path as the HTTP server.
    let mut exec_res = execute_approved_selection(approval);
    if let Some(message) = exec_res["error"].as_str() {
        let code = exec_res["code"].as_str().unwrap_or("APPROVAL_FAILED");
        return CliOutcome::err(EXIT_BLOCKED, code, message, json_mode);
    }
    let recycled_ok: Vec<String> = exec_res["recycled_paths"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    if !recycled_ok.is_empty() {
        exec_res["sync"] = sync_after_recycle(&recycled_ok, data_dir);
    }

    let succeeded = exec_res["succeeded"].as_u64().unwrap_or(0);
    let failed = exec_res["failed"].as_u64().unwrap_or(0);
    if let Some(obj) = exec_res.as_object_mut() {
        obj.insert("plan_id".to_string(), json!(plan_id));
        obj.insert("dry_run".to_string(), json!(false));
        obj.insert("applied".to_string(), json!(true));
    }

    let human = format!(
        "Applied plan {}: succeeded={}, failed={}, estimated_freed_mb={:.2}",
        plan_id,
        succeeded,
        failed,
        exec_res["freed_mb"].as_f64().unwrap_or(0.0)
    );

    if failed == 0 {
        CliOutcome::ok(exec_res, human, json_mode)
    } else if succeeded > 0 {
        CliOutcome {
            exit_code: EXIT_PARTIAL,
            envelope: CliEnvelope {
                ok: false,
                data: exec_res,
                error: Some(CliError {
                    code: "PARTIAL_FAILURE".to_string(),
                    message: format!(
                        "{} item(s) succeeded and {} item(s) failed",
                        succeeded, failed
                    ),
                }),
            },
            human_text: human,
            json_mode,
        }
    } else {
        CliOutcome {
            exit_code: EXIT_ERROR,
            envelope: CliEnvelope {
                ok: false,
                data: exec_res,
                error: Some(CliError {
                    code: "CLEAN_FAILED".to_string(),
                    message: format!("All {} selected item(s) failed or were blocked", failed),
                }),
            },
            human_text: human,
            json_mode,
        }
    }
}

fn cmd_history(data_dir: &Path, limit: Option<usize>, json_mode: bool) -> CliOutcome {
    let history = journal::read_history(data_dir, limit);
    let data = serde_json::to_value(&history).unwrap_or_else(|_| json!({}));

    let mut lines = vec![format!(
        "Journal sessions: {} returned (total: {})",
        history.returned_sessions, history.total_sessions
    )];
    if let Some(ref last_id) = history.last_restorable_session_id {
        lines.push(format!(
            "Last restorable : {} ({} items, {} bytes)",
            last_id, history.last_restorable_item_count, history.last_restorable_bytes
        ));
    }
    for s in &history.sessions {
        lines.push(format!(
            "  - {} | {} | ok={} fail={} restorable={} bytes={}",
            s.session_id,
            s.ended_at,
            s.succeeded_count,
            s.failed_count,
            s.restorable_count,
            s.total_bytes
        ));
    }

    CliOutcome::ok(data, lines.join("\n"), json_mode)
}

fn cmd_journal_verify(data_dir: &Path, json_mode: bool) -> CliOutcome {
    let report = journal::verify_journal_chain(data_dir);
    let data = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
    if report.ok {
        let mut human = format!(
            "Journal chain OK: total={} verified={} legacy_unchained={}",
            report.total_lines, report.verified_count, report.legacy_unchained_count
        );
        if report.legacy_unchained_count > 0 {
            human.push_str(" (legacy entries predate hash chaining)");
        }
        CliOutcome::ok(data, human, json_mode)
    } else {
        let msg = report
            .error
            .clone()
            .unwrap_or_else(|| "Journal hash-chain verification failed".to_string());
        CliOutcome {
            exit_code: EXIT_ERROR,
            envelope: CliEnvelope {
                ok: false,
                data,
                error: Some(CliError {
                    code: "JOURNAL_CHAIN_INVALID".to_string(),
                    message: msg.clone(),
                }),
            },
            human_text: format!("Error [JOURNAL_CHAIN_INVALID]: {msg}"),
            json_mode,
        }
    }
}

fn cmd_journal_repair(data_dir: &Path, json_mode: bool) -> CliOutcome {
    match journal::repair_journal(data_dir) {
        Ok(report) => {
            let data = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            let human = format!(
                "Journal repair complete: total={} salvaged={} quarantined={} sqlite_rebuilt={}",
                report.total_lines,
                report.salvaged_count,
                report.quarantined_count,
                report.sqlite_rebuilt
            );
            CliOutcome::ok(data, human, json_mode)
        }
        Err(e) => CliOutcome::err(EXIT_ERROR, "JOURNAL_REPAIR_FAILED", e, json_mode),
    }
}

fn cmd_restore(
    data_dir: &Path,
    last: bool,
    session_id: Option<&str>,
    json_mode: bool,
) -> CliOutcome {
    let target_session = if last {
        let hist = journal::read_history(data_dir, Some(50));
        match hist.last_restorable_session_id {
            Some(id) => id,
            None => {
                return CliOutcome::err(
                    EXIT_NOT_FOUND,
                    "NO_RESTORABLE_SESSION",
                    "No restorable cleanup session found in journal",
                    json_mode,
                );
            }
        }
    } else {
        session_id.unwrap_or("").trim().to_string()
    };

    match journal::restore_items(data_dir, Some(&target_session), None) {
        Ok(summary) => {
            let data = serde_json::to_value(&summary).unwrap_or_else(|_| json!({}));
            let human = format!(
                "Restore session {}: restored={}/{} failed={}",
                target_session,
                summary.restored_count,
                summary.requested_count,
                summary.failed_count
            );
            if summary.failed_count == 0 {
                CliOutcome::ok(data, human, json_mode)
            } else if summary.restored_count > 0 {
                CliOutcome {
                    exit_code: EXIT_PARTIAL,
                    envelope: CliEnvelope {
                        ok: false,
                        data,
                        error: Some(CliError {
                            code: "PARTIAL_RESTORE".to_string(),
                            message: format!(
                                "Restored {} of {} items ({} failed)",
                                summary.restored_count,
                                summary.requested_count,
                                summary.failed_count
                            ),
                        }),
                    },
                    human_text: human,
                    json_mode,
                }
            } else {
                CliOutcome {
                    exit_code: EXIT_ERROR,
                    envelope: CliEnvelope {
                        ok: false,
                        data,
                        error: Some(CliError {
                            code: "RESTORE_FAILED".to_string(),
                            message: "No items could be restored from the Recycle Bin".to_string(),
                        }),
                    },
                    human_text: human,
                    json_mode,
                }
            }
        }
        Err(e) => CliOutcome::err(EXIT_NOT_FOUND, "RESTORE_ERROR", e, json_mode),
    }
}

fn cmd_status(data_dir: &Path, json_mode: bool) -> CliOutcome {
    let summary_json = safe_read_json(&data_dir.join("summary.json"));
    let storage_json = safe_read_json(&data_dir.join("storage.json"));
    let dups_json = safe_read_json(&data_dir.join("duplicates.json"));
    let history = journal::read_history(data_dir, Some(5));
    let active_plans = count_active_persisted_plans(data_dir);
    let settings = crate::settings::load_settings(data_dir);

    let storage_generated_at = storage_json
        .as_ref()
        .and_then(|v| v.get("generated_at"))
        .cloned()
        .unwrap_or(Value::Null);
    let storage_summary = storage_json
        .as_ref()
        .and_then(|v| v.get("summary"))
        .cloned()
        .unwrap_or(Value::Null);
    let duplicates_summary = dups_json
        .as_ref()
        .and_then(|v| v.get("summary"))
        .cloned()
        .unwrap_or(Value::Null);

    let data = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "data_dir": data_dir.to_string_lossy(),
        "has_summary": summary_json.is_some(),
        "has_storage_scan": storage_json.is_some(),
        "storage_generated_at": storage_generated_at,
        "storage_summary": storage_summary,
        "duplicates_summary": duplicates_summary,
        "journal_sessions_total": history.total_sessions,
        "last_restorable_session_id": history.last_restorable_session_id,
        "active_plans": active_plans,
        "advanced_mode": settings.advanced_mode,
        "usn_elevated": mft::is_elevated(),
        "safety_policy": {
            "permanent_delete": false,
            "recycle_bin_only": true,
            "dry_run_default": true,
            "mcp_read_only": true,
        },
    });

    let human = format!(
        "ATLAS v{} | data_dir={} | storage_scan={} | sessions={} | active_plans={}",
        env!("CARGO_PKG_VERSION"),
        data_dir.display(),
        if storage_json.is_some() {
            "present"
        } else {
            "none"
        },
        history.total_sessions,
        active_plans
    );

    CliOutcome::ok(data, human, json_mode)
}
