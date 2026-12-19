---
name: atlas
description: Audit Windows disk usage, inspect duplicates, and draft safe dry-run cleanup plans using ATLAS CLI or its inspection and planning MCP server. Never runs destructive actions without explicit human confirmation.
---

# ATLAS Safe Cleanup Skill (Dry-Run -> Human Confirm)

Use this skill whenever the user asks to analyze disk space, find large folders or duplicate files, inspect cleanup history, or prepare a safe Windows cleanup with ATLAS (`atlas`).

## Strict Rules

1. **Never pass `--apply` on your own.** Agents may only inspect, scan, plan, and run dry-run previews. Only the human may execute `atlas clean --plan <id> --items <ids> --apply` or confirm inside the ATLAS dashboard.
2. ATLAS exposes `scan_summary`, `top_folders`, `duplicates`, `plan_cleanup`, `history`, `cleaners_scan`, `what_grew`, `compare_snapshots`, `explain_blocked_path`, `storage_search`. Resources include `atlas://summary`, `atlas://storage`, `atlas://history`. Only `plan_cleanup` writes local plan state. No MCP tool executes cleanup or restore.
3. **Never bypass ATLAS safety guards** or suggest `rm -rf` / `Remove-Item` as a workaround for blocked items. If ATLAS blocks an item, report its `blocked_reason` directly to the user.

## Workflow

### 1. Check Status & Audit Disk
- CLI:
  ```powershell
  atlas status --json
  ```
- Or via MCP: call `scan_summary`, `top_folders`, and `duplicates`.
- If no recent storage scan exists, ask the user or run:
  ```powershell
  atlas scan --category storage --json
  ```

### 2. Build a Cleanup Plan (15-Minute TTL)
- CLI:
  ```powershell
  atlas plan duplicates "older than 30 days" --json
  ```
- Or via MCP: call `plan_cleanup` with `{ "section": "duplicates", "filter": "older than 30 days" }`.
- Parse the returned JSON envelope `{ "ok": true, "data": { "plan_id": "...", "items": [...] }, "error": null }`.

### 3. Dry-Run Preview (Default)
- Verify the candidate item IDs without touching any files:
  ```powershell
  atlas clean --plan <plan_id> --items <id1,id2> --json
  ```
- Confirm `data.dry_run === true` and `data.applied === false`.

### 4. Present to Human for Confirmation
Show the user:
- The `plan_id` (note: expires in 15 minutes)
- Each candidate item's `id`, `target`, `size_mb`, `risk` (`safe` / `moderate` / `advanced`), and any `blocked_reason`
- The exact command for the user to run if they approve:
  ```powershell
  atlas clean --plan <plan_id> --items <id1,id2> --apply
  ```
- Mention that all recycled items are logged in `journal.jsonl` and can be undone via `atlas restore --last`.

## Exit Codes Reference

- `0`: Success
- `1`: Runtime or execution error
- `2`: Invalid CLI usage or conflicting flags
- `3`: Plan/session not found or expired
- `4`: Blocked by safety policy or forged item ID
- `5`: Partial failure (some items succeeded, some failed)

## Bilingual Evaluation Gate

Before changing agent workflows or MCP output shapes, run `python verification/agent_evals.py --selftest` against the 36-case Arabic/English fixture in `verification/fixtures/bilingual_eval_traces.jsonl` (`passed >= 33`, `0` critical failures, `median_token_ratio <= 0.75`).
