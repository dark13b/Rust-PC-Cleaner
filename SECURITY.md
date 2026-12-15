# Security Policy

## Supported Versions

| Version | Supported |
| ------- | --------- |
| 1.0.x   | Yes       |

## Security & Safety Model

ATLAS operates directly on local Windows filesystems. To minimize blast radius and prevent accidental data loss, the following invariants are enforced across the Rust engine (`rust-scanner/`) and local API server (`server/api.py`):

### 1. Localhost-Only Network Binding
- The HTTP server binds exclusively to `127.0.0.1` (default port `8742`, configurable via `ATLAS_PORT`).
- It never binds to `0.0.0.0` or exposes endpoints to the LAN or public internet.

### 2. Native Windows Recycle Bin Only (Zero Permanent Deletion)
- File and directory cleanup executes exclusively through the native Win32 Shell API (`SHFileOperationW`) with `FOF_ALLOWUNDO` enabled.
- ATLAS never performs permanent unrecoverable deletes (`std::fs::remove_file`, `std::fs::remove_dir_all`, `Remove-Item -Force`, or `rm -rf`) on user targets.
- Every cleanup action requires an explicit **Dry-Run Preview** and user selection before execution; no automatic or background deletions occur.

### 3. Strict Path & Extension Denylist
Both `rust-scanner/src/bin/atlas_action.rs` and `server/api.py` reject operations targeting protected system paths and creative/engineering source files:

- **Protected Windows System Directories** (case-insensitive prefix match):
  - `C:\Windows`
  - `C:\Program Files`
  - `C:\Program Files (x86)`
  - `C:\ProgramData`
  - `C:\Recovery`
  - `C:\System Volume Information`
- **Protected Engineering & Creative Source Extensions** (case-insensitive):
  - Core protected set: `.dwg`, `.rvt`, `.ifc`, `.edb`, `.blend`, `.uproject`, `.psd`, `.ai`, `.skp`, `.prproj`, `.aep`, `.drp`
  - Additional CAD/BIM/3D/design source assets: `.dxf`, `.rfa`, `.rte`, `.f2k`, `.db1`, `.rtd`, `.s2k`, `.e2k`, `.nwd`, `.3dm`, `.psb`, `.indd`, `.fig`, `.max`, `.c4d`

### 4. Privacy Boundaries
- **100% local execution**: scanning, BLAKE3 hashing, classification, and dashboard rendering all run locally on your machine.
- **Zero telemetry and zero cloud uploads**: ATLAS makes no outbound network requests to external servers.
- **Local-only audit artifacts**: scan outputs (`data/`, `reports/`, `*.db`, `*.sqlite`, `snapshots/`) are excluded from Git via `.gitignore`.

## Reporting a Vulnerability

If you discover a security issue — such as a path denylist bypass, localhost CSRF/binding issue, command injection, or unintended deletion behavior — please **do not** open a public GitHub issue.

Instead, report it privately using one of the following channels:

1. **GitHub Security Advisories (Preferred):**
   Submit a private report at [https://github.com/dark13b/Rust-PC-Cleaner/security/advisories/new](https://github.com/dark13b/Rust-PC-Cleaner/security/advisories/new).
2. **Direct Email:**
   Send details to **hzayni43@gmail.com** with the subject `[ATLAS Security] <short description>`.

Please include:
- A clear description of the vulnerability and its potential impact.
- Reproduction steps or a minimal proof of concept.
- The affected file(s), commit hash, and Windows / Rust / Python version.

We aim to acknowledge reports within **48 hours** and coordinate a fix and disclosure timeline with the reporter.
