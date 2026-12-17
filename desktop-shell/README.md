# ATLAS Native Desktop Shell (WebView2 / Tauri)

ATLAS supports two lightweight native desktop modes without bundling Electron:

1. **Zero-overhead Built-in Desktop Window (`atlas --desktop`)**
   - Uses the system's Microsoft Edge WebView2 / Chromium app-mode runtime with an isolated profile under `<data_dir>/desktop-profile`.
   - Enforces the exact `127.0.0.1` loopback + `X-Atlas-Token` security boundary.
   - Falls back cleanly to the default browser (`atlas --browser`) if no app-mode host is found.

2. **Tauri v2 / WebView2 Packaging Scaffold (`desktop-shell/tauri.conf.json`)**
   - Optional native MSI/NSIS packaging wrapper pointing at `http://127.0.0.1:8742` with strict loopback CSP and `withGlobalTauri: false`.
   - Combine with `atlas --tray` for minimize-to-tray + scheduled read-only growth alerts.
