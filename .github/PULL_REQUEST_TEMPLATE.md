## Summary
Brief description of what this PR changes and why.

Closes #(issue)

## Type of Change
- [ ] Bug fix
- [ ] New feature
- [ ] Documentation / OSS governance
- [ ] CI / tooling / refactor

## Verification
Describe the commands you ran locally and their results:
- [ ] `cd rust-scanner && cargo check && cargo test`
- [ ] `cd dashboard && npm ci && npm run build`
- [ ] `python -m py_compile` on modified Python files (and `unittest` if applicable)

## Safety & Privacy Checklist
- [ ] No permanent deletion introduced (all cleanup routes through `SHFileOperationW` Recycle Bin with `FOF_ALLOWUNDO`).
- [ ] Protected Windows system directory and engineering/creative extension denylists remain intact.
- [ ] Server remains bound strictly to `127.0.0.1` with zero telemetry or cloud uploads.
- [ ] No personal audit data (`data/`, `reports/`, `*.db`), credentials, local user paths, or machine names are included in the diff.
