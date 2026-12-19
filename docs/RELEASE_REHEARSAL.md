# Release Rehearsal & Dependency Audit (`#76`)

## Dry-Run Release Workflow
`.github/workflows/release.yml` exposes `workflow_dispatch.inputs.dry_run` (default `false`). When `dry_run: true`:
- Tag verification, dashboard build/tests, Rust/GPUI builds/tests, binary staging, `SHA256SUMS.txt`, and WinGet/Scoop manifest generation & upload all run normally.
- SLSA attestation publication, GitHub Release publishing, WinGet PR submission, and Scoop bucket push are all skipped.

## Local Rehearsal Script
Run `verification/rehearse_release.ps1` (also wired into `.github/workflows/ci.yml`):
1. Rejects malformed release tags (`1.3.0`, `v1.3`, `release-1.3.0`, shell injection suffixes).
2. Fails when any of the 3 required Windows x64 binaries is missing.
3. Confirms byte-for-byte determinism across two independent generations of `SHA256SUMS.txt`, Scoop `atlas.json`, and dual WinGet manifests (`dark13b.ATLAS` and `dark13b.ATLAS.Desktop`).
4. Verifies `SHA256SUMS.txt` passes on staged binaries and rejects a tampered binary.
5. Simulates an upgrade failure and verifies rollback restores the exact SHA-256 of the previous known-good binary.

## `proc-macro-error2` Audit (`desktop-gpui`)
- Current locked version: `proc-macro-error2 2.0.1` (`proc-macro-error-attr2 2.0.0`).
- Dependency chain: `atlas-desktop` -> `gpui 0.2.2` -> `stacksafe 0.1.4` -> `stacksafe-macro 0.1.4` -> `proc-macro-error2 2.0.1`.
- Status: `2.0.1` is the latest compatible version pinned by upstream `stacksafe-macro 0.1.4` (a proc-macro crate; executes only at compile time, never linked into runtime binaries). Revisit when upgrading `gpui` / `stacksafe`.
