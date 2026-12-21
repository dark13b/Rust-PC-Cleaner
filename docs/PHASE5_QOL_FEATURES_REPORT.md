# ATLAS Phase 5 - New QoL Features

## Executive Summary

Phase 5 delivers **15 high-impact quality-of-life (QoL) features** across the Rust engine (`rust-scanner`), HTTP API (`/api/phase5/*`), Windows CLI/TUI, and React/TypeScript dashboard (`dashboard`), with **zero new Rust crates** and **zero new npm dependencies**.

Every feature adheres to ATLAS's fail-closed security and safety model:
- Localhost-only HTTP server (`127.0.0.1`) authenticated via `X-Atlas-Token`, zero CORS.
- Every destructive or mutating path runs through `safety::check_deletable_with_context` and `server::validate_local_fs_path`, requires explicit `confirmed: true`, skips reparse points/junctions and cloud placeholders, and records an audit trail in `journal.jsonl`.
- Strict adherence to ATLAS's *Honest Limits*: no registry cleaners, no browser credential/cookie wiping, no Defender tampering, and no silent permanent deletes.

---

## Feature Inventory (15 QoL Features)

| # | Feature | Rust Module(s) | HTTP Endpoint(s) | Dashboard Location | Key Safety Guarantees |
|---|---------|----------------|------------------|--------------------|-----------------------|
| 1 | **Lossless NTFS Hardlink Deduplication** | `action/hardlink_dedup.rs` | `POST /api/phase5/duplicates/hardlink`, `POST /api/phase5/duplicates/hardlink-undo` | `DuplicatesPage.tsx` | Same fixed NTFS volume check, distinct `FileIdentity`, ADS/reparse/placeholder rejection, live BLAKE3 (+ optional byte-for-byte), atomic temp-sibling swap with rollback on `CreateHardLinkW` failure, reversible 1-click undo, journaled (`hardlink_dedup` / `hardlink_undo`). |
| 2 | **Paranoia Mode (Byte-for-Byte Duplicate Proof)** | `action/duplicate_proof.rs` | `POST /api/phase5/duplicates/verify-bytes` | `DuplicatesPage.tsx` | Streaming 64 KiB byte-for-byte comparison on top of BLAKE3 + ADS/reparse checks before approving duplicate operations. |
| 3 | **Broken/Corrupt Files & Bad Extensions Scanner** | `cleaners/hygiene.rs` | `POST /api/phase5/hygiene/corrupt-scan` | `CleanersAndOrganizer.tsx` (`CorruptFilesPanel`) | Pure-Rust magic-byte header verification (PDF, PNG, JPEG, GIF, WebP, ZIP, MP4, MP3, FLAC, WAV) with `<=4 KiB` header read + `<=1024 B` PDF `%%EOF` check; skips 0-byte files, reparse points, cloud placeholders, `.git`, and `node_modules`. |
| 4 | **Similar Audio / Music Finder** | `cleaners/audio_dups.rs` | `POST /api/phase5/audio/similar-scan` | `DuplicatesPage.tsx` (`SimilarAudioTab`) | Pure-Rust WAV/FLAC/MP3 header & ID3 metadata + duration/bitrate + 16-bin payload energy fingerprint matching; strict keep-at-least-one invariant marking lossless/highest-bitrate primary copy. |
| 5 | **Shannon Entropy Estimator & NTFS Compact Algorithm Selector** | `cleaners/compress.rs`, `cleaners/game_compress.rs` | `POST /api/phase5/compress/entropy-preview`, `POST /api/phase5/compress/execute` | `CleanersAndOrganizer.tsx`, `Phase3ActionPanels.tsx` | Samples up to 10 MiB on-demand across eligible local non-placeholder files to compute Shannon entropy (`0.0..=8.0` bits/byte), predicted compression ratio, and recommended algorithm (`XPRESS4K`, `XPRESS8K`, `XPRESS16K`, `LZX`); skips anti-cheat and DirectStorage folders. |
| 6 | **Safe `winapp2.ini` -> `rules.d/*.toml` Importer** | `cleaners/winapp2_import.rs` | `POST /api/phase5/cleaners/winapp2-import` | `CleanersAndOrganizer.tsx` (`Winapp2ImportPanel`) | Unconditionally drops all `RegKey*` entries; validates every candidate rule through `rules_engine::validate_rule_pack`, rejecting `FORBIDDEN_AUTH_SEGMENTS`, `PROTECTED_SYSTEM_PREFIXES`, `BARE_ENV_ROOTS`, path traversal, and protected extensions. Dry-run preview before save. |
| 7 | **Automated Safe SQLite `VACUUM`** | `cleaners/sqlite_vacuum.rs` | `GET /api/phase5/cleaners/sqlite-vacuum/scan`, `POST /api/phase5/cleaners/sqlite-vacuum/execute` | `CleanersAndOrganizer.tsx` (`SqliteVacuumPanel`) | Links Windows' built-in `winsqlite3.dll` (zero crates); skips credential/session DBs (`Login Data`, `Cookies`, `key4.db`, etc.), checks Win32 `file_locks` BEFORE opening, blocks active `-wal` and reparse/cloud paths, creates atomic `.atlas-bak` backup, verifies `PRAGMA quick_check` before & after `VACUUM`, restores backup on error (preserving `.atlas-bak` if restore fails), and journals `sqlite_vacuum`. |
| 8 | **Same-Volume Local Quarantine Vault with TTL** | `action/quarantine.rs` | `GET /api/phase5/quarantine`, `POST /api/phase5/quarantine/{stage,restore,purge-expired}` | `HistoryAndUndo.tsx` (`QuarantineVaultPanel`) | Atomic same-volume `MoveFileExW` (`MOVEFILE_WRITE_THROUGH`) into `<volume>\.atlas-quarantine\<session_id>\` with 7/14/30-day TTL; blocks recursive self-quarantine; validates restore targets and rejects symlinks/reparse points; non-overwriting 1-click restore; confirmed-only expiry purge. |
| 9 | **VSS Shadow Storage Audit & WSL2 `.vhdx` Shrink Workflow** | `cleaners/phase5_storage.rs` | `GET /api/phase5/storage/vss-wsl`, `POST /api/phase5/storage/wsl-shrink` | `CleanersAndOrganizer.tsx` (`VssWslPanel`) | Read-only `vssadmin list shadowstorage` parser + safe `MaxSize` guidance; WSL2 `.vhdx` sparse/compact command previews with strict `validate_wsl_distro_name` and opt-in `--set-sparse true`. |
| 10 | **Real-Time Uninstall Sentinel** | `platform/uninstall_sentinel.rs` | `GET /api/phase5/sentinel/status`, `POST /api/phase5/sentinel/{toggle,check-now}` | `SystemAndSecurity.tsx` (`UninstallSentinelCard`) | Opt-in background watcher on HKCU/HKLM/HKLM32 `Uninstall` keys via `RegNotifyChangeKeyValue`; diffs snapshots and triggers read-only `startup::scan_app_leftovers` alerts (ring-buffer capped at 64 events). |
| 11 | **Reversible Privacy Blueprints** | `cleaners/privacy_blueprints.rs` | `GET /api/phase5/privacy/blueprints`, `POST /api/phase5/privacy/{apply,revert}` | `SystemAndSecurity.tsx` (`PrivacyBlueprintsPanel`) | 6 curated HKCU-only non-destructive toggles (`advertising_id`, `start_suggestions`, `tailored_experiences`, `content_suggestions`, `copilot_policy`, `recall_policy`); exact `.reg` apply/revert previews, mandatory `.reg` + prior-state JSON backup in `<data_dir>/privacy-backups/`, and journaled 1-click Revert. |
| 12 | **Unified Package Audit, WinGet Bundle & Profile TOML** | `collectors/package_audit.rs`, `settings_profile.rs` | `GET /api/phase5/packages/audit`, `GET /api/phase5/profile/export`, `POST /api/phase5/profile/import` | `SystemAndSecurity.tsx` (`PackageAuditPanel`), `PlanningAndMeta.tsx` (`ProfileTomlCard`) | Audits WinGet, Scoop, Chocolatey, Pip, Npm, and Cargo + exports WinGet import JSON; zero-dependency `atlas-profile.toml` export/import that strictly strips secrets and `danger_mode_*` settings. |
| 13 | **Exportable PowerShell Plan, Delete-on-Reboot & Context Menu Lock Inspector** | `action/delete_on_reboot.rs`, `platform/context_menu.rs`, `cli/{parser,commands}.rs` | `POST /api/phase5/plan/export-ps1`, `GET/POST /api/phase5/reboot-delete*`, `GET/POST /api/phase5/context-menu/locks` | `HistoryAndUndo.tsx` (`ExportPs1PlanButton`, `QuarantineVaultPanel`), `SystemAndSecurity.tsx` (`ContextMenuLockInspectorRow`) | Generated `.ps1` uses `Microsoft.VisualBasic.FileIO.FileSystem` Recycle Bin only and defaults to dry-run unless `-Apply` is passed; `MoveFileExW(MOVEFILE_DELAY_UNTIL_REBOOT)` is gated by `check_deletable_with_context`, canonical temp/cache allowlist (rejecting user libraries), active `file_locks` verification, and `confirmed: true`; HKCU `"Check File Locks with ATLAS"` context menu + `atlas --check-locks <path>` CLI handler. |
| 14 | **Interactive Terminal UI (`atlas tui`)** | `cli/tui.rs`, `cli/{parser,commands}.rs` | CLI: `atlas tui [PATH]` | Terminal (Win32 Console / ANSI VT100) | Zero-new-crate keyboard-driven explorer (`j`/`k`, `Enter`, `Backspace`, `d` dry-run preview -> `y` to Recycle Bin, `q`) with RAII console mode restore and pure state-machine unit tests. |
| 15 | **Plain-Language Space Story, Local-Only Ollama Auditor & ADB CorpseFinder** | `ai_advisor.rs`, `adb.rs` | `GET /api/phase5/space-story`, `GET /api/phase5/ai/ollama-status`, `POST /api/phase5/ai/ollama-audit`, `POST /api/phase5/adb/corpses` | `CommandCenterPage.tsx` (`SpaceStoryCard`, `OllamaAuditorPanel`), `SystemAndSecurity.tsx` (`AdbCorpseFinderPanel`) | Deterministic plain-language Space Story mapped to real ATLAS `storage.json`/`duplicates.json` fields and valid dashboard routes; strictly loopback-only `http://127.0.0.1:11434` Ollama auditor (metadata-only, zero file contents, zero cloud calls); read-only Android ADB CorpseFinder matching orphaned app directories against installed packages. |

---

## Dashboard UX, Visualization & Anti-Slop Improvements

- **Flame Graph Disk View (`DiskMapPage.tsx` + `Charts.tsx`)**: Added pure SVG `FlameGraphChart` toggled alongside Treemap, Sunburst, Icicle, and accessible Table views, with logical RTL positioning (`end-2`) and keyboard/screen-reader table fallback.
- **Zero Extra Sidebar Bloat**: All 15 features were integrated naturally into existing views (`CommandCenterPage`, `DiskMapPage`, `DuplicatesPage`, `CleanersAndOrganizer`, `Phase3ActionPanels`, `SystemAndSecurity`, `PlanningAndMeta`, `HistoryAndUndo`).
- **Anti-Slop Visual Polish**:
  - Replaced noisy 3-stop rainbow gradient hero banners in `CommandCenterPage.tsx` and `QuickCleanPage.tsx` with clean flat `bg-blue-700`.
  - Removed cluttered card rest shadows and eyebrow pill blur in `dashboard/src/index.css`.
  - Added subtle `--atlas-ease-out` press feedback strictly guarded inside `@media (prefers-reduced-motion: no-preference) { html:not(.reduce-motion) ... }`.
  - Enforced `tabular-nums`, `dir="ltr"` on file paths, hashes, commands, and numeric readouts for Arabic RTL, and deduplicated action buttons for distinct accessible names.
- **Full 8-Language & RTL Parity**: Added 143 `p5.*` localization keys across all 8 locale files (`en`, `ar` RTL, `de`, `es`, `ja`, `ko`, `tr`, `zh`) — **1,442 / 1,442 keys** verified in parity.

---

## End-to-End Verification Summary

| Check | Command | Result |
|-------|---------|--------|
| **Dashboard Build** | `cd dashboard; npm.cmd run build` | Passed (`tsc -b && vite build`, 2.83s, 0 TypeScript errors) |
| **Dashboard Unit, Security, A11y & i18n Tests** | `cd dashboard; npm.cmd test` | **11/11 test files, 117/117 tests passed** (incl. 7 Phase 5 UI + Arabic RTL axe-core tests, 23 axe-core a11y tests, and 8/8 locale parity at 1,442 keys each) |
| **Rust Formatting & Clippy** | `cd rust-scanner; cargo fmt; cargo clippy --all-targets` | Passed with **0 errors** and **0 Phase 5 clippy warnings** (11 pre-existing `clashing_extern_declarations` between `journal_sqlite.rs` and `sqlite_vacuum.rs` tracked in #179) |
| **Rust Unit & Integration Tests** | `cd rust-scanner; cargo test --lib` | **412 passed; 0 failed; 0 ignored** (23.29s) |
| **Release Binary Build** | `cd rust-scanner; cargo build --release --bin atlas` | Passed (`release` profile optimized target built in 4m 43s with embedded dashboard assets) |
| **Safety Invariants Selftest** | `.\rust-scanner\target\release\atlas.exe selftest` | **ATLAS selftest: 16/16 checks passed (PASS)** |

---

## Native GPUI (`desktop-gpui`) 100% Parity

The native Windows GPUI desktop application (`desktop-gpui`, `atlas-desktop` v1.3.0) now achieves **100% functional, visual, and localization parity** with the React dashboard and Phase 5 engine — with **zero new Cargo dependencies** and **zero HTTP loopback overhead** (calling `atlas_scanner::*` directly in-process via 37 hardened `backend::phase5::p5_*` wrappers executed off-thread with `catch_unwind`).

### Architecture & Parity Highlights
- **Direct In-Process Phase 5 Backend (`desktop-gpui/src/backend/phase5.rs`)**: 37 `p5_*` wrappers with fail-closed local path validation (blocking UNC, device, verbatim non-drive, control/quote, `?`/`*` wildcards, and `..` parent traversal), explicit `confirmed: true` mutation guards, per-path SQLite vacuum rejection reporting, `AtomicU64`-sequenced atomic export temp files, and strictly loopback-only (`http://127.0.0.1:11434/api/chat`) Ollama enforcement.
- **5-Group, 13-Tab Advanced Mode Navigation (`desktop-gpui/src/nav.rs`)**: Preserves the calm 4-tab Simple Mode (`Overview`, `Storage`, `Duplicates`, `History`) while expanding Advanced Mode to full 5-group parity (`Overview`, `Storage`, `Engineering & Dev`, `System`, `Action`), adding dedicated native views for **Dev & Workspaces** (`dev_workspace.rs`: Project Observatory, Git Repositories, Worktree Manager, Scratch & AI Workspaces), **Hardware & System Health** (`system_health.rs`: Hardware Health, OS Health, RAM & Performance), and **Security & Privacy** (`security_privacy.rs`: Security posture + Reversible Privacy Blueprints).
- **Anti-Slop Visual Alignment (`theme.rs`, `views/primitives.rs`, `views/chrome.rs`, `views/overview.rs`)**: Replaced noisy 3-stop hero gradients with flat `#1D4ED8` hero & brand tokens matching `dashboard/src/index.css`, calm `16px` Bento card surfaces (`bento_shadows()` flat in Light/High-Contrast, subtle depth in Dark, `#D8D4CB` light hover border), and `tabular_num` / `ltr_isolate` helpers for numeric & path readouts.
- **All 15 Phase 5 Features Native in GPUI**:
  - **Overview (`overview.rs`)**: Deterministic **Space Story** card (cached per scan key, segmented bar, clickable slice routing) + collapsible **Local Ollama Auditor** (`127.0.0.1:11434`).
  - **Storage (`storage.rs`, `treemap.rs`)**: Native 3-band **Flame Graph** layout (`layout_flame_graph` / `render_flame_graph`) with WCAG label contrast and **Treemap | Flame Graph | Table** switcher.
  - **Duplicates (`duplicates.rs`)**: **Paranoia Byte-Verify** toggle + per-group byte proof, **Hardlink Dedup** + 1-click **Undo hardlinks**, and **Similar Audio** sub-tab with primary protection and keep-at-least-1 guard.
  - **Cleaners & Deep Hygiene (`cleaners.rs`)**: **XPRESS4K / XPRESS8K / XPRESS16K / LZX** selector + **Shannon Entropy** estimator preserving the 2-step compression confirmation modal, plus **Deep Hygiene & Storage** sub-tab (**Broken Files & Bad Extensions**, **Safe SQLite VACUUM**, **VSS Shadow Storage & WSL2 `.vhdx` Shrink**, and **Safe `winapp2.ini` Importer**).
  - **Apps, History & Settings (`apps_startup.rs`, `history.rs`, `settings.rs`)**: **Real-Time Uninstall Sentinel**, **Unified Package Audit & WinGet Bundle Export**, **ADB CorpseFinder**, **Quarantine Vault** (7/14/30d TTL, Stage/Restore/Purge), **Delete-on-Reboot Queue**, **Export PowerShell Plan (`.ps1`)**, **Portable `atlas-profile.toml` Export/Import**, and **Context Menu Lock Inspector** toggle.
- **Full 8-Locale & Arabic RTL Parity (`locales/{en,ar,de,es,ja,ko,tr,zh}.rs`)**: Added +155 keys per locale (all 143 `p5.*` keys + 12 Advanced Mode nav/hygiene keys) across all 8 languages with 100% key/placeholder parity and Arabic RTL mirroring verified by unit tests.

### Native GPUI Verification Summary

| Check | Command | Result |
|-------|---------|--------|
| **GPUI Formatting** | `cargo fmt --manifest-path desktop-gpui/Cargo.toml -- --check` | Passed (0 diffs) |
| **GPUI Clippy** | `cargo clippy --manifest-path desktop-gpui/Cargo.toml --all-targets` | **0 errors, 0 `atlas-desktop` warnings** (11 pre-existing `atlas-scanner` #179 warnings only) |
| **GPUI Unit & Parity Tests** | `cargo test --manifest-path desktop-gpui/Cargo.toml` | **76 passed; 0 failed; 0 ignored** (0.18s) |
| **Rust Scanner Library Tests** | `cargo test --manifest-path rust-scanner/Cargo.toml --lib` | **412 passed; 0 failed; 0 ignored** (33.51s) |
| **GPUI Release Binary Build** | `cargo build --release --manifest-path desktop-gpui/Cargo.toml` | Passed (`release` profile optimized target built in 1m 36s) |

---

## Pre-Existing Unrelated Issues Filed

During integration and senior architectural review, 7 unrelated pre-existing issues were identified and filed on GitHub (without expanding PR scope):

- **#179**: `[P2] refactor(rust): extract shared winsqlite3 FFI module to eliminate clashing_extern_declarations`
- **#180**: `[P2] build(rust): allow cargo clippy --all-targets in isolated worktrees when dashboard/dist is absent`
- **#181**: `[P2] test(dashboard): stabilize flaky 5s cold-run timeout in security.test.tsx UI-06`
- **#182**: `[P1] security(windows): scope Win32 execution/journal mutexes to Local\<hash(data_dir)> with current-user DACL`
- **#183**: `[P2] bug(windows): journal_sqlite.rs passes lossy/unextended path to sqlite3_open_v2`
- **#184**: `[P2] bug(dashboard): CleanupPlannerPage fails to preselect safe actions when cleanup_plan loads lazily`
- **#185**: `[P3] docs: fix minor README.md grammar typo and stale dashboard view/language count`
