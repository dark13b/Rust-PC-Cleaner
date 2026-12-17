use crate::action::{
    build_section_plan_with_store, execute_plan_items_with_journal, PlannedItem, StoredPlan,
    PLAN_TTL,
};
use crate::collectors::{
    collect_classify_and_plan, collect_git_and_dev, collect_software_and_security,
    collect_system_full, collect_tools_registry,
};
use crate::journal;
use crate::mft;
use crate::paths::{atomic_write_json, ensure_data_dirs, resolve_data_dir, safe_read_json};
use crate::safety::{
    check_ai_agent_protection, check_deletable, check_deletable_with_context, check_path_syntactic,
    SafetyContext,
};
use crate::scanner::run_storage_scan;
use crate::sync::sync_after_recycle;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

// ============================================================================
// Stable Exit Codes
// ============================================================================

pub const EXIT_OK: i32 = 0;
pub const EXIT_ERROR: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_NOT_FOUND: i32 = 3;
pub const EXIT_BLOCKED: i32 = 4;
pub const EXIT_PARTIAL: i32 = 5;

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
pub const MCP_READONLY_TOOLS: &[&str] = &[
    "scan_summary",
    "top_folders",
    "duplicates",
    "plan_cleanup",
    "history",
];

// ============================================================================
// JSON Envelope
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CliError {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CliEnvelope {
    pub ok: bool,
    pub data: Value,
    pub error: Option<CliError>,
}

impl CliEnvelope {
    pub fn ok(data: Value) -> Self {
        Self {
            ok: true,
            data,
            error: None,
        }
    }

    pub fn err(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: Value::Null,
            error: Some(CliError {
                code: code.into(),
                message: message.into(),
            }),
        }
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| {
            "{\"ok\":false,\"data\":null,\"error\":{\"code\":\"SERIALIZE_ERROR\",\"message\":\"Failed to serialize response\"}}".to_string()
        })
    }
}

#[derive(Clone, Debug)]
pub struct CliOutcome {
    pub exit_code: i32,
    pub envelope: CliEnvelope,
    pub human_text: String,
    pub json_mode: bool,
}

impl CliOutcome {
    fn ok(data: Value, human_text: String, json_mode: bool) -> Self {
        Self {
            exit_code: EXIT_OK,
            envelope: CliEnvelope::ok(data),
            human_text,
            json_mode,
        }
    }

    fn err(exit_code: i32, code: &str, message: impl Into<String>, json_mode: bool) -> Self {
        let msg = message.into();
        let human = format!("Error [{}]: {}", code, msg);
        Self {
            exit_code,
            envelope: CliEnvelope::err(code, msg),
            human_text: human,
            json_mode,
        }
    }

    pub fn print(&self) {
        if self.json_mode {
            println!("{}", self.envelope.to_json_pretty());
        } else if self.exit_code == EXIT_OK {
            println!("{}", self.human_text);
        } else {
            eprintln!("{}", self.human_text);
        }
    }
}

// ============================================================================
// Persistent Plan Store (for cross-process CLI + MCP -> CLI confirmation)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedPlanItem {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub target: String,
    pub size_mb: f64,
    pub reason: String,
    pub risk: String,
    pub category: String,
    pub excluded_by_rule: bool,
    pub exists_live: bool,
    pub blocked_reason: Option<String>,
    pub snapshot_size_bytes: Option<u64>,
    pub snapshot_mtime_secs: Option<u64>,
}

impl From<&PlannedItem> for PersistedPlanItem {
    fn from(it: &PlannedItem) -> Self {
        Self {
            id: it.id.clone(),
            kind: it.kind.clone(),
            label: it.label.clone(),
            target: it.target.clone(),
            size_mb: it.size_mb,
            reason: it.reason.clone(),
            risk: it.risk.clone(),
            category: it.category.clone(),
            excluded_by_rule: it.excluded_by_rule,
            exists_live: it.exists_live,
            blocked_reason: it.blocked_reason.clone(),
            snapshot_size_bytes: it.snapshot_size_bytes,
            snapshot_mtime_secs: it.snapshot_mtime_secs,
        }
    }
}

impl From<PersistedPlanItem> for PlannedItem {
    fn from(p: PersistedPlanItem) -> Self {
        Self {
            id: p.id,
            kind: p.kind,
            label: p.label,
            target: p.target,
            size_mb: p.size_mb,
            reason: p.reason,
            risk: p.risk,
            category: p.category,
            excluded_by_rule: p.excluded_by_rule,
            exists_live: p.exists_live,
            blocked_reason: p.blocked_reason,
            snapshot_size_bytes: p.snapshot_size_bytes,
            snapshot_mtime_secs: p.snapshot_mtime_secs,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersistedPlan {
    pub plan_id: String,
    pub section: String,
    pub prompt: String,
    pub created_at_unix_secs: u64,
    pub expires_at_unix_secs: u64,
    items: Vec<PersistedPlanItem>,
}

impl PersistedPlan {
    pub fn into_planned_items(self) -> Vec<PlannedItem> {
        self.items.into_iter().map(PlannedItem::from).collect()
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn is_valid_plan_id(plan_id: &str) -> bool {
    let trimmed = plan_id.trim();
    if !trimmed.starts_with("plan_") || trimmed.len() < 9 || trimmed.len() > 80 {
        return false;
    }
    trimmed[5..]
        .chars()
        .all(|c| c.is_ascii_hexdigit() || c == '_' || c == '-')
}

fn plans_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("plans")
}

pub fn prune_expired_persisted_plans(data_dir: &Path) -> usize {
    let dir = plans_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let now = unix_now_secs();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let expired = safe_read_json(&path)
            .and_then(|v| serde_json::from_value::<PersistedPlan>(v).ok())
            .map(|p| now > p.expires_at_unix_secs)
            .unwrap_or(true);
        if expired && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub fn count_active_persisted_plans(data_dir: &Path) -> usize {
    let _ = prune_expired_persisted_plans(data_dir);
    let dir = plans_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("json"))
        .count()
}

pub fn save_persisted_plan(data_dir: &Path, stored: &StoredPlan) -> Result<PathBuf, String> {
    if !is_valid_plan_id(&stored.plan_id) {
        return Err(format!("Invalid plan_id '{}'", stored.plan_id));
    }
    let dir = plans_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create plans directory: {}", e))?;
    let _ = prune_expired_persisted_plans(data_dir);

    let now = unix_now_secs();
    let persisted = PersistedPlan {
        plan_id: stored.plan_id.clone(),
        section: stored.section.clone(),
        prompt: stored.prompt.clone(),
        created_at_unix_secs: now,
        expires_at_unix_secs: now.saturating_add(PLAN_TTL.as_secs()),
        items: stored.items.iter().map(PersistedPlanItem::from).collect(),
    };
    let path = dir.join(format!("{}.json", stored.plan_id));
    let val = serde_json::to_value(&persisted)
        .map_err(|e| format!("Failed to serialize persisted plan: {}", e))?;
    atomic_write_json(&path, &val)
        .map_err(|e| format!("Failed to write persisted plan '{}': {}", path.display(), e))?;
    Ok(path)
}

pub fn load_persisted_plan(
    data_dir: &Path,
    plan_id: &str,
) -> Result<PersistedPlan, (i32, &'static str, String)> {
    let trimmed = plan_id.trim();
    if !is_valid_plan_id(trimmed) {
        return Err((
            EXIT_USAGE,
            "INVALID_PLAN_ID",
            format!("Invalid plan_id '{}'", trimmed),
        ));
    }
    let path = plans_dir(data_dir).join(format!("{}.json", trimmed));
    if !path.exists() {
        return Err((
            EXIT_NOT_FOUND,
            "PLAN_NOT_FOUND",
            format!(
                "Plan '{}' not found or expired (plans expire after 15 minutes); re-run `atlas plan`",
                trimmed
            ),
        ));
    }
    let raw = safe_read_json(&path).ok_or_else(|| {
        (
            EXIT_ERROR,
            "PLAN_CORRUPT",
            format!("Plan '{}' could not be read", trimmed),
        )
    })?;
    let plan: PersistedPlan = serde_json::from_value(raw).map_err(|e| {
        (
            EXIT_ERROR,
            "PLAN_CORRUPT",
            format!("Plan '{}' failed to parse: {}", trimmed, e),
        )
    })?;
    let now = unix_now_secs();
    if now > plan.expires_at_unix_secs {
        let _ = fs::remove_file(&path);
        return Err((
            EXIT_NOT_FOUND,
            "PLAN_EXPIRED",
            format!(
                "Plan '{}' expired (TTL is {}s); re-run `atlas plan`",
                trimmed,
                PLAN_TTL.as_secs()
            ),
        ));
    }
    Ok(plan)
}

// ============================================================================
// CLI Command Parsing
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub enum CliCommand {
    Scan {
        category: String,
    },
    Plan {
        section: String,
        filter: String,
    },
    Clean {
        plan_id: String,
        item_ids: Vec<String>,
        apply: bool,
        dry_run_explicit: bool,
    },
    History {
        limit: Option<usize>,
    },
    Restore {
        last: bool,
        session_id: Option<String>,
    },
    Status,
    Selftest,
    Mcp,
    RulesVerify {
        file: PathBuf,
    },
    Help,
    Version,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedCli {
    pub command: CliCommand,
    pub json: bool,
    pub portable: bool,
    pub data_dir_override: Option<PathBuf>,
}

/// Returns `true` if `args` (excluding `argv[0]`) starts with a CLI subcommand or CLI help/version flag.
/// Server-mode flags (`--port`, `--no-browser`, `--portable`, `--bench`) return `false`.
pub fn is_cli_invocation(args: &[String]) -> bool {
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--portable" | "--json" => {
                i += 1;
            }
            "--data-dir" => {
                i += 2;
            }
            "scan" | "plan" | "clean" | "history" | "restore" | "status" | "selftest" | "mcp"
            | "rules" | "help" | "-h" | "--help" | "-V" | "--version" => return true,
            _ => return false,
        }
    }
    false
}

pub fn parse_cli_args(args: &[String]) -> Result<ParsedCli, (i32, &'static str, String, bool)> {
    let json_flag = args.iter().any(|a| a == "--json");
    let mut portable = false;
    let mut data_dir_override: Option<PathBuf> = None;
    let mut rest: Vec<String> = Vec::with_capacity(args.len());

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                i += 1;
            }
            "--portable" => {
                portable = true;
                i += 1;
            }
            "--data-dir" => {
                let Some(val) = args.get(i + 1) else {
                    return Err((
                        EXIT_USAGE,
                        "INVALID_ARGS",
                        "Flag --data-dir requires a path value".to_string(),
                        json_flag,
                    ));
                };
                data_dir_override = Some(PathBuf::from(val));
                i += 2;
            }
            other => {
                rest.push(other.to_string());
                i += 1;
            }
        }
    }

    let Some(subcmd) = rest.first().map(String::as_str) else {
        return Ok(ParsedCli {
            command: CliCommand::Help,
            json: json_flag,
            portable,
            data_dir_override,
        });
    };

    let sub_args = &rest[1..];
    let command = match subcmd {
        "help" | "-h" | "--help" => CliCommand::Help,
        "-V" | "--version" => CliCommand::Version,
        "status" => {
            if !sub_args.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!("Unexpected argument '{}' for `atlas status`", sub_args[0]),
                    json_flag,
                ));
            }
            CliCommand::Status
        }
        "selftest" => {
            if !sub_args.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!("Unexpected argument '{}' for `atlas selftest`", sub_args[0]),
                    json_flag,
                ));
            }
            CliCommand::Selftest
        }
        "mcp" => {
            if !sub_args.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!("Unexpected argument '{}' for `atlas mcp`", sub_args[0]),
                    json_flag,
                ));
            }
            CliCommand::Mcp
        }
        "scan" => {
            let mut category = "storage".to_string();
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--category" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --category requires a value (storage|system|git|software|classify|all)".to_string(),
                                json_flag,
                            ));
                        };
                        category = val.to_lowercase();
                        j += 2;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas scan`", other),
                            json_flag,
                        ));
                    }
                }
            }
            if !matches!(
                category.as_str(),
                "storage" | "system" | "git" | "software" | "classify" | "all"
            ) {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    format!(
                        "Unknown scan category '{}'. Expected: storage, system, git, software, classify, all",
                        category
                    ),
                    json_flag,
                ));
            }
            CliCommand::Scan { category }
        }
        "plan" => {
            if sub_args.len() < 2 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas plan <section> \"<filter>\" [--json]".to_string(),
                    json_flag,
                ));
            }
            let section = sub_args[0].trim().to_lowercase();
            let filter = sub_args[1..].join(" ");
            if section.is_empty() || filter.trim().is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Both <section> and \"<filter>\" must be non-empty".to_string(),
                    json_flag,
                ));
            }
            CliCommand::Plan { section, filter }
        }
        "clean" => {
            let mut plan_id: Option<String> = None;
            let mut item_ids: Vec<String> = Vec::new();
            let mut apply = false;
            let mut dry_run_explicit = false;

            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--plan" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --plan requires a plan ID".to_string(),
                                json_flag,
                            ));
                        };
                        plan_id = Some(val.trim().to_string());
                        j += 2;
                    }
                    "--items" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --items requires one or more comma-separated item IDs"
                                    .to_string(),
                                json_flag,
                            ));
                        };
                        for part in val.split(',') {
                            let id = part.trim();
                            if !id.is_empty() {
                                item_ids.push(id.to_string());
                            }
                        }
                        j += 2;
                    }
                    "--dry-run" => {
                        dry_run_explicit = true;
                        j += 1;
                    }
                    "--apply" => {
                        apply = true;
                        j += 1;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas clean`", other),
                            json_flag,
                        ));
                    }
                }
            }

            if dry_run_explicit && apply {
                return Err((
                    EXIT_USAGE,
                    "CONFLICTING_FLAGS",
                    "Cannot pass both --dry-run and --apply together".to_string(),
                    json_flag,
                ));
            }
            let Some(plan_id) = plan_id.filter(|s| !s.is_empty()) else {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas clean --plan <id> --items <ids> [--dry-run | --apply] [--json]"
                        .to_string(),
                    json_flag,
                ));
            };
            if item_ids.is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Flag --items must specify at least one item ID".to_string(),
                    json_flag,
                ));
            }

            CliCommand::Clean {
                plan_id,
                item_ids,
                apply,
                dry_run_explicit,
            }
        }
        "history" => {
            let mut limit: Option<usize> = None;
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--limit" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --limit requires a positive integer".to_string(),
                                json_flag,
                            ));
                        };
                        let parsed = val.parse::<usize>().map_err(|_| {
                            (
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                format!("Invalid --limit value '{}'", val),
                                json_flag,
                            )
                        })?;
                        limit = Some(parsed);
                        j += 2;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas history`", other),
                            json_flag,
                        ));
                    }
                }
            }
            CliCommand::History { limit }
        }
        "restore" => {
            let mut last = false;
            let mut session_id: Option<String> = None;
            let mut j = 0usize;
            while j < sub_args.len() {
                match sub_args[j].as_str() {
                    "--last" => {
                        last = true;
                        j += 1;
                    }
                    "--session" => {
                        let Some(val) = sub_args.get(j + 1) else {
                            return Err((
                                EXIT_USAGE,
                                "INVALID_ARGS",
                                "Flag --session requires a session ID".to_string(),
                                json_flag,
                            ));
                        };
                        session_id = Some(val.trim().to_string());
                        j += 2;
                    }
                    other => {
                        return Err((
                            EXIT_USAGE,
                            "INVALID_ARGS",
                            format!("Unexpected argument '{}' for `atlas restore`", other),
                            json_flag,
                        ));
                    }
                }
            }
            if last && session_id.is_some() {
                return Err((
                    EXIT_USAGE,
                    "CONFLICTING_FLAGS",
                    "Specify either --last or --session <id>, not both".to_string(),
                    json_flag,
                ));
            }
            if !last && session_id.as_deref().unwrap_or("").is_empty() {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas restore (--last | --session <id>) [--json]".to_string(),
                    json_flag,
                ));
            }
            CliCommand::Restore { last, session_id }
        }
        "rules" => {
            let sub = sub_args.first().map(|s| s.as_str()).unwrap_or("");
            if sub != "verify" || sub_args.len() < 2 {
                return Err((
                    EXIT_USAGE,
                    "INVALID_ARGS",
                    "Usage: atlas rules verify <file.toml> [--json]".to_string(),
                    json_flag,
                ));
            }
            CliCommand::RulesVerify {
                file: PathBuf::from(&sub_args[1]),
            }
        }
        other => {
            return Err((
                EXIT_USAGE,
                "UNKNOWN_COMMAND",
                format!(
                    "Unknown subcommand '{}'. Run `atlas --help` for usage.",
                    other
                ),
                json_flag,
            ));
        }
    };

    Ok(ParsedCli {
        command,
        json: json_flag,
        portable,
        data_dir_override,
    })
}

pub fn usage_text() -> String {
    format!(
        "ATLAS v{} — Local-first Windows PC Auditor & Safe Cleaner\n\
\n\
SERVER MODE (default when no subcommand is given):\n\
  atlas [--port <PORT>] [--no-browser] [--portable]\n\
  atlas --bench <DRIVE>\n\
\n\
CLI SUBCOMMANDS:\n\
  atlas scan [--category <storage|system|git|software|classify|all>] [--json]\n\
  atlas plan <section> \"<filter>\" [--json]\n\
  atlas clean --plan <id> --items <id1,id2> [--dry-run | --apply] [--json]\n\
      (Dry-run is the default; --apply is required to move items to Recycle Bin)\n\
  atlas history [--limit <N>] [--json]\n\
  atlas restore (--last | --session <id>) [--json]\n\
  atlas status [--json]\n\
  atlas selftest [--json]\n\
  atlas mcp\n\
      (Read-only JSON-RPC 2.0 MCP server over stdio; never deletes files)\n\
\n\
GLOBAL FLAGS:\n\
  --json             Emit structured JSON envelope {{ok, data, error}}\n\
  --portable         Use <exe_dir>/atlas-data\n\
  --data-dir <PATH>  Override ATLAS data directory\n\
\n\
EXIT CODES:\n\
  0  Success\n\
  1  Runtime / execution error\n\
  2  Invalid arguments / usage error\n\
  3  Not found or expired (plan, session, dataset)\n\
  4  Blocked by safety policy or forged item ID\n\
  5  Partial execution failure",
        env!("CARGO_PKG_VERSION")
    )
}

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

    let data_dir = match parsed.data_dir_override {
        Some(dir) => {
            let _ = ensure_data_dirs(&dir);
            dir
        }
        None => resolve_data_dir(parsed.portable),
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
                let summary = rep
                    .errors
                    .iter()
                    .map(|e| format!("[{}.{}] {}", e.rule_id, e.field, e.message))
                    .collect::<Vec<_>>()
                    .join("; ");
                CliOutcome::err(EXIT_BLOCKED, "INVALID_RULE_PACK", summary, json_mode)
            }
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
        CliCommand::Scan { category } => cmd_scan(data_dir, category, json_mode),
        CliCommand::Plan { section, filter } => cmd_plan(data_dir, section, filter, json_mode),
        CliCommand::Clean {
            plan_id,
            item_ids,
            apply,
            ..
        } => cmd_clean(data_dir, plan_id, item_ids, *apply, json_mode),
        CliCommand::History { limit } => cmd_history(data_dir, *limit, json_mode),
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

fn cmd_scan(data_dir: &Path, category: &str, json_mode: bool) -> CliOutcome {
    let t0 = Instant::now();
    let log_cb = |line: String| {
        if json_mode {
            eprintln!("[atlas scan] {}", line);
        } else {
            println!("{}", line);
        }
    };

    let result: Result<(), String> = match category {
        "storage" => run_storage_scan(data_dir, log_cb),
        "system" => collect_system_full(data_dir, &log_cb),
        "git" => collect_git_and_dev(data_dir, &log_cb),
        "software" => collect_software_and_security(data_dir, &log_cb),
        "classify" => collect_classify_and_plan(data_dir, &log_cb),
        "all" => collect_system_full(data_dir, &log_cb)
            .and_then(|_| run_storage_scan(data_dir, log_cb))
            .and_then(|_| collect_git_and_dev(data_dir, &log_cb))
            .and_then(|_| collect_software_and_security(data_dir, &log_cb))
            .and_then(|_| collect_classify_and_plan(data_dir, &log_cb))
            .and_then(|_| collect_tools_registry(data_dir, &log_cb)),
        other => Err(format!("Unknown category '{}'", other)),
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

    let data = json!({
        "category": category,
        "elapsed_secs": elapsed_secs,
        "data_dir": data_dir.to_string_lossy(),
        "storage_summary": storage_summary,
        "duplicates_summary": duplicates_summary,
    });
    let human = format!(
        "Scan complete (category: {}, elapsed: {:.2}s, data_dir: {})",
        category,
        elapsed_secs,
        data_dir.display()
    );
    CliOutcome::ok(data, human, json_mode)
}

fn cmd_plan(data_dir: &Path, section: &str, filter: &str, json_mode: bool) -> CliOutcome {
    let (stored, mut response) = build_section_plan_with_store(data_dir, section, filter);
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
        format!("Filter    : {}", filter),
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

    CliOutcome::ok(response, lines.join("\n"), json_mode)
}

fn cmd_clean(
    data_dir: &Path,
    plan_id: &str,
    item_ids: &[String],
    apply: bool,
    json_mode: bool,
) -> CliOutcome {
    let persisted = match load_persisted_plan(data_dir, plan_id) {
        Ok(p) => p,
        Err((exit_code, code, msg)) => return CliOutcome::err(exit_code, code, msg, json_mode),
    };

    let all_items = persisted.into_planned_items();
    let mut selected: Vec<PlannedItem> = Vec::with_capacity(item_ids.len());
    let mut seen: HashSet<String> = HashSet::new();

    for raw_id in item_ids {
        let id = raw_id.trim();
        if !seen.insert(id.to_string()) {
            continue;
        }
        let Some(found) = all_items.iter().find(|it| it.id == id) else {
            return CliOutcome::err(
                EXIT_BLOCKED,
                "FORGED_ITEM_ID",
                format!("Unknown or forged item_id '{}' for plan '{}'", id, plan_id),
                json_mode,
            );
        };
        selected.push(found.clone());
    }

    if selected.is_empty() {
        return CliOutcome::err(
            EXIT_USAGE,
            "NO_ITEMS_SELECTED",
            "No valid item IDs were selected",
            json_mode,
        );
    }

    // Dry-run is the default; --apply is strictly required to execute any mutation.
    if !apply {
        let safety_ctx = SafetyContext {
            settings_dir: Some(data_dir.to_path_buf()),
            ..Default::default()
        };
        let mut preview_items = Vec::with_capacity(selected.len());
        let mut would_execute = 0usize;
        let mut blocked = 0usize;
        let mut estimated_mb = 0.0f64;

        for it in &selected {
            let live_block = if let Some(ref b) = it.blocked_reason {
                Some(b.clone())
            } else if matches!(it.kind.as_str(), "recycle_file" | "recycle_dir") {
                match check_deletable_with_context(Path::new(&it.target), &safety_ctx) {
                    Ok(_) => None,
                    Err(reason) => Some(format!("{}: {}", reason.code, reason.message)),
                }
            } else {
                None
            };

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
    let mut exec_res = execute_plan_items_with_journal(selected, Some(data_dir), Some(plan_id));
    let recycled_ok: Vec<String> = exec_res["logs"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|e| e["ok"].as_bool() == Some(true))
                .filter_map(|e| e["target"].as_str().map(str::to_string))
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

/// Runs isolated temp-dir self-checks covering safety rules, protection checks, plan persistence,
/// dry-run default enforcement, JSON envelope contract, and MCP read-only tool surface.
/// Never touches any real user folder.
pub fn run_selftest() -> (bool, Value) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_root =
        env::temp_dir().join(format!("atlas_selftest_{}_{}", std::process::id(), nanos));
    let _ = fs::create_dir_all(&temp_root);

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
    let stored = StoredPlan {
        plan_id: plan_id.clone(),
        section: "storage".to_string(),
        prompt: "selftest".to_string(),
        created_at: Instant::now(),
        items: vec![PlannedItem {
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
        }],
    };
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

fn cmd_selftest(json_mode: bool) -> CliOutcome {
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

// ============================================================================
// Read-Only Stdio MCP Server (JSON-RPC 2.0)
// ============================================================================

pub fn mcp_tools_schema() -> Value {
    let ro_annotations = json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    });

    json!([
        {
            "name": "scan_summary",
            "description": "Read-only summary of the latest ATLAS PC audit and storage scan.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "top_folders",
            "description": "Read-only list of largest folders from the latest ATLAS storage scan.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 20,
                        "description": "Maximum number of top folders to return"
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "duplicates",
            "description": "Read-only list of BLAKE3-verified duplicate file groups from the latest scan.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 250,
                        "default": 25,
                        "description": "Maximum number of duplicate groups to return"
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "plan_cleanup",
            "description": "Build a read-only dry-run cleanup plan (persisted for 15 minutes). Never deletes files; returns a plan_id that the human must confirm via the ATLAS dashboard or `atlas clean --plan <id> --items <ids> --apply`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "section": {
                        "type": "string",
                        "description": "ATLAS section (e.g. duplicates, storage, forgotten_files, unnecessary_files, projects, git_repos, worktrees)"
                    },
                    "filter": {
                        "type": "string",
                        "description": "Smart filter query (e.g. 'older than 90 days > 100mb')"
                    }
                },
                "required": ["section", "filter"],
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "history",
            "description": "Read-only list of past ATLAS cleanup and restore journal sessions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 20,
                        "description": "Maximum number of sessions to return"
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        }
    ])
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_err(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

fn mcp_tool_result(payload: Value) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "structuredContent": payload,
        "isError": false
    })
}

/// Handles a single JSON-RPC 2.0 MCP request. Returns `None` for notifications (no `id`).
pub fn handle_mcp_request(req: &Value, data_dir: &Path) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");

    // Notifications (no id) must not receive a response per JSON-RPC 2.0
    if id.is_none() && method.starts_with("notifications/") {
        return None;
    }

    let resp_id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => Some(jsonrpc_ok(
            resp_id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "atlas",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": "ATLAS MCP is strictly read-only. Use plan_cleanup to generate a plan_id, then ask the human to confirm in the ATLAS dashboard or run `atlas clean --plan <id> --items <ids> --apply`."
            }),
        )),
        "ping" => Some(jsonrpc_ok(resp_id, json!({}))),
        "tools/list" => Some(jsonrpc_ok(
            resp_id,
            json!({
                "tools": mcp_tools_schema()
            }),
        )),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            let tool_name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            match tool_name {
                "scan_summary" => {
                    let summary = safe_read_json(&data_dir.join("summary.json"));
                    let storage = safe_read_json(&data_dir.join("storage.json"));
                    let payload = json!({
                        "version": env!("CARGO_PKG_VERSION"),
                        "data_dir": data_dir.to_string_lossy(),
                        "summary": summary.unwrap_or(Value::Null),
                        "storage_generated_at": storage.as_ref().and_then(|v| v.get("generated_at")).cloned().unwrap_or(Value::Null),
                        "storage_summary": storage.as_ref().and_then(|v| v.get("summary")).cloned().unwrap_or(Value::Null),
                    });
                    Some(jsonrpc_ok(resp_id, mcp_tool_result(payload)))
                }
                "top_folders" => {
                    let limit = arguments
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .map(|n| (n as usize).clamp(1, 100))
                        .unwrap_or(20);
                    let storage = safe_read_json(&data_dir.join("storage.json"));
                    let folders: Vec<Value> = storage
                        .as_ref()
                        .and_then(|v| v.get("largest_dirs"))
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().take(limit).cloned().collect())
                        .unwrap_or_default();
                    let payload = json!({
                        "generated_at": storage.as_ref().and_then(|v| v.get("generated_at")).cloned().unwrap_or(Value::Null),
                        "returned_count": folders.len(),
                        "top_folders": folders,
                    });
                    Some(jsonrpc_ok(resp_id, mcp_tool_result(payload)))
                }
                "duplicates" => {
                    let limit = arguments
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .map(|n| (n as usize).clamp(1, 250))
                        .unwrap_or(25);
                    let dups = safe_read_json(&data_dir.join("duplicates.json"));
                    let groups: Vec<Value> = dups
                        .as_ref()
                        .and_then(|v| v.get("verified_groups"))
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().take(limit).cloned().collect())
                        .unwrap_or_default();
                    let payload = json!({
                        "generated_at": dups.as_ref().and_then(|v| v.get("generated_at")).cloned().unwrap_or(Value::Null),
                        "summary": dups.as_ref().and_then(|v| v.get("summary")).cloned().unwrap_or(Value::Null),
                        "returned_count": groups.len(),
                        "verified_groups": groups,
                    });
                    Some(jsonrpc_ok(resp_id, mcp_tool_result(payload)))
                }
                "plan_cleanup" => {
                    let section = arguments
                        .get("section")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let filter = arguments
                        .get("filter")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if section.is_empty() || filter.is_empty() {
                        return Some(jsonrpc_err(
                            resp_id,
                            -32602,
                            "plan_cleanup requires non-empty `section` and `filter` string arguments",
                        ));
                    }
                    let (stored, mut plan_json) =
                        build_section_plan_with_store(data_dir, section, filter);
                    if let Err(e) = save_persisted_plan(data_dir, &stored) {
                        return Some(jsonrpc_err(resp_id, -32603, e));
                    }
                    if let Some(obj) = plan_json.as_object_mut() {
                        obj.insert("dry_run".to_string(), json!(true));
                        obj.insert("expires_in_secs".to_string(), json!(PLAN_TTL.as_secs()));
                        obj.insert(
                            "human_confirmation_required".to_string(),
                            json!(format!(
                                "MCP cannot execute deletions. Ask the human to review and run: atlas clean --plan {} --items <id1,id2> --apply",
                                stored.plan_id
                            )),
                        );
                    }
                    Some(jsonrpc_ok(resp_id, mcp_tool_result(plan_json)))
                }
                "history" => {
                    let limit = arguments
                        .get("limit")
                        .and_then(|v| v.as_u64())
                        .map(|n| (n as usize).clamp(1, 100));
                    let hist = journal::read_history(data_dir, limit);
                    let payload = serde_json::to_value(&hist).unwrap_or_else(|_| json!({}));
                    Some(jsonrpc_ok(resp_id, mcp_tool_result(payload)))
                }
                unknown => Some(jsonrpc_err(
                    resp_id,
                    -32601,
                    format!(
                        "Unknown or disallowed MCP tool '{}'. ATLAS MCP is strictly read-only and only exposes: {}",
                        unknown,
                        MCP_READONLY_TOOLS.join(", ")
                    ),
                )),
            }
        }
        other => Some(jsonrpc_err(
            resp_id,
            -32601,
            format!("Unsupported MCP method '{}'", other),
        )),
    }
}

pub fn run_mcp_stdio(data_dir: &Path) -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => handle_mcp_request(&req, data_dir),
            Err(e) => Some(jsonrpc_err(
                Value::Null,
                -32700,
                format!("JSON parse error: {}", e),
            )),
        };

        if let Some(reply) = resp {
            if let Ok(serialized) = serde_json::to_string(&reply) {
                if writeln!(out, "{}", serialized).is_err() || out.flush().is_err() {
                    break;
                }
            }
        }
    }
    EXIT_OK
}

// ============================================================================
// Unit & Integration Tests (Temp Dirs Only)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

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
                category: "storage".to_string()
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
            }
        );
        assert!(plan.json);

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

        let stored = StoredPlan {
            plan_id: "plan_11223344aabb".to_string(),
            section: "storage".to_string(),
            prompt: "test".to_string(),
            created_at: Instant::now(),
            items: vec![PlannedItem {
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
                snapshot_size_bytes: Some(26),
                snapshot_mtime_secs: None,
            }],
        };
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
    fn mcp_tools_list_exact_five_readonly_and_rejects_mutating() {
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

        // tools/list must return EXACTLY the 5 read-only tools
        let list = handle_mcp_request(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            &data_dir,
        )
        .expect("list reply");
        let tools = list["result"]["tools"].as_array().expect("tools array");
        assert_eq!(tools.len(), 5);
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
                "history"
            ]
        );
        for t in tools {
            assert_eq!(t["annotations"]["readOnlyHint"], json!(true));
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
}
