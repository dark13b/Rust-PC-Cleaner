## Summary & Linked Issue

<!-- Concise summary of what changed and why it justifies its review/maintenance cost. -->

Closes #

## Verification Run

<!-- Record exact commands executed on the final diff and their actual results. -->

- [ ] `cd rust-scanner && cargo fmt --check`
- [ ] `cd rust-scanner && cargo clippy --all-targets -- -D warnings`
- [ ] `cd rust-scanner && cargo test`
- [ ] `cd dashboard && npm ci && npm run build`
- [ ] `cd dashboard && npm run test:a11y`
- [ ] `atlas.exe selftest`
- [ ] Security probes (`Host`, `Origin`, `Sec-Fetch-Site`, `X-Atlas-Token`, zero CORS) *(required if touching `server.rs`)*

**Results / notes:**
-

## Unavailable / Untested Coverage

<!-- Explicitly state anything you could not run or verify (e.g., elevated MFT/USN scan, non-Windows host), or write "None". -->

-

## Non-Negotiable Safety & Scope Checklist

- [ ] Single concern per PR; issue claimed/linked before coding.
- [ ] Bug fixes include a regression test (temp-dir only; never touches live user folders).
- [ ] No permanent deletion introduced (COM `IFileOperation` + `FOFX_RECYCLEONDELETE` only).
- [ ] Two-step server-side plans + TOCTOU re-validation remain intact.
- [ ] Fail-closed `safety.rs` protections remain intact (protected roots, pro-app masters, AI-agent data, git/project guard).
- [ ] Strict `127.0.0.1` binding, `X-Atlas-Token`, `Host`/`Origin`/`Sec-Fetch-Site` checks, and zero telemetry preserved.
- [ ] UI string/layout changes ship EN + AR translations and preserve RTL + a11y *(or N/A)*.
- [ ] Zero personal data (`data/`, `reports/`, `snapshots/`, `journal.jsonl`, `*.db`, machine names, local user paths) in diff.
