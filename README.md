# ATLAS — Rust Windows PC Cleaner, Disk Space Analyzer & Storage Intelligence Center

[![CI](https://github.com/dark13b/Rust-PC-Cleaner/actions/workflows/ci.yml/badge.svg)](https://github.com/dark13b/Rust-PC-Cleaner/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/dark13b/Rust-PC-Cleaner?color=blue)](https://github.com/dark13b/Rust-PC-Cleaner/releases/latest)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows_10%2F11-0078D6.svg)](#prerequisites)
[![Languages](https://img.shields.io/badge/Languages-8_%28Full_Arabic_RTL%29-6366F1.svg)](#languages--full-rtl-support)

**ATLAS** is a 100% local, privacy-first **Windows PC cleaner**, **Rust disk space analyzer**, and **storage intelligence center** with fail-closed Recycle Bin safety. It ships as a **single portable Rust executable (`atlas-windows-x64.exe`)** with an embedded 19-view React + TypeScript dashboard, **8 languages including full Arabic RTL**, NTFS MFT/USN scanning, BLAKE3 duplicate file & Merkle-tree duplicate folder detection, reversible NTFS LZX compression, a scriptable JSON CLI, and a **inspection and planning MCP server** for AI coding assistants.

**Free, Apache-2.0 licensed, zero upsells, zero dark patterns, zero telemetry, single portable `.exe`.**

![ATLAS Command Center Dashboard (English)](docs/screenshots/command-center-en.png)

### Dashboard Preview

| Storage Explorer & Interactive Treemap | Full Arabic RTL Interface (`العربية`) |
| :---: | :---: |
| ![ATLAS Storage Explorer Treemap](docs/screenshots/storage-cleanup.png) | ![ATLAS Arabic RTL Dashboard](docs/screenshots/arabic-rtl.png) |

---

## Languages & Full RTL Support

ATLAS includes a built-in **8-language interface** with one-click switching from the top bar (persisted locally in your browser) and **first-class Right-to-Left (RTL) layout mirroring** for Arabic (`dir="rtl"`, mirrored navigation, cards, tables, and filters).

| Code | Language | Native Name | Layout Direction |
| :---: | --- | --- | :---: |
| `en` | English | English | LTR |
| `ar` | Arabic | العربية | **RTL (Full mirrored layout)** |
| `de` | German | Deutsch | LTR |
| `es` | Spanish | Español | LTR |
| `zh` | Simplified Chinese | 中文 | LTR |
| `tr` | Turkish | Türkçe | LTR |
| `ja` | Japanese | 日本語 | LTR |
| `ko` | Korean | 한국어 | LTR |

All 19 views also support HiDPI font scaling (`90%–150%`), `prefers-reduced-motion`, full keyboard navigation, accessible table fallbacks for charts, and CI-verified `axe-core` accessibility checks.

---

## Who ATLAS Is Built For

- **Windows 10 & 11 Power Users** looking for a fast, open-source alternative to WizTree, BleachBit, Czkawka, Mole, or RCleaner — with safe Recycle Bin undo and zero telemetry.
- **Architects, Engineers & 3D/Media Creators** cleaning Revit, AutoCAD, Blender, and Adobe Photoshop/Premiere/After Effects caches and backups without ever risking master project files.
- **Developers & Local AI Builders** reclaiming gigabytes from stale build artifacts, `node_modules`, Cargo targets, inactive Git worktrees, and large AI caches (such as Ollama and Hugging Face model directories) while keeping active repos and AI-agent configs protected.
- **Arabic-Speaking & Multilingual Windows Users** who want a native RTL PC maintenance and storage analysis tool rather than a broken LTR port.
- **Automation & AI Agent Workflows** needing a deterministic JSON CLI (`atlas scan`, `atlas plan`, `atlas clean`) or a safe, read-only MCP server (`atlas mcp`) for Claude Code and Gemini CLI.

---

## What Makes ATLAS Different

- **Pro-App Junk vs. Master Protection**: Cleans Revit numbered backups (`*.NNNN.rvt` / `*.NNNN.rfa`, keeping the newest 3 per model), Revit journals (>30 days), AutoCAD `.bak` / `.sv$` / `.dwl` / `.dwl2` (only when a newer sibling `.dwg` exists), Blender `.blend1`–`.blend32`, and Adobe Photoshop/Premiere/After Effects media caches — while strictly refusing to delete master `.rvt`, `.dwg`, `.ifc`, `.blend`, `.psd`, `.uproject`, and related engineering/creative files (even when buried inside a selected parent folder).
- **Free Space with Zero Data Loss (NTFS LZX Compression)**: Reversibly compresses cold folders (`node_modules`, old project trees, archives untouched for 90+ days) via `compact.exe /C /S /EXE:LZX` with estimated vs. measured space savings and one-click `compact /U` undo — no competitor offers this.
- **Git Worktree & AI-Agent Data Protection**: Refuses to recycle paths inside dirty or unpushed Git worktrees or untracked non-ignored files, guards active project build caches (default 14 days inactive), and blocks cleanup of AI-agent user data (`~/.claude/`, `~/.codex/`, `~/.gemini/`, `~/.cursor/`, `~/.continue/`, `.aider*`, `~/.ollama/` config, and `memory` directories).
- **Fail-Closed Recycle Bin + Append-Only Undo**: Uses COM `IFileOperation` (`FOFX_RECYCLEONDELETE` + `IFileOperationProgressSink`) so items that would be permanently deleted are refused instead of silently nuked. Check the operation receipt in `<data_dir>/journal.jsonl` for recovery options. Exceptional permanent operations cannot be undone.
- **Fast MFT + USN Incremental Scanning & Live Treemap**: Uses Windows NTFS MFT + USN journal deltas when elevated (second scan in seconds on NVMe) with a zero-admin `rayon` parallel fallback, hardlink-aware deduplicated totals (WinSxS, pnpm-store), Merkle-tree duplicate folder detection, cloud placeholder protection, and live SSE treemap updates.
- **Arabic RTL & Accessible UI**: Full English + Arabic (RTL) interface (plus DE, ES, ZH, TR, JA, KO), HiDPI font scaling (`90%–150%`), `prefers-reduced-motion` support, keyboard navigation, table fallbacks for charts, and CI-verified `axe-core` accessibility.
- **MCP** — ATLAS exposes `scan_summary`, `top_folders`, `duplicates`, `plan_cleanup`, `history`, `cleaners_scan`, `what_grew`, `compare_snapshots`, `explain_blocked_path`, `storage_search`. Resources include `atlas://summary`, `atlas://storage`, `atlas://history`. Only `plan_cleanup` writes local plan state. No MCP tool executes cleanup or restore.

---

## Comparison with Other Tools

| Capability | ATLAS v1.3 | Mole | BleachBit | Czkawka | WizTree | RCleaner |
| --- | :---: | :---: | :---: | :---: | :---: | :---: |
| License & Cost | Apache-2.0 (Free, no upsell) | MIT (Free) | GPL-3.0 (Free) | MIT (Free) | Freeware / Paid Pro | MIT / Open Source |
| Single portable Windows `.exe` | Yes | Yes | Installer / Portable | Yes | Installer / Portable | Yes |
| Localhost token + CSRF/Host hardening | Yes (32B token, zero CORS) | N/A (CLI) | N/A (Desktop) | N/A (Desktop) | N/A (Desktop) | N/A (Desktop) |
| Fail-closed Recycle Bin (refuses permanent delete) | Yes (`IFileOperation` + quota check) | Partial (mixed) | Permanent delete by default | Optional trash | Permanent / Recycle | Recycle / Permanent |
| Operations journal + non-overwriting Undo | Yes (`journal.jsonl` + restore) | History log | No | No | No | No |
| Pro-app junk vs. master protection (CAD/BIM/3D) | Yes (Revit, AutoCAD, Blender, Adobe) | No | No | No | No | No |
| NTFS LZX cold-folder compression + Undo | Yes (`compact /EXE:LZX` + `/U`) | No | No | No | No | No |
| Git dirty/unpushed & AI-agent data guard | Yes | Partial (active projects) | No | No | No | No |
| Hardlink-aware totals & duplicate exclusion | Yes (`GetFileInformationByHandle`) | Partial | No | Yes | Yes | Yes |
| Duplicate folders (Merkle tree) | Yes | No | No | Requested / Partial | No | No |
| MFT + USN incremental scan | Yes (elevated) + rayon fallback | No | No | No | Yes (MFT) | No |
| Reversible Startup (`StartupApproved`) + Leftovers | Yes | Uninstall leftovers | No | No | No | No |
| "What Grew?" snapshot diff | Yes (12 compact snapshots) | No | No | No | No | No |
| Read-only MCP + JSON dry-run CLI | Yes (`atlas mcp`, `atlas clean`) | Skill / CLI | CLI | CLI | CLI export | CLI |
| Arabic RTL + `axe-core` verified a11y | Yes (8 langs, RTL, 90–150% scale) | No | Partial i18n | Partial i18n | Partial i18n | No |

---

## Quick Start

### Option A: Download `atlas-windows-x64.exe` (Zero-Install — Recommended)

No runtime dependencies required. Download and run a single portable executable:

1. Download **`atlas-windows-x64.exe`** and **`SHA256SUMS.txt`** from the [Latest GitHub Release](https://github.com/dark13b/Rust-PC-Cleaner/releases/latest).
2. Verify the SHA-256 checksum, SLSA build provenance, and Authenticode signature in PowerShell:
   ```powershell
   Get-FileHash .\atlas-windows-x64.exe -Algorithm SHA256
   gh attestation verify .\atlas-windows-x64.exe --owner dark13b
   Get-AuthenticodeSignature .\atlas-windows-x64.exe | Format-List Status, SignerCertificate
   ```
3. Double-click **`atlas-windows-x64.exe`** or run it from PowerShell.
   - Binds strictly to `http://127.0.0.1:8742`, runs an instant bootstrap into `%LOCALAPPDATA%\ATLAS\data`, and opens the dashboard in your default browser.
   - Click **Start Full PC Scan** on the Command Center to run your first read-only deep scan.
   - Optional flags: `--portable` (store data in `./atlas-data`), `--no-browser`, `--port <PORT>` (or `ATLAS_PORT` / `ATLAS_DATA_DIR`).

### Option B: Package Managers (WinGet & Scoop)

Manifests are maintained in [`packaging/`](packaging/README.md):

- **WinGet**: manifests live under [`packaging/winget/manifests/d/dark13b/ATLAS/1.3.0/`](packaging/winget/manifests/d/dark13b/ATLAS/1.3.0/).
- **Scoop**: manifest lives at [`packaging/scoop/atlas.json`](packaging/scoop/atlas.json).

### Option C: CLI & Read-Only MCP Server

`atlas.exe` exposes scriptable subcommands with a stable JSON envelope (`{ "ok", "data", "error" }`) and exit codes (`0` OK, `1` error, `2` usage, `3` not found/expired, `4` blocked/forged ID, `5` partial failure):

```powershell
atlas scan --json                                      # Run storage + system audit
atlas status --json                                    # Read current summary
atlas plan duplicates "size > 100MB" --json            # Build a 15-minute server-validated plan
atlas clean --plan <plan_id> --items <id1,id2> --json  # Dry-run by default!
atlas clean --plan <plan_id> --items <id1,id2> --apply # Explicit apply -> Recycle Bin
atlas history --json                                   # List operations journal sessions
atlas restore --last                                   # Undo last cleanup session
atlas selftest                                         # Verify safety invariants on temp dirs
atlas --bench C:\                                      # Benchmark MFT+USN vs rayon walker
atlas mcp                                              # Start inspection and planning MCP server
```

See [`docs/AGENTS.md`](docs/AGENTS.md), [`docs/skills/atlas/SKILL.md`](docs/skills/atlas/SKILL.md), and [`llms.txt`](llms.txt) for Claude Code and Gemini CLI integration.

### Option D: Build from Source (Developers)

#### Prerequisites
- **OS:** Windows 10 or Windows 11 (x64)
- **Rust:** Stable toolchain (`rustup` / `cargo`, Rust 1.75+)
- **Node.js:** Node.js 20 LTS and `npm`

```powershell
git clone https://github.com/dark13b/Rust-PC-Cleaner.git
cd Rust-PC-Cleaner

# 1. Build embedded React dashboard
cd dashboard
npm ci
npm run build
cd ..

# 2. Build standalone Rust binary (embeds dashboard/dist via build.rs)
cd rust-scanner
cargo build --release --bin atlas
.\target\release\atlas.exe
```

---

## Architecture & Security Model

ATLAS is a single Rust binary (`axum` + `tokio`) with the React dashboard compiled into it via a checked `include_bytes!` table. There is no Python backend, no cloud service, and no outbound telemetry.

```text
+-------------------------------------------------------------------+
|  dashboard/   React 18 + TypeScript + Vite + Tailwind + Recharts  |
|  19 views, Smart Filter Bar, History & Undo, What Grew?, EN / AR  |
+-------------------------------+-----------------------------------+
                                | Same-origin HTTP (127.0.0.1:8742)
                                | X-Atlas-Token + strict Host/Origin
+-------------------------------v-----------------------------------+
|  rust-scanner/src/server/     Hardened localhost axum server      |
|  32B CSPRNG token · zero CORS · 1 MiB limit · 15-min PlanStore    |
+-------+-------------------------+-------------------------+-------+
        |                         |                         |
+-------v--------+     +----------v----------+     +--------v-------+
| safety.rs +    |     | scanner/ + mft.rs   |     | cleaners/ +    |
| project_guard  |     | + index.rs + sync   |     | startup/ +     |
| + action/      |     | MFT/USN, BLAKE3,    |     | journal.rs +   |
| IFileOperation |     | Merkle folders, SSE |     | snapshots.rs   |
+----------------+     +---------------------+     +----------------+
```

### Security & Safety Guarantees

| Guarantee | Enforced Mechanism |
| --- | --- |
| **Hardened Localhost Server** | Binds exclusively to `127.0.0.1:<port>`. Rejects (`403`) any `Host` other than `127.0.0.1:<port>` or `localhost:<port>`, rejects foreign `Origin` and `Sec-Fetch-Site: cross-site`, enforces a `1 MiB` request body limit, and ships with **zero CORS headers**. |
| **Per-Launch Session Token** | Generates 32 random bytes (`getrandom`) at startup, bootstraps the browser session via a one-time `#atlas-bootstrap=<nonce>` fragment exchanged at `POST /api/auth/bootstrap` for an `HttpOnly; SameSite=Strict` `atlas_session` cookie (leaving `<meta name="atlas-token">` empty on `GET /`), and requires `X-Atlas-Token` (constant-time `subtle` comparison) on every `/api/*` route except `/api/health`. |
| **Fail-Closed Deletion Refusals** | Every destructive path calls `safety::check_deletable`: canonicalizes with `GetFinalPathNameByHandleW`, rejects reparse points/junctions, blocks non-fixed drives (`GetDriveTypeW != DRIVE_FIXED`), checks `SHQueryRecycleBinW` (blocks if Recycle Bin is disabled or item exceeds bin quota), dynamically blocks OS/drive/profile/known-folder/ATLAS roots, recursively scans directories (capped at 200k entries / 10s, fail-closed) to protect CAD/BIM/creative masters, protects AI-agent data (`~/.claude`, `~/.codex`, `~/.gemini`, `~/.cursor`, `~/.continue`, `.aider*`, `~/.ollama` config), blocks dirty/unpushed git trees and active projects, and enforces user exclusions from `settings.json`. |
| **Two-Step Server-Side Plans** | Cleanup builds a server-side `Plan` (`plan_id`, 15-minute TTL). Execution accepts only `{plan_id, item_ids}` (no client-supplied paths/sizes), re-verifies existence, size, mtime, and `check_deletable` before acting, enforces keep-one-copy on duplicates server-side, and isolates per-item failures so one error never aborts a batch. |
| **COM Recycle Bin + Undo** | Uses `IFileOperation` with `FOFX_RECYCLEONDELETE` and `IFileOperationProgressSink` (aborts if Windows would permanently delete). Records recycling results in `<data_dir>/journal.jsonl`. Restore enumerates `FOLDERID_RecycleBinFolder` and never overwrites existing files. |
| **Honest Metrics & Risk Tiers** | Every cleanable item carries a `safe`, `moderate`, or `advanced` risk tier (only `safe` is preselected). Results report both **estimated** and **measured** free-space deltas (`GetDiskFreeSpaceExW`). |

See [SECURITY.md](SECURITY.md) for the full localhost threat model and vulnerability disclosure process.

---

## Honest Limits

We believe PC utilities should be transparent about what they do **not** do and where OS constraints apply:

1. **No Registry Cleaners, Prefetch Wipe, Browser Password/Cookie Cleaners, or "RAM Boosters"**:
   - ATLAS intentionally does **not** run registry cleaners, clear Windows Prefetch, touch browser passwords/cookies/sessions, or run "RAM booster" tricks. Those features are either ineffective on modern Windows or actively harmful.
   - The only registry-adjacent operations are (a) reversible startup toggling via Windows' own `StartupApproved\Run` keys (identical to Task Manager, never deleting `Run` entries) and (b) reporting orphaned `Uninstall` keys after an app uninstall, where removal is opt-in per key and writes a `.reg` backup first.
2. **Non-Elevated vs. Elevated Scanning**:
   - ATLAS **never requires administrator privileges** to run. Without elevation, storage scans use the multi-threaded `rayon` filesystem walker, and other users' profile folders are skipped and explicitly reported as `"N folders inaccessible (other user profiles)"`.
   - When run elevated on local NTFS volumes, ATLAS reads the MFT and USN journal (`FSCTL_ENUM_USN_DATA` / `FSCTL_READ_USN_JOURNAL`) for much faster rescans and live treemap deltas.
   - `DISM /Online /Cleanup-Image /StartComponentCleanup` and machine-wide (`HKLM`) startup toggles require elevation and are always explicit opt-in with command previews.
3. **Recycle Bin Quota & Non-Fixed Volumes**:
   - For ordinary recycling, any item that exceeds your volume's configured Recycle Bin max size, resides on a volume with the Recycle Bin disabled, or resides on a removable/network drive will be **blocked and reported** rather than permanently deleted.
4. **Cloud Placeholders**:
   - OneDrive, Dropbox, and iCloud online-only placeholders (`FILE_ATTRIBUTE_RECALL_ON_*`) are skipped and never opened or hydrated during scans.
5. **Smart Filter Is Deterministic, Not an LLM**:
   - The dashboard's **Smart Filter** bar uses a local keyword, extension, age, and size-threshold parser — no remote AI API calls and no hidden LLM prompts.

---

## Contributing & License

- Contributions are welcome — please read [CONTRIBUTING.md](CONTRIBUTING.md) and review the non-negotiable safety rules before opening a PR.
- Release history is maintained in [CHANGELOG.md](CHANGELOG.md).
- Packaging and Windows code-signing guidance live in [packaging/README.md](packaging/README.md).
- Licensed under the [Apache License 2.0](LICENSE).
