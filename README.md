<div align="center">

# ATLAS

### Local-First Windows PC Cleaner, Disk Space Analyzer & Storage Intelligence Center

[![CI](https://github.com/dark13b/Rust-PC-Cleaner/actions/workflows/ci.yml/badge.svg)](https://github.com/dark13b/Rust-PC-Cleaner/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/dark13b/Rust-PC-Cleaner?color=1d4ed8&label=release)](https://github.com/dark13b/Rust-PC-Cleaner/releases/latest)
[![License](https://img.shields.io/badge/license-Apache%202.0-1d4ed8.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D6.svg)](#quick-start)
[![Languages](https://img.shields.io/badge/languages-8%20(Full%20Arabic%20RTL)-0f766e.svg)](#languages--full-rtl-support)
[![Telemetry](https://img.shields.io/badge/telemetry-zero-15803d.svg)](#architecture--security-model)

**100% local · Fail-closed Recycle Bin & Quarantine Vault · Zero upsells · Zero dark patterns · Single portable Rust `.exe`**

[What's New in v1.4](#-whats-new-in-v140--phase-5-qol--100-gpui-parity) · [Screenshots](#-dashboard-preview) · [Comparison](#-comparison-with-other-tools) · [Quick Start](#-quick-start) · [CLI & TUI](#-cli-interactive-tui--mcp-server) · [Security](#-architecture--security-model) · [Honest Limits](#-honest-limits)

</div>

---

**ATLAS** is a privacy-first, open-source **Windows PC cleaner**, **NTFS disk space analyzer**, and **storage intelligence center** built in Rust. It ships as a **single portable executable** with an embedded 20-view React + TypeScript dashboard, an **opt-in native GPU-accelerated Rust desktop app (`desktop-gpui`) at 100% feature parity**, **8 languages including full Arabic RTL**, NTFS MFT/USN incremental scanning, BLAKE3 + byte-for-byte duplicate verification, NTFS Hardlink deduplication, reversible `XPRESS`/`LZX` compression, a keyboard-driven `atlas tui`, a scriptable JSON CLI, and **an inspection and planning MCP server** for AI coding assistants.

![ATLAS Command Center Dashboard (English)](docs/screenshots/command-center-en.png)

---

## 📸 Dashboard Preview

| Plain-Language Space Story & Local Ollama Auditor | Full Arabic RTL Interface (`العربية`) |
| :---: | :---: |
| ![Space Story & Local Ollama Auditor](docs/screenshots/space-story-ollama.png) | ![ATLAS Arabic RTL Dashboard](docs/screenshots/arabic-rtl.png) |

<details>
<summary><b>Explore more v0.1.4 screens</b> — Deep Hygiene Cleaners, Reversible Privacy Blueprints, Quarantine Vault &amp; Storage Explorer</summary>
<br/>

| Deep Hygiene, SQLite VACUUM, VSS/WSL2 &amp; Safe `winapp2.ini` | Reversible Privacy Blueprints (Code Preview + 1-Click Revert) |
| :---: | :---: |
| ![Cleaners & Deep Hygiene](docs/screenshots/cleaners-phase5.png) | ![Reversible Privacy Blueprints](docs/screenshots/privacy-blueprints.png) |

| Same-Volume Quarantine Vault (TTL) &amp; Delete-on-Reboot | Interactive Storage Explorer (Treemap, Sunburst &amp; Flame Graph) |
| :---: | :---: |
| ![Quarantine Vault & Delete-on-Reboot](docs/screenshots/quarantine-vault.png) | ![ATLAS Storage Explorer](docs/screenshots/storage-cleanup.png) |

</details>

---

## What's new in v0.1.612

- **25 Dashboard UX Micro-Interactions**: Added hold-to-confirm guards on Quarantine purge and Delete-on-Reboot, concentric corners, instant warmup tooltips, Dark Mode radial wipe, stage focus, rolling odometer numbers, a 3-layer `ToastStack` preserving Undo, sliding tabs/nav pills, drag-lift Favorites reordering, stacked chips fan-out, contextual row actions, error shake, and BLAKE3 hex verification feedback.
- **Native GPUI Desktop Parity & CI Fix**: Brought native parity to `desktop-gpui` (`concentric_radius`, `HoldConfirmState`, `Cascadia Code` tabular numerics, `ToastQueue` with Undo, `TooltipWarmupState`, copy checkmark swap, and modal backdrop/elevation) and fixed `desktop-gpui` formatting for clean CI and release builds.

## What's new in v0.1.61

- **Minimalist Dashboard Redesign**: Streamlined all 20 dashboard views and Simple Mode with a quieter, high-whitespace layout, one primary action per view, flat surfaces without nested borders or gradients, collapsible filters, and split-pane inspection for Cleaners and Duplicate Finder.
- **Plain-Language Copy & Full 8-Language Parity**: Removed redundant sublabels and clutter, synced tabs and filters to the URL, and verified 100% translation parity across all 8 locales including full Arabic RTL.

## What's new in v0.1.6

Storage scanning is substantially faster across both standard and elevated modes:

- **Elevated scans (Administrator)** now stream the raw NTFS `$MFT` sequentially in 4 MiB chunks with zero per-file Win32 syscalls (falling back cleanly to `FSCTL_ENUM_USN_DATA` when needed), while subsequent rescans continue using incremental USN deltas.
- **Standard scans (non-elevated)** now use Win32 `FindFirstFileExW` (`FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`), skip unnecessary per-file `CreateFileW` handles on small files outside hardlink-heavy trees, combine hardlink + allocated-size lookups into one handle, batch stats per directory/thread, and scan multiple fixed drives concurrently.
- **Duplicate verification** now deduplicates hardlinks up-front using the already-open file handle, reuses thread-local read buffers, and reads `HashCache` concurrently via `RwLock`.
- **Native Desktop Localization**: Fixed reversed Arabic rendering in GPUI on Windows (proper connected RTL shaping across all Arabic views and the language picker) and updated the Simplified Chinese (`zh`) picker label to **`简体中文`**.

## What's new in v0.1.5

The native Windows desktop now starts on systems where v0.1.4 reported a missing `TaskDialogIndirect` entry point. Download the [updated desktop executable](https://github.com/dark13b/Rust-PC-Cleaner/releases/latest/download/atlas-desktop-windows-x64.exe). It requests Windows Common Controls v6 through its embedded manifest. No separate DLL download is required.

## ✨ What's New in v0.1.4 — Phase 5 QoL & 100% GPUI Parity

v0.1.4 adds **15 safe Quality-of-Life engines**, **33 hardened `/api/phase5/*` endpoints**, an anti-slop UI polish pass, and **100% visual & feature parity in the native GPUI desktop client (`desktop-gpui`)** — with **zero new external Rust or npm dependencies**.

| Area | Capabilities |
| :--- | :--- |
| **Zero-Loss Deduplication** | **NTFS Hardlink Deduplication** (`CreateHardLinkW` + 1-click Undo), **Paranoia Byte-for-Byte Proof**, **Merkle-Tree Duplicate Folders**, and **Similar Audio/Music Finder** (keep-at-least-one invariant). |
| **Deep Hygiene & Storage** | **Broken/Corrupt Files & Bad Extensions** magic-byte detector, **Automated Safe `SQLite VACUUM`** (via Windows `winsqlite3.dll`, lock checks, `.atlas-bak` backup & `PRAGMA quick_check`), **VSS Shadow Storage Audit**, **WSL2 `.vhdx` Shrink Workflow**, and **Safe `winapp2.ini` → `rules.d/*.toml` Importer** (rejects all `RegKey*` and auth/system paths). |
| **Smarter Compression** | **Shannon Entropy Estimator** (10 MiB sample predicts savings before compressing) + **`XPRESS4K` / `XPRESS8K` / `XPRESS16K` / `LZX`** selector for both cold folders and Steam/Epic/Xbox games (excluding Anti-Cheat & DirectStorage). |
| **Safety & Recovery** | **Same-Volume Local Quarantine Vault** (atomic `MoveFileExW`, 7/14/30-day TTL, 1-click Restore — solves Recycle Bin quota blocks safely), **Delete-on-Reboot Queue** (strictly gated to locked temp/cache files), **Exportable Recycle-Bin PowerShell Plan (`--export-ps1`)**, and **Explorer Context Menu Lock Inspector (`--check-locks`)**. |
| **System, Privacy & Dev** | **Reversible Privacy Blueprints** (HKCU-only with exact code preview, mandatory `.reg` backup & 1-click Revert), **Real-Time Uninstall Sentinel** (`RegNotifyChangeKeyValue`), **Unified Package Audit + WinGet Bundle Export**, **Portable `atlas-profile.toml`**, **ADB CorpseFinder**, **Flame Graph** disk map, **Plain-Language Space Story**, **Local-Only Ollama Auditor (`127.0.0.1:11434`)**, and **`atlas tui`**. |
| **100% Native GPUI Parity** | `atlas-desktop-windows-x64.exe` (`atlas --gpui`) now mirrors all 5 sidebar groups (13 tabs), all 15 Phase 5 engines directly against `atlas_scanner`, flat `#1D4ED8` Bento styling, Warm Light / Dark / High-Contrast, and all 8 languages with full Arabic RTL. |

See [`docs/PHASE5_QOL_FEATURES_REPORT.md`](docs/PHASE5_QOL_FEATURES_REPORT.md) for the full technical architecture and verification breakdown.

---

## 🎯 Who ATLAS Is Built For

- **Windows 10 & 11 Power Users** who want a fast, transparent, zero-telemetry alternative to WizTree, BleachBit, Czkawka, CompactGUI, and BCUninstaller — with fail-closed Recycle Bin & Quarantine undo.
- **Architects, Engineers & 3D/Media Creators** cleaning Revit (`*.NNNN.rvt` keeping newest 3), AutoCAD (`.bak`/`.sv$`/`.dwl`), Blender (`.blend1`–`.blend32`), Adobe, DaVinci Resolve, Cinema 4D, and Houdini caches while strictly protecting master project files.
- **Developers & Local AI Builders** reclaiming gigabytes from `node_modules`, Cargo targets, Docker/WSL2 `.vhdx` disks, inactive Git worktrees, and local AI model caches (Ollama, Hugging Face, LM Studio, ComfyUI) without touching dirty repos or AI-agent configs (`~/.claude`, `~/.codex`, `~/.gemini`, `~/.cursor`).
- **Arabic-Speaking & Multilingual Users** who want a first-class native RTL PC intelligence center rather than a broken LTR port.
- **Automation & AI Agent Workflows** needing a deterministic JSON CLI, interactive `atlas tui`, or a safe, read-only MCP server (`atlas mcp`).

---

## ⚖️ Comparison with Other Tools

| Capability | ATLAS v1.4 | BleachBit | Czkawka | WizTree | CompactGUI | BCUninstaller |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| License & Cost | Apache-2.0 (Free) | GPL-3.0 | MIT | Freeware / Pro | GPL-3.0 | Apache-2.0 |
| Single portable Windows `.exe` + Native GPUI | **Yes (Both)** | Portable | Yes | Portable | Yes | Portable |
| Fail-closed Recycle Bin + Same-Volume Quarantine TTL | **Yes** | Permanent default | Optional trash | Recycle / Perm | N/A | Recycle / Perm |
| Operations journal + non-overwriting 1-Click Undo | **Yes** | No | No | No | Undo compress | Registry backup |
| Hardlink dedup + Paranoia byte-verify + Similar Audio/Media | **Yes** | No | Yes (Media/HL) | No | No | No |
| Multi-algo `XPRESS`/`LZX` + Shannon Entropy Estimator | **Yes** | No | No | No | Yes | No |
| Safe `SQLite VACUUM` + `winapp2.ini` safety-gated importer | **Yes** | Yes | No | No | No | No |
| Pro-app CAD/BIM/3D master protection + Git/AI-agent guards | **Yes** | No | No | No | No | No |
| MFT + USN incremental scan + Treemap/Sunburst/Flame Graph | **Yes** | No | No | MFT + Treemap | No | No |
| Reversible Privacy Blueprints + Uninstall Sentinel | **Yes** | No | No | No | No | Leftover scan |
| Interactive `atlas tui`, JSON CLI & Read-Only MCP server | **Yes** | CLI | CLI | CLI export | CLI | CLI |
| 8 languages + Full Arabic RTL + `axe-core` verified a11y | **Yes** | Partial | Partial | Partial | No | Partial |

---

## 🚀 Quick Start

### Three Ways to Run ATLAS

| Binary | Experience | Best For |
| :--- | :--- | :--- |
| **`atlas-gui-windows-x64.exe`** | Console-free launcher. Keep it beside `atlas-windows-x64.exe` | Daily Windows desktop use (Recommended) |
| **`atlas-desktop-windows-x64.exe`** | Native GPU-accelerated Rust UI (`desktop-gpui`) at 100% parity (`atlas --gpui`) | Zero-browser-overhead native performance |
| **`atlas-windows-x64.exe`** | Portable server + JSON CLI + `atlas tui` + `atlas mcp` | Power users, scripts, CI & AI agents |

### Option A: Zero-Install Release Binary (Recommended)

**Updating from 1.x?** This release uses the version number `0.1.612`. Version checks treat it as older than 1.x. Download the Windows binaries manually and keep matching files together in a new folder.

1. Download **`atlas-windows-x64.exe`** (plus optional **`atlas-gui-windows-x64.exe`** / **`atlas-desktop-windows-x64.exe`**) and **`SHA256SUMS.txt`** from the [Latest GitHub Release](https://github.com/dark13b/Rust-PC-Cleaner/releases/latest).
2. Verify checksum, SLSA provenance, and signature in PowerShell:
   ```powershell
   Get-FileHash .\atlas-windows-x64.exe -Algorithm SHA256
   gh attestation verify .\atlas-windows-x64.exe --owner dark13b
   Get-AuthenticodeSignature .\atlas-windows-x64.exe | Format-List Status, SignerCertificate
   ```
3. Double-click **`atlas-gui-windows-x64.exe`** (or run `.\atlas-windows-x64.exe`).
   - Binds strictly to `http://127.0.0.1:8742`, bootstraps into `%LOCALAPPDATA%\ATLAS\data`, and opens the dashboard.
   - Useful flags: `--portable` (store data in `./atlas-data`), `--gpui`, `--no-browser`, `--port <PORT>`.

### Option B: Package Managers (WinGet & Scoop)

Manifests are maintained in [`packaging/`](packaging/README.md):
- **WinGet**: [`packaging/winget/manifests/d/dark13b/ATLAS/`](packaging/winget/manifests/d/dark13b/ATLAS/)
- **Scoop**: [`packaging/scoop/atlas.json`](packaging/scoop/atlas.json)

---

## 💻 CLI, Interactive TUI & MCP Server

`atlas.exe` exposes scriptable subcommands with a stable JSON envelope (`{ "ok", "data", "error" }`) and exit codes (`0` OK, `1` error, `2` usage, `3` not found/expired, `4` blocked/forged ID, `5` partial failure):

```powershell
atlas scan --json                                      # Run storage + system audit
atlas status --json                                    # Read current summary
atlas tui C:\                                          # Launch interactive keyboard-driven TUI
atlas plan duplicates "size > 100MB" --json            # Build a 15-minute server-validated plan
atlas plan duplicates "size > 100MB" --export-ps1      # Export auditable Recycle-Bin .ps1 script
atlas clean --plan <plan_id> --items <id1,id2> --json  # Dry-run by default!
atlas clean --plan <plan_id> --items <id1,id2> --apply # Explicit apply -> Recycle Bin
atlas --check-locks C:\path\to\locked.dll              # Inspect processes holding a file lock
atlas history --json                                   # List operations journal sessions
atlas restore --last                                   # Undo last cleanup session
atlas selftest                                         # Verify 16 safety invariants on temp dirs
atlas --bench C:\                                      # Benchmark MFT+USN vs rayon walker
atlas mcp                                              # Start read-only inspection & planning MCP server
```

> **MCP Server (`atlas mcp`)**: ATLAS exposes `scan_summary`, `top_folders`, `duplicates`, `plan_cleanup`, `history`, `cleaners_scan`, `what_grew`, `compare_snapshots`, `explain_blocked_path`, `storage_search`. Resources include `atlas://summary`, `atlas://storage`, `atlas://history`. Only `plan_cleanup` writes local plan state — **no MCP tool executes cleanup or restore**. See [`docs/AGENTS.md`](docs/AGENTS.md), [`docs/skills/atlas/SKILL.md`](docs/skills/atlas/SKILL.md), and [`llms.txt`](llms.txt).

---

## 🌍 Languages & Full RTL Support

<details>
<summary><b>8 built-in languages (1,442 keys each) with full Arabic RTL mirroring</b></summary>
<br/>

One-click language switching in the top bar (synced across both Web Dashboard and Native GPUI) with full Right-to-Left layout mirroring for Arabic (`dir="rtl"`, mirrored navigation, cards, tables, tooltips, and isolated LTR paths/numbers):

| Code | Language | Native Name | Layout Direction |
| :---: | :--- | :--- | :---: |
| `en` | English | English | LTR |
| `ar` | Arabic | العربية | **RTL (Full mirrored layout)** |
| `de` | German | Deutsch | LTR |
| `es` | Spanish | Español | LTR |
| `zh` | Simplified Chinese | 中文 | LTR |
| `tr` | Turkish | Türkçe | LTR |
| `ja` | Japanese | 日本語 | LTR |
| `ko` | Korean | 한국어 | LTR |

All views support Light / Dark / WCAG AAA High-Contrast themes, HiDPI font scaling (`90%–150%`), `prefers-reduced-motion`, full keyboard navigation, accessible table fallbacks for charts, and CI-verified `axe-core` accessibility tests.

</details>

---

## 🛡️ Architecture & Security Model

ATLAS is a single Rust binary (`axum` + `tokio`) with the React dashboard compiled into it via a checked `include_bytes!` table, paired with an optional native GPUI crate (`desktop-gpui`) linking `atlas_scanner` directly. **No Python backend, no cloud service, and zero outbound telemetry.**

```text
+-------------------------------------------------------------------+
|  dashboard/   React 18 + TypeScript + Vite + Tailwind             |
|  20 views · Flame Graph · Space Story · 8 languages + Arabic RTL  |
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
| project_guard  |     | + index.rs + sync   |     | privacy + tui  |
| + action/      |     | MFT/USN, BLAKE3,    |     | + quarantine + |
| IFileOperation |     | Merkle + Audio/Img  |     | journal.jsonl  |
+-------+--------+     +----------+----------+     +--------+-------+
        +-------------------------+-------------------------+
                                  | Direct Rust crate link (zero HTTP)
+---------------------------------v---------------------------------+
|  desktop-gpui/   Native GPU-Accelerated Rust UI (`atlas --gpui`)  |
|  5 groups / 13 tabs · 100% Phase 5 & 8-language RTL parity        |
+-------------------------------------------------------------------+
```

<details>
<summary><b>Full Security &amp; Safety Guarantees</b> (Host/Origin hardening, COM Recycle Bin, TOCTOU PlanStore, Formal Verification)</summary>
<br/>

| Guarantee | Enforced Mechanism |
| :--- | :--- |
| **Hardened Localhost Server** | Binds exclusively to `127.0.0.1:<port>`. Rejects (`403`) any `Host` other than `127.0.0.1:<port>` or `localhost:<port>`, rejects foreign `Origin` and `Sec-Fetch-Site: cross-site`, enforces a `1 MiB` request body limit, and ships with **zero CORS headers**. |
| **Per-Launch Session Token** | Generates 32 random bytes (`getrandom`) at startup, bootstraps the browser session via a one-time `#atlas-bootstrap=<nonce>` fragment exchanged at `POST /api/auth/bootstrap` for an `HttpOnly; SameSite=Strict` `atlas_session` cookie, and requires `X-Atlas-Token` (constant-time `subtle` comparison) on every `/api/*` route except `/api/health`. |
| **Fail-Closed Deletion Refusals** | Every destructive path calls `safety::check_deletable`: canonicalizes with `GetFinalPathNameByHandleW`, rejects reparse points/junctions, blocks non-fixed drives, checks `SHQueryRecycleBinW`, dynamically blocks OS/drive/profile/known-folder/ATLAS roots, recursively guards CAD/BIM/creative masters, protects AI-agent data, blocks dirty/unpushed git trees and active projects, and enforces user exclusions. |
| **Two-Step Server-Side Plans** | Cleanup builds a server-side `Plan` (`plan_id`, 15-minute TTL). Execution accepts only `{plan_id, item_ids}`, re-verifies existence, size, mtime, and `check_deletable` before acting, enforces keep-one-copy on duplicates server-side, and isolates per-item failures. |
| **COM Recycle Bin + Quarantine + Undo** | Uses `IFileOperation` (`FOFX_RECYCLEONDELETE` + `IFileOperationProgressSink`) and same-volume atomic `MoveFileExW` Quarantine Vault with TTL. Records all operations in `<data_dir>/journal.jsonl` + SQLite WAL mirror. Restore never overwrites existing files. |
| **Formal & Automated Verification** | Backed by 600+ automated tests (412 Rust scanner + 76 GPUI + 117 Dashboard/axe-core + Playwright RTL audit), TLA+ recovery specification (`verification/cleanup_recovery.tla`), Z3 arithmetic proofs (`verification/size.smt2`), and `proptest` security fuzzing. |

See [SECURITY.md](SECURITY.md) for the full localhost threat model and vulnerability disclosure process.

</details>

---

## 🧭 Honest Limits

We believe PC utilities should be transparent about what they do **not** do and where OS constraints apply:

1. **No Registry Cleaners, Prefetch Wipe, Browser Password/Cookie Cleaners, or "RAM Boosters"**:
   - ATLAS intentionally refuses to run registry cleaners, wipe Windows Prefetch, touch browser passwords/cookies/sessions, or run "RAM booster" tricks. Those features are either ineffective on modern Windows or actively harmful.
   - The only registry-adjacent operations are (a) reversible startup toggling via Windows' own `StartupApproved\Run` keys, (b) opt-in orphaned `Uninstall` key cleanup with mandatory `.reg` backup, and (c) curated HKCU-only **Reversible Privacy Blueprints** with code preview, `.reg` backup, and 1-click Revert.
2. **Non-Elevated vs. Elevated Scanning**:
   - ATLAS **never requires administrator privileges** to run. Without elevation, storage scans use the multi-threaded `rayon` filesystem walker, and inaccessible other-user profile folders are explicitly reported.
   - When elevated on local NTFS volumes, ATLAS reads the MFT and USN journal (`FSCTL_ENUM_USN_DATA` / `FSCTL_READ_USN_JOURNAL`) for near-instant rescans. `DISM`, `pnputil /delete-driver`, and machine-wide (`HKLM`) startup toggles are always explicit opt-in with command previews.
3. **Recycle Bin Quota & Quarantine Vault**:
   - For ordinary recycling, items exceeding your volume's Recycle Bin quota or on non-fixed drives are **blocked and reported** rather than silently permanently deleted. For large local items that exceed Recycle Bin quota, you can explicitly stage them into the **Same-Volume Quarantine Vault** (with 7/14/30-day TTL and 1-click Restore).
4. **Cloud Placeholders**:
   - OneDrive, Dropbox, and iCloud online-only placeholders (`FILE_ATTRIBUTE_RECALL_ON_*`) are skipped and never hydrated during scans.
5. **Local-Only AI (Optional)**:
   - The **Smart Filter** bar and **Space Story** are 100% deterministic with zero LLM calls. The optional **Local Ollama Auditor** connects strictly to loopback `http://127.0.0.1:11434` with metadata-only summaries — never file contents, never cloud APIs.

---

## 🛠️ Build from Source

<details>
<summary><b>Developer Build Instructions (Windows 10/11 x64 · Rust 1.75+ · Node.js 20+)</b></summary>
<br/>

```powershell
git clone https://github.com/dark13b/Rust-PC-Cleaner.git
cd Rust-PC-Cleaner

# 1. Build embedded React dashboard
cd dashboard
npm ci
npm run build
cd ..

# 2. Build standalone Rust server / CLI / GUI shim (embeds dashboard/dist)
cd rust-scanner
cargo build --release --bin atlas --bin atlas-gui
cd ..

# 3. (Optional) Build native GPU-accelerated GPUI desktop app
cd desktop-gpui
cargo build --release --bin atlas-desktop
```

</details>

---

## 🤝 Contributing & License

- Contributions are welcome — please read [CONTRIBUTING.md](CONTRIBUTING.md) and review the non-negotiable safety rules before opening a PR.
- Release history is maintained in [CHANGELOG.md](CHANGELOG.md).
- Packaging and Windows code-signing guidance live in [`packaging/README.md`](packaging/README.md).
- Licensed under the [Apache License 2.0](LICENSE).
