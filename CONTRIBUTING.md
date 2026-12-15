# Contributing to ATLAS

Thank you for your interest in contributing to **ATLAS** (`dark13b/Rust-PC-Cleaner`). This guide covers local setup, build and test commands, mandatory safety rules, and pull request guidelines.

## Prerequisites

- **OS:** Windows 10 or Windows 11 (x64)
- **Rust:** Stable toolchain (`rustup` / `cargo`, Rust 1.75+)
- **Python:** Python 3.10+ with `psutil` (`pip install psutil`)
- **Node.js:** Node.js 18+ (20 LTS recommended) and `npm`

## Local Development Setup

```powershell
# 1. Clone your fork
git clone https://github.com/<your-username>/Rust-PC-Cleaner.git
cd Rust-PC-Cleaner

# 2. Install Python runtime dependency
pip install psutil

# 3. Build the Rust scanner and live action engine
cd rust-scanner
cargo build --release
cd ..

# 4. Install and build the React + TypeScript dashboard
cd dashboard
npm ci
npm run build
cd ..
```

To run the dashboard in hot-reload development mode alongside the local API server:

```powershell
# Terminal 1 — Local API server (127.0.0.1:8742)
python server/api.py

# Terminal 2 — Vite dev server (127.0.0.1:5173)
cd dashboard
npm run dev
```

## Build & Verification Commands

Run these checks locally before opening a pull request:

```powershell
# Rust type-check & unit tests
cd rust-scanner
cargo check
cargo test
cd ..

# Dashboard TypeScript check & production build
cd dashboard
npm ci
npm run build
cd ..

# Python syntax check across server/ and engine/
Get-ChildItem -Path server, engine -Filter *.py -Recurse | ForEach-Object {
    python -m py_compile $_.FullName
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

# Python unit tests (when tests/ is present)
if (Test-Path tests) { python -m unittest discover -s tests -v }
```

## Non-Negotiable Safety Rules

Every contribution **must** uphold ATLAS's safety and privacy invariants. PRs that weaken any of these rules will be rejected:

1. **Recycle Bin Only:** All file/directory deletions must route through native Windows Recycle Bin (`SHFileOperationW` with `FOF_ALLOWUNDO`). Never introduce permanent unrecoverable deletions (`remove_file`, `remove_dir_all`, `Remove-Item -Force`, `rm -rf`).
2. **Dry-Run First:** Destructive or mutating actions must always produce a selectable dry-run preview before execution. Never run silent or automatic deletions.
3. **Preserve Denylists:** Never bypass or narrow the protected Windows system directory denylist (`C:\Windows`, `C:\Program Files`, `C:\Program Files (x86)`, `C:\ProgramData`, `C:\Recovery`, `C:\System Volume Information`) or the protected engineering/creative source extension denylist (`.dwg`, `.rvt`, `.ifc`, `.edb`, `.blend`, `.uproject`, `.psd`, `.ai`, `.skp`, `.prproj`, `.aep`, `.drp`, etc.).
4. **Localhost-Only Binding:** The API server must bind strictly to `127.0.0.1`. Never bind to `0.0.0.0` or add outbound telemetry, analytics, or cloud upload calls.
5. **Zero Personal Data in Git:** Never commit `data/`, `reports/`, `*.db`, `*.sqlite`, personal machine names, local user paths, or credentials.

## Pull Request Guidelines

1. Branch from `main` using a descriptive name (`feat/...`, `fix/...`, `docs/...`, `chore/...`).
2. Keep PRs focused on a single concern and include unit tests for new logic or bug fixes.
3. Use clear, concise commit messages (e.g., `feat(scanner): add --summary flag`, `fix(api): handle missing storage.json`).
4. Complete the Pull Request template checklist, verify all CI checks pass, and reference any related issue (`Closes #<number>`).

## Reporting Security Issues

Do not report security vulnerabilities in public issues or pull requests. See [SECURITY.md](SECURITY.md) for private disclosure instructions.
