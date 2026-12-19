# Security Policy

## Supported Versions

| Version | Supported          |
| ------- | ------------------ |
| 1.3.x   | Yes                |
| 1.2.x   | Security fixes only|
| <= 1.1  | No                 |

---

## Localhost Threat Model & Mitigations

ATLAS runs a local HTTP server (`127.0.0.1:<port>`, default `8742`) that serves the embedded React dashboard and executes local filesystem operations. Even though it binds only to loopback, both malicious websites in a browser and unprivileged local processes on the same machine are treated as untrusted threats. ATLAS explicitly models and mitigates the following threats:

### 1. Drive-By Websites, Local Token Theft, CSRF & Cross-Origin Requests
- **Threat**: A malicious website opened in another browser tab sends `fetch()` or form `POST` requests to `http://127.0.0.1:8742/api/...`, or an unprivileged local process probes `GET http://127.0.0.1:8742/` to harvest a session token.
- **Mitigations (`rust-scanner/src/server/middleware.rs`, `rust-scanner/src/server/spa.rs`, `rust-scanner/src/bin/atlas.rs`)**:
  - **Zero CORS**: `CorsLayer` is completely absent; no `Access-Control-Allow-Origin` header is ever emitted.
  - **One-Time Authenticated Bootstrap + `HttpOnly` Session Cookie**: Unauthenticated `GET /` responses NEVER disclose the session token (`<meta name="atlas-token" content="" />`). On launch, `atlas.exe` issues a single-use, 120-second CSPRNG bootstrap nonce in the URL fragment (`#atlas-bootstrap=<nonce>`). The dashboard exchanges it once via `POST /api/auth/bootstrap`, which sets `Set-Cookie: atlas_session=<secret>; HttpOnly; SameSite=Strict; Path=/` and returns the in-memory `X-Atlas-Token`. Subsequent reloads authenticate via the `HttpOnly` cookie (`POST /api/auth/session` or cookie-verified `GET /`). Every other `/api/*` route requires `X-Atlas-Token` verified in constant time (`subtle::ConstantTimeEq`).
  - **Port-Squatting Protection (`instance.lock` HMAC Handshake)**: Single-instance detection verifies a DPAPI-protected per-user `instance.lock` secret using a fresh CSPRNG challenge against `/api/health?challenge=...` before focusing an existing port.
  - **Origin & Fetch-Metadata Enforcement**: On `/api/*` routes, any `Sec-Fetch-Site` header other than `same-origin` or `none` (including `cross-site` and `same-site` from other localhost ports) is rejected (`403 Forbidden`). Non-`GET` requests with a foreign `Origin` — or browser API mutations missing `Origin` — are rejected (`403 Forbidden`). All SPA assets enforce `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, and an offline `Content-Security-Policy`.

### 2. DNS Rebinding
- **Threat**: An attacker-controlled domain (`evil.example`) resolves first to an attacker IP, then rebinds to `127.0.0.1`, attempting to read `/api/bundle` or execute actions under `Host: evil.example:8742`.
- **Mitigation**: Middleware rejects (`403 Forbidden`) every request whose `Host` header is not strictly `127.0.0.1:<port>` or `localhost:<port>` (or portless `127.0.0.1`/`localhost` when `--port 80` is configured).

### 3. Oversized Request Payloads & Resource Exhaustion
- **Threat**: Memory exhaustion via huge JSON bodies, unbounded plan creation, SSE flooding, or oversized MCP stdio frames.
- **Mitigations**:
  - `DefaultBodyLimit::max(1024 * 1024)` enforces a strict **1 MiB** HTTP body cap across the router.
  - In-memory `PlanStore` (capped at 64 active plans), persisted CLI/MCP plans (capped at 32 files), SSE streams (semaphore-capped at 16 concurrent connections), live telemetry polling (1s coalescing cache), and MCP stdio lines (`MAX_MCP_LINE_BYTES = 1 MiB`) are all strictly bounded.

### 4. Forged Client Payloads, Replay & TOCTOU Races
- **Threat**: A compromised client submits arbitrary paths, forged sizes, replays an executed plan, tampers with persisted CLI plan files, or swaps targets between preview and execution.
- **Mitigations (`rust-scanner/src/action/`, `rust-scanner/src/cli/plan_store.rs`, `rust-scanner/src/safety.rs`)**:
  - **Single-Use Server-Side Plans**: Preview endpoints store plans in `AppState::plans` (`PlanStore`) with a **15-minute TTL** and return `plan_id` + `item_ids`. Execution endpoints atomically consume the plan (`take_valid`) so each plan executes at most once and never trusts client-supplied paths, kinds, or sizes.
  - **Signed & Single-Use Persisted CLI/MCP Plans**: Persisted plans under `<data_dir>/plans/` carry a DPAPI-protected keyed BLAKE3 MAC (`plan_store.rs`) verified in constant time before dry-run or execution, and are atomically consumed on `atlas clean --apply`.
  - **Execution-Time Re-Validation**: Immediately before acting on each item, ATLAS re-checks `PathEvidence` (volume serial, NTFS file ID, creation/write timestamps, size, and type) and re-runs `safety::check_deletable_with_context`.
  - **Two-Step Danger Mode**: `PUT /api/settings` requires explicit confirmation flags to unlock `danger_mode_enabled` or clear exclusions. Permanent deletion requires `POST /api/danger/plan` followed by `POST /api/danger/delete` with the plan's random per-plan challenge code (never echoed in error responses), `PathEvidence`, and single-use consumption.
  - **Duplicate Keep-One-Copy Invariant**: Duplicate recycle plans enforce server-side that at least one live, independent, verified copy remains on disk.
  - **Explicit Confirmation on Mutating Endpoints**: Startup toggles/undo, application uninstallers, registry removal, Explorer context menu changes, NTFS decompression undo, and Android ADB cleanup all require explicit confirmation.

### 5. Silent Permanent-Delete Footguns, UNC/SMB Leakage & Path Traversal
- **Threat**: Legacy `SHFileOperationW` silently permanently deletes files when an item exceeds Recycle Bin quota; directory junctions or `..` segments could escape into protected directories; UNC paths (`\\server\share`) could leak NTLMv2 credentials or hang threads.
- **Mitigations (`rust-scanner/src/safety.rs`, `rust-scanner/src/server/mod.rs`, `rust-scanner/src/server/routes_system.rs`)**:
  - **COM `IFileOperation` + Progress Sink**: Uses COM `IFileOperation` with `FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT` and a custom `IFileOperationProgressSink` that aborts if Windows attempts a permanent delete.
  - **Local-Drive-Only Path Enforcement**: Path inspection, verification, index children, compression, and open-folder endpoints reject UNC shares (`\\server\share`, `\\?\UNC\...`), Win32 device paths (`\\.\...`, `\\?\Volume...`), control characters, and embedded quotes. Opening files/folders uses native Win32 Shell APIs (`SHOpenFolderAndSelectItems` / `ShellExecuteW` with `"explore"` verb) instead of `explorer.exe` command-line interpolation.
  - **Preflight Checks (`check_deletable`)**:
    - Canonicalizes paths via `GetFinalPathNameByHandleW` and rejects reparse points/junctions (including ancestor reparse points).
    - Blocks any volume where `GetDriveTypeW != DRIVE_FIXED` and blocks items exceeding Recycle Bin quota.
    - Dynamically builds protected roots from `%SystemRoot%`, `%ProgramFiles%`, `%ProgramFiles(x86)%`, `%ProgramData%`, boot/EFI paths (`Boot`, `EFI`, `bootmgr`), every drive root, `\Users`, `\Users\Public`, every user profile root, known folder roots, `%LOCALAPPDATA%` / `%APPDATA%` roots, and the ATLAS data directory.
    - Protects CAD/BIM/creative master extensions (`.dwg`, `.dxf`, `.rvt`, `.rfa`, `.rte`, `.ifc`, `.edb`, `.blend`, `.uproject`, `.psd`, `.psb`, `.ai`, `.indd`, `.prproj`, `.aep`, `.drp`, `.fig`, `.skp`, `.3dm`, `.max`, `.c4d`, etc.) both on direct targets and via a bounded recursive directory walk (**fail-closed** if limits exceeded).
    - Protects AI-agent user data (`~/.claude/`, `~/.codex/`, `~/.gemini/`, `~/.cursor/`, `~/.continue/`, `.aider*`, `~/.ollama/` config, and `memory` subdirectories).
    - Enforces `project_guard.rs` (blocks dirty/unpushed Git repositories/worktrees, untracked/gitignored secrets, and active project build caches) and user-defined exclusions in `<data_dir>/settings.json` (fail-closed on unreadable/corrupt settings).

### 6. Command & Argument Injection
- **Threat**: Crafted folder names starting with `-` passed to Git, silent uninstall flags hiding destructive uninstallers, or elevated execution of user-writable `HKCU` uninstallers.
- **Mitigations**:
  - Worktree removal validates `wt_path` against `git worktree list --porcelain` and uses literal pathspecs without `--force`.
  - Application uninstallers resolve system binaries via `GetSystemDirectoryW`, strip silent/quiet flags (`/S`, `/SILENT`, `/VERYSILENT`, `/qn`, `/quiet`, `/passive`, etc.), reject script/shell interpreters, and de-elevate `HKCU` uninstallers to the interactive medium-integrity Explorer shell token (failing closed when elevated without a medium token).

### 7. AI Agent / MCP Safety Boundary
- **Threat**: An autonomous AI agent invokes cleanup tools without human review.
- **Mitigations (`rust-scanner/src/cli/mcp.rs`, `rust-scanner/src/cli/commands.rs`)**:
  - `atlas mcp` exposes **10 non-destructive tools** (`scan_summary`, `top_folders`, `duplicates`, `plan_cleanup`, `history`, `cleaners_scan`, `what_grew`, `compare_snapshots`, `explain_blocked_path`, `storage_search`) and **3 read-only resources** (`atlas://summary`, `atlas://storage`, `atlas://history`). Only `plan_cleanup` writes a local signed dry-run plan (`readOnlyHint: false`, `destructiveHint: false`); there is no execute, delete, or restore tool over MCP.
  - `atlas clean --plan <id> --items <ids>` is **dry-run by default**; `--apply` is required to move items to the Recycle Bin and atomically consumes the signed plan file.

### 8. Privacy, Optional Outbound Network & Distribution Integrity
- **Zero Telemetry & Opt-In Network Only**: ATLAS collects no telemetry or analytics and makes **zero outbound network calls by default**. The only optional outbound network feature is the strictly opt-in Bring-Your-Own-LLM (BYO-LLM) metadata advisor (`enabled: false` by default), which requires explicit per-request metadata payload preview confirmation before sending filenames/sizes/ages (never file contents) to the user-configured endpoint. API keys are encrypted at rest with Windows DPAPI and cleared if the configured endpoint changes.
- **Local Datasets**: Audit datasets (`data/`, `reports/`, `snapshots/`, `journal.jsonl`) stay on disk and are gitignored.
- **Release Verification & Code Signing**: GitHub Releases publish `SHA256SUMS.txt` and SLSA build provenance attestations (`gh attestation verify atlas-windows-x64.exe --owner dark13b`) alongside `atlas-windows-x64.exe`, with optional SignPath Foundation OSS Authenticode signing (`Get-AuthenticodeSignature atlas-windows-x64.exe`) applied before checksums and attestations are generated. See [`packaging/README.md`](packaging/README.md) for the signing policy and verification steps.

---

## Reporting a Vulnerability

If you discover a security issue — such as a path denylist bypass, localhost CSRF/DNS-rebinding bypass, token leak, command injection, or unintended permanent deletion — please **do not** open a public GitHub issue.

Report it privately through one of these channels:

1. **GitHub Security Advisories (Preferred):**
   Submit a private report at [https://github.com/dark13b/Rust-PC-Cleaner/security/advisories/new](https://github.com/dark13b/Rust-PC-Cleaner/security/advisories/new).
2. **Direct Email:**
   Send details to **hzayni43@gmail.com** with the subject `[ATLAS Security] <short description>`.

Please include:
- A clear description of the vulnerability and its potential impact.
- Reproduction steps or a minimal proof of concept.
- Affected file(s), commit hash, and Windows / Rust version.

We aim to acknowledge reports within **48 hours** and coordinate a fix and disclosure timeline with the reporter.
