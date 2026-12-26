# ATLAS UI Redesign Report — Hybrid A+B+C (All Pages & Shared Chrome)

> **Status:** **Implemented & Verified** (all builds, unit tests, accessibility checks, i18n parity checks, and rubric audits pass).
> **Architecture Shipped:** **Hybrid A+B+C** — Option A Command Rail shell + Option B Master-Detail Split Inspector on dense workflows + Option C full-width visual anchors & URL-synced sub-tabs.
> **Git State:** No commits, no merges, and no pushes were performed. (`desktop-gpui/` contains pre-existing local modifications untouched by this web dashboard redesign pass.)

---

## 1. Verification Results (Final Green Run)

All checks executed from `dashboard/` via `npm.cmd`:

| Check | Command | Result |
| :--- | :--- | :--- |
| **TypeScript + Production Build** | `npm.cmd run build` (`tsc -b && vite build`) | **EXIT 0** (2084 modules, built in 2.52s) |
| **Unit & Integration Tests** | `npm.cmd run test` | **EXIT 0** (**13/13** files, **152/152** tests passed) |
| **Accessibility Audit (axe-core)** | `npm.cmd run test:a11y` | **EXIT 0** (**28/28** passed, 0 serious/critical violations) |
| **Locale Key Parity (8 languages)** | `npm.cmd run test:i18n` | **EXIT 0** (**8 locales**, **1552/1552** keys each: `en`, `ar`, `de`, `es`, `ja`, `ko`, `tr`, `zh`) |

### Live-UI Rubric Grep Audit (`dashboard/src/`, excluding `*.test.*` & `locales/`)

| Pattern | Result | Notes |
| :--- | :--- | :--- |
| `Sparkles` icon | **0 hits** | Replaced with `Eraser`, `FolderCode`, `SlidersHorizontal` |
| `animate-pulse` | **0 hits** | Removed from `DiskMapPage.tsx` and `Phase5SystemPanels.tsx` |
| `bg-gradient` | **0 hits** | Flat solid surfaces only |
| `border-l-` / `border-s-4` | **0 hits** | Clean flat hairline dividers (`1px #E6E4DF` / dark var) |
| `uppercase` | **0 live UI hits** | Only `utils/pageReport.ts:611` offline print-export HTML CSS |
| ` · ` (mid-dot separator) | **0 live UI hits** | Only `utils/exportReport.ts:205` and `utils/pageReport.ts:625` offline exported HTML metadata |
| `Phase 3` / `Phase 4` / `Phase 5` | **0 comment/JSX hits** | Removed leaked internal jargon from code comments and all 8 locales |

---

## 2. Shared Chrome & Global Components

| Component / File | What Changed |
| :--- | :--- |
| **`dashboard/src/App.tsx`** | Implemented **Option A Command Rail**: narrow quiet left rail (`w-56`, `#F5F4F0` light / dark var), uniform `font-medium` active nav item (`bg-blue-50 text-blue-700`, no pill border), removed all-caps eyebrow group headers in favor of `space-y-4` vertical spacing, removed brand subtitle (`PC Intelligence Center`) and footer separator text (`127.0.0.1 · Local Only`), replaced `Sparkles` with `Eraser`/`FolderCode`. Added quiet single-row `h-14` header with outline `Refresh Audit` button. Removed global persistent `<SectionPromptBar>` banner above pages. Synced `?tab=` and preserved `?sub=`, `?drive=`, `?q=` query params across refresh (keeping `parseDeepLink` shape intact). Replaced generic 3-KPI-card flash with layout-matched `PageSkeleton`. Closed `inspectPath` inside `requestRecycle` to prevent nested modals. |
| **`dashboard/src/index.css`** | Added `--atlas-rail` (`#F5F4F0` / `#0F172A`) and `--atlas-border` (`#E6E4DF` / `#263244`), removed `bento-card` hover glow shadow, unified active nav weight, added flat underline `.view-tabs` styling and flat hairline `.drive-meter` rows. |
| **`dashboard/src/components/UiPrimitives.tsx`** | Exported reusable `SplitPane` (Option B master-detail container), `RowChevron` (visible `›` cue before hover), and `InfoTooltip` (moves secondary explanations out of on-page sublabels into tooltips). Flattened `BentoCard` to 1px outer hairline dividers. Kept `FreshnessBar` exported for compatibility returning `null` so zero timestamp/separator clutter renders. Updated `RiskBadge` to return `null` for default `'safe'` tier (exception-only badges). Switched `ChartTableToggle` to a quiet neutral segmented toggle. |
| **`dashboard/src/components/ViewTabs.tsx`** | Replaced floating pill tabs with flat underline active indicator (2px bottom bar). |
| **`dashboard/src/components/Charts.tsx`** | Redrew `MultiLineChart` with straight lines (`strokeLinejoin="miter"`, `strokeLinecap="square"`) and square `<rect>` markers always rendered for single/isolated data points. Switched `HorizontalBarChart` and `VerticalBarChart` to crisp flat `rx={0}` bars and square legend swatches. Removed `·` separators from chart tooltips and removed `(PHASE 5)` comment on Flame Graph section. |
| **`dashboard/src/components/DriveUsageCard.tsx`** | Converted to flat hairline clickable row with visible `RowChevron`, crisp `h-1.5` bar, and exception-only amber `Low space` badge at `>=80%` usage. |
| **`dashboard/src/components/WhatGrewPanel.tsx`** | Removed nested borders and competing filled blue toggles (quiet neutral baseline switch + outline empty-state CTA). |
| **`dashboard/src/components/PrecisionFilterBar.tsx`** | Flattened to hairline section dividers with neutral action buttons. |
| **`dashboard/src/components/SectionPromptBar.tsx`** | Removed global top-of-page mount from `App.tsx` and flattened nested card borders (kept exported for tests). |
| **`dashboard/src/components/InteractiveModals.tsx`** | Eliminated nested modal stacking in `RecycleConfirmModal` by swapping the single dialog in-place to `WhyProtectedBody` (`Escape` returns to confirm list). Flattened `InspectorDrawer` nested cards and removed `·` separator in blocked row. |
| **`dashboard/src/components/GlobalFileSearch.tsx`** | Replaced both ` · ` separators in the status line with `, `. |
| **`dashboard/src/components/LanguageSelector.tsx`** | Replaced `' · RTL'` with `' (RTL)'`. |
| **`dashboard/src/components/ShortcutCheatSheetModal.tsx`** | Replaced `text-[10px] font-bold uppercase tracking-wider text-slate-500` heading with `text-xs font-medium text-slate-500`. |

---

## 3. Page-by-Page Changes Shipped (All 4 Simple Mode + All 20 Advanced Mode Views)

### Simple Mode (4 Primary Views)

| # | View & File | Exact Changes Shipped |
| :--- | :--- | :--- |
| 1 | **Quick Clean** (`pages/QuickCleanPage.tsx`) | Removed `FreshnessBar`. Converted drives list to flat hairline clickable rows with straight capacity bar, exception-only amber `Low space` badge (`>80%`), and visible `›` cue. Moved `Compress a folder` behind a quiet collapsible section (subtitle moved to `title` tooltip). `CleanersPanel` owns the live estimate and single filled primary CTA. |
| 2 | **Disk Map — Simple** (`pages/DiskMapPage.tsx`) | **Option C** full-width flat Treemap as dominant visual anchor above the fold, drive switcher beside the map, URL-synced `?sub=map|largest|forgotten|grew&drive=...` underline sub-tabs, flat clickable folder table directly below (visible `›` cue, no duplicate path strings, capped at 10 + `Show more`). Removed `FreshnessBar`, `animate-pulse`, and hardlink/reparse jargon counts. Combined `storage.treemapTitle` and `p3.vizTreemap` in `aria-label` for accessibility. |
| 3 | **Duplicates — Simple** (`pages/DuplicatesPage.tsx`) | Removed `FreshnessBar` and 4 colored KPI tiles, replaced with a crisp 1-line recoverable summary. Synced `?sub=files|folders|near|audio` in URL. Hid ignored-groups banner when count is `0`. **Option B** master-detail split inspector with flat clickable rows (visible `›` cue, capped at 40 + `Show more`), side inspector for files/checkboxes/actions, strictly 1 filled primary CTA (`Move N selected to Recycle Bin`), BLAKE3/hardlink details moved into `title` tooltips, zero `·` separators or decorative badges. |
| 4 | **Undo & Settings — Simple** (`pages/UndoAndSettingsPage.tsx`) | Synced `?tab=undo|settings` in URL (`sub` param cleared when switching to `settings`) wrapping the redesigned History & Settings views below. |

---

### Advanced Mode (All 20 Views)

| # | View & File | Exact Changes Shipped |
| :--- | :--- | :--- |
| 5 | **Command Center** (`pages/CommandCenterPage.tsx`) | **Option A** dominant anchor (`"X GB ready to clean"`), 1 filled primary CTA, flat segmented square capacity bar, flat hairline clickable Drive rows (visible `›` cue, amber `Low space` badge only if `>80%`), and flat clickable `Needs review` list (capped at 5 + `Show more`, exception-only badges). Removed `FreshnessBar`, 6-tile rainbow KPI strip, `Sparkles`, `ScoreRing`, and zero-padded steps (`01`–`04`). Auto-hid empty `Priority Issues`, `Classification Mix`, and `Recommendations` sections. |
| 6 | **Cleaners & Compress** (`pages/CleanersAndOrganizer.tsx`) | **Option B** two-pane Master-Detail layout in `CleanersPanel`: left category checklist (`All` default, visible `›` cue, uniform `font-medium` active state) + right persistent Inspector (flat 1px `#E6E4DF` hairlines, capped at 30 + `Show more` / `VirtualList` over 80, strictly 1 filled `#1D4ED8` CTA). Synced `?sub=cleaners|compress|games|organizer` in URL. Replaced `Sparkles` with `Eraser`, stripped `·` separators, violet styling, and `Phase 4`/`Phase 5` jargon. Hid empty `RulePackTrustSection` unless rules exist or an error occurs. Flattened `FolderCompressionPanel` & `SmartFolderOrganizerPanel`. Preserved `Select recommended` (`quickClean.lowRisk`) button and `useState(!simpleMode)` for `PrecisionFilterBar` (open in Advanced Mode, collapsed in Simple Mode). |
| 7 | **Storage Explorer** (`pages/DiskMapPage.tsx`) | Same **Option C** full-width Treemap + flat folder table anchor above the fold with secondary views (`largest`, `forgotten`, `grew`) organized into URL-synced underline sub-tabs so the main map stays focused. |
| 8 | **File Intelligence** (`pages/FileIntelligencePage.tsx`) | Removed `FreshnessBar`, KPI clutter tiles, and decorative violet category badges (plain text category; badges strictly for exceptions). Added visible `›` cue, URL-synced `?q=&cat=&sort=`, and collapsed `CloudFootprint` & `Forensics` inside a `"Cloud footprint and file checks"` disclosure. |
| 9 | **Duplicate Finder** (`pages/DuplicatesPage.tsx`) | Same **Option B** Master-Detail split inspector as Simple Mode with 1-line summary, URL-synced sub-tabs (`files`, `folders`, `near`, `audio`), inline smart-selection controls, 1 filled primary CTA, tooltips for BLAKE3/hardlinks, and 40-group initial `Show more` cap. |
| 10 | **Forgotten Files** (`pages/ForgottenFilesPage.tsx`) | Removed `FreshnessBar`; dominant flat clickable table with visible `›` cue and exception-only badges. Synced `?q=&sort=` to URL. Auto-hid empty chart and collapsed `ColdArchive` & `SupersededInstallers` inside a `"Cold archive and old installers"` disclosure. |
| 11 | **Project Observatory** (`pages/ProjectsAndDev.tsx`) | Deleted `FreshnessBar` and KPI tile grid (replaced with 1-line summary). Eliminated 3-level nested borders in favor of flat hairline expandable rows with visible `›` cue and `Show more` cap. Removed default `Protected` violet badges and hid empty `Project Caches` subsection. |
| 12 | **Git Repositories** (`pages/ProjectsAndDev.tsx`) | Deleted `FreshnessBar` and 5 colored KPI tiles. Synced `?filter=all|dirty|stale|inactive` in URL. Removed default `Clean` badge (exception-only `Dirty`, `Unpushed`, `Stale`, `Inactive` badges). Flat hairline clickable rows with visible `›` cue and `Show more`. Hid empty `Duplicate Clones` subsection. |
| 13 | **Worktree Manager** (`pages/ProjectsAndDev.tsx`) | Deleted `FreshnessBar`, 4 KPI tiles, `·` separators (`repo_name · branch`), and neutral size badges. Flat hairline list with exception-only `Dirty` / `Inactive` badges, visible `›` cue, and `Show more`. |
| 14 | **Scratch & AI Workspaces** (`pages/ProjectsAndDev.tsx`) | Replaced `Sparkles` icon with `FolderCode`. Deleted `FreshnessBar` and KPI clutter. Hid empty AI Workspace subsections; flattened lists with `Show more`. Paired with flattened `Phase4DevPanels.tsx` (1-line summary, hairline rows, quiet outline Scan controls). |
| 15 | **Applications** (`pages/SystemAndSecurity.tsx`) | Deleted `FreshnessBar` and 4 KPI tiles. Grouped secondary panels under URL-synced `?sub=installed|startup|packages|leftovers` underline sub-tabs. Flat clickable rows with visible `›` cue and `Show more` (row actions moved into expanded row detail; overlapping software shown as plain comma-separated text). |
| 16 | **Hardware Health** (`pages/SystemAndSecurity.tsx`) | Deleted `FreshnessBar` and `·` separators. Showed each hardware fact **once** (collapsed `<details>` live probe for `SmartNvme`/`BatteryHealth` instead of duplicating main cards). Removed default `Healthy` badges (exception-only wear/temp/unhealthy badges). Hid NVIDIA GPU section when no NVIDIA GPU is detected. |
| 17 | **System Health** (`pages/SystemAndSecurity.tsx`) | Deleted `FreshnessBar` and 5 colored KPI tiles. Hid empty `Issues`, `System Errors`, and `App Errors` sections, rendering a single clean all-clear state with Scan CTA when healthy. Exception-only badges for critical/high-frequency events. |
| 18 | **RAM & Performance** (`pages/SystemAndSecurity.tsx`) | Deleted `FreshnessBar` and `·` separators. Added compact single-row live metrics bar above the dominant straight-line + square-marks `MultiLineChart` (all 3 series set `showDots: true` so isolated points stay visible). Single filled primary CTA (`Start live monitor` / `Pause live monitor`) and 2 clean table view toggles. |
| 19 | **Security & Privacy** (`pages/SystemAndSecurity.tsx`) | Deleted `FreshnessBar` and 5 colored KPI tiles (including red `0` exposed ports). Replaced with 1-line posture summary with exception-only badges. Hid empty `Credentials` and `Ports` sections. Flattened `PrivacyBlueprintsPanel` (removed `Default` badge and multiple filled blue `Apply` buttons; quiet outline `Apply`/`Revert` + inline confirm). |
| 20 | **Cleanup Planner** (`pages/PlanningAndMeta.tsx`) | Replaced `Sparkles` with `SlidersHorizontal`. Removed nested tier boxes and redundant `Safe`/timeline/confidence badges. Kept 1 filled primary CTA + sticky selection bar. Synced `?risk=` and `?conf=` in URL. Flat expandable rows with `Show more`; preserved `data-atlas-row=""` and `tabIndex={0}` with `focus-visible` ring for `j`/`k`/`Space` keyboard navigation. |
| 21 | **Skills & Tools** (`pages/PlanningAndMeta.tsx`) | Deleted `FreshnessBar`. Removed default blue badges on available tools (exception-only `Skipped` / `Missing` badges). Capped rows with `Show more`. |
| 22 | **Audit History** (`pages/PlanningAndMeta.tsx`) | Replaced 5 separate rescan buttons with a single scope selector + `Scan` button. Removed default badges on health scores and `0` critical issues (coral badge only when `>0` critical issues). Capped rows with `Show more`. |
| 23 | **History & Undo** (`pages/HistoryAndUndo.tsx`) | Synced `?sub=history|recovery|quarantine` in URL. Removed `·` separators in `UndoLastCleanupBar`. Flattened nested session/item borders to 1px `#E6E4DF` hairlines with visible `›` cue. Exception-only badges (`failed_count > 0`, `blocked`, `error`, `expired`). Strictly 1 filled primary CTA (latest restorable session only; row actions outline). Capped sessions (15) and items (25) with `Show more`. |
| 24 | **Settings** (`pages/PlanningAndMeta.tsx`) | Converted 8+ stacked bordered cards into clean hairline-grouped sections. Enforced **strictly 1 label per HTML input** (secondary help moved into `title` tooltips; validation errors shown inline). Instant optimistic saves without competing filled buttons. |

---

## 4. Supporting Panel Components

| File | Changes Shipped |
| :--- | :--- |
| **`components/Phase3ScanPanels.tsx`** | Removed `·` separators, default `Read-only` badges, and violet DISM button; flattened nested borders to hairline dividers across overhead, diff, reparse, volumes, cloud, forensics, installers, autoruns, and AppX panels. |
| **`components/Phase3ActionPanels.tsx`** | Flattened `ColdArchivePanel`, `GameCompressPanel`, `BulkUninstallPanel`, and `RecoveryCenterPanel` to hairline lists; removed `·` separators and violet badges; quiet outline list actions; `Show more` cap (20). |
| **`components/Phase4DevPanels.tsx`** | Flattened `LocalAiHubPanel`, `ContainerRuntimeCard`, and `DevEcosystemAuditPanels` to hairline rows; replaced KPI boxes with 1-line summary; hid empty dev audit subsections; capped model lists with `Show more`; quiet outline Scan controls. |
| **`components/Phase4ProPanels.tsx`** | Flattened all 4 specialized cleaner cards to hairline lists; removed nested borders and subtitle walls (pledge/note in `title` tooltips); quiet outline Scan button; `Show more` cap (8). |
| **`components/Phase5CorePanels.tsx`** | Removed `·` separators (`OllamaAuditorPanel` keeps `127.0.0.1:11434` as plain mono text alongside `Local only`; `QuarantineVaultPanel` splits volume and TTL retention), removed nested borders, kept 1 filled primary button per panel, exception-only expiry badge, straight capacity bar and visible `›` cues on `SpaceStoryCard`. Removed `Phase 5` comments. |
| **`components/Phase5SystemPanels.tsx`** | Flattened `CorruptFiles`, `SqliteVacuum`, `VssWsl`, `Winapp2Import`, `PrivacyBlueprints`, `UninstallSentinel`, `PackageAudit`, `AdbCorpseFinder`, and `ContextMenuLockInspectorRow` to hairline rows. Removed `animate-pulse` on `<FileWarning>`, default `Available`/`Not-registered`/`Default` badges, multiple filled `Apply` buttons, and `·` separators. |
| **`components/StartupAndUninstallPanel.tsx`** | Flattened `StartupManagerPanel` (inline boot summary, hairline rows, `Show more` cap, removed default `HKCU`/`HKLM` & `Not-measured` badges) and `UninstallLeftoversModal` (flat hairline rows, safety gates preserved, removed leading `· ` from blocked reason). |

---

## 5. Copy, i18n & Localization Pass (All 8 Locales)

Updated `dashboard/src/locales/{en,ar,de,es,ja,ko,tr,zh}.ts`:
- **100% Key Parity:** Added `common.showMore` across all 8 locales (`1552/1552` keys each, verified by `node dashboard/scripts/check-locale-parity.mjs` and loaded cleanly as ES modules in Node v24).
- **Removed all ` · ` UI separators** across all 8 locales (`en`, `ar`, `de`, `es`, `ja`, `tr`, `zh` have **0** `·` characters remaining; `ko` retains only 6 native interpunct word conjunctions like `키워드·임계값`). Literal invalid Windows filename character `|` remains solely inside `settings.exclusionErrInvalid` and `validation.pathInvalid`.
- **Removed leaked internal jargon** across all 8 locales: removed `"Phase 4"` (and its translations in all languages) from `p4.proSectionSub`; removed `"Rust parallel"`, `"Rust-powered"`, `"Rust scanner"` from `duplicates.freshnessNote`, `command.firstRunSubtitle`, `spells.tipScanned`, `spells.paletteRescan`, `preset.tools.0`.
- **Replaced cute slogans & headings with plain literal copy** in `en.ts` (and mirrored cleaned keys across all 8 locales): `Gravity Universe` → `Folder size canvas`, `Orbital Drive Solar System` → `Drive capacity map`, `Guided Action Roadmap` → `Recommended cleanup steps`, `First-Run Setup` → `Local read-only setup`, `ATLAS Companion` → `ATLAS Status`, `All systems calm & cozy` → `No critical issues found`, `Zero-G Float` → `Free layout`, `Celebrate & Fire Confetti Burst` → `Run test notification`, `Magic` → `Extras`, `Paranoia Byte-Verify` → `Byte-for-byte verify`, `ADB CorpseFinder` → `Android leftover folders (ADB)`, `magic-byte` → `file header`, `Honest Coverage Disclosure` → `Unverified areas and audit limitations`, `Non-Destructive Audit` → `Read-only audit`, `Interactive Storage Map (Treemap)` → `Storage map`, `Interactive Recovery Calculator` → `Recovery calculator`.
- **Action-specific button labels:** Updated `cleaners.profileSaveBtn` (`Save profile`), `cleaners.profileUpdateBtn` (`Update profile`), and `p5.privacyApplyBtn` (`Apply setting`), while keeping `p3.loadBtn`, `p3/p4/p5.scanBtn`, `quickClean.ctaScan`, and `p4.honestLimitsBadge` unchanged to preserve existing UI test contracts.

---

## 6. Zombie Code & Violations Removed

1. Removed all rendered `FreshnessBar` calls across pages (kept stub export returning `null` for compatibility).
2. Removed all `Sparkles` icon imports and usages across the entire `dashboard/src/` tree.
3. Removed persistent global `<SectionPromptBar>` banner mount from `App.tsx`.
4. Removed `ScoreRing` decorative gauge and zero-padded `01`–`04` step numbers from `CommandCenterPage.tsx`.
5. Consolidated duplicate hardware cards (`SmartNvmeCard` / `BatteryHealthCard`) into collapsed live probes inside `HardwareHealthPage` so each fact renders once.
6. Removed `bento-card` hover glow shadow, rounded chart bars, circle chart markers, and competing filled primary pills across `index.css`, `Charts.tsx`, and `ViewTabs.tsx`.
7. Removed `animate-pulse` from `DiskMapPage.tsx` and `Phase5SystemPanels.tsx:106`.
8. Removed leaked `(PHASE 5)` comment in `Charts.tsx:1158` and all `Phase 3`/`4`/`5` jargon in live UI & locales.

---

## 7. Verification QA Fixes & Test Updates

Issues caught during verifier review and fixed immediately:
- **Production fixes:**
  - `PlanningAndMeta.tsx`: restored `data-atlas-row=""` + `tabIndex={0}` on `CleanupPlannerPage` rows (`j`/`k`/`Space` keyboard nav).
  - `Phase5SystemPanels.tsx:106`: removed `animate-pulse` on `<FileWarning>`.
  - `StartupAndUninstallPanel.tsx:839`: removed leading `· ` from blocked reason span.
  - `CleanersAndOrganizer.tsx`: restored `t('quickClean.lowRisk')` (`Select recommended`) button and `useState(!simpleMode)` for `filtersOpen` so Advanced Mode shows `PrecisionFilterBar` by default while Simple Mode stays quiet.
  - `Charts.tsx:1158`, `GlobalFileSearch.tsx:184-185`, `LanguageSelector.tsx:75`, `ShortcutCheatSheetModal.tsx:86`: cleaned remaining comment/middot/uppercase rubric hits.
- **Test files updated strictly for intentional redesign changes:**
  - `dashboard/src/a11y.test.tsx:250` — `DiskMapPage` Option C `largest` sub-tab.
  - `dashboard/src/security.test.tsx:422` — `DuplicatesPage` UI-06 40-group initial `Show more` cap.
  - `dashboard/src/ux_fixes.test.tsx:297` — `cleaners.resultMetrics` middot removal.
  - `dashboard/src/pages/CleanersPanel.test.tsx` — `Save profile` button label + custom profile rejection test run outside Simple Mode.

---

## 8. Notes & Optional Follow-Up

- **No Git Mutations:** All changes remain uncommitted in the working tree as requested (no `git commit`, `git merge`, or `git push`).
- **Optional Live Browser Walk-Through:** Chrome remote debugging was unavailable in this environment (`DevToolsActivePort` missing). You can enable `chrome://inspect/#remote-debugging` or run `npm.cmd run dev` inside `dashboard/` to visually spot-check all views in light, dark, and RTL Arabic modes.
