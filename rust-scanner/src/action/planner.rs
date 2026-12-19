use super::duplicate_proof::attach_proofs;
use super::git_safety::{list_safe_merged_branches, validate_safe_branch_delete};
use super::plan_types::{
    capture_live_snapshot, classify_path_risk, file_age_days, generate_danger_challenge,
    generate_plan_id, load_json, path_matches_extensions, PlannedItem, StoredPlan,
};
use super::prompt_parser::{
    extract_extension_filters, parse_thresholds, prompt_mentions_ai_models,
    prompt_mentions_downloads, prompt_mentions_image, prompt_mentions_temp, prompt_mentions_video,
    prompt_wants_mutation,
};
use super::recycle::is_allowlisted_cache_dir;
use super::PLAN_TTL;
use crate::safety::{
    check_deletable_for_permanent_delete, check_deletable_with_context, to_win32_path,
    SafetyContext,
};
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::Path;
use std::time::Instant;

pub const MAX_DANGER_PLAN_PATHS: usize = 200;

/// Builds a server-side recycle plan for arbitrary user-inspected paths (e.g. File Intelligence,
/// Forgotten Files, Inspector drawer). Every path is checked with `safety::check_deletable` and
/// snapshotted for TOCTOU verification.
pub fn build_recycle_plan_for_paths(paths: &[String]) -> (StoredPlan, Value) {
    build_recycle_plan_for_paths_with_data_dir(paths, None)
}

pub fn build_recycle_plan_for_paths_with_data_dir(
    paths: &[String],
    data_dir: Option<&Path>,
) -> (StoredPlan, Value) {
    build_recycle_plan(paths, data_dir, None, false)
}

pub fn build_duplicate_recycle_plan(
    data_dir: &Path,
    paths: &[String],
    group_hash: Option<&str>,
) -> (StoredPlan, Value) {
    build_recycle_plan(paths, Some(data_dir), group_hash, true)
}

/// Builds a two-step server-side Danger Mode permanent-deletion plan with `PathEvidence`,
/// `DuplicateProof`, `check_deletable_with_context`, and a random CSPRNG per-plan challenge token.
pub fn build_danger_delete_plan(
    paths: &[String],
    data_dir: &Path,
) -> Result<(StoredPlan, Value), String> {
    let policy = crate::settings::SafetyPolicy::load(data_dir)?;
    if !policy.settings.danger_mode_enabled {
        return Err(
            "Danger Mode is disabled. Enable it explicitly in Settings before planning permanent deletion."
                .to_string(),
        );
    }
    if paths.is_empty() {
        return Err("No target paths provided for permanent deletion".to_string());
    }
    if paths.len() > MAX_DANGER_PLAN_PATHS {
        return Err(format!(
            "Danger Mode batch exceeds maximum limit of {} paths per plan",
            MAX_DANGER_PLAN_PATHS
        ));
    }

    let plan_id = generate_plan_id();
    let challenge = generate_danger_challenge();
    let safety_ctx = SafetyContext::for_data_dir(Some(data_dir));
    let mut items: Vec<PlannedItem> = Vec::with_capacity(paths.len());
    let mut excluded_by_rules_count = 0usize;

    for (idx, raw) in paths.iter().enumerate() {
        let p = raw.trim().to_string();
        let path_obj = Path::new(&p);
        let meta_opt = fs::symlink_metadata(to_win32_path(path_obj)).ok();
        let exists = meta_opt.is_some();
        let is_dir = meta_opt.as_ref().is_some_and(|m| m.is_dir());
        let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
        let (size_mb, blocked_meta, excluded_by_rule) =
            match check_deletable_for_permanent_delete(path_obj, &safety_ctx) {
                Ok(target) => (
                    ((target.size_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0,
                    (None, None, None, None),
                    false,
                ),
                Err(reason) => {
                    let is_user_ex = reason.code == "user_excluded";
                    if is_user_ex {
                        excluded_by_rules_count += 1;
                    }
                    let hint = reason.resolved_remediation_hint();
                    (
                        snap_sz
                            .map(|b| ((b as f64) / 1_048_576.0 * 100.0).round() / 100.0)
                            .unwrap_or(0.0),
                        (
                            Some(reason.message),
                            Some(reason.code.to_string()),
                            reason.offending_path,
                            Some(hint),
                        ),
                        is_user_ex,
                    )
                }
            };
        let label = path_obj
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| p.clone());
        items.push(PlannedItem {
            id: format!("DNG-{}", idx + 1),
            kind: if is_dir {
                "danger_delete_dir".to_string()
            } else {
                "danger_delete_file".to_string()
            },
            label,
            target: p,
            size_mb,
            reason: "Danger Mode permanent deletion (irreversible, bypasses Recycle Bin)"
                .to_string(),
            risk: "advanced".to_string(),
            category: "Danger Mode".to_string(),
            excluded_by_rule,
            exists_live: exists,
            blocked_reason: blocked_meta.0,
            block_code: blocked_meta.1,
            offending_path: blocked_meta.2,
            remediation_hint: blocked_meta.3,
            snapshot_size_bytes: snap_sz,
            snapshot_mtime_secs: snap_mtime,
            duplicate_proof: None,
        });
    }

    let report = load_json(data_dir, "duplicates.json");
    attach_proofs(&mut items, &report, None, false);

    let stored = StoredPlan::new(
        plan_id.clone(),
        "danger_delete".to_string(),
        "permanent_delete".to_string(),
        items,
        &safety_ctx,
    )
    .with_danger_challenge(challenge.clone());

    let safe_count = stored
        .items
        .iter()
        .filter(|i| i.blocked_reason.is_none())
        .count();
    let blocked_count = stored.items.len() - safe_count;
    let body = json!({
        "plan_id": plan_id,
        "challenge_code": challenge,
        "danger_challenge": challenge,
        "permanent": true,
        "irreversible": true,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "executable_count": safe_count,
        "blocked_protected_count": blocked_count,
        "excluded_by_rules_count": excluded_by_rules_count,
        "items": stored.items,
    });
    Ok((stored, body))
}

fn build_recycle_plan(
    paths: &[String],
    data_dir: Option<&Path>,
    group_hash: Option<&str>,
    duplicate_only: bool,
) -> (StoredPlan, Value) {
    let plan_id = generate_plan_id();
    let mut items: Vec<PlannedItem> = Vec::with_capacity(paths.len());
    let mut excluded_by_rules_count = 0usize;
    let safety_ctx = SafetyContext::for_data_dir(data_dir);

    for (idx, raw) in paths.iter().enumerate() {
        let p = raw.trim().to_string();
        let path_obj = Path::new(&p);
        let meta_opt = fs::symlink_metadata(to_win32_path(path_obj)).ok();
        let exists = meta_opt.is_some();
        let is_dir = meta_opt.as_ref().is_some_and(|m| m.is_dir());
        let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
        let (size_mb, blocked_meta, excluded_by_rule) =
            match check_deletable_with_context(path_obj, &safety_ctx) {
                Ok(target) => (
                    ((target.size_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0,
                    (None, None, None, None),
                    false,
                ),
                Err(reason) => {
                    let is_user_ex = reason.code == "user_excluded";
                    if is_user_ex {
                        excluded_by_rules_count += 1;
                    }
                    let hint = reason.resolved_remediation_hint();
                    (
                        snap_sz
                            .map(|b| ((b as f64) / 1_048_576.0 * 100.0).round() / 100.0)
                            .unwrap_or(0.0),
                        (
                            Some(reason.message),
                            Some(reason.code.to_string()),
                            reason.offending_path,
                            Some(hint),
                        ),
                        is_user_ex,
                    )
                }
            };
        let label = path_obj
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| p.clone());
        let risk = classify_path_risk(&p).to_string();
        items.push(PlannedItem {
            id: format!("REC-{}", idx + 1),
            kind: if is_dir {
                "recycle_dir".to_string()
            } else {
                "recycle_file".to_string()
            },
            label,
            target: p,
            size_mb,
            reason: "User-selected item for Recycle Bin".to_string(),
            risk,
            category: "Direct Selection".to_string(),
            excluded_by_rule,
            exists_live: exists,
            blocked_reason: blocked_meta.0,
            block_code: blocked_meta.1,
            offending_path: blocked_meta.2,
            remediation_hint: blocked_meta.3,
            snapshot_size_bytes: snap_sz,
            snapshot_mtime_secs: snap_mtime,
            duplicate_proof: None,
        });
    }

    if let Some(dir) = data_dir {
        let report = load_json(dir, "duplicates.json");
        attach_proofs(&mut items, &report, group_hash, duplicate_only);
    }

    let stored = StoredPlan::new(
        plan_id.clone(),
        "recycle".to_string(),
        "direct_recycle".to_string(),
        items,
        &safety_ctx,
    );
    let safe_count = stored
        .items
        .iter()
        .filter(|i| i.blocked_reason.is_none())
        .count();
    let blocked_count = stored.items.len() - safe_count;
    let body = json!({
        "plan_id": plan_id,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "executable_count": safe_count,
        "blocked_protected_count": blocked_count,
        "excluded_by_rules_count": excluded_by_rules_count,
        "items": stored.items,
    });
    (stored, body)
}

pub fn build_section_plan(data_dir: &Path, section: &str, prompt: &str) -> Value {
    build_section_plan_with_store(data_dir, section, prompt).1
}

pub fn build_section_plan_with_store(
    data_dir: &Path,
    section: &str,
    prompt: &str,
) -> (StoredPlan, Value) {
    build_section_plan_with_minimum_age(data_dir, section, prompt, None)
}

pub(crate) fn build_section_plan_with_minimum_age(
    data_dir: &Path,
    section: &str,
    prompt: &str,
    minimum_live_age: Option<u64>,
) -> (StoredPlan, Value) {
    let t0 = Instant::now();
    let plan_id = generate_plan_id();
    let pl = prompt.to_lowercase();
    let safety_ctx = SafetyContext::for_data_dir(Some(data_dir));
    let (size_filter, age_filter) = match parse_thresholds(prompt) {
        Ok(filters) => filters,
        Err(message) => {
            return (
                StoredPlan::new(
                    plan_id,
                    section.to_string(),
                    prompt.to_string(),
                    Vec::new(),
                    &safety_ctx,
                ),
                json!({"error": message, "code": "INVALID_FILTER", "items": []}),
            );
        }
    };
    let matches_size = |mb: f64| {
        size_filter.is_none_or(|(comparison, bytes)| {
            mb.is_finite()
                && mb >= 0.0
                && comparison.matches((mb * 1_048_576.0).round() as u64, bytes)
        })
    };
    let ext_filters = extract_extension_filters(prompt);
    let wants_delete = prompt_wants_mutation(&pl);

    let mut items: Vec<PlannedItem> = Vec::new();
    let mut live_checked = 0usize;
    let mut already_deleted = 0usize;
    let settings = safety_ctx
        .policy
        .as_ref()
        .and_then(|policy| policy.as_ref().ok())
        .map(|policy| policy.settings.clone())
        .unwrap_or_default();

    let summary_msg: String = match section {
        "duplicates" => {
            let dups = load_json(data_dir, "duplicates.json");
            let groups = dups["verified_groups"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let ignored_set: HashSet<String> = settings
                .ignored_duplicate_groups
                .iter()
                .map(|h| h.to_lowercase())
                .collect();
            let candidates: Vec<(String, String, f64, String, Option<String>)> = groups
                .iter()
                .filter(|g| {
                    let h = g["hash_sha256"].as_str().unwrap_or("").to_lowercase();
                    !ignored_set.contains(&h)
                })
                .flat_map(|g| {
                    let fmb = g["file_size_mb"].as_f64().unwrap_or(0.0);
                    let cat = g["category"].as_str().unwrap_or("File").to_string();
                    g["files"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|f| !f["is_recommended_keep"].as_bool().unwrap_or(false))
                        .map(move |f| {
                            (
                                f["name"].as_str().unwrap_or("file").to_string(),
                                f["path"].as_str().unwrap_or("").to_string(),
                                fmb,
                                cat.clone(),
                                f["mtime"].as_str().map(|s| s.to_string()),
                            )
                        })
                })
                .collect();

            let checked: Vec<(String, String, f64, String, Option<String>, bool)> = candidates
                .into_par_iter()
                .map(|(nm, p, mb, cat, mtime)| {
                    let ex = Path::new(&p).exists();
                    (nm, p, mb, cat, mtime, ex)
                })
                .collect();

            live_checked = checked.len();
            for (idx, (nm, p, mb, cat, mtime, ex)) in checked.into_iter().enumerate() {
                if !ex {
                    already_deleted += 1;
                    continue;
                }
                if !matches_size(mb) {
                    continue;
                }
                if !path_matches_extensions(&p, &ext_filters) {
                    continue;
                }
                if let Some((comparison, days)) = age_filter {
                    if !file_age_days(mtime.as_deref(), &p)
                        .is_some_and(|age| comparison.matches(age, days))
                    {
                        continue;
                    }
                }
                if prompt_mentions_video(&pl) && !cat.to_lowercase().contains("video") {
                    continue;
                }
                if prompt_mentions_image(&pl) && !cat.to_lowercase().contains("image") {
                    continue;
                }
                let (blocked_meta, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => ((None, None, None, None), false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            let hint = r.resolved_remediation_hint();
                            (
                                (
                                    Some(r.message),
                                    Some(r.code.to_string()),
                                    r.offending_path,
                                    Some(hint),
                                ),
                                is_ex,
                            )
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                items.push(PlannedItem {
                    id: format!("DUP-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Exact duplicate candidate ({})", cat),
                    risk: "safe".to_string(),
                    category: "Duplicates".to_string(),
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked_meta.0,
                    block_code: blocked_meta.1,
                    offending_path: blocked_meta.2,
                    remediation_hint: blocked_meta.3,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                    duplicate_proof: None,
                });
                if items.len() >= 120 {
                    break;
                }
            }
            attach_proofs(&mut items, &dups, None, true);
            let verified = items
                .iter()
                .filter(|item| item.duplicate_proof.is_some())
                .count();
            format!(
                "Checked {} duplicate candidates ({} already gone). {} matched the filter and have a live, independent survivor.",
                live_checked, already_deleted, verified
            )
        }

        "worktrees" => {
            let wt = load_json(data_dir, "worktrees.json");
            let list = wt["worktrees"].as_array().cloned().unwrap_or_default();
            for (idx, w) in list.iter().enumerate() {
                if w["is_primary"].as_bool().unwrap_or(true) {
                    continue;
                }
                let st = w["status"].as_str().unwrap_or("");
                let dirty = w["dirty_changes"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_add(w["untracked_files"].as_u64().unwrap_or(0));
                let path = w["path"].as_str().unwrap_or("").to_string();
                let repo = w["repo_root"].as_str().unwrap_or("").to_string();
                let mb = w["size_mb"].as_f64().unwrap_or(0.0);
                let exists = Path::new(&path).exists();
                live_checked += 1;

                let is_safe_inactive = (st.contains("Completed")
                    || st.contains("Merged")
                    || st.contains("Inactive")
                    || st.contains("Orphaned"))
                    && dirty == 0;

                if !is_safe_inactive {
                    continue;
                }
                let (blocked_meta, excluded_by_rule) =
                    match crate::settings::check_exclusions_list(&path, &settings.exclusions)
                        .and_then(|()| {
                            crate::settings::check_exclusions_list(&repo, &settings.exclusions)
                        }) {
                        Err(r) => {
                            let hint = r.resolved_remediation_hint();
                            (
                                (
                                    Some(r.message),
                                    Some(r.code.to_string()),
                                    r.offending_path,
                                    Some(hint),
                                ),
                                true,
                            )
                        }
                        Ok(()) => {
                            match crate::project_guard::validate_worktree_removal_with_data_dir(
                                &repo,
                                &path,
                                Some(data_dir),
                            ) {
                                Ok(_) => ((None, None, None, None), false),
                                Err(r) => {
                                    let br = r.to_block_reason();
                                    let hint = br.resolved_remediation_hint();
                                    (
                                        (
                                            Some(br.message),
                                            Some(br.code.to_string()),
                                            br.offending_path,
                                            Some(hint),
                                        ),
                                        false,
                                    )
                                }
                            }
                        }
                    };
                items.push(PlannedItem {
                    id: format!("WT-{}", idx + 1),
                    kind: "git_worktree_remove".to_string(),
                    label: format!(
                        "{} ({})",
                        w["repo_name"].as_str().unwrap_or("repo"),
                        w["branch"].as_str().unwrap_or("detached")
                    ),
                    target: format!("{}||{}", repo, path),
                    size_mb: mb,
                    reason: format!("{} · Clean working tree (0 uncommitted changes)", st),
                    risk: "moderate".to_string(),
                    category: "Git Worktrees".to_string(),
                    excluded_by_rule,
                    exists_live: exists,
                    blocked_reason: blocked_meta.0,
                    block_code: blocked_meta.1,
                    offending_path: blocked_meta.2,
                    remediation_hint: blocked_meta.3,
                    snapshot_size_bytes: None,
                    snapshot_mtime_secs: None,
                    duplicate_proof: None,
                });
            }
            format!(
                "Smart filter inspected {} secondary worktrees. {} clean/inactive worktree(s) ready for safe removal (all dirty worktrees strictly protected).",
                live_checked,
                items.len()
            )
        }

        "storage" | "files" | "forgotten" => {
            let src_name = if section == "forgotten" {
                "forgotten_files.json"
            } else {
                "storage.json"
            };
            let doc = load_json(data_dir, src_name);
            let arr = if section == "forgotten" {
                doc["large_forgotten_files"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            } else {
                doc["largest_files"].as_array().cloned().unwrap_or_default()
            };

            let checked: Vec<(Value, bool)> = arr
                .into_par_iter()
                .map(|f| {
                    let p = f["path"].as_str().unwrap_or("");
                    let ex = Path::new(p).exists();
                    (f, ex)
                })
                .collect();
            live_checked = checked.len();

            for (idx, (f, ex)) in checked.into_iter().enumerate() {
                if !ex {
                    already_deleted += 1;
                    continue;
                }
                let p = f["path"].as_str().unwrap_or("").to_string();
                let nm = f["name"].as_str().unwrap_or("file").to_string();
                let mb = f["mb"]
                    .as_f64()
                    .unwrap_or_else(|| f["gb"].as_f64().unwrap_or(0.0) * 1024.0);
                if !matches_size(mb) {
                    continue;
                }
                if !path_matches_extensions(&p, &ext_filters) {
                    continue;
                }
                if let Some((comparison, days)) = age_filter {
                    let age = f["age_days"]
                        .as_u64()
                        .or_else(|| file_age_days(f["mtime"].as_str(), &p));
                    if !age.is_some_and(|age| comparison.matches(age, days)) {
                        continue;
                    }
                }
                let pl_path = p.to_lowercase();
                if prompt_mentions_downloads(&pl) && !pl_path.contains("\\downloads\\") {
                    continue;
                }
                if prompt_mentions_temp(&pl)
                    && !pl_path.contains("\\temp\\")
                    && !pl_path.ends_with(".dmp")
                    && !pl_path.ends_with(".tmp")
                {
                    continue;
                }
                let (blocked_meta, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => ((None, None, None, None), false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            let hint = r.resolved_remediation_hint();
                            (
                                (
                                    Some(r.message),
                                    Some(r.code.to_string()),
                                    r.offending_path,
                                    Some(hint),
                                ),
                                is_ex,
                            )
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                let risk = classify_path_risk(&p).to_string();
                let category = if pl_path.contains("\\downloads\\") {
                    "Downloads & Installers"
                } else if pl_path.contains("\\temp\\")
                    || pl_path.ends_with(".tmp")
                    || pl_path.ends_with(".dmp")
                {
                    "Temp & Caches"
                } else {
                    "Large Files"
                }
                .to_string();
                items.push(PlannedItem {
                    id: format!("FIL-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Live-verified active file ({:.1} MB)", mb),
                    risk,
                    category,
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked_meta.0,
                    block_code: blocked_meta.1,
                    offending_path: blocked_meta.2,
                    remediation_hint: blocked_meta.3,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                    duplicate_proof: None,
                });
                if items.len() >= 80 {
                    break;
                }
            }
            format!(
                "Smart filter live-verified {} files ({} already deleted). Matched {} active file(s) for review/cleanup.",
                live_checked, already_deleted, items.len()
            )
        }

        "ai_workspaces" | "cleanup" | "command" => {
            let dev = load_json(data_dir, "dev_dependencies.json");
            let caches = dev["package_and_model_caches"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (idx, c) in caches.iter().enumerate() {
                let p = c["path"].as_str().unwrap_or("").to_string();
                let nm = c["name"].as_str().unwrap_or("cache").to_string();
                let mb = c["size_mb"].as_f64().unwrap_or(0.0);
                let repro = c["reproducibility"].as_str().unwrap_or("");
                let ex = Path::new(&p).exists();
                live_checked += 1;
                if !ex || !matches_size(mb) {
                    continue;
                }
                let is_ai_model = repro.contains("AI Models");
                if is_ai_model && !prompt_mentions_ai_models(&pl) {
                    continue;
                }
                let (blocked_meta, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => ((None, None, None, None), false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            let hint = r.resolved_remediation_hint();
                            (
                                (
                                    Some(r.message),
                                    Some(r.code.to_string()),
                                    r.offending_path,
                                    Some(hint),
                                ),
                                is_ex,
                            )
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                let risk = if is_ai_model { "advanced" } else { "safe" }.to_string();
                let category = if is_ai_model {
                    "AI Model Caches"
                } else {
                    "Package Caches"
                }
                .to_string();
                items.push(PlannedItem {
                    id: format!("CAC-{}", idx + 1),
                    kind: "recycle_dir".to_string(),
                    label: nm,
                    target: p,
                    size_mb: mb,
                    reason: format!("{} — safe to clear and auto-rebuilds on demand", repro),
                    risk,
                    category,
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked_meta.0,
                    block_code: blocked_meta.1,
                    offending_path: blocked_meta.2,
                    remediation_hint: blocked_meta.3,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                    duplicate_proof: None,
                });
            }
            if let Ok(temp_dir) = env::var("TEMP") {
                if Path::new(&temp_dir).exists() && is_allowlisted_cache_dir(Path::new(&temp_dir)) {
                    // Expand Windows User Temp into explicit per-file `recycle_file` items with
                    // full `PathEvidence` & `check_deletable_with_context` instead of opaque `run_cache_clean`.
                    if let Ok(rd) = fs::read_dir(&temp_dir) {
                        let mut temp_files: Vec<(u64, std::path::PathBuf, String)> = Vec::new();
                        for e in rd.flatten().take(500) {
                            let p = e.path();
                            if let Ok(m) = fs::symlink_metadata(&p) {
                                use std::os::windows::fs::MetadataExt;
                                if m.is_file()
                                    && (m.file_attributes()
                                        & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT.0)
                                        == 0
                                {
                                    temp_files.push((
                                        m.len(),
                                        p,
                                        e.file_name().to_string_lossy().to_string(),
                                    ));
                                }
                            }
                        }
                        temp_files.sort_by_key(|a| std::cmp::Reverse(a.0));
                        for (t_idx, (sz, p, fname)) in temp_files.into_iter().take(50).enumerate() {
                            let p_str = p.to_string_lossy().to_string();
                            let mb = ((sz as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                            if !matches_size(mb) {
                                continue;
                            }
                            let (blocked_meta, excluded_by_rule) =
                                match check_deletable_with_context(&p, &safety_ctx) {
                                    Ok(_) => ((None, None, None, None), false),
                                    Err(r) => {
                                        let is_ex = r.code == "user_excluded";
                                        let hint = r.resolved_remediation_hint();
                                        (
                                            (
                                                Some(r.message),
                                                Some(r.code.to_string()),
                                                r.offending_path,
                                                Some(hint),
                                            ),
                                            is_ex,
                                        )
                                    }
                                };
                            let (snap_sz, snap_mtime) = capture_live_snapshot(&p_str);
                            items.push(PlannedItem {
                                id: format!("TMP-{:03}", t_idx + 1),
                                kind: "recycle_file".to_string(),
                                label: fname,
                                target: p_str,
                                size_mb: mb,
                                reason: "Transient temporary file in %TEMP% safe to recycle"
                                    .to_string(),
                                risk: "safe".to_string(),
                                category: "Temp & Caches".to_string(),
                                excluded_by_rule,
                                exists_live: true,
                                blocked_reason: blocked_meta.0,
                                block_code: blocked_meta.1,
                                offending_path: blocked_meta.2,
                                remediation_hint: blocked_meta.3,
                                snapshot_size_bytes: snap_sz,
                                snapshot_mtime_secs: snap_mtime,
                                duplicate_proof: None,
                            });
                        }
                    }
                }
            }
            format!(
                "Smart filter live-checked {} reproducible dev/system cache locations. {} actionable cleanup item(s) ready.",
                live_checked,
                items.len()
            )
        }

        "projects" => {
            let pro = load_json(data_dir, "projects.json");
            let protected_count = pro["summary"]["total_protected_files"]
                .as_u64()
                .unwrap_or(0);
            let caches = pro["project_caches"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (idx, c) in caches.iter().enumerate() {
                let p = c["path"].as_str().unwrap_or("").to_string();
                let mb = c["size_mb"].as_f64().unwrap_or(0.0);
                let ex = Path::new(&p).exists();
                live_checked += 1;
                if !ex || !matches_size(mb) {
                    continue;
                }
                let pro_safety_ctx = &safety_ctx;
                let (blocked_meta, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), pro_safety_ctx) {
                        Ok(_) => ((None, None, None, None), false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            let hint = r.resolved_remediation_hint();
                            (
                                (
                                    Some(r.message),
                                    Some(r.code.to_string()),
                                    r.offending_path,
                                    Some(hint),
                                ),
                                is_ex,
                            )
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                items.push(PlannedItem {
                    id: format!("PRO-{}", idx + 1),
                    kind: "recycle_dir".to_string(),
                    label: Path::new(&p)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string(),
                    target: p,
                    size_mb: mb,
                    reason: "Reproducible project cache (Intermediate / DerivedDataCache / Media Cache) — original source files untouched".to_string(),
                    risk: "moderate".to_string(),
                    category: "Project Caches".to_string(),
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked_meta.0,
                    block_code: blocked_meta.1,
                    offending_path: blocked_meta.2,
                    remediation_hint: blocked_meta.3,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                    duplicate_proof: None,
                });
                if items.len() >= 40 {
                    break;
                }
            }
            format!(
                "Smart filter verified {} generated project cache folders. All {} engineering/creative source assets remain strictly PROTECTED.",
                live_checked, protected_count
            )
        }

        "git" | "branches" => {
            let git_doc = load_json(data_dir, "git_repos.json");
            let repos = git_doc["repositories"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut br_idx = 0usize;
            for repo in &repos {
                let repo_path = repo["path"].as_str().unwrap_or("");
                let repo_name = repo["name"].as_str().unwrap_or("repo");
                if repo_path.is_empty() {
                    continue;
                }
                let dirty = repo["uncommitted_changes"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_add(repo["untracked_files"].as_u64().unwrap_or(0));
                live_checked += 1;
                if dirty > 0 {
                    continue;
                }
                let path_obj = Path::new(repo_path);
                let repo_excl =
                    crate::settings::check_exclusions_list(repo_path, &settings.exclusions).err();
                let safe_branches = if path_obj.exists() {
                    list_safe_merged_branches(path_obj)
                } else {
                    repo["merged_branches"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str())
                                .filter(|b| validate_safe_branch_delete(repo_path, b).is_ok())
                                .map(|b| b.to_string())
                                .collect()
                        })
                        .unwrap_or_default()
                };
                for br in safe_branches {
                    br_idx += 1;
                    let (blocked_meta, excluded_by_rule) = if let Some(ref r) = repo_excl {
                        (
                            (
                                Some(r.message.clone()),
                                Some(r.code.to_string()),
                                r.offending_path.clone(),
                                Some(r.resolved_remediation_hint()),
                            ),
                            true,
                        )
                    } else {
                        (
                            (
                                validate_safe_branch_delete(repo_path, &br)
                                    .err()
                                    .map(|s| s.to_string()),
                                None,
                                None,
                                None,
                            ),
                            false,
                        )
                    };
                    items.push(PlannedItem {
                        id: format!("BR-{}", br_idx),
                        kind: "git_branch_delete".to_string(),
                        label: format!("{} ({})", repo_name, br),
                        target: format!("{}||{}", repo_path, br),
                        size_mb: 0.0,
                        reason:
                            "Merged local branch on clean working tree — safe `git branch -d` only"
                                .to_string(),
                        risk: "moderate".to_string(),
                        category: "Git Branches".to_string(),
                        excluded_by_rule,
                        exists_live: path_obj.exists(),
                        blocked_reason: blocked_meta.0,
                        block_code: blocked_meta.1,
                        offending_path: blocked_meta.2,
                        remediation_hint: blocked_meta.3,
                        snapshot_size_bytes: None,
                        snapshot_mtime_secs: None,
                        duplicate_proof: None,
                    });
                    if items.len() >= 100 {
                        break;
                    }
                }
                if items.len() >= 100 {
                    break;
                }
            }
            format!(
                "Smart filter inspected {} Git repositories. Found {} safe merged local branch(es) on clean working trees eligible for `git branch -d` (main/master/HEAD and dirty repos strictly protected).",
                live_checked,
                items.len()
            )
        }

        _ => {
            let cls = load_json(data_dir, "classification.json");
            let all_items = cls["items"].as_array().cloned().unwrap_or_default();
            for (idx, it) in all_items.iter().enumerate() {
                let cat = it["category"].as_str().unwrap_or("").to_lowercase();
                let title = it["title"].as_str().unwrap_or("").to_string();
                let action = it["recommended_action"].as_str().unwrap_or("").to_string();
                let gb = it["storage_impact_gb"].as_f64().unwrap_or(0.0);
                let risk_str = it["risk_level"]
                    .as_str()
                    .unwrap_or("moderate")
                    .to_lowercase();
                let risk = match risk_str.as_str() {
                    "safe" | "low-risk" | "low" => "safe",
                    "advanced" | "archive" | "high" => "advanced",
                    _ => "moderate",
                }
                .to_string();
                let matches_sec = match section {
                    "git" => cat.contains("git"),
                    "hardware" => cat.contains("hardware"),
                    "os_health" => cat.contains("operating") || cat.contains("system"),
                    "security" => cat.contains("security"),
                    _ => true,
                };
                if matches_sec {
                    items.push(PlannedItem {
                        id: format!("ADV-{}", idx + 1),
                        kind: "info".to_string(),
                        label: title,
                        target: action,
                        size_mb: (gb * 1024.0 * 100.0).round() / 100.0,
                        reason: format!(
                            "{} · Severity: {}",
                            it["classification"].as_str().unwrap_or("Review"),
                            it["severity"].as_str().unwrap_or("Info")
                        ),
                        risk,
                        category: it["category"].as_str().unwrap_or("Advisory").to_string(),
                        excluded_by_rule: false,
                        exists_live: true,
                        blocked_reason: None,
                        block_code: None,
                        offending_path: None,
                        remediation_hint: None,
                        snapshot_size_bytes: None,
                        snapshot_mtime_secs: None,
                        duplicate_proof: None,
                    });
                }
            }
            format!(
                "Smart filter analyzed live '{}' section state for filter '{}'. Generated {} targeted diagnostic/remediation recommendation(s).",
                section,
                prompt.chars().take(60).collect::<String>(),
                items.len()
            )
        }
    };

    fn age_target_for(item: &PlannedItem) -> Option<&str> {
        match item.kind.as_str() {
            "git_worktree_remove" => item.target.split_once("||").map(|(_, wt)| wt),
            "git_branch_delete" | "info" => None,
            _ => Some(item.target.as_str()),
        }
    }
    if let Some(days) = minimum_live_age {
        items.retain(|item| {
            age_target_for(item)
                .and_then(|p| file_age_days(None, p))
                .is_some_and(|age| age >= days)
        });
    }
    let section_uses_scanned_age = matches!(
        section.trim().to_ascii_lowercase().as_str(),
        "storage" | "files" | "forgotten" | "duplicates"
    );
    items.retain(|item| {
        matches_size(item.size_mb)
            && (section_uses_scanned_age
                || age_filter.is_none_or(|(comparison, days)| {
                    age_target_for(item).is_none_or(|p| {
                        file_age_days(None, p).is_some_and(|age| comparison.matches(age, days))
                    })
                }))
    });
    let stored = StoredPlan::new(
        plan_id.clone(),
        section.to_string(),
        prompt.to_string(),
        items,
        &safety_ctx,
    );
    let excluded_by_rules_count = stored
        .items
        .iter()
        .filter(|item| item.excluded_by_rule)
        .count();
    let summary_msg = if size_filter.is_some() || age_filter.is_some() || minimum_live_age.is_some()
    {
        format!(
            "{} items matched the specified filters.",
            stored.items.len()
        )
    } else {
        summary_msg
    };
    let safe_items: Vec<&PlannedItem> = stored
        .items
        .iter()
        .filter(|i| i.blocked_reason.is_none() && i.kind != "info")
        .collect();
    let total_mb: f64 = safe_items.iter().map(|i| i.size_mb).sum();
    let blocked_cnt = stored
        .items
        .iter()
        .filter(|i| i.blocked_reason.is_some())
        .count();

    let response = json!({
        "engine": "ATLAS Native Rust Smart Filter",
        "plan_id": plan_id,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "section": section,
        "prompt": prompt,
        "wants_mutation": wants_delete,
        "filters": {
            "size": size_filter.map(|(comparison, bytes)| json!({"operator": comparison.operator(), "bytes": bytes})),
            "age": age_filter.map(|(comparison, days)| json!({"operator": comparison.operator(), "days": days})),
            "min_live_age_days": minimum_live_age,
            "extensions": ext_filters,
        },
        "elapsed_ms": t0.elapsed().as_millis(),
        "live_checked_count": live_checked,
        "already_deleted_skipped": already_deleted,
        "executable_count": safe_items.len(),
        "blocked_protected_count": blocked_cnt,
        "excluded_by_rules_count": excluded_by_rules_count,
        "estimated_reclaim_mb": (total_mb * 100.0).round() / 100.0,
        "estimated_reclaim_gb": (total_mb / 1024.0 * 100.0).round() / 100.0,
        "summary": summary_msg,
        "items": stored.items,
    });

    (stored, response)
}
