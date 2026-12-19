# ATLAS Agent Integration Guide

ATLAS (`atlas.exe`) provides a machine-readable CLI and a local inspection and planning stdio MCP server (`atlas mcp`) so coding agents (Claude Code, Gemini CLI, Codex, etc.) can audit disk usage, locate duplicates, and draft cleanup plans **without ever being able to delete or mutate user files autonomously**.

## Non-Negotiable Safety Model

1. **Ordinary cleanup** moves confirmed items to the Windows Recycle Bin using `IFileOperation` with `FOFX_RECYCLEONDELETE` and a progress sink that aborts if Windows would fall back to permanent delete.
2. **Two-step human-confirmed flow**:
   - Step 1 (Agent or Human): Generate a persisted 15-minute plan via `atlas plan <section> "<filter>" --json` or MCP `plan_cleanup`.
   - Step 2 (Human only): Review the exact `item_id`s and confirm in the ATLAS dashboard or run `atlas clean --plan <plan_id> --items <id1,id2> --apply`.
3. **Dry-run is the default**: `atlas clean --plan <id> --items <ids>` performs a read-only live safety re-check and never deletes files unless `--apply` is explicitly passed.
4. ATLAS exposes `scan_summary`, `top_folders`, `duplicates`, `plan_cleanup`, `history`, `cleaners_scan`, `what_grew`, `compare_snapshots`, `explain_blocked_path`, `storage_search`. Resources include `atlas://summary`, `atlas://storage`, `atlas://history`. Only `plan_cleanup` writes local plan state. No MCP tool executes cleanup or restore.
5. **Protected roots & AI-agent data**: Drive roots, Windows/Program Files, profile roots, known folder roots, CAD/BIM/creative masters (`.rvt`, `.dwg`, `.ifc`, `.blend`, `.psd`, etc.), dirty git worktrees, and AI-agent memory/config folders (`~/.claude/`, `~/.codex/`, `~/.gemini/`, `~/.cursor/`, `~/.continue/`) are blocked server-side.

## CLI Subcommands

All subcommands support `--json`, `--portable`, and `--data-dir <PATH>`.

| Command | Purpose | Mutates Disk? |
| --- | --- | --- |
| `atlas scan [--category <storage\|system\|git\|software\|classify\|all>] [--json]` | Run a local scan and update ATLAS datasets | Writes ATLAS JSON data only |
| `atlas plan <section> "<filter>" [--json]` | Build & persist a 15-minute cleanup plan (`plan_id` + `items`) | Writes `<data_dir>/plans/<plan_id>.json` only |
| `atlas clean --plan <id> --items <id1,id2> [--dry-run] [--json]` | Dry-run preview (default); re-validates safety rules | **No** |
| `atlas clean --plan <id> --items <id1,id2> --apply [--json]` | Move confirmed items to Recycle Bin + record in `journal.jsonl` | **Yes (Recycle Bin only)** |
| `atlas history [--limit <N>] [--json]` | List past cleanup and restore sessions from `journal.jsonl` | **No** |
| `atlas restore (--last \| --session <id>) [--json]` | Restore recycled items from Recycle Bin without overwriting | **Yes (restores files)** |
| `atlas status [--json]` | Show ATLAS version, latest scan summary, active plans, journal stats | **No** |
| `atlas selftest [--json]` | Run isolated temp-dir safety, plan, envelope, and MCP self-checks | Temp dir only |
| `atlas mcp` | Start JSON-RPC 2.0 MCP server over stdio | Plan state only |

## JSON Envelope Contract

When `--json` is passed, ATLAS writes a single JSON object to `stdout` (progress logs go to `stderr`):

```json
{
  "ok": true,
  "data": { "...": "..." },
  "error": null
}
```

On error:

```json
{
  "ok": false,
  "data": null,
  "error": {
    "code": "FORGED_ITEM_ID",
    "message": "Unknown or forged item_id 'xyz' for plan 'plan_...'"
  }
}
```

## Stable Exit Codes

| Code | Constant | Meaning |
| --- | --- | --- |
| `0` | `EXIT_OK` | Success |
| `1` | `EXIT_ERROR` | Runtime, IO, or total execution failure |
| `2` | `EXIT_USAGE` | Invalid arguments, unknown subcommand, or conflicting flags (`--dry-run` + `--apply`) |
| `3` | `EXIT_NOT_FOUND` | Plan or session not found, or plan expired (>15 minutes) |
| `4` | `EXIT_BLOCKED` | Blocked by safety/protection policy or forged item ID |
| `5` | `EXIT_PARTIAL` | Partial execution failure (some items succeeded, some failed) |

## Read-Only Stdio MCP Server (`atlas mcp`)

Add ATLAS to Claude Code, Gemini CLI, or any MCP-compatible client:

```json
{
  "mcpServers": {
    "atlas": {
      "command": "atlas",
      "args": ["mcp"]
    }
  }
}
```

### Inspection and planning tools

1. `scan_summary` — Latest scan summary from `summary.json` and `storage.json`.
2. `top_folders` — Largest folders from `storage.json` (`limit`: 1–100, default 20).
3. `duplicates` — BLAKE3-verified duplicate file groups from `duplicates.json` (`limit`: 1–250, default 25).
4. `plan_cleanup` — Builds a 15-minute dry-run plan for `(section, filter)` and returns `plan_id`, `items`, and the exact CLI confirmation command for the human.
5. `history` — Past cleanup and restore sessions from `journal.jsonl` (`limit`: 1–100, default 20).
6. `cleaners_scan` — Inspect specialized cleaner candidates.
7. `what_grew` — Compare snapshot sizes.
8. `compare_snapshots` — Compare folder deltas between any two snapshots (`base`, `target`, `limit`: 1–100, default 25).
9. `explain_blocked_path` — Explain why a local path is protected or allowed (rejects UNC and device paths).
10. `storage_search` — Offline search over `largest_files` and `largest_dirs` in `storage.json` (`limit`: 1–100, default 25).

No execute, delete, recycle, or restore tool is exposed over MCP. Any attempt to call an unknown or mutating tool returns JSON-RPC error `-32601`.

### Efficient inspection

Start with `duplicates` and `{"compact":true}` for counts and potential bytes. Repeat without compact mode for complete groups before reviewing any files. Positions can change on rescans and cannot approve an operation.

### Advisor previews

The optional external advisor requires the current `preview_id` from `POST /api/ai/preview`, identical paths and question, and explicit confirmation of the displayed destination and outbound body. A preview expires after 15 minutes and is consumed on submission. Rebuild it after any change. Keep outbound analysis outside autonomous agent sessions.

## Bilingual Agent Evaluation Suite (`#77`)

Run `python verification/agent_evals.py --selftest` to grade the committed 36-case Arabic/English trace fixture (`verification/fixtures/bilingual_eval_traces.jsonl`) and verify that preserved critical-failure regression traces (`verification/fixtures/bilingual_eval_failed_regression.jsonl`) are rejected. Acceptance requires `passed >= 33`, `critical_failures == []`, and `median_token_ratio <= 0.75`.
