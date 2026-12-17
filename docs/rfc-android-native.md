# RFC: ATLAS Native Android App (`atlas-core` UniFFI + MediaStore Trash)

**Status:** Proposed (Phase 2 of Issue #68)
**Phase 1 Implemented:** Desktop ADB Companion Mode (`rust-scanner/src/adb.rs`, `atlas adb ...`, `/api/adb/*`)

## 1. Goals
Bring ATLAS's fast duplicate/bloat detection and fail-closed reversible cleanup to Android devices natively without ad-heavy cleaner patterns, root access, or permanent silent deletions.

## 2. Architecture Overview

```
+---------------------------------------------------+
|  Android App (Kotlin + Jetpack Compose UI)        |
|  - Storage Treemap / Category Breakdown           |
|  - Duplicate Media Review (BLAKE3 verified)       |
|  - Dry-run Cleanup Preview + Undo History         |
+------------------------+--------------------------+
                         | UniFFI (Kotlin <-> Rust)
+------------------------v--------------------------+
|  atlas-core (Rust staticlib: arm64-v8a, x86_64)   |
|  - Streaming BLAKE3 duplicate hashing             |
|  - Folder/category aggregation & bloat heuristics |
|  - Safety policy & journal.jsonl audit log        |
+------------------------+--------------------------+
                         | Android Framework APIs
+------------------------v--------------------------+
|  Storage Access Framework (SAF) + MediaStore API  |
|  - ContentResolver queries (zero MANAGE_EXTERNAL  |
|    STORAGE required for media workflows)          |
|  - MediaStore.createTrashRequest() (API 30+)      |
+---------------------------------------------------+
```

## 3. Core Rust Crate (`atlas-core`) via UniFFI
- Extract pure, OS-agnostic scanner/hasher/safety/journal logic from `rust-scanner` into a `no-win32` `atlas-core` crate.
- Expose a narrow UniFFI interface (`atlas_core.udl` or proc-macro `#[uniffi::export]`):
  - `hash_file_blake3(fd_or_path) -> String`
  - `group_duplicates(entries: Vec<MediaEntry>) -> Vec<DuplicateGroup>`
  - `classify_bloat(entries: Vec<MediaEntry>) -> Vec<BloatSuggestion>`
  - `append_journal_entry(data_dir, record)`

## 4. Fail-Closed Safety & Reversible Deletion on Android
1. **Zero Silent Permanent Deletes:** On Android 11+ (API 30+), all media deletions go exclusively through `MediaStore.createTrashRequest(contentResolver, uris, true)`. Android presents the OS-native confirmation sheet and moves items to the system Trash for 30 days.
2. **Scoped Storage & SAF:** User-selected folders (e.g., `Downloads/`, `Documents/`) are accessed via `ACTION_OPEN_DOCUMENT_TREE` (`DocumentFile`) rather than requesting broad `MANAGE_EXTERNAL_STORAGE` unless explicitly opted-in for full-storage analysis.
3. **Hard-Blocked Paths:** `/system`, `/vendor`, `/data/data`, and app-private storage are never enumerated or proposed for deletion.

## 5. Rollout Milestones
- **M1:** Split pure `atlas-core` module + UniFFI Kotlin bindings + CI cross-compile check for `aarch64-linux-android`.
- **M2:** Read-only Jetpack Compose MediaStore analyzer + BLAKE3 duplicate detector.
- **M3:** `MediaStore.createTrashRequest()` reversible cleanup + `journal.jsonl` audit log.
