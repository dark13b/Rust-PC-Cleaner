//! Android Storage Analyzer & Safe Cleaner — Phase 1 Desktop ADB Companion (#68):
//! - Lists connected USB/wireless Android devices via `adb devices -l`.
//! - Performs strictly read-only storage breakdown (`df`, `du`), WhatsApp/Telegram media bloat
//!   detection, `.apk` leftover discovery, and duplicate media detection.
//! - Any cleanup action is strictly previewed (dry-run by default), requires explicit confirmation,
//!   and is restricted to user-accessible media/downloads subpaths under `/sdcard/` or
//!   `/storage/emulated/0/` — NEVER touching `/system`, `/vendor`, `/data`, or app private storage.

use crate::action::receipts::{with_receipt_classified, EffectError};
use crate::journal::{append_record, new_item_id, new_session_id, now_rfc3339, JournalRecord};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::process::Command;

const ALLOWED_ANDROID_SUBDIRS: &[&str] = &[
    "Download/",
    "Downloads/",
    "WhatsApp/Media/",
    "Android/media/com.whatsapp/",
    "Telegram/",
    "Android/media/org.telegram.messenger/",
    "Pictures/",
    "Movies/",
    "DCIM/",
    "Documents/",
];

const BLOCKED_ANDROID_PREFIXES: &[&str] = &[
    "/system", "/vendor", "/data", "/proc", "/sys", "/boot", "/root", "/apex", "/odm", "/product",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
    pub device: Option<String>,
    pub transport_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AndroidFolderUsage {
    pub path: String,
    pub size_bytes: u64,
    pub category: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AndroidMediaFile {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AndroidDuplicateGroup {
    pub name: String,
    pub size_bytes: u64,
    pub paths: Vec<String>,
    pub reclaimable_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidStorageReport {
    pub serial: String,
    pub read_only: bool,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub top_folders: Vec<AndroidFolderUsage>,
    pub apk_leftovers: Vec<AndroidMediaFile>,
    pub duplicate_media: Vec<AndroidDuplicateGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidCleanupOutcome {
    pub serial: String,
    pub dry_run: bool,
    pub allowed_paths: Vec<String>,
    pub blocked_paths: Vec<(String, String)>,
    pub removed_count: usize,
    pub errors: Vec<String>,
}

/// Validates an ADB device serial (alphanumeric, `.`, `:`, `-`, `_` only; never starts with `-`).
pub fn validate_adb_serial(serial: &str) -> Result<String, String> {
    let s = serial.trim();
    if s.is_empty() || s.starts_with('-') || s.len() > 128 {
        return Err(format!("Invalid ADB device serial '{}'", s));
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '_'))
    {
        return Err(format!("ADB serial '{}' contains unsafe characters", s));
    }
    Ok(s.to_string())
}

/// Strictly validates that an Android path is safe for user-confirmed cleanup:
/// - Must be under `/sdcard/` or `/storage/emulated/0/` AND inside an allowlisted user media/downloads folder.
/// - Rejects `/system`, `/data`, traversal (`..`), shell metacharacters, and directory roots.
pub fn validate_android_cleanup_path(raw: &str) -> Result<String, String> {
    let path = raw.trim();
    if path.is_empty() || !path.starts_with('/') {
        return Err("Android path must be absolute (starting with '/')".to_string());
    }
    if path.contains("..") || path.contains('\0') {
        return Err("Path traversal or null byte is blocked".to_string());
    }
    if path.chars().any(|c| {
        matches!(
            c,
            ';' | '|' | '&' | '$' | '`' | '\n' | '\r' | '\'' | '"' | '\\' | '<' | '>'
        )
    }) {
        return Err("Path contains unsafe shell metacharacters".to_string());
    }
    let lower = path.to_ascii_lowercase();
    for blocked in BLOCKED_ANDROID_PREFIXES {
        if lower == *blocked || lower.starts_with(&format!("{}/", blocked)) {
            return Err(format!(
                "Protected Android system/private path '{}' is strictly blocked",
                blocked
            ));
        }
    }

    let rel = path
        .strip_prefix("/sdcard/")
        .or_else(|| path.strip_prefix("/storage/emulated/0/"))
        .ok_or_else(|| {
            "Cleanup is restricted exclusively to user storage under /sdcard/ or /storage/emulated/0/"
                .to_string()
        })?;

    if rel.is_empty() || rel.ends_with('/') {
        return Err("Cleanup targets must be specific files, not directory roots".to_string());
    }

    let allowed = ALLOWED_ANDROID_SUBDIRS.iter().any(|prefix| {
        rel.len() > prefix.len()
            && rel
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    });
    if !allowed {
        return Err(format!(
            "Path '/sdcard/{}' is outside allowed user media/downloads cleanup folders",
            rel
        ));
    }

    Ok(path.to_string())
}

/// Parses `adb devices -l` stdout into structured `AdbDevice` records.
pub fn parse_adb_devices(output: &str) -> Vec<AdbDevice> {
    let mut devices = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("List of devices") || trimmed.starts_with('*')
        {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        let mut model = None;
        let mut device = None;
        let mut transport_id = None;
        for token in parts {
            if let Some(v) = token.strip_prefix("model:") {
                model = Some(v.to_string());
            } else if let Some(v) = token.strip_prefix("device:") {
                device = Some(v.to_string());
            } else if let Some(v) = token.strip_prefix("transport_id:") {
                transport_id = Some(v.to_string());
            }
        }
        devices.push(AdbDevice {
            serial: serial.to_string(),
            state: state.to_string(),
            model,
            device,
            transport_id,
        });
    }
    devices
}

/// Parses `df -k /sdcard` output into `(total_bytes, used_bytes, available_bytes)`.
pub fn parse_df_k(output: &str) -> (u64, u64, u64) {
    for line in output.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 4 {
            if let (Ok(total_k), Ok(used_k), Ok(avail_k)) = (
                cols[1].parse::<u64>(),
                cols[2].parse::<u64>(),
                cols[3].parse::<u64>(),
            ) {
                return (
                    total_k.saturating_mul(1024),
                    used_k.saturating_mul(1024),
                    avail_k.saturating_mul(1024),
                );
            }
        }
    }
    (0, 0, 0)
}

/// Parses `du -sk /sdcard/*` lines into sorted `AndroidFolderUsage` entries.
pub fn parse_du_sk(output: &str) -> Vec<AndroidFolderUsage> {
    let mut folders = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut split = trimmed.splitn(2, char::is_whitespace);
        let Some(kb_str) = split.next() else {
            continue;
        };
        let Some(path) = split.next().map(str::trim).filter(|p| !p.is_empty()) else {
            continue;
        };
        let Ok(kb) = kb_str.parse::<u64>() else {
            continue;
        };
        let lower = path.to_ascii_lowercase();
        let category = if lower.contains("whatsapp") || lower.contains("telegram") {
            "messenger_media"
        } else if lower.contains("download") {
            "downloads"
        } else if lower.contains("dcim") || lower.contains("pictures") || lower.contains("movies") {
            "camera_media"
        } else {
            "user_storage"
        };
        folders.push(AndroidFolderUsage {
            path: path.to_string(),
            size_bytes: kb.saturating_mul(1024),
            category: category.to_string(),
        });
    }
    folders.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    folders
}

/// Groups candidate duplicate media files by `(lowercased basename, exact byte size)`.
pub fn find_duplicate_media_candidates(files: &[AndroidMediaFile]) -> Vec<AndroidDuplicateGroup> {
    let mut map: HashMap<(String, u64), Vec<String>> = HashMap::new();
    for f in files {
        if f.size_bytes == 0 {
            continue;
        }
        map.entry((f.name.to_ascii_lowercase(), f.size_bytes))
            .or_default()
            .push(f.path.clone());
    }
    let mut groups: Vec<AndroidDuplicateGroup> = map
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .map(|((name, size_bytes), mut paths)| {
            paths.sort();
            let reclaimable_bytes = size_bytes.saturating_mul((paths.len() - 1) as u64);
            AndroidDuplicateGroup {
                name,
                size_bytes,
                paths,
                reclaimable_bytes,
            }
        })
        .collect();
    groups.sort_by_key(|a| std::cmp::Reverse(a.reclaimable_bytes));
    groups
}

/// Parses on-device `sha256sum` output (`<64-hex>  <path>` or `<64-hex> *<path>`) into `path -> digest`.
pub fn parse_sha256sum_output(output: &str) -> HashMap<String, String> {
    let mut hashes = HashMap::new();
    for line in output.lines() {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.len() < 66 {
            continue;
        }
        let Some(hex) = trimmed.get(..64) else {
            continue;
        };
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let Some(rest) = trimmed.get(64..) else {
            continue;
        };
        let path = if let Some(p) = rest.strip_prefix("  ") {
            p
        } else if let Some(p) = rest.strip_prefix(" *") {
            p
        } else if let Some(p) = rest.strip_prefix(' ') {
            p.trim_start()
        } else {
            continue;
        };
        if !path.is_empty() {
            hashes.insert(path.to_string(), hex.to_ascii_lowercase());
        }
    }
    hashes
}

/// Filters candidate duplicate groups using verified content hashes (fail-closed: files without
/// a matching hash are dropped so same-name/same-size distinct media is never flagged as duplicate).
pub fn filter_verified_duplicates(
    candidates: Vec<AndroidDuplicateGroup>,
    hashes: &HashMap<String, String>,
) -> Vec<AndroidDuplicateGroup> {
    let mut verified = Vec::new();
    for group in candidates {
        let mut by_hash: HashMap<&str, Vec<String>> = HashMap::new();
        for p in group.paths {
            if let Some(digest) = hashes.get(&p) {
                by_hash.entry(digest.as_str()).or_default().push(p);
            }
        }
        for (_, mut paths) in by_hash {
            if paths.len() < 2 {
                continue;
            }
            paths.sort();
            let reclaimable_bytes = group.size_bytes.saturating_mul((paths.len() - 1) as u64);
            verified.push(AndroidDuplicateGroup {
                name: group.name.clone(),
                size_bytes: group.size_bytes,
                paths,
                reclaimable_bytes,
            });
        }
    }
    verified.sort_by_key(|a| std::cmp::Reverse(a.reclaimable_bytes));
    verified
}

fn verify_android_duplicates_via_sha256(
    clean_serial: &str,
    candidates: Vec<AndroidDuplicateGroup>,
) -> Vec<AndroidDuplicateGroup> {
    let mut hashes = HashMap::new();
    for group in &candidates {
        let safe_paths: Vec<String> = group
            .paths
            .iter()
            .filter_map(|p| validate_android_cleanup_path(p).ok())
            .collect();
        if safe_paths.len() < 2 {
            continue;
        }
        let quoted: Vec<String> = safe_paths.iter().map(|p| format!("'{}'", p)).collect();
        let shell_cmd = format!("sha256sum -- {} 2>/dev/null || true", quoted.join(" "));
        if let Ok(out) = run_adb(&["-s", clean_serial, "shell", &shell_cmd]) {
            hashes.extend(parse_sha256sum_output(&out));
        }
    }
    filter_verified_duplicates(candidates, &hashes)
}

fn run_adb(args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("adb");
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = crate::project_guard::run_command_with_timeout(
        &mut cmd,
        std::time::Duration::from_secs(20),
    )
    .ok_or_else(|| {
        "ADB (`adb`) not found on PATH or timed out after 20s. Install Android Platform-Tools and check USB authorization."
            .to_string()
    })?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("adb exited with error: {}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Lists connected Android devices via `adb devices -l`.
pub fn list_adb_devices() -> Result<Vec<AdbDevice>, String> {
    let stdout = run_adb(&["devices", "-l"])?;
    Ok(parse_adb_devices(&stdout))
}

/// Runs a strictly read-only storage breakdown + APK/duplicate media scan over ADB.
pub fn scan_android_storage(serial: &str) -> Result<AndroidStorageReport, String> {
    let clean_serial = validate_adb_serial(serial)?;
    let df_out = run_adb(&["-s", &clean_serial, "shell", "df", "-k", "/sdcard"])?;
    let (total_bytes, used_bytes, available_bytes) = parse_df_k(&df_out);

    let du_out = run_adb(&[
        "-s",
        &clean_serial,
        "shell",
        "du -sk /sdcard/* /sdcard/Android/media/* 2>/dev/null || true",
    ])
    .unwrap_or_default();
    let top_folders = parse_du_sk(&du_out);

    // Read-only APK leftover scan in /sdcard/Download
    let apk_out = run_adb(&[
        "-s",
        &clean_serial,
        "shell",
        "find /sdcard/Download -maxdepth 3 -type f -iname '*.apk' -exec stat -c '%s|%n' {} + 2>/dev/null || true",
    ])
    .unwrap_or_default();
    let apk_leftovers = parse_stat_lines(&apk_out);

    // Read-only media scan for duplicate candidates across Downloads, DCIM, Pictures, WhatsApp/Telegram
    let media_out = run_adb(&[
        "-s",
        &clean_serial,
        "shell",
        "find /sdcard/Download /sdcard/DCIM /sdcard/Pictures /sdcard/WhatsApp/Media /sdcard/Telegram -maxdepth 4 -type f -size +500k -exec stat -c '%s|%n' {} + 2>/dev/null | head -n 500 || true",
    ])
    .unwrap_or_default();
    let media_files = parse_stat_lines(&media_out);
    let duplicate_candidates = find_duplicate_media_candidates(&media_files);
    let duplicate_media = verify_android_duplicates_via_sha256(&clean_serial, duplicate_candidates);

    Ok(AndroidStorageReport {
        serial: clean_serial,
        read_only: true,
        total_bytes,
        used_bytes,
        available_bytes,
        top_folders,
        apk_leftovers,
        duplicate_media,
    })
}

fn parse_stat_lines(output: &str) -> Vec<AndroidMediaFile> {
    let mut files = Vec::new();
    for line in output.lines() {
        let Some((size_str, path)) = line.trim().split_once('|') else {
            continue;
        };
        let Ok(size_bytes) = size_str.trim().parse::<u64>() else {
            continue;
        };
        let clean_path = path.trim();
        let name = clean_path
            .rsplit('/')
            .next()
            .unwrap_or(clean_path)
            .to_string();
        files.push(AndroidMediaFile {
            path: clean_path.to_string(),
            name,
            size_bytes,
        });
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    files
}

fn verify_adb_audit_storage_writable(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Audit data directory unavailable (fail-closed): {e}"))?;
    let journal_path = data_dir.join("journal.jsonl");
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&journal_path)
        .map_err(|e| {
            format!(
                "Audit journal '{}' is not writable (fail-closed): {e}",
                journal_path.display()
            )
        })?;
    Ok(())
}

fn clean_android_paths_with_runner<F>(
    data_dir: &Path,
    serial: &str,
    paths: &[String],
    confirm: bool,
    mut run_shell_rm: F,
) -> Result<AndroidCleanupOutcome, String>
where
    F: FnMut(&str, &str) -> Result<String, String>,
{
    let clean_serial = validate_adb_serial(serial)?;
    let mut allowed_paths = Vec::new();
    let mut blocked_paths = Vec::new();

    for p in paths {
        match validate_android_cleanup_path(p) {
            Ok(valid) => allowed_paths.push(valid),
            Err(reason) => blocked_paths.push((p.clone(), reason)),
        }
    }

    if !confirm {
        return Ok(AndroidCleanupOutcome {
            serial: clean_serial,
            dry_run: true,
            allowed_paths,
            blocked_paths,
            removed_count: 0,
            errors: Vec::new(),
        });
    }

    if !allowed_paths.is_empty() {
        // P0 #72: Fail closed BEFORE any irreversible `adb shell rm -f` if audit storage is unavailable.
        verify_adb_audit_storage_writable(data_dir)?;
    }

    let session_id = new_session_id();
    let mut removed_count = 0usize;
    let mut errors = Vec::new();
    for target in &allowed_paths {
        let audit_target = format!("adb://{clean_serial}{target}");
        // `validate_android_cleanup_path` rejects single quotes and all shell metacharacters,
        // so wrapping in single quotes preserves spaces safely across `adb shell`.
        let shell_cmd = format!("rm -f -- '{}'", target);
        let item_id = new_item_id();

        let step_res = with_receipt_classified(
            Some(data_dir),
            "adb_permanent_delete",
            &audit_target,
            || {
                verify_adb_audit_storage_writable(data_dir).map_err(EffectError::CleanAbort)?;

                run_shell_rm(&clean_serial, &shell_cmd).map_err(EffectError::Uncertain)?;

                append_record(
                    data_dir,
                    &JournalRecord {
                        item_id: item_id.clone(),
                        session_id: session_id.clone(),
                        timestamp: now_rfc3339(),
                        action_kind: "adb_permanent_delete".to_string(),
                        original_path: audit_target.clone(),
                        size: 0,
                        mtime: None,
                        plan_id: None,
                        result: "ok".to_string(),
                        error: None,
                        restored_path: None,
                        restored_item_id: None,
                    },
                )
                .map_err(|e| {
                    EffectError::Uncertain(format!(
                        "ADB delete ran for '{}' but audit journal append failed: {e}",
                        audit_target
                    ))
                })
            },
        );

        match step_res {
            Ok(()) => removed_count += 1,
            Err(e) => {
                // If audit storage or receipt creation failed before any mutation, abort the batch fail-closed.
                if removed_count == 0
                    && (e.contains("Audit ")
                        || e.contains("Receipt ")
                        || e.contains("receipt unavailable")
                        || e.contains("Could not persist operation intent"))
                {
                    return Err(e);
                }
                errors.push(format!("{}: {}", target, e));
            }
        }
    }

    Ok(AndroidCleanupOutcome {
        serial: clean_serial,
        dry_run: false,
        allowed_paths,
        blocked_paths,
        removed_count,
        errors,
    })
}

/// Evaluates (or executes, only when `confirm == true`) safe cleanup of user media/downloads files
/// with fail-closed pre-effect operation receipts and audit journaling in `data_dir` (#72).
pub fn clean_android_paths_audited(
    data_dir: &Path,
    serial: &str,
    paths: &[String],
    confirm: bool,
) -> Result<AndroidCleanupOutcome, String> {
    clean_android_paths_with_runner(
        data_dir,
        serial,
        paths,
        confirm,
        |clean_serial, shell_cmd| run_adb(&["-s", clean_serial, "shell", shell_cmd]),
    )
}

/// Evaluates (or executes, only when `confirm == true`) safe cleanup of user media/downloads files.
/// Strictly dry-run by default; rejects any protected/system/unsafe path before touching ADB.
pub fn clean_android_paths(
    serial: &str,
    paths: &[String],
    confirm: bool,
) -> Result<AndroidCleanupOutcome, String> {
    let default_dir = crate::paths::resolve_data_dir_path(false);
    clean_android_paths_audited(&default_dir, serial, paths, confirm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_adb_devices_extracts_serial_state_and_model() {
        let sample = "\
List of devices attached
R58M123456A            device product:beyond1 model:SM_G973F device:beyond1 transport_id:2
192.168.1.42:5555      offline transport_id:3
";
        let devs = parse_adb_devices(sample);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].serial, "R58M123456A");
        assert_eq!(devs[0].state, "device");
        assert_eq!(devs[0].model.as_deref(), Some("SM_G973F"));
        assert_eq!(devs[1].serial, "192.168.1.42:5555");
        assert_eq!(devs[1].state, "offline");
    }

    #[test]
    fn android_cleanup_path_guard_blocks_system_traversal_and_shell_injection() {
        assert!(validate_android_cleanup_path("/sdcard/Download/old_installer.apk").is_ok());
        assert!(
            validate_android_cleanup_path("/storage/emulated/0/WhatsApp/Media/VID_01.mp4").is_ok()
        );

        // Blocked paths
        assert!(validate_android_cleanup_path("/system/bin/sh").is_err());
        assert!(validate_android_cleanup_path("/data/data/com.bank.app/db.sqlite").is_err());
        assert!(validate_android_cleanup_path("/sdcard/Download/../Android/data/foo").is_err());
        assert!(validate_android_cleanup_path("/sdcard/Download/a.apk; rm -rf /").is_err());
        assert!(validate_android_cleanup_path("/sdcard/").is_err());
        assert!(validate_android_cleanup_path("/sdcard/Download/").is_err());
        assert!(validate_android_cleanup_path("/sdcard/Android/data/com.app/files/a.dat").is_err());
    }

    #[test]
    fn df_du_and_duplicate_media_parsers_work() {
        let df = "Filesystem     1K-blocks     Used Available Use% Mounted on\n/dev/fuse      115000000 80000000  35000000  70% /storage/emulated\n";
        let (total, used, avail) = parse_df_k(df);
        assert_eq!(total, 115_000_000 * 1024);
        assert_eq!(used, 80_000_000 * 1024);
        assert_eq!(avail, 35_000_000 * 1024);

        let du = "102400\t/sdcard/WhatsApp\n512000\t/sdcard/DCIM\n";
        let folders = parse_du_sk(du);
        assert_eq!(folders[0].path, "/sdcard/DCIM");
        assert_eq!(folders[0].category, "camera_media");
        assert_eq!(folders[1].category, "messenger_media");

        let files = vec![
            AndroidMediaFile {
                path: "/sdcard/Download/photo.jpg".to_string(),
                name: "photo.jpg".to_string(),
                size_bytes: 2_000_000,
            },
            AndroidMediaFile {
                path: "/sdcard/WhatsApp/Media/photo.jpg".to_string(),
                name: "photo.jpg".to_string(),
                size_bytes: 2_000_000,
            },
        ];
        let dups = find_duplicate_media_candidates(&files);
        assert_eq!(dups.len(), 1);
        assert_eq!(dups[0].reclaimable_bytes, 2_000_000);
    }

    #[test]
    fn dry_run_clean_never_invokes_adb_and_reports_blocked() {
        let out = clean_android_paths(
            "R58M123456A",
            &[
                "/sdcard/Download/old.apk".to_string(),
                "/system/build.prop".to_string(),
            ],
            false,
        )
        .unwrap();
        assert!(out.dry_run);
        assert_eq!(out.allowed_paths, vec!["/sdcard/Download/old.apk"]);
        assert_eq!(out.blocked_paths.len(), 1);
        assert_eq!(out.removed_count, 0);
    }

    #[test]
    fn sys11_non_ascii_paths_do_not_panic_and_sha256_filters_false_duplicates() {
        // Multi-byte UTF-8 paths where byte offsets split characters must never panic
        assert!(validate_android_cleanup_path("/sdcard/下载/фото.jpg").is_err());
        assert!(validate_android_cleanup_path("/sdcard/Download/фото_2026.jpg").is_ok());

        let candidates = find_duplicate_media_candidates(&[
            AndroidMediaFile {
                path: "/sdcard/Download/IMG_0001.JPG".to_string(),
                name: "IMG_0001.JPG".to_string(),
                size_bytes: 1_500_000,
            },
            AndroidMediaFile {
                path: "/sdcard/DCIM/IMG_0001.JPG".to_string(),
                name: "IMG_0001.JPG".to_string(),
                size_bytes: 1_500_000,
            },
            AndroidMediaFile {
                path: "/sdcard/Pictures/IMG_0001.JPG".to_string(),
                name: "IMG_0001.JPG".to_string(),
                size_bytes: 1_500_000,
            },
        ]);
        assert_eq!(candidates.len(), 1);

        let sha_out = concat!(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  /sdcard/Download/IMG_0001.JPG\n",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  /sdcard/DCIM/IMG_0001.JPG\n",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa */sdcard/Pictures/IMG_0001.JPG\n",
        );
        let hashes = parse_sha256sum_output(sha_out);
        let verified = filter_verified_duplicates(candidates, &hashes);
        assert_eq!(verified.len(), 1);
        assert_eq!(
            verified[0].paths,
            vec![
                "/sdcard/Download/IMG_0001.JPG".to_string(),
                "/sdcard/Pictures/IMG_0001.JPG".to_string(),
            ]
        );
        assert_eq!(verified[0].reclaimable_bytes, 1_500_000);
    }

    #[test]
    fn simulated_audit_write_failure_blocks_adb_rm_with_zero_mutation_p0_72() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Case 1: journal.jsonl is obstructed by a directory
        let bad_journal_dir = std::env::temp_dir().join(format!(
            "atlas_adb_audit_fail_{}_{}",
            std::process::id(),
            new_session_id()
        ));
        fs::create_dir_all(bad_journal_dir.join("journal.jsonl")).unwrap();

        let adb_calls = AtomicUsize::new(0);
        let res = clean_android_paths_with_runner(
            &bad_journal_dir,
            "R58M123456A",
            &["/sdcard/Download/old.apk".to_string()],
            true,
            |_serial, _cmd| {
                adb_calls.fetch_add(1, Ordering::SeqCst);
                Ok(String::new())
            },
        );
        assert!(res.is_err(), "Unwritable audit journal must fail closed");
        assert_eq!(
            adb_calls.load(Ordering::SeqCst),
            0,
            "adb shell rm -f must NEVER run when audit journal is unwritable"
        );

        // Case 2: operation-receipts is obstructed by a regular file
        let bad_receipt_dir = std::env::temp_dir().join(format!(
            "atlas_adb_receipt_fail_{}_{}",
            std::process::id(),
            new_session_id()
        ));
        fs::create_dir_all(&bad_receipt_dir).unwrap();
        fs::write(bad_receipt_dir.join("operation-receipts"), b"blocked").unwrap();

        let res2 = clean_android_paths_with_runner(
            &bad_receipt_dir,
            "R58M123456A",
            &["/sdcard/Download/old.apk".to_string()],
            true,
            |_serial, _cmd| {
                adb_calls.fetch_add(1, Ordering::SeqCst);
                Ok(String::new())
            },
        );
        assert!(
            res2.is_err(),
            "Unwritable receipt directory must fail closed"
        );
        assert_eq!(
            adb_calls.load(Ordering::SeqCst),
            0,
            "adb shell rm -f must NEVER run when receipt creation fails"
        );

        // Case 3: healthy audit dir executes once and appends journal record
        let ok_dir = std::env::temp_dir().join(format!(
            "atlas_adb_audit_ok_{}_{}",
            std::process::id(),
            new_session_id()
        ));
        let ok = clean_android_paths_with_runner(
            &ok_dir,
            "R58M123456A",
            &["/sdcard/Download/old.apk".to_string()],
            true,
            |_serial, cmd| {
                assert!(cmd.contains("rm -f -- '/sdcard/Download/old.apk'"));
                adb_calls.fetch_add(1, Ordering::SeqCst);
                Ok(String::new())
            },
        )
        .expect("healthy audit dir succeeds");
        assert_eq!(ok.removed_count, 1);
        assert_eq!(adb_calls.load(Ordering::SeqCst), 1);
        let journal = fs::read_to_string(ok_dir.join("journal.jsonl")).unwrap();
        assert!(journal.contains("adb_permanent_delete"));
        assert!(journal.contains("adb://R58M123456A/sdcard/Download/old.apk"));

        let _ = fs::remove_dir_all(&bad_journal_dir);
        let _ = fs::remove_dir_all(&bad_receipt_dir);
        let _ = fs::remove_dir_all(&ok_dir);
    }

    #[test]
    fn corpse_finder_matches_orphaned_packages_only() {
        let installed = parse_pm_list_packages("package:com.whatsapp\npackage:com.spotify.music\n");
        let dirs = vec![
            ("/sdcard/Android/data/com.whatsapp".to_string(), 10_000_000),
            (
                "/sdcard/Android/data/org.telegram.messenger".to_string(),
                50_000_000,
            ),
            (
                "/sdcard/Android/obb/com.unknown.game".to_string(),
                120_000_000,
            ),
        ];
        let corpses = detect_android_corpses(&dirs, &installed);
        assert_eq!(corpses.len(), 2);
        assert_eq!(corpses[0].package_id, "com.unknown.game");
        assert_eq!(corpses[1].package_id, "org.telegram.messenger");
        assert_eq!(corpses[1].app_label, "Telegram");
        assert!(!corpses[0].cleanable);
    }
}

// ============================================================================
// Phase 5: Read-Only Android CorpseFinder (known-package orphan detector)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CorpseEntry {
    pub path: String,
    pub package_id: String,
    pub app_label: String,
    pub size_bytes: u64,
    pub cleanable: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorpseReport {
    pub serial: String,
    pub installed_packages_count: usize,
    pub corpses: Vec<CorpseEntry>,
}

/// Curated known package-ID -> friendly app label signatures for CorpseFinder.
pub fn known_package_label(package_id: &str) -> &'static str {
    match package_id.to_ascii_lowercase().as_str() {
        "com.whatsapp" => "WhatsApp",
        "org.telegram.messenger" => "Telegram",
        "com.zhiliaoapp.musically" | "com.ss.android.ugc.trill" => "TikTok",
        "com.instagram.android" => "Instagram",
        "com.facebook.katana" => "Facebook",
        "com.facebook.orca" => "Messenger",
        "com.snapchat.android" => "Snapchat",
        "com.spotify.music" => "Spotify",
        "com.netflix.mediaclient" => "Netflix",
        "com.twitter.android" => "X (Twitter)",
        "com.discord" => "Discord",
        "com.tencent.ig" | "com.pubg.imobile" => "PUBG Mobile",
        "com.supercell.clashofclans" => "Clash of Clans",
        "com.epicgames.fortnite" => "Fortnite",
        "com.mihoyo.genshinimpact" => "Genshin Impact",
        "com.adobe.lrmobile" => "Adobe Lightroom",
        _ => "Uninstalled App Data",
    }
}

/// Parses `pm list packages` stdout into a lowercase set of installed package IDs.
pub fn parse_pm_list_packages(output: &str) -> std::collections::HashSet<String> {
    output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("package:"))
        .map(|pkg| pkg.trim().to_ascii_lowercase())
        .filter(|pkg| !pkg.is_empty())
        .collect()
}

/// Pure read-only orphan detector comparing `/sdcard/Android/{data,obb}/<pkg>` directories
/// against installed package IDs. Marks corpses as `cleanable: false` (read-only advisory)
/// because Android scoped storage requires user review or ADB/file-manager removal.
pub fn detect_android_corpses(
    data_dirs: &[(String, u64)],
    installed_packages: &std::collections::HashSet<String>,
) -> Vec<CorpseEntry> {
    let mut corpses = Vec::new();
    for (path, size_bytes) in data_dirs {
        let Some(pkg) = path.trim_end_matches('/').rsplit('/').next() else {
            continue;
        };
        let lower = pkg.to_ascii_lowercase();
        if !lower.contains('.') || installed_packages.contains(&lower) {
            continue;
        }
        let app_label = known_package_label(&lower).to_string();
        corpses.push(CorpseEntry {
            path: path.clone(),
            package_id: pkg.to_string(),
            app_label,
            size_bytes: *size_bytes,
            cleanable: false,
            reason:
                "Package is not installed in `pm list packages` (read-only CorpseFinder advisory)."
                    .to_string(),
        });
    }
    corpses.sort_by_key(|c| std::cmp::Reverse(c.size_bytes));
    corpses
}

/// Runs a read-only CorpseFinder scan over ADB for the specified device serial.
pub fn scan_android_corpses(serial: &str) -> Result<CorpseReport, String> {
    let clean_serial = validate_adb_serial(serial)?;
    let pm_out = run_adb(&["-s", &clean_serial, "shell", "pm", "list", "packages"])?;
    let installed = parse_pm_list_packages(&pm_out);

    let du_out = run_adb(&[
        "-s",
        &clean_serial,
        "shell",
        "du -sk /sdcard/Android/data/* /sdcard/Android/obb/* 2>/dev/null || true",
    ])
    .unwrap_or_default();
    let folders: Vec<(String, u64)> = parse_du_sk(&du_out)
        .into_iter()
        .map(|f| (f.path, f.size_bytes))
        .collect();
    let corpses = detect_android_corpses(&folders, &installed);
    Ok(CorpseReport {
        serial: clean_serial,
        installed_packages_count: installed.len(),
        corpses,
    })
}
