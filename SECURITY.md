# Security Policy

## Supported Versions

| Version | Supported          |
| ------- | ------------------ |
| 1.2.x   | Yes                |
| 1.1.x   | Security fixes only|
| 1.0.x   | No                 |

---

## Localhost Threat Model & Mitigations

ATLAS runs a local HTTP server (`127.0.0.1:<port>`, default `8742`) that serves the embedded React dashboard and executes local filesystem operations. Even though it binds only to loopback, a browser running on the same machine can be coerced by malicious websites into making requests to `127.0.0.1`. ATLAS explicitly models and mitigates the following threats:

### 1. Drive-By Websites, CSRF & Cross-Site Requests
- **Threat**: A malicious website opened in another browser tab sends `fetch()` or form `POST` requests to `http://127.0.0.1:8742/api/recycle`, `/api/inspect-path`, or `/api/open-folder`.
- **Mitigations (`rust-scanner/src/server.rs`)**:
  - **Zero CORS**: `CorsLayer` is completely absent; no `Access-Control-Allow-Origin` header is ever emitted.
  - **Per-Launch Session Token (`X-Atlas-Token`)**: On startup, ATLAS generates 32 random bytes from the OS CSPRNG (`getrandom`), hex-encodes them, and injects `<meta name="atlas-token" content="...">` into served `index.html`. Every `/api/*` route except `/api/health` requires a matching `X-Atlas-Token` header verified in constant time (`subtle::ConstantTimeEq`).
  - **Origin & Fetch-Metadata Enforcement**: Every non-`GET` request whose `Origin` header is present must match `http://127.0.0.1:<port>` or `http://localhost:<port>`; otherwise it is rejected with `403 Forbidden`. Any request with `Sec-Fetch-Site: cross-site` is rejected with `403 Forbidden`.

### 2. DNS Rebinding
- **Threat**: An attacker-controlled domain (`evil.example`) resolves first to an attacker IP, then rebinds to `127.0.0.1`, attempting to read `/api/bundle` or execute actions under `Host: evil.example:8742`.
- **Mitigation**: Middleware rejects (`403 Forbidden`) every request whose `Host` header is not strictly `127.0.0.1:<port>` or `localhost:<port>`.

### 3. Oversized Request Payloads
- **Threat**: Memory exhaustion via huge JSON bodies posted to local endpoints.
- **Mitigation**: `DefaultBodyLimit::max(1024 * 1024)` enforces a strict **1 MiB** body size cap across the router.

### 4. Forged Client Payloads & TOCTOU Races
- **Threat**: A compromised client submits arbitrary paths, forged sizes, or stale targets that changed between preview and execution (e.g., replaced with a symlink/junction or modified into a sensitive file).
- **Mitigations (`rust-scanner/src/action.rs`, `rust-scanner/src/safety.rs`)**:
  - **Server-Side Plans**: Preview endpoints store plans in `AppState::plans` (`PlanStore`) with a **15-minute TTL** and return `plan_id` + `item_ids`. Execution endpoints accept only `{plan_id, item_ids}` and never trust client-supplied paths, kinds, or sizes.
  - **Execution-Time Re-Validation**: Immediately before acting on each item, the server re-checks that the path still exists, its size and `mtime` match the planned snapshot, and `safety::check_deletable` still passes.
  - **Allowlisted Cache Targets**: Cache cleanup runs only against a server-side allowlist of known cache directories.
  - **Duplicate Keep-One-Copy Invariant**: `/api/recycle` for duplicate groups enforces server-side that at least one verified copy remains on disk.

### 5. Silent Permanent-Delete Footguns & Path Traversal
- **Threat**: Legacy `SHFileOperationW` with `FOF_ALLOWUNDO | FOF_NOCONFIRMATION` silently permanently deletes files when an item exceeds the Recycle Bin quota, resides on a removable/network drive, or when the Recycle Bin is disabled. Directory junctions or `..` segments could escape into protected directories.
- **Mitigations (`rust-scanner/src/safety.rs`, `rust-scanner/src/action.rs`)**:
  - **COM `IFileOperation` + Progress Sink**: Replaced `SHFileOperationW` with COM `IFileOperation` using `FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_SILENT` and a custom `IFileOperationProgressSink` that aborts if Windows attempts a permanent delete. Post-operation verification confirms the item is gone from its original path and present in the Recycle Bin.
  - **Preflight Checks (`check_deletable`)**:
    - Canonicalizes paths via `GetFinalPathNameByHandleW` (resolves `..`, 8.3 short names, and mount paths) and rejects reparse points/junctions.
    - Blocks any volume where `GetDriveTypeW != DRIVE_FIXED`.
    - Queries `SHQueryRecycleBinW` and blocks when the Recycle Bin is disabled or the item's size exceeds the volume's bin quota.
    - Dynamically builds protected roots from `%SystemRoot%`, `%ProgramFiles%`, `%ProgramFiles(x86)%`, `%ProgramData%`, every drive root, `\Users`, `\Users\Public`, every user profile root, known folder roots (`Desktop`, `Documents`, `Downloads`, `Pictures`, `Videos`, `Music`, `OneDrive` — protecting the roots while allowing children), `%LOCALAPPDATA%` / `%APPDATA%` roots, and the ATLAS data directory.
    - Protects CAD/BIM/creative master extensions (`.dwg`, `.dxf`, `.rvt`, `.rfa`, `.rte`, `.ifc`, `.edb`, `.blend`, `.uproject`, `.psd`, `.psb`, `.ai`, `.indd`, `.prproj`, `.aep`, `.drp`, `.fig`, `.skp`, `.3dm`, `.max`, `.c4d`, etc.) both on direct targets and via a bounded recursive directory walk (200,000 entries / 10 seconds, **fail-closed** if exceeded). Only explicit pro-app backup patterns (e.g., `*.NNNN.rvt`, AutoCAD `.bak`/`.sv$`/`.dwl`/`.dwl2` with newer sibling `.dwg`, Blender `.blend1`–`.blend32`) are exempted.
    - Protects AI-agent user data (`~/.claude/`, `~/.codex/`, `~/.gemini/`, `~/.cursor/`, `~/.continue/`, `.aider*`, `~/.ollama/` config, and `memory` subdirectories), allowing only explicit `cache`, `logs`, or `temp` subdirectories as `moderate`.
    - Enforces `project_guard.rs` (blocks dirty/unpushed Git worktrees, untracked non-ignored files, and active project build caches younger than the configured inactivity threshold) and user-defined exclusions in `<data_dir>/settings.json`.

### 6. Command & Argument Injection
- **Threat**: Crafted folder names starting with `-` passed to `git worktree remove` or silent uninstall flags hiding destructive uninstallers.
- **Mitigations**:
  - Worktree removal validates `wt_path` as an exact absolute path reported by `git worktree list --porcelain` for that repository and runs `git worktree remove` **without** `--force`.
  - Application uninstall strips silent flags (`/S`, `/SILENT`, `/VERYSILENT`, `/qn`, `/quiet`, etc.) so the native uninstaller UI is always visible to the user.

### 7. AI Agent / MCP Safety Boundary
- **Threat**: An autonomous AI agent invokes cleanup tools without human review.
- **Mitigations (`rust-scanner/src/cli.rs`)**:
  - `atlas mcp` exposes **only 5 read-only tools** (`scan_summary`, `top_folders`, `duplicates`, `plan_cleanup`, `history`). There is no execute, delete, or restore tool over MCP.
  - `atlas clean --plan <id> --items <ids>` is **dry-run by default**; `--apply` is required to move items to the Recycle Bin.

### 8. Privacy & Distribution Integrity
- **Zero Telemetry**: ATLAS makes no outbound network requests and collects no analytics. Local audit datasets (`data/`, `reports/`, `snapshots/`, `journal.jsonl`) stay on disk and are gitignored.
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
