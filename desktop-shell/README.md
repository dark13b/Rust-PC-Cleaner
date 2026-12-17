# ATLAS Native Desktop UI (GPUI)

ATLAS ships a **native GPU-accelerated Rust desktop application** built with [Zed's GPUI framework](https://gpui.rs) (`desktop-gpui/`), replacing WebView2/Tauri wrappers with zero browser runtime overhead.

## Architecture

- **Dedicated Crate (`desktop-gpui/`)**: Kept separate from `rust-scanner/Cargo.toml` so `atlas.exe` stays lean and fast.
- **Direct Rust Backend + Loopback Health**: Connects directly to the `atlas_scanner` Rust engine (sharing `data_dir`, `journal.jsonl`, `settings.json`, and `ai_config.json`) while validating and probing the local `127.0.0.1` server URL when launched via `atlas --desktop`.
- **Safety Guarantees Preserved**:
  - **Dry-run preview modal** before any Recycle Bin action (`build_recycle_plan_for_paths_with_data_dir`).
  - **Keep-at-least-one duplicate guard** enforced in both UI selection and `validate_duplicate_group_recycle`.
  - **1-Click Undo** per session or individual item via `journal.jsonl`.
  - **ATLAS Dark + High-Contrast theme** toggle (`Ctrl+H`) and full keyboard navigation (`Ctrl+1`..`Ctrl+6`, `Ctrl+R`, `Esc`, `Ctrl+Q`).

## Build & Run

```powershell
# Build the native GPUI desktop binary
cd desktop-gpui
cargo build --release

# Run standalone
cargo run --release
```

## Launching via `atlas --desktop`

Place `atlas-desktop.exe` next to `atlas.exe` and run:

```powershell
atlas --desktop
```

`atlas --desktop` automatically detects `atlas-desktop.exe` beside `atlas.exe` and launches it with `--url http://127.0.0.1:<port> --data-dir <data_dir>`. If `atlas-desktop.exe` is not present, `atlas --desktop` gracefully falls back to the system browser.
