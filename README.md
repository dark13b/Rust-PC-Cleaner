# ATLAS — Rust PC Cleaner & Personal Computer Intelligence Center

[![CI](https://github.com/dark13b/Rust-PC-Cleaner/actions/workflows/ci.yml/badge.svg)](https://github.com/dark13b/Rust-PC-Cleaner/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows_10%2F11-0078D6.svg)](#prerequisites)

**ATLAS** is a 100% local, privacy-first Windows PC auditing, storage intelligence, and safe cleanup platform. It combines a **32-thread Rust parallel scanner (`rayon` + `BLAKE3`)** with `--json` / `--summary` CLI reporting, a native Windows Recycle Bin action engine (`SHFileOperationW`) with multilingual prompt filters and safe merged Git branch pruning, and an **18-view React + TypeScript dashboard** localized in **8 languages** (**EN · AR (RTL) · DE · ES · ZH · TR · JA · KO**).

> **Verified Benchmark:** **8.3M files scanned in 4.4 minutes across 32 threads** on NTFS drives, measuring true allocated disk size (`GetCompressedFileSizeW`) and performing two-stage parallel **BLAKE3** hashing for exact duplicate detection.

---

## Prerequisites

- **OS:** Windows 10 or Windows 11 (x64)
- **Rust:** Stable toolchain (`rustup` / `cargo`, Rust 1.75+)
- **Python:** Python 3.10+ with `psutil` (`pip install psutil`)
- **Node.js:** Node.js 18+ (20 LTS recommended) and `npm`

## Quick Start

### Option A: Download `atlas-windows-x64.exe` (Zero-Install — Recommended)

No Python, Node.js, or Rust toolchain required. Just download and run a single ~5 MB executable:

1. Download **`atlas-windows-x64.exe`** (and optional `SHA256SUMS.txt`) from the [Latest GitHub Release](https://github.com/dark13b/Rust-PC-Cleaner/releases/latest).
2. *(Optional)* Verify integrity in PowerShell:
   ```powershell
   Get-FileHash .\atlas-windows-x64.exe -Algorithm SHA256
   ```
3. Double-click **`atlas-windows-x64.exe`** (or run it from PowerShell).
   - ATLAS binds strictly to `http://127.0.0.1:8742`, runs an instant system bootstrap into `%LOCALAPPDATA%\ATLAS\data`, and automatically opens the 18-view dashboard in your default browser.
   - Click **Start Full PC Scan** on the welcome banner to run your first read-only deep scan.
   - Optional CLI flags: `--portable` (store data in `./atlas-data` next to the `.exe`), `--no-browser`, `--port <PORT>` (or `ATLAS_PORT` / `ATLAS_DATA_DIR` env vars).

### Option B: Build from Source (Developers)

#### 1. Clone and Install Python Runtime Dependency
```powershell
git clone https://github.com/dark13b/Rust-PC-Cleaner.git
cd Rust-PC-Cleaner
pip install psutil
```

### 2. Build the Rust Engines
```powershell
cd rust-scanner
cargo build --release
cd ..
```

### 3. Run the Full Read-Only Audit
```powershell
python engine/run_audit.py all
```

### 4. Build the Dashboard Frontend
```powershell
cd dashboard
npm ci
npm run build
cd ..
```

### 5. Launch ATLAS Locally
```powershell
python server/api.py
```

Open **http://127.0.0.1:8742** in your browser.

---

## Architecture Overview

ATLAS is organized into four focused layers that communicate exclusively over local files (`data/`) and localhost HTTP (`127.0.0.1:8742`):

```text
+-------------------------------------------------------------------+
|  dashboard/   React 18 + TypeScript + Vite + Tailwind + Recharts  |
|  18 interactive views, Live Prompt Bar, 8 Languages + Arabic RTL  |
+-------------------------------+-----------------------------------+
                                | HTTP (127.0.0.1:8742 only)
+-------------------------------v-----------------------------------+
|  server/api.py   Python ThreadingHTTPServer + psutil telemetry    |
|  Serves static UI, audit JSON datasets, 2s live telemetry & exec  |
+----------------+--------------------------------+-----------------+
                 |                                |
+----------------v----------------+  +------------v-----------------+
|  rust-scanner/src/main.rs       |  | rust-scanner/src/bin/        |
|  32-thread rayon NTFS scanner   |  |   atlas_action.rs            |
|  GetCompressedFileSizeW + BLAKE3|  | Live prompt parser, dry-run  |
+----------------+----------------+  | preview, SHFileOperationW    |
                 |                   +------------------------------+
+----------------v--------------------------------------------------+
|  engine/ (01..06 + run_audit.py)                                  |
|  Read-only audit modules: tools, hardware, storage, git, OS, plan |
+-------------------------------------------------------------------+
```

### Core Components

- **Rust 32-Thread Parallel Scanner (`rust-scanner/src/main.rs`)**: Uses `rayon` work-stealing across CPU cores, queries true Windows allocated size via `GetCompressedFileSizeW`, excludes `$Recycle.Bin`, skips reparse points and cloud-only OneDrive placeholders, verifies live file existence, computes two-stage **BLAKE3** hashes for zero-false-positive duplicate detection, and supports `--json`, `--summary`, `--data-dir <PATH>`, and `--help` CLI flags.
- **Rust Live Section Action Engine (`rust-scanner/src/bin/atlas_action.rs`)**: Powers the Live Section Prompt Bar across all 18 views with multilingual prompts (8 languages), **KB/MB/GB/TB** size thresholds (English & Arabic), age thresholds (`> 90d`, `older than 30 days`), extension filters (`*.log`, `*.tmp`), safe merged Git branch pruning (`git branch -d` only), selectable **Dry-Run Preview**, and native Windows Recycle Bin execution (`SHFileOperationW`).
- **Native Rust Collectors & Optional Python Audit Pipeline (`rust-scanner/src/collectors.rs`, `engine/`, `server/api.py`)**: Collects hardware, Git repository/worktree/merged-branch inventory, duplicate/idle MCP & AI-agent processes, read-only Docker/WSL2 `.vhdx` disk sizes, applications, OS, and security posture into local `data/` JSON files (gitignored) and streams 2-second live CPU/RAM/Disk/Network/GPU telemetry.
- **18-View Interactive Dashboard (`dashboard/`)**: Command Center, Storage Explorer (clickable Treemap), File Intelligence, Duplicate Finder, Forgotten Files, Project Observatory, Git Repositories, Worktree Manager, Scratch & AI Workspaces, Applications, Hardware Health, System Health, RAM & Performance, Security & Privacy, Cleanup Planner, Skills & Tools, Audit History, and Settings — with `Ctrl+K` Command Palette, Live Disk Inspector Drawer, and **8-language localization** (**EN, AR (RTL), DE, ES, ZH, TR, JA, KO**).

---

## Safety Guarantees

| Guarantee | Mechanism |
| --- | --- |
| **Localhost-Only Server** | Binds strictly to `127.0.0.1:8742` (configurable via `ATLAS_PORT`); never listens on `0.0.0.0`. |
| **Zero Permanent Deletion** | Uses native Win32 `SHFileOperationW` with `FOF_ALLOWUNDO` to move targets to the Windows Recycle Bin only. |
| **Dry-Run Preview Required** | Every cleanup action previews matched files and sizes for explicit selection before execution. No automatic deletions. |
| **Protected System Paths** | Hardcoded denylist blocks `C:\Windows`, `C:\Program Files`, `C:\Program Files (x86)`, `C:\ProgramData`, `C:\Recovery`, and `C:\System Volume Information`. |
| **Protected Creative & Engineering Assets** | Blocks deletion of `.dwg`, `.rvt`, `.ifc`, `.edb`, `.blend`, `.uproject`, `.psd`, `.ai`, `.skp`, `.prproj`, `.aep`, `.drp`, and related CAD/BIM/3D/design source extensions. |
| **100% Local & Private** | Zero telemetry, zero analytics, zero cloud uploads. Personal audit outputs (`data/`, `reports/`, `*.db`) are excluded via `.gitignore`. |

See [SECURITY.md](SECURITY.md) for the full security model and vulnerability disclosure policy.

---

## Roadmap

Planned milestones — including deeper `atlas_action` filters, safe merged Git branch pruning, MCP process monitoring, expanded Arabic RTL coverage, optional SMART/DISM diagnostics, and native Windows packaging — are tracked on the **[Public Roadmap & Issues](https://github.com/dark13b/Rust-PC-Cleaner/issues)**.

## Contributing & License

- Contributions are welcome — please read [CONTRIBUTING.md](CONTRIBUTING.md) and review the non-negotiable safety rules before opening a PR.
- Release history is maintained in [CHANGELOG.md](CHANGELOG.md).
- Licensed under the [Apache License 2.0](LICENSE).
