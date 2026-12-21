mod audit_digest;
mod commands;
mod mcp;
mod parser;
mod plan_store;
mod selftest;
#[cfg(test)]
mod tests;
pub mod tui;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use commands::{
    execute_cli_command, generate_completions, render_plan_powershell, run_cli_from_args,
};
pub use mcp::{handle_mcp_request, mcp_resources_schema, mcp_tools_schema, run_mcp_stdio};
pub use parser::{is_cli_invocation, parse_cli_args, usage_text, CliCommand, ParsedCli};
pub use plan_store::{
    consume_persisted_plan, count_active_persisted_plans, is_valid_plan_id, load_persisted_plan,
    prune_expired_persisted_plans, save_persisted_plan, PersistedPlan, MAX_PERSISTED_PLANS,
};
pub use selftest::run_selftest;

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
    "cleaners_scan",
    "what_grew",
    "compare_snapshots",
    "explain_blocked_path",
    "storage_search",
];
pub const MCP_READONLY_RESOURCES: &[&str] =
    &["atlas://summary", "atlas://storage", "atlas://history"];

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
