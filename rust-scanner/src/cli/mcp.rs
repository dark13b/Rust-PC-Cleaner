use super::plan_store::save_persisted_plan;
use super::{EXIT_OK, MCP_PROTOCOL_VERSION, MCP_READONLY_RESOURCES, MCP_READONLY_TOOLS};
use crate::action::{build_section_plan_with_store, PLAN_TTL};
use crate::cleaners::{scan_cleaners, CleanerOptions};
use crate::journal;
use crate::paths::safe_read_json;
use crate::snapshots::{compute_snapshot_diff, DiffBaseline};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::Path;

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
                    },
                    "compact": {
                        "type": "boolean",
                        "default": false,
                        "description": "Return counts and recoverable bytes only. Omit or set false for full details."
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "plan_cleanup",
            "description": "Write a dry-run plan to local ATLAS state for 15 minutes. Never deletes files; returns a plan_id that the human must confirm via the ATLAS dashboard or `atlas clean --plan <id> --items <ids> --apply`.",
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
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false
            }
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
        },
        {
            "name": "cleaners_scan",
            "description": "Read-only scan of ATLAS specialized cleaners (windows, packages, ai_models, pro_apps, compress) without modifying any files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "category": {
                        "type": "string",
                        "description": "Optional cleaner category (windows, packages, ai_models, pro_apps, compress). Omit to scan all."
                    },
                    "min_age_days": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 3650,
                        "description": "Optional minimum unmodified age in days"
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        },
        {
            "name": "what_grew",
            "description": "Read-only folder growth diff comparing the latest ATLAS storage snapshot against the previous scan or last week.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "baseline": {
                        "type": "string",
                        "enum": ["last_scan", "last_week"],
                        "default": "last_scan",
                        "description": "Snapshot baseline to compare against"
                    }
                },
                "additionalProperties": false
            },
            "annotations": ro_annotations
        }
    ])
}

pub fn mcp_resources_schema() -> Value {
    json!([
        {
            "uri": "atlas://summary",
            "name": "ATLAS Summary",
            "description": "Read-only JSON summary of the latest ATLAS PC audit and KPIs.",
            "mimeType": "application/json"
        },
        {
            "uri": "atlas://storage",
            "name": "ATLAS Storage",
            "description": "Read-only JSON storage breakdown, drives, and largest folders from the latest scan.",
            "mimeType": "application/json"
        },
        {
            "uri": "atlas://history",
            "name": "ATLAS History",
            "description": "Read-only JSON history of past ATLAS cleanup and restore journal sessions.",
            "mimeType": "application/json"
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
    if id.is_none() {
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
                    },
                    "resources": {
                        "subscribe": false,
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
        "resources/list" => Some(jsonrpc_ok(
            resp_id,
            json!({
                "resources": mcp_resources_schema()
            }),
        )),
        "resources/read" => {
            let uri = req
                .get("params")
                .and_then(|p| p.get("uri"))
                .and_then(|u| u.as_str())
                .unwrap_or("")
                .trim();
            let payload = match uri {
                "atlas://summary" => {
                    safe_read_json(&data_dir.join("summary.json")).unwrap_or_else(|| json!({}))
                }
                "atlas://storage" => {
                    safe_read_json(&data_dir.join("storage.json")).unwrap_or_else(|| json!({}))
                }
                "atlas://history" => {
                    let hist = journal::read_history(data_dir, Some(50));
                    serde_json::to_value(&hist).unwrap_or_else(|_| json!({}))
                }
                _ => {
                    return Some(jsonrpc_err(
                        resp_id,
                        -32602,
                        format!(
                            "Unknown MCP resource URI '{}'. Available: {}",
                            uri,
                            MCP_READONLY_RESOURCES.join(", ")
                        ),
                    ));
                }
            };
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
            Some(jsonrpc_ok(
                resp_id,
                json!({
                    "contents": [
                        {
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": text
                        }
                    ]
                }),
            ))
        }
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
                    let groups = if arguments.get("compact").and_then(Value::as_bool) == Some(true) {
                        groups.iter().enumerate().map(|(i, group)| json!({
                            "position":i+1, "copies":group["copies"],
                            "recoverable_bytes":group["recoverable_bytes"]
                        })).collect()
                    } else { groups };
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
                    if let Some(message) = plan_json["error"].as_str() {
                        return Some(jsonrpc_err(resp_id, -32602, message));
                    }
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
                "cleaners_scan" => {
                    let category = arguments
                        .get("category")
                        .and_then(|v| v.as_str())
                        .map(str::trim);
                    let min_age_days = arguments.get("min_age_days").and_then(|v| v.as_u64());
                    let opts = CleanerOptions {
                        min_age_days,
                        scan_roots: Vec::new(),
                    };
                    let report = match scan_cleaners(category, &opts) {
                        Ok(report) => report,
                        Err(message) => return Some(jsonrpc_err(resp_id, -32602, message)),
                    };
                    let payload = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
                    Some(jsonrpc_ok(resp_id, mcp_tool_result(payload)))
                }
                "what_grew" => {
                    let baseline_raw = arguments.get("baseline").and_then(|v| v.as_str());
                    let baseline = match DiffBaseline::parse(baseline_raw) {
                        Ok(b) => b,
                        Err(e) => return Some(jsonrpc_err(resp_id, -32602, e)),
                    };
                    let diff = compute_snapshot_diff(data_dir, baseline);
                    let payload = serde_json::to_value(&diff).unwrap_or_else(|_| json!({}));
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

pub const MAX_MCP_LINE_BYTES: usize = 1024 * 1024; // 1 MiB

enum BoundedLine {
    Eof,
    Line(String),
    TooLong,
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<BoundedLine> {
    let mut buf = Vec::new();
    let mut total = 0usize;
    let mut overflow = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if total == 0 {
                return Ok(BoundedLine::Eof);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..=nl_pos];
            if !overflow && buf.len() + chunk.len() <= max_bytes {
                buf.extend_from_slice(chunk);
            } else {
                overflow = true;
            }
            let consume_len = chunk.len();
            reader.consume(consume_len);
            break;
        } else {
            let len = available.len();
            if !overflow && buf.len() + len <= max_bytes {
                buf.extend_from_slice(available);
            } else {
                overflow = true;
            }
            total = total.saturating_add(len);
            reader.consume(len);
        }
    }
    if overflow {
        return Ok(BoundedLine::TooLong);
    }
    let text = String::from_utf8(buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(BoundedLine::Line(text))
}

pub fn run_mcp_stdio(data_dir: &Path) -> i32 {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut out = io::BufWriter::new(stdout.lock());

    loop {
        let resp = match read_bounded_line(&mut reader, MAX_MCP_LINE_BYTES) {
            Ok(BoundedLine::Eof) | Err(_) => break,
            Ok(BoundedLine::TooLong) => Some(jsonrpc_err(
                Value::Null,
                -32600,
                format!(
                    "MCP request exceeds maximum line size of {} bytes",
                    MAX_MCP_LINE_BYTES
                ),
            )),
            Ok(BoundedLine::Line(line)) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(trimmed) {
                    Ok(req) => handle_mcp_request(&req, data_dir),
                    Err(e) => Some(jsonrpc_err(
                        Value::Null,
                        -32700,
                        format!("JSON parse error: {}", e),
                    )),
                }
            }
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
