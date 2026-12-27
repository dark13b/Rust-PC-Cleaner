# Changelog

All notable changes to **ATLAS** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.613] - 2026-12-27

### Performance
- **Zero-Cheat Sub-30s Deep Storage Scan (`rust-scanner`)**: Cut full `C:\` deep scans (`~3.78M` files / `~737 GB`) from `227.27s` down to `27.23s` warm (`101.33s` cold) with 100% file, hardlink, and BLAKE3 duplicate parity:
  - Replaced `~1.47M` per-file `CreateFileW` opens with bulk Win32 `GetFileInformationByHandleEx(FileIdExtdDirectoryInfo)` in `fs_meta.rs` (with bounds- and alignment-checked 88-byte header parsing) and removed `PARALLEL_WALK_MAX_DEPTH = 5` Rayon starvation while preserving tree/rollup depth caps.
  - Hardened BLAKE3 duplicate verification (`duplicates.rs`, `hash_cache.rs`) with `GetFileAttributesExW` + `FILE_FLAG_OPEN_NO_RECALL` cloud anti-hydration, single-open handles, 3×16 KiB head/mid/tail pre-hashing, LPT parallel BLAKE3, separate `ATHC`/`ATHQ` cache magics, exact-EOF + post-read stability checks, and live 128-bit `FileIdInfo` + NTFS `FILE_BASIC_INFO.ChangeTime` verification (defeating `SetFileTime` mtime restoration).
  - Replaced blind folder-duplicate hashing with a 2-stage fail-closed structural skeleton -> `ATLAS_DIR_MERKLE_V2` content Merkle (`37.66s` -> `0.86s` warm, bit-for-bit identical groups).
  - Orchestrated full audits into a race-free 3-phase parallel schedule (`system || software || tools` -> `storage || git` -> `classify`) with panic-safe sibling cancellation and read-only caller `cancel_flag`.
- **18× Faster Cleaners (`rust-scanner/src/cleaners/`)**: Switched `dir_stats_bounded` to Win32 `read_dir_fast` (`FindFirstFileExW` + `FIND_FIRST_EX_LARGE_FETCH`) and parallelized `packages`, `windows` (User Temp), and `"all"` cleaner scans with Rayon (`>120s` timeout -> `6.78s–10.19s`).
- **Eliminated GPUI & Dashboard Lag (`desktop-gpui/`, `dashboard/`)**: Moved settings/prefs/favorites/report-export persistence off the GPUI UI thread with mutex + atomic-revision rollback, removed recursive `StorageTreeNode` cloning on treemap hover, precomputed `Arc<SearchIndexFallbackInputs>` in background `load_snapshot`, cached sorted duplicate groups with full FNV-1a ignored-set keys, added incremental "Show more" pagination for capped lists/modals, enforced a 300ms deadline on `WaitNamedPipeW` health probes, and split startup into fast overview + generation-guarded Phase-2 panels.

### Fixed
- **Real-Job Execution, Safety & Recovery (`rust-scanner`)**:
  - **User Temp Cleaner (`A08`)**: Added safety-validated User Temp candidate discovery (`%TEMP%`/`%TMP%`/`%LOCALAPPDATA%\Temp`, rejecting reparse points and protected roots) with `min_age_days` filtering and locked-file reporting.
  - **Quick Clean, Planner & Batch Approval (`A01/A06/A07/A10/A11/A34`)**: Bound GPUI Quick Clean and cleaner previews strictly to exact scanned/selected candidate IDs, centralized `is_cleaner_plan_item_actionable` so `info`-only rows (`pnpm`/`uv`/`conda`/DISM) never abort recycle batches, replaced substring planner matching with typed `PlannerActionRoute`, enforced `min_age_days` in browser/messaging/AI cleaners, deduplicated overlapping cleaner paths, and propagated active `data_dir`.
  - **Data-Integrity & Recovery (`A02/A03/A04/A05/A12/A20/A24`)**: Hardened hardlink dedup (write-denying rehash, non-replacing rollback, journal-before-backup-delete), transactional cross-process-locked Quarantine with corrupt-index preservation and fallible purge, SQLite online `VACUUM INTO` + `PRAGMA quick_check` + identity-verified rollback + non-auth browser DB allowlist, and verified recycle-only PowerShell exports rejecting empty/mixed plans.
  - **Honest Sync, Restore, Compression, Privacy, Startup & Launchers (`A14–A29/A31–A42/B12–B23`)**: Stopped fabricating reclaimed free space on Recycle Bin moves, added `sync_after_restore` and O(depth) ancestor lookup, bound compression algorithm/plan ID across preview and execute, fixed Restart Manager lock-owner reporting, distinguished `Present/Absent/Error` privacy registry reads, parsed `<Settings><Enabled>` in scheduled tasks, fixed Explorer `--check-locks` + queued single-instance activations, discovered `atlas-desktop-windows-x64.exe`, fixed Dashboard `PageSkeleton` refresh race (`A39`) and first-run cleaner trigger (`A40`), and batched incremental scoped FS watcher updates.

## [0.1.612] - 2026-12-25

### Added
- **25 Dashboard UX Micro-Interactions (`dashboard/`)**: Added accessible, `prefers-reduced-motion`-aware interaction polish including hold-to-confirm on Quarantine purge and Delete-on-Reboot, concentric corners, instant warmup tooltips, Dark Mode radial wipe, stage focus, rolling odometer tabular numbers, a 3-layer `ToastStack` preserving 1-click Undo, checkmark draw, delete row collapse, sliding tabs and nav pills, blurred icon swap, error shake, stacked chips fan-out, contextual row actions, drag-lift Favorites reordering, safe-triangle menu hover hook, staggered entrance, and BLAKE3 hex verification polish.
- **Native GPUI Desktop Parity (`desktop-gpui/`)**: Added `concentric_radius` helpers, `HoldConfirmState` (with drag-off safety), `Cascadia Code` tabular numerics, `ToastQueue` with Undo action, `TooltipWarmupState`, copy checkmark swap, and modal backdrop/elevation tokens with full 8-language and Arabic RTL parity.

### Fixed
- **GPUI Formatting & Clippy Cleanliness (`desktop-gpui/`)**: Formatted `desktop-gpui/` with `cargo fmt --all`, removed a redundant `let` binding in `tab_pill` (`clippy::let_and_return`), and simplified `hold_danger_button` to accept `HoldConfirmState` directly (`clippy::too_many_arguments`) so `cargo fmt --all -- --check` and `cargo clippy --locked --all-targets -- -D warnings` pass cleanly across both Rust workspaces.

## [0.1.61] - 2026-12-24

### Changed
- **Minimalist Dashboard Redesign (Hybrid A+B+C)**: Simplified all 20 dashboard pages and 4 Simple Mode views with a calmer high-whitespace layout, flat surfaces without nested borders or gradients, one primary action per view, collapsible secondary filters, URL-synced tabs and filters, and full-row clickable lists with "Show more" pagination.
- **Plain-Language Copy & Icon Discipline**: Removed redundant sublabels, eyebrow labels, KPI clutter, and decorative sparkles; moved secondary guidance into tooltips; enforced consistent terminology across all 8 locales (`en`, `ar`, `de`, `es`, `ja`, `ko`, `tr`, `zh`, including full Arabic RTL).
- **Split-Pane Inspection & Sharp Charts**: Adopted split list/inspector layouts for Cleaners and Duplicate Finder, straight-line charts with square markers and isolated points, and unified layout-matched loading skeletons.

## [0.1.6] - 2026-12-22

### Performance
- **Direct Raw NTFS `$MFT` Reader (`mft_raw.rs`)**: Elevated full-volume scans now stream `$MFT` cluster extents sequentially in 4 MiB chunks via `FSCTL_GET_NTFS_VOLUME_DATA`, extracting paths, allocated/compressed sizes, timestamps, and reparse/cloud flags directly from MFT records with zero per-file Win32 syscalls (with transparent fallback to `FSCTL_ENUM_USN_DATA` on unusual `$MFT` layouts).
- **High-Throughput Win32 Directory Walker (`fs_meta.rs`, `walk.rs`)**: Non-elevated scans now enumerate directories with `FindFirstFileExW` (`FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`), eliminate per-file `CreateFileW` hardlink opens on small non-hardlink files while preserving full hardlink deduplication across `WinSxS`/`System32`/`pnpm`/`node_modules`/files ≥ 1 MiB, combine hardlink + compressed-size queries into a single metadata handle, batch per-directory and per-thread stats to eliminate `DashMap` lock contention, and parallelize recursion down to depth 5.
- **Parallel Multi-Drive Scans & Faster Duplicate Verification (`mod.rs`, `duplicates.rs`)**: Multiple fixed volumes now scan concurrently while preserving deterministic drive ordering; BLAKE3 duplicate verification now deduplicates hardlinks up-front via the already-open file handle, reuses a thread-local 1 MiB read buffer, and switches `HashCache` to an `RwLock` for concurrent cache reads.

### Fixed
- **Native Desktop Arabic RTL Text Shaping (`desktop-gpui`)**: Added a pure-Rust Arabic Presentation Forms-B contextual shaper and visual BiDi reorderer (`arabic.rs`) to work around `gpui 0.2.2`'s Windows DirectWrite `DrawGlyphRun` ignoring `bidiLevel`, fixing reversed Arabic text (e.g. `ةيبرعلا` -> `العربية`) across the language menu, Command Palette, Settings, and all Arabic UI strings.
- **Simplified Chinese Label Clarity**: Updated the Simplified Chinese (`zh`) selector label from `中文` to `简体中文` across both the native GPUI desktop and web dashboard.

## [0.1.5] - 2026-12-22

### Fixed
- The Windows GPUI desktop requests Common Controls v6 so Windows can resolve `TaskDialogIndirect` at startup.
- Desktop builds fail if Windows resources cannot be embedded. Packaging runs the staged executable with `--version` to catch loader errors before publication.

## [0.1.4] - 2026-12-21

### Added
- **Phase 5 - New QoL Features (15 Safe Engines + 33 Localhost API Routes + Zero New Dependencies)**:
  - **Algorithms & Deduplication**: Same-volume NTFS Hardlink Deduplication (`CreateHardLinkW` with reversible undo), Paranoia Byte-for-Byte Duplicate Proof, Broken/Corrupt Files & Bad Extensions magic-byte detector, Similar Audio/Music Finder (keep-at-least-one invariant), Shannon Entropy Compression Estimator + `XPRESS4K`/`XPRESS8K`/`XPRESS16K`/`LZX` selector, Safe `winapp2.ini` -> `rules.d/*.toml` Importer (drops all `RegKey*` and validates every path), and Automated Safe `SQLite VACUUM` (using Windows built-in `winsqlite3.dll`, lock checks, atomic `.atlas-bak` backup, and `PRAGMA quick_check`).
  - **Platform & Workflows**: Same-Volume Local Quarantine Vault with 7/14/30-day TTL & 1-click Restore, VSS Shadow Storage Audit & WSL2 `.vhdx` Shrink Workflow, Real-Time Uninstall Sentinel (`RegNotifyChangeKeyValue`), Reversible Privacy Blueprints (HKCU-only with code preview, mandatory `.reg` backup, and 1-click Revert), Unified Package Audit & WinGet Bundle Export, Portable `atlas-profile.toml` Export/Import, Recycle-Bin-only PowerShell Plan Export (`--export-ps1`), Delete-on-Reboot Queue (`MOVEFILE_DELAY_UNTIL_REBOOT` strictly gated to locked temp/cache files), Context Menu Lock Inspector (`--check-locks`), Interactive Terminal UI (`atlas tui`), Plain-Language Space Story, Local-Only Ollama Auditor (`127.0.0.1:11434`), and ADB CorpseFinder.
- **Dashboard & Anti-Slop UX Polish (`dashboard/`)**:
  - Integrated all 15 Phase 5 features across existing views (including pure SVG Flame Graph alongside Treemap/Sunburst/Icicle/Table), replaced rainbow hero gradients with flat `#1D4ED8`, reduced visual noise, honored `prefers-reduced-motion`, and maintained 8-language + Arabic RTL parity (1,442/1,442 keys).
- **100% Native GPUI Desktop Parity (`desktop-gpui/`)**:
  - Aligned `theme.rs`, `primitives.rs`, and `chrome.rs` to `dashboard/src/index.css` (flat `#1D4ED8` hero, calm `16px` Bento surfaces, RTL mirroring), expanded Advanced Mode navigation to 5 sidebar groups / 13 tabs, wired all 15 Phase 5 engines directly to `atlas_scanner`, and synced +155 translation keys across all 8 locales.
- **Shared `winsqlite3` FFI (Closes #179)**:
  - Unified `winsqlite3` FFI declarations between `journal_sqlite.rs` and `cleaners/sqlite_vacuum.rs` to eliminate `clashing_extern_declarations` warnings under `clippy -D warnings`.

### Security
- Hardened browser authentication bootstrap: `GET /` leaves `<meta name="atlas-token">` empty; launches exchange a one-time `#atlas-bootstrap=<nonce>` fragment at `POST /api/auth/bootstrap` for an `HttpOnly; SameSite=Strict` `atlas_session` cookie, with automatic `POST /api/auth/session` recovery and a plain-language 401 auth recovery screen.
- Hardened Danger Mode with two-step `/api/danger/plan` + CSPRNG challenge code, single-use plan consumption, handle-verified deletion, and operation receipts; hardened `rules.d`, descendant `.git` detection, Revit sibling master guards, and unprefixed Windows task protection.
- Added Win32 DLL search-order lockdown (`SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` + `SetDllDirectoryW("")`) in `desktop-gpui`.

### Added
- **Dashboard Dark Mode & Accessibility**: Added a standard Dark Mode theme (respecting `prefers-color-scheme: dark` with manual Light / Dark / High-Contrast switching), persisted `high_contrast` and `chart_palette` via `/api/settings` (with `localStorage` fallback), added focus traps to `CommandPalette` and `UninstallLeftoversModal`, and made clickable storage/file/forgotten rows keyboard-accessible.
- **Dashboard Settings & OS Integrations**: Exposed Windows Explorer Context Menu (`/api/platform/context-menu`) and Tray Growth Alerts controls in Settings, added live deep-linking (`?focus=`, `?view=what-grew`, `#storage`), wired drive cards to focus the selected drive in Disk Map, added scan cancellation (`POST /api/scan/cancel`), and added an inline SVG ATLAS favicon.
- **8-Language Localization Parity**: Translated `UNDO`, `What Grew?`, Startup/Uninstaller, Cleaners, Precision Filter, Duplicate Folders, and modal strings across all 8 supported locales (`en`, `ar`, `de`, `es`, `ja`, `ko`, `tr`, `zh`).
- **Release Packaging**: Built and staged `atlas-gui-windows-x64.exe` alongside `atlas-windows-x64.exe` in `.github/workflows/release.yml`, switched Authenticode timestamping to HTTPS (`https://timestamp.digicert.com`), and fixed WinGet template sorting to use semantic version comparison.

### Fixed
- Aligned Quick Clean hero totals and `CleanersPanel` selection rules strictly to executable recycle items (`recycle_file` / `recycle_dir`), rendering `info_only` CLI items as Guided CLI Action rows with Copy Command buttons.
- Surfaced partial failures, locked/in-use item logs, and estimated vs. measured MB in `CleanersPanel`, checked `res.ok` before parsing plan JSON, and updated `ToastBanner` to differentiate error/warning vs. success states.
- Updated `desktop-gpui` default window size to `1180x700` to fit `1280x720` / `1366x768` laptop displays, resolved `clippy::question_mark` in `desktop-gpui/src/backend/config.rs`, and moved `desktop-shell/README.md` into `desktop-gpui/README.md`.

## [1.3.0] - 2026-12-15

### Security
- **Hardened Localhost Server (WS1)**:
  - Removed `CorsLayer` completely (zero `Access-Control-Allow-Origin` headers).
  - Added strict `Host` header validation (`127.0.0.1:<port>` or `localhost:<port>` only; rejects DNS-rebinding attempts with `403`).
  - Added `Origin` validation on non-`GET` requests and `Sec-Fetch-Site: cross-site` rejection (`403`).
  - Added 32-byte OS-CSPRNG per-launch session token (`getrandom`) injected into served `index.html` as `<meta name="atlas-token">` and verified in constant time (`subtle`) via `X-Atlas-Token` on all `/api/*` routes except `/api/health`.
  - Added `1 MiB` request body size limit (`DefaultBodyLimit`).
  - Migrated all dashboard API calls to a shared `apiFetch` helper sending `X-Atlas-Token`.
  - Removed legacy Python stack (`server/`, `engine/`, and CI Python job) after migrating remaining sync tests to Rust.

### Added
- **Fail-Closed Safety Engine & COM Recycle Bin (WS2, WS12 #1–#2, #8)**:
  - Added `rust-scanner/src/safety.rs` (`check_deletable`) used by every destructive path: canonicalizes via `GetFinalPathNameByHandleW`, rejects reparse points/junctions, blocks non-fixed drives (`GetDriveTypeW != DRIVE_FIXED`), checks `SHQueryRecycleBinW` to block items that exceed Recycle Bin quota or live on volumes with the bin disabled, dynamically protects OS/drive/profile/known-folder/ATLAS roots, and recursively checks directories (200k entries / 10s fail-closed cap) to protect CAD/BIM/creative masters.
  - Added AI-agent user data protection (`~/.claude/`, `~/.codex/`, `~/.gemini/`, `~/.cursor/`, `~/.continue/`, `.aider*`, `~/.ollama/` config, and `memory` folders), allowing only explicit `cache`, `logs`, and `temp` subfolders as `moderate`.
  - Replaced `SHFileOperationW` with COM `IFileOperation` (`FOFX_RECYCLEONDELETE` + `IFileOperationProgressSink`) so items that would be permanently deleted are aborted instead of silently nuked.
  - Added server-side 15-minute `PlanStore` (`plan_id` + `item_ids`) with execution-time TOCTOU re-validation (existence, size, mtime, `check_deletable`), allowlisted cache-clean targets, server-side duplicate keep-one-copy enforcement, isolated per-item failure handling, and measured free-space delta reporting (`GetDiskFreeSpaceExW`).
  - Added hardlink deduplication via `GetFileInformationByHandle` (`(volume serial, file index)`) so WinSxS and pnpm-store hardlinks are excluded from duplicates and never double-counted.
- **Append-Only Operations Journal & Undo (WS3)**:
  - Added `rust-scanner/src/journal.rs` recording every executed action atomically to `<data_dir>/journal.jsonl`.
  - Added `GET /api/history` and `POST /api/restore` enumerating `FOLDERID_RecycleBinFolder` and restoring items without overwriting (`name (restored).ext` on conflict).
  - Added Command Center **Undo last cleanup** bar and full **History & Undo** dashboard view (`HistoryAndUndo.tsx`).
- **Project- & Git-Aware Guard (WS4)**:
  - Added `rust-scanner/src/project_guard.rs` blocking cleanup inside dirty/unpushed Git worktrees and untracked non-ignored files, guarding build artifacts (`node_modules`, `target`, `.next`, `dist`, `build`, `.venv`, `__pycache__`, etc.) for active projects (< `N` days inactive, default 14, configurable in Settings), and validating `git worktree remove` (without `--force`) against `git worktree list --porcelain` absolute paths.
- **Risk Tiers, User Exclusions, Honest UI & Accessibility (WS5, WS12 #3, #5–#6)**:
  - Added `safe` / `moderate` / `advanced` risk tiers across cleanable items (only `safe` preselected; AI models, Downloads, installers, and user-authored files are `advanced`).
  - Added user exclusions (paths & globs) and permanently ignored duplicate groups persisted in `<data_dir>/settings.json` and enforced server-side, with `"Excluded by your rules: N items"` echoed in every plan.
  - Renamed keyword/threshold prompt bar to **Smart Filter**, surfaced block reasons on blocked items, and displayed estimated vs. measured freed space.
  - Added Duplicate Finder ergonomics (sort by size/count/path, ignore forever, select duplicates inside folder, open in Explorer, Recycle Bin only).
  - Added HiDPI font scaling (`90%–150%`), `prefers-reduced-motion` support, keyboard navigation, accessible table fallbacks for charts, and CI `axe-core` accessibility tests (`npm run test:a11y`).
- **Fast MFT + USN Incremental Index, Merkle Duplicate Folders & Live Treemap (WS6, WS12 #4, #9–#11)**:
  - Added `rust-scanner/src/mft.rs` and `rust-scanner/src/index.rs` for elevated NTFS MFT enumeration (`FSCTL_ENUM_USN_DATA`), LZ4-compressed persistent index keyed by volume serial + USN journal ID, and incremental `FSCTL_READ_USN_JOURNAL` delta rescans with automatic `rayon` fallback when non-elevated or non-NTFS.
  - Added Merkle-tree duplicate and similar folder detection, live SSE folder-delta streaming (`/api/storage/stream`), explicit reporting of inaccessible other-user profile folders, cloud placeholder non-hydration tests, and `atlas --bench <drive>`.
- **CLI, JSON Envelope & Read-Only MCP Server (WS7)**:
  - Added `rust-scanner/src/cli.rs` with `atlas scan`, `atlas plan`, `atlas clean` (dry-run default; `--apply` required), `atlas history`, `atlas restore`, `atlas status`, `atlas selftest`, and `atlas mcp`.
  - Shipped read-only stdio MCP server exposing 5 tools (`scan_summary`, `top_folders`, `duplicates`, `plan_cleanup`, `history`) with no execute/delete tool.
  - Added `docs/AGENTS.md`, `docs/skills/atlas/SKILL.md`, and `llms.txt`.
- **Pro-App, AI Model, Package, Windows Cleaners & NTFS LZX Compression (WS8, WS12 #7, #12)**:
  - Added `rust-scanner/src/cleaners/` covering pro-app junk (Revit `*.NNNN.rvt`/`*.NNNN.rfa` keeping newest 3, Revit journals >30d, AutoCAD `.bak`/`.sv$`/`.dwl`/`.dwl2` with newer `.dwg`, Blender `.blend1`–`.blend32`, Adobe media caches), AI model caches (Ollama, Hugging Face, LM Studio, ComfyUI, torch hub, whisper — always `advanced`), package caches (npm, pnpm, yarn, bun, cargo, pip, uv, poetry, conda, NuGet, Gradle, Maven, Go), Windows Update / Delivery Optimization / WER / crash dumps, `DISM` opt-in preview, and info-only hiberfil/pagefile reporting.
  - Added `min_age_days` filtering across cleaners.
  - Added reversible NTFS LZX cold-folder compression (`compact.exe /C /S /EXE:LZX` with `compact /U` undo) for zero-data-loss space reclamation.
- **Reversible Startup Manager & Uninstall Leftovers (WS9)**:
  - Added `rust-scanner/src/startup.rs` and `StartupAndUninstallPanel.tsx` for reversible `StartupApproved\Run` toggling (journaled for undo), read-only boot duration from `Microsoft-Windows-Diagnostics-Performance` (Event 100), visible native uninstall (stripping silent flags), leftover file scanning through `check_deletable` → Recycle Bin, and orphaned `Uninstall` registry key reporting with mandatory `.reg` backup before opt-in removal.
- **"What Grew?" Snapshot Diff (WS10)**:
  - Added `rust-scanner/src/snapshots.rs` saving up to 12 compact storage snapshots in `<data_dir>/snapshots/` and `WhatGrewPanel.tsx` on the Command Center comparing top 20 growing folders since last scan or last week with Inspect and Clean actions.
- **Packaging, Release Checksums, Trust Docs & Arabic RTL Polish (WS11, WS12 #13–#14)**:
  - Added WinGet manifests (`packaging/winget/`), Scoop manifest (`packaging/scoop/atlas.json`), Authenticode code-signing guide (`packaging/README.md`), and GitHub Actions release workflow (`.github/workflows/release.yml`) publishing `SHA256SUMS.txt`.
  - Updated `README.md` (with factual competitor comparison table, Honest Limits, and no-dark-patterns pledge) and `SECURITY.md` (full localhost threat model).
  - Completed Arabic (`ar`) localization and RTL layout/accessibility polish across all new v1.3 dashboard views.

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

[Unreleased]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v0.1.612...HEAD
[0.1.612]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v0.1.61...v0.1.612
[0.1.61]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v0.1.6...v0.1.61
[0.1.6]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v0.1.5...v0.1.6
[0.1.5]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v1.3.0...v0.1.4
[1.3.0]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/dark13b/Rust-PC-Cleaner/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/dark13b/Rust-PC-Cleaner/releases/tag/v1.0.0
