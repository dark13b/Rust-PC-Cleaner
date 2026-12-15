# Changelog

All notable changes to **ATLAS** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.2.0] - 2026-12-15

### Added
- **Full 8-Language Localization & Complete Arabic RTL (`dashboard/`, #4, #11)**:
  - Added full multi-language UI support across **8 languages**: English (`en`), Arabic (`ar`, complete RTL), German (`de`), Spanish (`es`), Simplified Chinese (`zh`), Turkish (`tr`), Japanese (`ja`), and Korean (`ko`).
  - Added accessible `LanguageSelector` dropdown with `atlas_lang` `localStorage` persistence and automatic `document.documentElement.dir` / `lang` synchronization.
  - Refactored all 18 views, modals, Command Palette, and Live Section Prompt Bar to use 532 strongly-typed translation keys (`Record<TranslationKey, string>`) with logical RTL CSS utilities (`start`/`end`/`ps`/`pe`) and isolated LTR paths.
- **`atlas-scanner` CLI `--json`, `--summary`, `--data-dir`, and `--help` Flags (`rust-scanner/`, #5, #10)**:
  - `--json`: emits a clean machine-readable JSON scan summary to stdout while routing progress logs to stderr.
  - `--summary`: emits a human-readable summary table (drives scanned, total files/size, BLAKE3 duplicates & reclaimable GB, protected pro assets, elapsed time).
  - `--data-dir <PATH>` and `-h` / `--help` with unit-tested CLI argument parsing and serialization.
- **Deeper `atlas_action` Filters, Multilingual Prompts & Safe Merged Git Branch Pruning (`rust-scanner/src/action.rs`, #6, #3, #10)**:
  - Extended size threshold parser to support **KB, MB, GB, TB** (English & Arabic units such as `كيلوبايت`, `ميجابايت`, `جيجابايت`, `تيرابايت`) with overflow guards.
  - Added multilingual action & target synonyms across all 8 languages (`en`, `ar`, `de`, `es`, `zh`, `tr`, `ja`, `ko`).
  - Added age thresholds (`> 90d`, `> 1y`, `older than 30 days`, `أقدم من 90 يوم`) and extension filters (`*.log`, `*.zip`, `*.tmp`) while strictly enforcing the protected CAD/BIM/3D/creative extension and Windows system path denylists.
  - Added safe merged local Git branch pruning using strictly `git branch -d -- <branch>` (never `-D`, never `main`/`master`/`HEAD`, clean working trees only).
- **Roadmap Collectors Upgrade (`rust-scanner/src/collectors.rs`, #3, #10)**:
  - Safe prunable merged branch detection in `git_repos.json`.
  - Read-only duplicate & idle MCP / AI-agent process detection (`node`, `python`, `uvx`, `npx`) in `performance.json`.
  - Read-only Docker Desktop & WSL2 `.vhdx` virtual disk size reporting in `dev_dependencies.json`.

## [1.1.0] - 2026-12-15

### Added
- **Standalone Zero-Dependency Windows Executable (`atlas-windows-x64.exe`)**:
  - Unified single-binary Rust server (`axum` + `tokio`) with the compiled 18-view React dashboard embedded directly via `rust-embed` (~5 MB, zero Python/Node/Rust runtime dependencies).
  - 100% native Rust audit collectors (`src/collectors.rs`) covering instant startup system bootstrap, hardware health, live telemetry (`sysinfo`), Git repos/worktrees, AI workspaces/dev caches, Windows Uninstall/Startup registry (`winreg`), OS/security posture, and disjoint cleanup classification.
  - Native thread-safe atomic JSON state sync (`src/sync.rs`) after Recycle Bin moves, automatically pruning resolved duplicate groups and refreshing KPIs.
  - Smart writable data directory resolution (`ATLAS_DATA_DIR` -> portable `./atlas-data` -> `%LOCALAPPDATA%\ATLAS\data`) and automatic localhost port-in-use detection (reuses existing ATLAS instance or auto-binds `8743..=8752`).
  - CLI flags: `--portable`, `--no-browser`, `--port <PORT>`, and graceful `Ctrl+C` shutdown.
- **First-Run Experience & Clean-Data Overhaul (`dashboard/`)**:
  - Bilingual (English + Arabic RTL) **Welcome to ATLAS — Run Your First Deep Scan** banner on Command Center when no storage scan has run yet, with one-click **Start Full PC Scan** CTA and live progress log.
  - 100% dynamic 4-Step Guided Action Roadmap and Companion Orb tips computed from live audit data (removed all hardcoded sample machine numbers).
  - Comprehensive null/undefined guards across all 18 views for crash-free rendering on brand-new PCs and partial datasets.
- **Governance, CI & Documentation**:
  - Open-source governance files: Apache-2.0 `LICENSE`, `SECURITY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, and issue/PR templates.
  - Updated GitHub Actions CI (`.github/workflows/ci.yml`) so `dashboard` builds and passes `dashboard/dist` artifact to `rust` (`cargo check` / `cargo test`).
  - Added Zero-Install `atlas-windows-x64.exe` Quick Start instructions in `README.md`.

### Fixed
- Replaced hardcoded `10,126` protected-file count in `rust-scanner/src/action.rs` with dynamic interpolation from `projects.json`.
- Fixed duplicate hash label in Command Center from `SHA-256 groups` to `BLAKE3 groups`.

## [1.0.0] - 2026-12-15

### Added
- **Rust 32-Thread Parallel Scanner (`rust-scanner/src/main.rs`)**:
  - `rayon` work-stealing NTFS scanner verified at **8.3M files scanned in 4.4 minutes across 32 threads**.
  - True Windows allocated disk size measurement via `GetCompressedFileSizeW` for accurate reporting of sparse and compressed files.
  - Two-stage parallel **BLAKE3** cryptographic hashing for exact duplicate detection.
  - Automatic exclusion of `$Recycle.Bin`, safe skipping of reparse points and cloud-only OneDrive placeholders, and live existence verification.
- **Rust Live Section Action Engine (`rust-scanner/src/bin/atlas_action.rs`)**:
  - Live Section Prompt Bar supporting English and Arabic natural-language cleanup queries with MB/GB size threshold extraction.
  - Selectable **Dry-Run Preview** before any filesystem action.
  - Native Windows Recycle Bin execution via `SHFileOperationW` (`FOF_ALLOWUNDO`) with zero permanent deletions.
  - Hardcoded denylist blocking Windows system directories and protected engineering/creative source extensions (`.dwg`, `.rvt`, `.ifc`, `.edb`, `.blend`, `.uproject`, `.psd`, `.ai`, `.skp`, `.prproj`, `.aep`, `.drp`, and related CAD/3D/design formats).
- **Python Audit Pipeline & Localhost API Server (`engine/`, `server/api.py`)**:
  - Six-stage read-only audit pipeline covering tools registry, hardware health, storage & duplicates, Git repositories & worktrees, OS/security posture, and cleanup classification.
  - Localhost-only HTTP server (`127.0.0.1:8742`) serving audit datasets, 2-second live CPU/RAM/Disk/Network/GPU telemetry, and action execution endpoints.
- **18-View Interactive React + TypeScript Dashboard (`dashboard/`)**:
  - Light-mode Bento dashboard with Command Center, Storage Explorer (interactive Treemap), File Intelligence, Duplicate Finder, Forgotten Files, Project Observatory, Git Repositories, Worktree Manager, Scratch & AI Workspaces, Applications, Hardware Health, System Health, RAM & Performance, Security & Privacy, Cleanup Planner, Skills & Tools, Audit History, and Settings.
  - Interactive Storage Gravity Universe, Orbital Drive Solar System, floating dock, `Ctrl+K` Command Palette, Live Disk Inspector drawer, and full English / Arabic (RTL) localization.

[Unreleased]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v1.2.0...HEAD
[1.2.0]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/dark13b/Rust-PC-Cleaner/releases/tag/v1.0.0
