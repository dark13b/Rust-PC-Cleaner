# ATLAS Native Desktop UI (GPUI — Opt-In Experimental)

ATLAS ships an **opt-in experimental native GPU-accelerated Rust desktop client** built with [Zed's GPUI framework](https://gpui.rs) (`desktop-gpui/`), offering zero browser runtime overhead for users who explicitly opt in via `atlas --gpui`.

> **Default Desktop Experience:** By default, `atlas.exe` uses the embedded single-source-of-truth UI (`dashboard/`) inside a native chromeless desktop window, which provides both Simple and Advanced Mode, Arabic/RTL localization, interactive folder-drilldown Treemap, and NTFS LZX compression. `desktop-gpui/` is retained as a clean, modular opt-in experimental client behind `--gpui`.

## Architecture

- **Dedicated Crate (`desktop-gpui/`)**: Kept separate from `rust-scanner/Cargo.toml` so `atlas.exe` stays lean and fast.
- **Direct Rust Backend + Loopback Health**: Connects directly to the `atlas_scanner` Rust engine (sharing `data_dir`, `journal.jsonl`, `settings.json`, and `ai_config.json`) while validating and probing the local `127.0.0.1` server URL when launched via `atlas --gpui`.
- **Safety Guarantees Preserved**:
  - **Dry-run preview modal** before any Recycle Bin action (`build_recycle_plan_for_paths_with_data_dir`).
  - **Keep-at-least-one duplicate guard** enforced in both UI selection and `validate_duplicate_group_recycle`.
  - **1-Click Undo** per session or individual item via `journal.jsonl`.
  - **ATLAS Warm Light + WCAG AAA High-Contrast theme** toggle (`Ctrl+H`) and full keyboard navigation (`Ctrl+1`..`Ctrl+6`, `Ctrl+R`, `Esc`, `Ctrl+Q`).

## Module Layout (`desktop-gpui/src/`)

```text
desktop-gpui/src/
├── main.rs            # Minimal GPUI bootstrap, keybindings, and window creation
├── nav.rs             # NavTab enum and GPUI actions! definitions
├── app.rs             # AtlasDesktopApp state, async command handlers, and Render impl
├── theme.rs           # ATLAS Warm Light Bento + WCAG AAA High-Contrast palette & formatters
├── backend/
│   ├── mod.rs         # Re-exports preserving crate::backend::* API
│   ├── config.rs      # LaunchConfig CLI parsing & loopback /api/health probe
│   ├── models.rs      # Snapshot, drive, folder, duplicate, and recycle preview types
│   ├── snapshot.rs    # Dataset loading, storage/cleaners scans, and report pruning
│   ├── actions.rs     # Dry-run previews, duplicate guard, Recycle Bin execution, and Undo
│   └── settings.rs    # Settings persistence, duplicate ignore list, and AI metadata preview
└── views/
    ├── mod.rs         # Public view exports and render_active_view router
    ├── primitives.rs  # Badges, bento cards, buttons, KPI tiles, and formatting helpers
    ├── treemap.rs     # 2D Squarified Treemap layout algorithm and unit tests
    ├── chrome.rs      # Sidebar, top bar, status banners, selection bar, and dry-run modal
    ├── overview.rs    # Command Center overview and category bars
    ├── storage.rs     # Storage Explorer view
    ├── duplicates.rs  # Duplicate Finder view
    ├── cleaners.rs    # Cleaners & Organizer view
    ├── history.rs     # History & Undo view
    └── settings.rs    # Settings & AI Advisor view
```

## Build & Run

```powershell
# Build the native GPUI desktop binary
cd desktop-gpui
cargo build --release

# Run standalone
cargo run --release

# Run unit & safety tests
cargo test --manifest-path desktop-gpui/Cargo.toml
```

## Launching via `atlas --gpui`

Place `atlas-desktop.exe` next to `atlas.exe` and pass the opt-in `--gpui` flag:

```powershell
atlas --gpui
```

When `--gpui` is passed and `atlas-desktop.exe` is present beside `atlas.exe`, ATLAS launches it with `--url http://127.0.0.1:<port> --data-dir <data_dir>` (and `--focus-path <path>` when scoped). Without `--gpui`, `atlas.exe` launches the default chromeless desktop shell hosting `dashboard/`.
