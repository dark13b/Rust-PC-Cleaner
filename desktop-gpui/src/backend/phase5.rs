//! Direct in-process backend wrappers for all 15 ATLAS Phase 5 QoL features.
//!
//! Zero HTTP loopback needed: delegates directly to `atlas_scanner::*` with
//! fail-closed path validation and explicit `confirmed` guards on all mutations.

use atlas_scanner::action::delete_on_reboot::{
    list_scheduled_reboot_deletions, schedule_delete_on_reboot,
};
use atlas_scanner::action::duplicate_proof::verify_duplicate_group_paranoia;
use atlas_scanner::action::hardlink_dedup::{execute_hardlink_dedup, undo_hardlink_dedup};
use atlas_scanner::action::quarantine::{
    list_quarantine_entries, purge_expired_quarantine, quarantine_paths, restore_quarantine_by_id,
};
use atlas_scanner::adb::scan_android_corpses;
use atlas_scanner::ai_advisor::{
    build_space_story, probe_local_ollama_status, query_local_ollama_only,
};
use atlas_scanner::cleaners::audio_dups::scan_similar_audio;
use atlas_scanner::cleaners::compress::game_compress::compress_or_undo_game_with_algo;
use atlas_scanner::cleaners::compress::{
    estimate_shannon_entropy, execute_compress_with_algo, preview_compress_with_algo,
    undo_compress, CompressExecutionResult, CompressPreview,
};
use atlas_scanner::cleaners::hygiene::scan_corrupt_and_bad_extensions;
use atlas_scanner::cleaners::phase5_storage::{
    audit_vss_shadow_storage, build_wsl_vhdx_workflow, execute_wsl_set_sparse,
    validate_wsl_distro_name,
};
use atlas_scanner::cleaners::privacy_blueprints::{
    apply_privacy_blueprint, list_privacy_blueprints, revert_privacy_blueprint,
};
use atlas_scanner::cleaners::sqlite_vacuum::{
    execute_sqlite_vacuum, scan_sqlite_vacuum_candidates, SqliteVacuumExecItem,
};
use atlas_scanner::cleaners::winapp2_import::import_winapp2_ini;
use atlas_scanner::cli::render_plan_powershell;
use atlas_scanner::collectors::package_audit::{
    audit_installed_packages, build_winget_export_json,
};
use atlas_scanner::paths::{atomic_write_json, safe_read_json};
use atlas_scanner::platform::context_menu::{
    locks_context_menu_status, register_locks_context_menu, unregister_locks_context_menu,
    ContextMenuStatus,
};
use atlas_scanner::platform::uninstall_sentinel::{
    check_now as sentinel_check_now, sentinel_status, start_sentinel, stop_sentinel,
};
use atlas_scanner::safety::{check_deletable_with_context, SafetyContext};
use atlas_scanner::settings::AtlasSettings;
use atlas_scanner::settings_profile::{export_profile_toml, import_profile_toml};
use serde_json::Value;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use atlas_scanner::action::delete_on_reboot::ScheduledRebootDeletion;
pub use atlas_scanner::action::duplicate_proof::GroupParanoiaReport;
pub use atlas_scanner::action::hardlink_dedup::{HardlinkDedupReport, HardlinkUndoResult};
#[allow(unused_imports)]
pub use atlas_scanner::action::quarantine::{
    QuarantineItem, QuarantineListing, QuarantineMoveOutcome, QuarantinePurgeOutcome,
    ALLOWED_TTL_DAYS, DEFAULT_TTL_DAYS,
};
pub use atlas_scanner::adb::CorpseReport;
#[allow(unused_imports)]
pub use atlas_scanner::ai_advisor::{
    OllamaLocalAuditOutcome, OllamaLocalStatus, SpaceStory, SpaceStorySlice, LOCAL_OLLAMA_BASE,
};
pub use atlas_scanner::cleaners::audio_dups::AudioDupReport;
pub use atlas_scanner::cleaners::compress::{CompactAlgo, EntropyEstimate};
pub use atlas_scanner::cleaners::hygiene::CorruptFilesReport;
pub use atlas_scanner::cleaners::phase5_storage::{
    VssAuditReport, WslSparseExecOutcome, WslVhdxWorkflowReport,
};
pub use atlas_scanner::cleaners::privacy_blueprints::{
    PrivacyApplyOutcome, PrivacyBlueprintView, PrivacyRevertOutcome,
};
pub use atlas_scanner::cleaners::sqlite_vacuum::{SqliteVacuumExecReport, SqliteVacuumScanReport};
pub use atlas_scanner::cleaners::winapp2_import::Winapp2ImportReport;
pub use atlas_scanner::collectors::package_audit::PackageAuditReport;
pub use atlas_scanner::platform::uninstall_sentinel::{
    UninstallAlertEvent, UninstallSentinelStatus,
};

fn validate_local_path(path: &Path) -> Result<PathBuf, String> {
    let raw = path
        .to_str()
        .ok_or_else(|| "Path contains invalid UTF-8".to_string())?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Missing path".to_string());
    }
    if trimmed.chars().any(|c| c.is_ascii_control() || c == '"') {
        return Err("Path contains invalid control or quote characters".to_string());
    }

    #[cfg(windows)]
    {
        let mut s = trimmed.replace('/', "\\");
        let upper = s.to_ascii_uppercase();
        if upper.starts_with(r"\\?\UNC\") {
            return Err("UNC and network paths are not permitted".to_string());
        }
        if s.starts_with(r"\\.\") {
            return Err("Device paths are not permitted".to_string());
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            let b = rest.as_bytes();
            if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
                s = rest.to_string();
            } else {
                return Err("Device and non-drive verbatim paths are not permitted".to_string());
            }
        } else if s.starts_with(r"\\") {
            return Err("UNC and network paths are not permitted".to_string());
        }

        let b = s.as_bytes();
        if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            s.push('\\');
        } else if !(b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\') {
            return Err("Path must be an absolute local drive path (e.g. C:\\...)".to_string());
        }
        if s.contains(['?', '*']) {
            return Err("Path contains invalid wildcard characters".to_string());
        }
        while s.len() > 3 && s.ends_with('\\') {
            s.pop();
        }
        let pb = PathBuf::from(s);
        if pb.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err("Parent directory traversal ('..') is not permitted".to_string());
        }
        Ok(pb)
    }

    #[cfg(not(windows))]
    {
        if !trimmed.starts_with('/') || trimmed.starts_with("//") {
            return Err("Path must be an absolute local path".to_string());
        }
        if trimmed.contains(['?', '*']) {
            return Err("Path contains invalid wildcard characters".to_string());
        }
        let pb = PathBuf::from(trimmed);
        if pb.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err("Parent directory traversal ('..') is not permitted".to_string());
        }
        Ok(pb)
    }
}

fn validate_local_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        out.push(validate_local_path(p)?);
    }
    Ok(out)
}

fn default_user_roots(subdirs: &[&str]) -> Vec<PathBuf> {
    let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return Vec::new();
    };
    subdirs
        .iter()
        .map(|sub| profile.join(sub))
        .filter(|p| p.is_dir())
        .collect()
}

fn require_confirmed(confirmed: bool, action: &str) -> Result<(), String> {
    if !confirmed {
        return Err(format!("Explicit confirmation required to {action}."));
    }
    Ok(())
}

static EXPORT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn write_export_text(data_dir: &Path, filename: &str, content: &str) -> Result<PathBuf, String> {
    let exports_dir = data_dir.join("exports");
    fs::create_dir_all(&exports_dir)
        .map_err(|e| format!("Failed to create exports directory: {e}"))?;
    let target = exports_dir.join(filename);
    let seq = EXPORT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = exports_dir.join(format!(".{filename}.{}.{seq}.tmp", std::process::id()));
    fs::write(&tmp, content).map_err(|e| format!("Failed to write export temp file: {e}"))?;
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed to finalize export file: {e}")
    })?;
    Ok(target)
}

// ============================================================================
// Features 1–7: Algorithms & Deep Hygiene
// ============================================================================

pub fn p5_hardlink_dedup(
    data_dir: &Path,
    survivor: &Path,
    duplicates: &[PathBuf],
    verify_bytes: bool,
    dry_run: bool,
    confirmed: bool,
) -> Result<HardlinkDedupReport, String> {
    let clean_survivor = validate_local_path(survivor)?;
    let clean_dups = validate_local_paths(duplicates)?;
    let effective_dry_run = dry_run || !confirmed;
    execute_hardlink_dedup(
        &clean_survivor,
        &clean_dups,
        verify_bytes,
        effective_dry_run,
        Some(data_dir),
    )
}

pub fn p5_hardlink_undo(
    data_dir: &Path,
    path: &Path,
    confirmed: bool,
) -> Result<HardlinkUndoResult, String> {
    require_confirmed(confirmed, "undo hardlink deduplication")?;
    let clean_path = validate_local_path(path)?;
    undo_hardlink_dedup(&clean_path, Some(data_dir))
}

pub fn p5_verify_duplicate_bytes(paths: &[PathBuf]) -> Result<GroupParanoiaReport, String> {
    let clean_paths = validate_local_paths(paths)?;
    verify_duplicate_group_paranoia(&clean_paths)
}

pub fn p5_scan_corrupt_files(roots: Option<&[PathBuf]>, min_age_days: u64) -> CorruptFilesReport {
    let target_roots: Vec<PathBuf> = match roots {
        Some(r) if !r.is_empty() => r
            .iter()
            .filter_map(|p| validate_local_path(p).ok())
            .collect(),
        _ => default_user_roots(&["Downloads", "Documents", "Pictures", "Music", "Videos"]),
    };
    scan_corrupt_and_bad_extensions(&target_roots, min_age_days)
}

pub fn p5_scan_similar_audio(roots: Option<&[PathBuf]>, min_age_days: u64) -> AudioDupReport {
    let target_roots: Vec<PathBuf> = match roots {
        Some(r) if !r.is_empty() => r
            .iter()
            .filter_map(|p| validate_local_path(p).ok())
            .collect(),
        _ => default_user_roots(&["Music", "Downloads"]),
    };
    scan_similar_audio(&target_roots, min_age_days)
}

pub fn p5_estimate_entropy(path: &Path) -> EntropyEstimate {
    let Ok(target) = validate_local_path(path) else {
        return EntropyEstimate {
            sampled_bytes: 0,
            entropy_bits_per_byte: 0.0,
            predicted_ratio: 1.0,
            recommended_algo: "NONE".to_string(),
            compressible: false,
        };
    };
    estimate_shannon_entropy(&target)
}

pub fn p5_preview_compress_algo(
    data_dir: &Path,
    path: &Path,
    min_age_days: u64,
    algo: CompactAlgo,
) -> Result<CompressPreview, String> {
    let clean_path = validate_local_path(path)?;
    preview_compress_with_algo(&clean_path, min_age_days, Some(data_dir), algo)
        .map_err(|b| b.message)
}

pub fn p5_execute_compress_algo(
    data_dir: &Path,
    path: &Path,
    algo: CompactAlgo,
    is_game: bool,
    undo: bool,
    confirmed: bool,
) -> Result<CompressExecutionResult, String> {
    require_confirmed(confirmed, "run NTFS compression")?;
    let clean_path = validate_local_path(path)?;
    if is_game {
        compress_or_undo_game_with_algo(&clean_path, undo, true, Some(data_dir), algo)
            .map(|res| CompressExecutionResult {
                ok: res.ok,
                unchanged: res.ok && res.measured_saved_bytes == 0,
                session_id: res.session_id,
                path: res.install_dir,
                command: res.command_preview,
                allocated_before_bytes: res.allocated_before_bytes,
                allocated_after_bytes: res.allocated_after_bytes,
                measured_saved_bytes: res.measured_saved_bytes,
                measured_saved_mb: res.measured_saved_mb,
                volume_free_delta_bytes: 0,
                skipped_cloud_placeholders: 0,
                message: res.message,
            })
            .map_err(|b| b.message)
    } else if undo {
        undo_compress(&clean_path, Some(data_dir)).map_err(|b| b.message)
    } else {
        execute_compress_with_algo(&clean_path, Some(data_dir), None, algo).map_err(|b| b.message)
    }
}

pub fn p5_import_winapp2(
    data_dir: &Path,
    ini_content: &str,
    pack_name: &str,
    dry_run: bool,
    confirmed: bool,
) -> Result<Winapp2ImportReport, String> {
    let effective_dry_run = dry_run || !confirmed;
    let name = if pack_name.trim().is_empty() {
        "winapp2_imported"
    } else {
        pack_name.trim()
    };
    let save_dir = if effective_dry_run {
        None
    } else {
        Some(data_dir)
    };
    import_winapp2_ini(ini_content, name, save_dir)
}

pub fn p5_scan_sqlite_vacuum() -> SqliteVacuumScanReport {
    scan_sqlite_vacuum_candidates()
}

pub fn p5_execute_sqlite_vacuum(
    data_dir: &Path,
    paths: &[PathBuf],
    dry_run: bool,
    confirmed: bool,
) -> SqliteVacuumExecReport {
    let effective_dry_run = dry_run || !confirmed;
    let mut valid_paths = Vec::with_capacity(paths.len());
    let mut rejected_items = Vec::new();
    for p in paths {
        match validate_local_path(p) {
            Ok(clean) => valid_paths.push(clean),
            Err(err) => rejected_items.push(SqliteVacuumExecItem {
                path: p.to_string_lossy().into_owned(),
                ok: false,
                before_bytes: 0,
                after_bytes: 0,
                saved_bytes: 0,
                error: Some(err),
            }),
        }
    }

    let mut report = if valid_paths.is_empty() {
        SqliteVacuumExecReport {
            ok: rejected_items.is_empty(),
            dry_run: effective_dry_run,
            session_id: String::new(),
            vacuumed_count: 0,
            reclaimed_bytes: 0,
            items: Vec::new(),
        }
    } else {
        execute_sqlite_vacuum(&valid_paths, effective_dry_run, Some(data_dir))
    };
    if !rejected_items.is_empty() {
        report.ok = false;
        report.items.extend(rejected_items);
    }
    report
}

// ============================================================================
// Feature 8: Quarantine Vault with TTL
// ============================================================================

pub fn p5_quarantine_list(data_dir: &Path) -> QuarantineListing {
    list_quarantine_entries(data_dir, None)
}

pub fn p5_quarantine_stage(
    data_dir: &Path,
    paths: &[PathBuf],
    ttl_days: u64,
    confirmed: bool,
) -> Result<QuarantineMoveOutcome, String> {
    require_confirmed(confirmed, "stage files into Quarantine Vault")?;
    let clean_paths = validate_local_paths(paths)?;
    quarantine_paths(data_dir, &clean_paths, ttl_days, None)
}

pub fn p5_quarantine_restore(
    data_dir: &Path,
    item_ids: &[String],
    confirmed: bool,
) -> Result<(usize, Vec<String>), String> {
    require_confirmed(confirmed, "restore quarantined items")?;
    let mut restored_count = 0usize;
    let mut errors = Vec::new();
    for id in item_ids {
        match restore_quarantine_by_id(data_dir, id) {
            Ok(_) => restored_count += 1,
            Err(e) => errors.push(format!("{id}: {e}")),
        }
    }
    Ok((restored_count, errors))
}

pub fn p5_quarantine_purge_expired(
    data_dir: &Path,
    confirmed: bool,
) -> Result<QuarantinePurgeOutcome, String> {
    require_confirmed(confirmed, "purge expired Quarantine Vault items")?;
    purge_expired_quarantine(data_dir, true, None)
}

// ============================================================================
// Feature 9: VSS Shadow Storage & WSL2 .vhdx Shrink
// ============================================================================

pub fn p5_audit_vss_and_wsl() -> (VssAuditReport, WslVhdxWorkflowReport) {
    (audit_vss_shadow_storage(), build_wsl_vhdx_workflow(None))
}

pub fn p5_wsl_set_sparse(distro: &str, confirmed: bool) -> Result<WslSparseExecOutcome, String> {
    validate_wsl_distro_name(distro)?;
    execute_wsl_set_sparse(distro, confirmed)
}

// ============================================================================
// Feature 10: Uninstall Sentinel
// ============================================================================

pub fn p5_sentinel_status() -> UninstallSentinelStatus {
    sentinel_status()
}

pub fn p5_sentinel_toggle(
    enabled: bool,
    confirmed: bool,
) -> Result<UninstallSentinelStatus, String> {
    require_confirmed(confirmed, "toggle Uninstall Sentinel")?;
    Ok(if enabled {
        start_sentinel()
    } else {
        stop_sentinel()
    })
}

pub fn p5_sentinel_check_now() -> (usize, Vec<UninstallAlertEvent>) {
    sentinel_check_now()
}

// ============================================================================
// Feature 11: Reversible Privacy Blueprints
// ============================================================================

pub fn p5_privacy_list(data_dir: &Path) -> Vec<PrivacyBlueprintView> {
    list_privacy_blueprints(data_dir)
}

pub fn p5_privacy_apply(
    data_dir: &Path,
    blueprint_id: &str,
    confirmed: bool,
) -> Result<PrivacyApplyOutcome, String> {
    require_confirmed(confirmed, "apply privacy blueprint")?;
    apply_privacy_blueprint(data_dir, blueprint_id, true)
}

pub fn p5_privacy_revert(
    data_dir: &Path,
    blueprint_id: &str,
    confirmed: bool,
) -> Result<PrivacyRevertOutcome, String> {
    require_confirmed(confirmed, "revert privacy blueprint")?;
    revert_privacy_blueprint(data_dir, blueprint_id, true)
}

// ============================================================================
// Feature 12: Unified Package Audit & WinGet Bundle + Profile TOML
// ============================================================================

pub fn p5_audit_packages() -> (PackageAuditReport, Value) {
    let report = audit_installed_packages();
    let bundle = build_winget_export_json(&report);
    (report, bundle)
}

pub fn p5_export_winget_bundle_file(data_dir: &Path, bundle: &Value) -> Result<PathBuf, String> {
    let exports_dir = data_dir.join("exports");
    fs::create_dir_all(&exports_dir)
        .map_err(|e| format!("Failed to create exports directory: {e}"))?;
    let target = exports_dir.join("atlas-winget-bundle.json");
    atomic_write_json(&target, bundle)
        .map_err(|e| format!("Failed to write WinGet bundle JSON: {e}"))?;
    Ok(target)
}

pub fn p5_profile_export_file(data_dir: &Path) -> Result<(PathBuf, String), String> {
    let toml_raw = export_profile_toml(data_dir);
    let path = write_export_text(data_dir, "atlas-profile.toml", &toml_raw)?;
    Ok((path, toml_raw))
}

pub fn p5_profile_import_toml(
    data_dir: &Path,
    toml_raw: &str,
    confirmed: bool,
) -> Result<AtlasSettings, String> {
    require_confirmed(confirmed, "import profile TOML")?;
    import_profile_toml(data_dir, toml_raw)
}

// ============================================================================
// Feature 13: Export PowerShell Plan + Delete-on-Reboot + Context Menu Locks
// ============================================================================

pub fn p5_export_plan_ps1(
    data_dir: &Path,
    paths: &[String],
) -> Result<(PathBuf, usize, String), String> {
    let safety_ctx = SafetyContext::for_data_dir(Some(data_dir));
    let mut target_paths = Vec::new();

    if paths.is_empty() {
        if let Some(plan_json) = safe_read_json(&data_dir.join("cleanup_plan.json")) {
            if let Some(actions) = plan_json.get("actions").and_then(Value::as_array) {
                for act in actions {
                    let risk = act
                        .get("risk")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !matches!(risk.as_str(), "safe" | "low") {
                        continue;
                    }
                    let Some(raw) = act
                        .get("path")
                        .or_else(|| act.get("target"))
                        .and_then(Value::as_str)
                    else {
                        continue;
                    };
                    if let Ok(clean) = validate_local_path(Path::new(raw)) {
                        if check_deletable_with_context(&clean, &safety_ctx).is_ok() {
                            target_paths.push(clean.to_string_lossy().into_owned());
                        }
                    }
                }
            }
        }
    } else {
        for raw in paths {
            let clean = validate_local_path(Path::new(raw))?;
            if let Err(reason) = check_deletable_with_context(&clean, &safety_ctx) {
                return Err(format!(
                    "Blocked protected path '{}': {}",
                    clean.display(),
                    reason.message
                ));
            }
            target_paths.push(clean.to_string_lossy().into_owned());
        }
    }

    let script = render_plan_powershell(&target_paths);
    let out_path = write_export_text(data_dir, "atlas-cleanup-plan.ps1", &script)?;
    Ok((out_path, target_paths.len(), script))
}

pub fn p5_reboot_delete_list(data_dir: &Path) -> Vec<ScheduledRebootDeletion> {
    list_scheduled_reboot_deletions(data_dir)
}

pub fn p5_reboot_delete_queue(
    data_dir: &Path,
    path: &Path,
    confirmed: bool,
) -> Result<ScheduledRebootDeletion, String> {
    require_confirmed(confirmed, "schedule delete-on-reboot")?;
    let clean_path = validate_local_path(path)?;
    schedule_delete_on_reboot(data_dir, &clean_path, true, "locked temp/cache file")
}

pub fn p5_locks_context_menu_status() -> ContextMenuStatus {
    locks_context_menu_status()
}

pub fn p5_locks_context_menu_toggle(
    enabled: bool,
    confirmed: bool,
) -> Result<ContextMenuStatus, String> {
    require_confirmed(confirmed, "update File Locks context menu")?;
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Cannot resolve ATLAS executable path: {e}"))?;
        // Prefer sibling CLI `atlas.exe` (which natively executes `--check-locks`),
        // falling back to current executable (which also handles `--check-locks`).
        let target_exe = exe
            .parent()
            .and_then(|dir| {
                for name in ["atlas.exe", "atlas-windows-x64.exe"] {
                    let cand = dir.join(name);
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
                None
            })
            .unwrap_or(exe);
        register_locks_context_menu(&target_exe)
    } else {
        unregister_locks_context_menu()
    }
}

// ============================================================================
// Feature 15: Space Story + Local-Only Ollama Auditor + ADB CorpseFinder
// ============================================================================

pub fn p5_space_story(data_dir: &Path) -> SpaceStory {
    let storage = safe_read_json(&data_dir.join("storage.json"));
    let dups = safe_read_json(&data_dir.join("duplicates.json"));
    build_space_story(storage.as_ref(), dups.as_ref())
}

pub fn p5_ollama_status() -> OllamaLocalStatus {
    probe_local_ollama_status()
}

pub fn p5_ollama_audit(
    data_dir: &Path,
    model: Option<&str>,
    question: Option<&str>,
    confirmed: bool,
) -> Result<OllamaLocalAuditOutcome, String> {
    require_confirmed(confirmed, "query local Ollama")?;
    let story = p5_space_story(data_dir);
    let prompt = format!(
        "Local storage summary (metadata only, no file contents):\n{}\n{}\n\nUser question: {}",
        story.headline,
        story.summary_sentences.join(" "),
        question.unwrap_or("Suggest a safe dry-run cleanup priority order.")
    );
    let selected_model = model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("llama3.2");
    // Hardcoded loopback-only endpoint: never transmits metadata off-device.
    let endpoint = format!("{LOCAL_OLLAMA_BASE}/api/chat");
    query_local_ollama_only(&endpoint, selected_model, &prompt, true)
}

pub fn p5_adb_corpses(serial: &str) -> Result<CorpseReport, String> {
    scan_android_corpses(serial)
}

pub fn p5_load_dataset_json(data_dir: &Path, stem: &str) -> Value {
    let clean = stem.trim();
    if clean.is_empty()
        || clean.len() > 64
        || !clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Value::Null;
    }
    safe_read_json(&data_dir.join(format!("{clean}.json"))).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("atlas_gpui_p5_{tag}_{nanos}"));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn fail_closed_unconfirmed_mutations_are_rejected() {
        let dir = unique_temp_dir("unconfirmed");
        let sample_path = dir.join("sample.tmp");
        let _ = fs::write(&sample_path, b"hello");

        assert!(p5_hardlink_undo(&dir, &sample_path, false).is_err());
        assert!(p5_execute_compress_algo(
            &dir,
            &sample_path,
            CompactAlgo::Lzx,
            false,
            false,
            false
        )
        .is_err());
        assert!(p5_quarantine_stage(&dir, std::slice::from_ref(&sample_path), 14, false).is_err());
        assert!(p5_quarantine_restore(&dir, &["id-1".to_string()], false).is_err());
        assert!(p5_quarantine_purge_expired(&dir, false).is_err());
        assert!(p5_sentinel_toggle(true, false).is_err());
        assert!(p5_privacy_apply(&dir, "telemetry", false).is_err());
        assert!(p5_privacy_revert(&dir, "telemetry", false).is_err());
        assert!(p5_profile_import_toml(&dir, "schema_version = 1\n", false).is_err());
        assert!(p5_reboot_delete_queue(&dir, &sample_path, false).is_err());
        assert!(p5_locks_context_menu_toggle(true, false).is_err());
        assert!(p5_ollama_audit(&dir, Some("llama3.2"), None, false).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn winapp2_dry_run_drops_regkeys_and_writes_nothing() {
        let dir = unique_temp_dir("winapp2");
        let ini = r#"
[Sample Safe Temp *]
LangSecRef=3025
FileKey1=%LocalAppData%\Temp|*.tmp
RegKey1=HKCU\Software\Example\ShouldDrop
"#;
        let report = p5_import_winapp2(&dir, ini, "test_pack", true, false).expect("dry-run ok");
        assert!(report.skipped_regkeys_count >= 1);
        assert!(report.saved_path.is_none());
        assert!(!dir.join("rules.d").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ollama_endpoint_is_strictly_loopback() {
        assert_eq!(LOCAL_OLLAMA_BASE, "http://127.0.0.1:11434");
        assert!(
            query_local_ollama_only("https://example.com/api/chat", "llama3.2", "hi", true)
                .is_err()
        );
    }

    #[test]
    fn export_plan_ps1_generates_safe_dry_run_script_and_blocks_traversal() {
        let base = unique_temp_dir("ps1");
        let dir = base.join("data");
        let files_dir = base.join("files");
        fs::create_dir_all(&dir).expect("create data_dir");
        fs::create_dir_all(&files_dir).expect("create files_dir");
        let tmp_file = files_dir.join("cache.tmp");
        fs::write(&tmp_file, b"cache").expect("write tmp");

        let (out_path, count, script) =
            p5_export_plan_ps1(&dir, &[tmp_file.to_string_lossy().into_owned()])
                .expect("export ps1");
        assert_eq!(count, 1);
        assert!(out_path.is_file());
        assert!(script.contains("Dry-run by default"));
        assert!(script.contains("cache.tmp"));

        // Protected Windows path must be refused.
        #[cfg(windows)]
        assert!(
            p5_export_plan_ps1(&dir, &[r"C:\Windows\System32\kernel32.dll".to_string()]).is_err()
        );

        // Path validation rejects UNC, quotes, wildcards, and traversal; entropy fails closed.
        #[cfg(windows)]
        {
            assert!(validate_local_path(Path::new(r"\\server\share\file.txt")).is_err());
            assert!(validate_local_path(Path::new(r#"C:\bad"quote.txt"#)).is_err());
            assert!(validate_local_path(Path::new(r"C:\Temp\*.db")).is_err());
            assert!(
                validate_local_path(Path::new(r"C:\Temp\..\..\Windows\System32\kernel32.dll"))
                    .is_err()
            );
            let ent = p5_estimate_entropy(Path::new(r"\\server\share\big.bin"));
            assert_eq!(ent.sampled_bytes, 0);
            assert!(!ent.compressible);
        }

        // SQLite vacuum rejects invalid paths individually instead of reporting ok: true.
        #[cfg(windows)]
        {
            let bad = PathBuf::from(r"C:\Temp\..\evil.db");
            let report = p5_execute_sqlite_vacuum(&dir, &[bad], true, false);
            assert!(!report.ok);
            assert_eq!(report.vacuumed_count, 0);
            assert_eq!(report.items.len(), 1);
            assert!(!report.items[0].ok);
            assert!(report.items[0].error.is_some());
        }

        // Export temp-file sequence counter produces distinct names within the same process.
        let s1 = EXPORT_TEMP_SEQ.load(Ordering::Relaxed);
        let _ = write_export_text(&dir, "seq_test.txt", "a").expect("write a");
        let _ = write_export_text(&dir, "seq_test.txt", "b").expect("write b");
        let s2 = EXPORT_TEMP_SEQ.load(Ordering::Relaxed);
        assert!(s2 >= s1 + 2);

        // Dataset loader blocks traversal stems.
        assert!(p5_load_dataset_json(&dir, "../secret").is_null());
        assert!(p5_load_dataset_json(&dir, "missing_file").is_null());

        let _ = fs::remove_dir_all(&base);
    }
}
