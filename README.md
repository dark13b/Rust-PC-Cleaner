# ATLAS — Rust PC Cleaner & Personal Computer Intelligence Center

A fast, privacy-first, **100% local** PC auditing, storage intelligence, and safe cleanup platform powered by a **32-thread Rust parallel scanner (`rayon` + `BLAKE3`)**, a native Windows Recycle Bin executor (`SHFileOperationW`), and an interactive **18-view React + TypeScript + Framer Motion** dashboard.

## Key Features

- **Rust 32-Thread Parallel Scanner (`rust-scanner/src/main.rs`)**
  - Uses `rayon` work-stealing across all CPU cores to scan millions of files across NTFS drives in minutes.
  - Queries true Windows allocated disk size (`GetCompressedFileSizeW`) so sparse/compressed files are never over-counted.
  - Excludes `$Recycle.Bin` from active file/duplicate reports, skips reparse points & cloud-only OneDrive files safely, and verifies live file existence before output.
  - Parallel **BLAKE3** two-stage cryptographic hashing for exact, zero-false-positive duplicate detection.

- **Rust Live Section Action Engine (`rust-scanner/src/bin/atlas_action.rs`)**
  - Powers a **Live Section Prompt Bar** across all 18 views (English & Arabic prompts supported).
  - Live-verifies current disk state in milliseconds, generates a selectable **Dry-Run Preview**, and executes safe deletions natively via Windows Recycle Bin (`SHFileOperationW`).
  - Strictly blocks protected Windows system directories and protected engineering/creative source assets (`.dwg`, `.rvt`, `.ifc`, `.edb`, `.blend`, `.uproject`, `.psd`, `.ai`, `.skp`, `.prproj`, `.aep`, `.drp`).

- **Interactive Light-Mode Bento Dashboard (`dashboard/`)**
  - **18 Specialized Views:** Command Center, Storage Explorer (clickable Treemap), File Intelligence, Duplicate Finder, Forgotten Files, Project Observatory, Git Repositories, Worktree Manager, Scratch & AI Workspaces, Applications, Hardware Health, System Health, RAM & Performance (with 2-second Live Telemetry Monitor), Security & Privacy, Cleanup Planner, Skills & Tools, Audit History, and Settings.
  - **Interactive Experience:** 2D Physics *Storage Gravity Universe*, *Orbital Drive Solar System*, *macOS-style Magnification Floating Dock*, *Living ATLAS Companion Orb*, Raycast-style `Ctrl+K` Command Palette, *Live Disk Inspector Drawer*, and full **English / Arabic (RTL)** support.

- **Privacy & Safety First**
  - Binds exclusively to `127.0.0.1:8742` (localhost only).
  - Zero cloud uploads, zero telemetry, zero automatic deletions.

## Quick Start

### 1. Build the Rust Engines
```powershell
cd rust-scanner
cargo build --release
```

### 2. Run the Full Read-Only Audit
```powershell
python engine/run_audit.py all
```

### 3. Build the Dashboard Frontend
```powershell
cd dashboard
npm install
npm run build
```

### 4. Launch ATLAS Locally
```powershell
python server/api.py
```
Then open **http://127.0.0.1:8742** in your browser.
