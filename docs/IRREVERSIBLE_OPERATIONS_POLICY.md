# Irreversible Operations Review & Audit Policy

## 1. Core Principle: Reversible by Default

ATLAS Storage Guardian is designed to make ordinary storage cleanup **strictly reversible**. Every standard cleanup path (`recycle_file`, `recycle_dir`, `recycle_duplicate`) binds to live `PathEvidence` (volume serial, NTFS file ID, timestamps, size, type), passes `safety::check_deletable_with_context`, moves targets exclusively through Windows COM `IFileOperation` with `FOFX_RECYCLEONDELETE` + `SafeRecycleProgressSink` (aborting if Windows Shell would permanently delete), and appends an audit record to `<data_dir>/journal.jsonl` for one-click non-overwriting restore.

Irreversible operations are **exceptional, human-only escape hatches**. No autonomous agent, MCP client, or ordinary cleanup plan may invoke them.

---

## 2. Supported Human-Only Irreversible Operations

Only three exceptional irreversible operations are supported in ATLAS, each gated by explicit opt-in, human review, target-scoped evidence, and fail-closed audit logging:

| Operation | Entry Point & Implementation | Required Human Authorization & Evidence | Irreversible Effect |
| --- | --- | --- | --- |
| **Danger Mode Permanent Deletion** | `POST /api/danger/plan` → `POST /api/danger/delete` (`rust-scanner/src/action/planner.rs`, `approval.rs`, `danger.rs`) | 1. Explicitly unlock `danger_mode_enabled: true` via `PUT /api/settings` with `confirm_danger_mode: true` (strictly `false` by default).<br>2. Two-step preview creating a server-side `StoredPlan` (`PlanRoute::DangerDelete`, 15-minute TTL, max `200` paths) capturing live `PathEvidence` + `DuplicateProof`.<br>3. Constant-time verification (`subtle::ConstantTimeEq`) of the random per-plan CSPRNG challenge (`DELETE-<8-HEX>`), never echoed on error.<br>4. Single-use plan consumption (`PlanStore::take_valid`) + durable `journal::reserve_plan_execution`.<br>5. Full safety gate (`safety::check_deletable_for_permanent_delete`) enforcing every protected root, Known Folder, reparse-point/junction, CAD/BIM/creative master, AI-agent, VCS/Git, project-age, duplicate keep-one-copy, and user-exclusion rule (skipping *only* Recycle Bin quota). | Handle-verified permanent unlink (`CreateFileW(FILE_FLAG_OPEN_REPARSE_POINT)` → `GetFinalPathNameByHandleW` root containment → `SetFileInformationByHandle(FileDispositionInfoEx / FileDispositionInfo)`), bypassing the Recycle Bin. |
| **Android Device File Deletion (ADB)** | `POST /api/adb/clean` (`rust-scanner/src/adb.rs:clean_android_paths`) | 1. Dry-run by default (`confirm: false`); requires explicit `confirm: true`.<br>2. Strict ADB serial validation and user-media path allowlist (blocks system partitions, traversal `..`, quotes, and shell metacharacters).<br>3. On-device `sha256sum` verification for duplicate groups. | Runs `adb shell rm -f -- '<validated_path>'` on the connected Android device (Android has no desktop Recycle Bin). |
| **Uninstall Registry Key Removal** | `POST /api/uninstall/remove-key` (`rust-scanner/src/startup/reg_backup.rs:remove_uninstall_key_with_backup`) | 1. Explicit human confirmation on a single validated leaf subkey under standard Windows `Uninstall` registry hives.<br>2. Mandatory export and read-back verification of a `.reg` backup file before deletion.<br>3. Live inventory TOCTOU re-check immediately before deletion. | Deletes the leaf Uninstall registry key (`delete_leaf_subkey`); recoverable by importing the verified `.reg` backup. |

### Explicitly Blocked From Ordinary Cleanup Approvals

External commands that perform opaque, irreversible mutations outside the Recycle Bin (`package_cache_cmd`, `dism_cleanup`, `pnputil_delete_driver`, `run_cache_clean`) are intentionally rejected by `action/plan_types.rs` and `action/approval.rs` (`WRONG_ACTION_KIND`). Users are shown copyable guided CLI commands (`info_only: true`, `preselected: false`) rather than executing irreversible shell commands through the ordinary Recycle Bin approval pipeline.

---

## 3. Non-Agent Enforcement Boundary

Autonomous agents and automated scripts **cannot** trigger irreversible operations:

1. **Read-Only / Dry-Run MCP Surface (`rust-scanner/src/cli/mcp.rs`)**: `atlas mcp` exposes only 7 non-destructive tools (`scan_summary`, `top_folders`, `duplicates`, `plan_cleanup`, `history`, `cleaners_scan`, `what_grew`) and 3 read-only resources (`atlas://summary`, `atlas://storage`, `atlas://history`). No execute, delete, danger, ADB-clean, or registry-delete tool exists in MCP.
2. **Type-Level Route Isolation (`rust-scanner/src/action/approval.rs`)**:
   - `ApprovedSelection` is an opaque Rust type that cannot be deserialized from JSON (enforced by a `compile_fail` doctest).
   - `Action::DangerDeleteFile` and `Action::DangerDeleteDirectory` are permitted **only** on `PlanRoute::DangerDelete` via `StoredPlan::approve_danger`, never on `PlanRoute::Recycle`, `PlanRoute::Section`, `PlanRoute::Cli`, or `PlanRoute::Compress`.
3. **Authenticated Human-Interactive HTTP Boundary (`rust-scanner/src/server/middleware.rs`)**:
   - Localhost API mutations require a bootstrap-exchanged `X-Atlas-Token`, `HttpOnly; SameSite=Strict` session cookie, `Sec-Fetch-Site: same-origin` / `none`, and strict loopback `Host` validation.
   - Challenge tokens (`DELETE-<8-HEX>`) are freshly generated per plan from OS CSPRNG (`getrandom`) and never echoed in error responses.

---

## 4. Fail-Closed Audit Storage Contract

**Invariant: No audit trail, no irreversible mutation.**

Before mutating any target on an irreversible path, ATLAS MUST verify that durable audit storage is writable:

- **Pre-Effect Checks**:
  - `<data_dir>/journal.jsonl` must be creatable and openable for append (`journal::verify_audit_writable`).
  - `<data_dir>/execution-reservations/` must accept a `create_new(true)` + `sync_all()` reservation for the plan (`journal::reserve_plan_execution`).
  - `<data_dir>/operation-results/` must persist the initial `in_flight` `OperationRecord` (`receipts::record_operation_in_flight`).
  - `<data_dir>/operation-receipts/active/<blake3(normalized_path)>` must be created exclusively with `create_new(true)` + `sync_all()` (`receipts::with_receipt_classified_outcome`).
- **Pre-Effect Failure Behavior**:
  - If any of the above fails (read-only media, permission denied, disk full, path collision, or corrupt `settings.json`), execution **aborts immediately** (`code: "AUDIT_STORAGE_UNAVAILABLE"` or `"INVALID_SAFETY_POLICY"`) with **zero files, device paths, or registry keys mutated**.
- **Post-Effect Failure Behavior**:
  - If an irreversible mutation succeeds on disk/device/registry and the subsequent audit append (`append_permanent_delete_audit` / `append_record`) or receipt archival fails:
    1. The error is classified as `EffectError::Uncertain` (NEVER downgraded to `CleanAbort` and NEVER silently ignored with `let _ = ...`).
    2. The active path receipt remains in `operation-receipts/active/` with `"state": "uncertain"`, blocking blind retries on that path.
    3. The durable `OperationRecord` is marked `OperationState::Uncertain` so repeated requests return a non-success uncertain status rather than fabricating success or re-running the operation.
  - Every Danger Mode journal record is tagged with `"action_kind": "permanent_delete"`, `"irreversible": true`, `"plan_id"`, `"session_id"`, and any user-supplied `"reason"`.

---

## 5. Idempotent Replay & Crash Reconciliation

1. **At-Most-Once Execution (`operation-results/` + `execution-reservations/`)**:
   - Repeated submissions for an already-reserved `plan_id` / `operation_id` never execute a second mutation.
   - `query_operation_status(data_dir, operation_id)` provides a read-only status inspection (`in_flight`, `completed`, `uncertain`, `aborted_clean`).
   - `lookup_recorded_operation_result(data_dir, operation_id)` returns the exact recorded outcome with `"replayed": true` for completed operations, or an explicit non-success status for `in_flight` / `uncertain` operations (never fabricating success).
2. **Stale Receipt Reconciliation (`action::reconcile_stale_receipts`)**:
   - Invoked safely at startup to archive only provably-resolved receipts:
     - `aborted_clean` or unarchived `completed` receipts (e.g., crash immediately before archive rename).
     - `uncertain` receipts for `recycle` / `permanent_delete` where the target is demonstrably still intact on disk.
   - `intent`-only receipts and `uncertain` receipts whose target is no longer on disk are **preserved** in `active/` for explicit human inspection.

---

## 6. Verification Requirements

Changes touching irreversible paths or audit storage MUST keep all of the following passing:

- Simulated audit-write-failure unit tests (`action::danger::tests::danger_mode_fails_closed_with_zero_deletions_when_audit_storage_is_unwritable`, plus corresponding ADB and Registry Backup audit-failure tests) proving **zero mutations** when audit/receipt storage is unwritable.
- Crash-boundary & idempotent replay unit tests (`action::receipts::tests::*`, `action::tests::*`) covering pre-effect, mid-effect, and post-effect boundaries and `reconcile_stale_receipts`.
- Dedicated Windows NTFS E2E safety integration tests (`rust-scanner/tests/ntfs_e2e.rs`) covering intermediate junctions, hardlinks, sparse files, ADS, `>260`-char long paths, and Unicode smart-quote filenames.
- CI policy checks (`verification/check_recovery.py`, `verification/seeded_mutations.py`, and `cargo test`).
