# Contributing to ATLAS

Contributions from humans and AI coding agents are welcome under the same quality, safety, and honesty bar. Keep changes focused, verifiable, and safe by default.

## Prerequisites & Local Setup

- **OS:** Windows 10 or Windows 11 (x64)
- **Rust:** Stable toolchain (`rustup` / `cargo`)
- **Node.js:** Node.js 20 LTS (`npm`)

ATLAS is a single pure-Rust binary (`atlas.exe`) that embeds `dashboard/dist` via a checked `include_bytes!` table.

```powershell
# 1. Build the embedded dashboard first
cd dashboard
npm ci
npm run build
cd ..

# 2. Build standalone atlas.exe
cd rust-scanner
cargo build --release --bin atlas
cd ..
```

For hot-reload frontend development against the local Rust API server:

```powershell
# Terminal 1 — Rust API server on 127.0.0.1:8742
.\rust-scanner\target\release\atlas.exe --no-browser

# Terminal 2 — Vite dev server on 127.0.0.1:5173
cd dashboard
npm run dev
```

## Pick & Claim, Scope, and Review Cost

1. **Pick & Claim before coding:** Comment on an open issue to claim it before starting work so contributors do not duplicate PRs. For substantial new work, open an issue first to align on scope.
2. **One concern per PR:** Keep each PR focused on a single bug fix, feature, refactor, or doc update.
3. **Branch naming:** Branch from `main` using `feat/`, `fix/`, `docs/`, `test/`, `refactor/`, or `chore/` prefixes.
4. **Justify review & maintenance cost:** Every PR must earn its maintenance footprint. Bundle minor cosmetic or typo fixes with substantive work, or collect them into a single issue rather than opening drive-by one-line PRs.

## Human & AI Coding Agent Parity

Human contributors and AI coding agents are held to identical standards:

- Read [docs/AGENTS.md](docs/AGENTS.md) and [llms.txt](llms.txt) before using or modifying the CLI, JSON envelopes, exit codes, or read-only MCP surface.
- Every bug fix must include a regression test that fails before the fix and passes after.
- Report honestly what you actually ran and what you did not or could not verify. Never claim a check passed unless you ran it on the final diff.

## Verification Gates & Unavailable Coverage

Run the checks relevant to your changes locally before opening a PR:

```powershell
# Rust formatting, lints, and unit/integration tests (in rust-scanner/)
cd rust-scanner
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cd ..

# Dashboard type-check, build, and axe-core accessibility suite (in dashboard/)
cd dashboard
npm ci
npm run build
npm run test:a11y
cd ..

# Standalone binary self-test (isolated temp-dir safety, plan, envelope, and MCP checks)
.\rust-scanner\target\release\atlas.exe selftest
```

- **Touching `rust-scanner/src/server.rs`:** Also run localhost security probes verifying `403` on foreign `Host`, foreign `Origin`, `Sec-Fetch-Site: cross-site`, and missing/invalid `X-Atlas-Token`, plus zero `Access-Control-Allow-Origin` headers.
- **Unavailable / untested coverage:** If any check cannot be executed in your environment (for example, elevated NTFS MFT/USN paths on a non-elevated shell, or Windows COM paths on a non-Windows host), explicitly list it under **Unavailable / Untested Coverage** in the PR description.

## Temp-Dir Test Hygiene & Non-Negotiable Safety Rules

PRs that weaken any of these invariants will be rejected:

1. **Recycle Bin only (`IFileOperation`):** Deletions must route through COM `IFileOperation` with `FOFX_RECYCLEONDELETE` and the abort-on-permanent-delete progress sink. Never introduce permanent deletion (`remove_file`, `remove_dir_all`, `Remove-Item -Force`, etc.) for user files.
2. **Two-step server-side plans with TOCTOU validation:** Preview creates a server-side `plan_id` (15-minute TTL). Execution accepts only `{plan_id, item_ids}` (never client-supplied paths or sizes), re-validates existence, size, `mtime`, and `safety::check_deletable` before acting, and enforces duplicate keep-one-copy server-side.
3. **Fail-closed `safety.rs`:** Preserve canonicalization, reparse-point/junction rejection, fixed-drive and Recycle Bin quota checks, protected OS/drive/profile/known-folder/ATLAS roots, recursive CAD/BIM/creative master protection, AI-agent data protection (`~/.claude/`, `~/.codex/`, `~/.gemini/`, `~/.cursor/`, `~/.continue/`, `.aider*`, `~/.ollama/`), and `project_guard.rs` (dirty/unpushed Git worktrees and active project caches).
4. **Hardened localhost server:** Bind strictly to `127.0.0.1` with per-launch `X-Atlas-Token`, strict `Host` / `Origin` / `Sec-Fetch-Site` enforcement, 1 MiB body cap, and zero CORS headers.
5. **Zero telemetry & zero personal data in Git:** Never add outbound network/telemetry calls, and never commit `data/`, `reports/`, `snapshots/`, `journal.jsonl`, `*.db`, credentials, local user paths, or machine names.
6. **Temp-dir-only tests:** All automated tests must operate exclusively inside isolated temporary directories (e.g., `tempfile::tempdir()`) and clean up after themselves — never mutate live user directories or real projects.

## i18n & RTL

- Any new or changed UI string must ship with both **English (`en`)** and **Arabic (`ar`)** translations in the same PR.
- Layout changes must work cleanly in **RTL (`dir="rtl"`)**, support HiDPI scaling, and pass `npm run test:a11y`.

## Security Disclosures

Do not report security vulnerabilities in public issues or pull requests. Follow the private disclosure process in [SECURITY.md](SECURITY.md).
