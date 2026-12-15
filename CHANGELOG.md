# Changelog

All notable changes to **ATLAS** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Open-source governance files: Apache-2.0 `LICENSE`, `SECURITY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`.
- GitHub Actions CI workflow (`.github/workflows/ci.yml`) running on `windows-latest` for Rust (`cargo check` / `cargo test`), React dashboard (`npm ci` / `npm run build`), and Python syntax/test verification.
- GitHub issue templates (bug report, feature request) and pull request template.
- Expanded `README.md` with architecture overview, verified benchmark metrics, safety guarantees table, and quick start guide.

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

[Unreleased]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/dark13b/Rust-PC-Cleaner/releases/tag/v1.0.0
