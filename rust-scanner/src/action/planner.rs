use super::git_safety::{list_safe_merged_branches, validate_safe_branch_delete};
use super::plan_types::{
    capture_live_snapshot, classify_path_risk, file_age_days, generate_plan_id, load_json,
    path_matches_extensions, PlannedItem, StoredPlan,
};
use super::prompt_parser::{
    extract_age_days_threshold, extract_extension_filters, extract_mb_threshold,
    prompt_mentions_ai_models, prompt_mentions_downloads, prompt_mentions_image,
    prompt_mentions_temp, prompt_mentions_video, prompt_wants_mutation,
};
use super::recycle::is_allowlisted_cache_dir;
use super::PLAN_TTL;
use crate::safety::{check_deletable_with_context, normalize_path_lower, SafetyContext};
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::Path;
use std::time::Instant;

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
    let plan_id = generate_plan_id();
    let mut items: Vec<PlannedItem> = Vec::with_capacity(paths.len());
    let mut excluded_by_rules_count = 0usize;
    let safety_ctx = SafetyContext {
        settings_dir: data_dir.map(|d| d.to_path_buf()),
        ..Default::default()
    };

    for (idx, raw) in paths.iter().take(100).enumerate() {
        let p = raw.trim().to_string();
        let path_obj = Path::new(&p);
        let exists = path_obj.exists();
        let is_dir = path_obj.is_dir();
        let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
        let (size_mb, blocked, excluded_by_rule) =
            match check_deletable_with_context(path_obj, &safety_ctx) {
                Ok(target) => (
                    ((target.size_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0,
                    None,
                    false,
                ),
                Err(reason) => {
                    let is_user_ex = reason.code == "user_excluded";
                    if is_user_ex {
                        excluded_by_rules_count += 1;
                    }
                    (
                        snap_sz
                            .map(|b| ((b as f64) / 1_048_576.0 * 100.0).round() / 100.0)
                            .unwrap_or(0.0),
                        Some(reason.message),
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
            blocked_reason: blocked,
            snapshot_size_bytes: snap_sz,
            snapshot_mtime_secs: snap_mtime,
        });
    }

    let safe_count = items.iter().filter(|i| i.blocked_reason.is_none()).count();
    let blocked_count = items.iter().filter(|i| i.blocked_reason.is_some()).count();
    let stored = StoredPlan {
        plan_id: plan_id.clone(),
        section: "recycle".to_string(),
        prompt: "direct_recycle".to_string(),
        created_at: Instant::now(),
        items: items.clone(),
    };
    let body = json!({
        "plan_id": plan_id,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "executable_count": safe_count,
        "blocked_protected_count": blocked_count,
        "excluded_by_rules_count": excluded_by_rules_count,
        "items": items,
    });
    (stored, body)
}

/// Validates a duplicate-group recycle request (`{group_hash, paths}`):
/// 1. Looks up `group_hash` in `<data_dir>/duplicates.json`.
/// 2. Ensures every requested path belongs to that verified duplicate group.
/// 3. Verifies on disk that at least one verified copy in the group remains after deletion.
pub fn validate_duplicate_group_recycle(
    data_dir: &Path,
    group_hash: &str,
    requested_paths: &[String],
) -> Result<Vec<String>, String> {
    let hash_clean = group_hash.trim();
    if hash_clean.is_empty() {
        return Err("Missing duplicate group_hash".to_string());
    }
    if requested_paths.is_empty() {
        return Err("No paths provided for duplicate group".to_string());
    }

    let dups = load_json(data_dir, "duplicates.json");
    let group_files: Vec<String> = if let Some(group) =
        dups["verified_groups"].as_array().and_then(|groups| {
            groups
                .iter()
                .find(|g| g["hash_sha256"].as_str() == Some(hash_clean))
        }) {
        group["files"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f["path"].as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    } else if let Some(folder_group) = dups["duplicate_folders"].as_array().and_then(|groups| {
        groups
            .iter()
            .find(|g| g["merkle_hash"].as_str() == Some(hash_clean))
    }) {
        folder_group["folders"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|f| f.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        return Err(format!("Unknown duplicate group_hash: {}", hash_clean));
    };

    if group_files.len() < 2 {
        return Err("Duplicate group does not have multiple copies".to_string());
    }

    let group_norm_map: HashMap<String, String> = group_files
        .iter()
        .map(|p| (normalize_path_lower(p), p.clone()))
        .collect();

    let mut requested_norms: HashSet<String> = HashSet::new();
    let mut verified_targets: Vec<String> = Vec::new();
    for raw in requested_paths {
        let norm = normalize_path_lower(raw);
        let Some(canonical_member) = group_norm_map.get(&norm) else {
            return Err(format!(
                "Path '{}' does not belong to duplicate group '{}'",
                raw, hash_clean
            ));
        };
        if requested_norms.insert(norm) {
            verified_targets.push(canonical_member.clone());
        }
    }

    // Count how many copies in this group currently exist on disk and are NOT being deleted.
    let remaining_existing = group_files
        .iter()
        .filter(|p| {
            let norm = normalize_path_lower(p);
            !requested_norms.contains(&norm) && Path::new(p).exists()
        })
        .count();

    if remaining_existing == 0 {
        return Err(
            "Blocked: cannot delete the last remaining copy in a duplicate group (at least one verified copy must remain on disk)"
                .to_string(),
        );
    }

    Ok(verified_targets)
}

pub fn build_section_plan(data_dir: &Path, section: &str, prompt: &str) -> Value {
    build_section_plan_with_store(data_dir, section, prompt).1
}

pub fn build_section_plan_with_store(
    data_dir: &Path,
    section: &str,
    prompt: &str,
) -> (StoredPlan, Value) {
    let t0 = Instant::now();
    let plan_id = generate_plan_id();
    let pl = prompt.to_lowercase();
    let min_mb = extract_mb_threshold(&pl).unwrap_or(0.0);
    let min_age_days = extract_age_days_threshold(&pl);
    let ext_filters = extract_extension_filters(prompt);
    let wants_delete = prompt_wants_mutation(&pl);

    let mut items: Vec<PlannedItem> = Vec::new();
    let mut live_checked = 0usize;
    let mut already_deleted = 0usize;
    let mut excluded_by_rules_count = 0usize;
    let settings = crate::settings::load_settings(data_dir);
    let safety_ctx = SafetyContext {
        settings_dir: Some(data_dir.to_path_buf()),
        ..Default::default()
    };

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
                if mb < min_mb {
                    continue;
                }
                if !path_matches_extensions(&p, &ext_filters) {
                    continue;
                }
                if let Some(min_age) = min_age_days {
                    let age = file_age_days(mtime.as_deref(), &p).unwrap_or(0);
                    if age < min_age {
                        continue;
                    }
                }
                if prompt_mentions_video(&pl) && !cat.to_lowercase().contains("video") {
                    continue;
                }
                if prompt_mentions_image(&pl) && !cat.to_lowercase().contains("image") {
                    continue;
                }
                let (blocked, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => (None, false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (Some(r.message), is_ex)
                        }
                    };
                let (snap_sz, snap_mtime) = capture_live_snapshot(&p);
                items.push(PlannedItem {
                    id: format!("DUP-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Verified BLAKE3 redundant copy ({})", cat),
                    risk: "safe".to_string(),
                    category: "Duplicates".to_string(),
                    excluded_by_rule,
                    exists_live: true,
                    blocked_reason: blocked,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                });
                if items.len() >= 120 {
                    break;
                }
            }
            format!(
                "Smart filter live-verified {} duplicate copies ({} already gone). Found {} live redundant file(s) matching your filter.",
                live_checked, already_deleted, items.len()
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
                let dirty = w["dirty_changes"].as_u64().unwrap_or(0)
                    + w["untracked_files"].as_u64().unwrap_or(0);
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
                let (blocked, excluded_by_rule) =
                    match crate::settings::check_exclusions_list(&path, &settings.exclusions) {
                        Err(r) => {
                            excluded_by_rules_count += 1;
                            (Some(r.message), true)
                        }
                        Ok(()) => (
                            crate::project_guard::validate_worktree_removal(&repo, &path)
                                .err()
                                .map(|r| r.to_block_reason().message),
                            false,
                        ),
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
                    blocked_reason: blocked,
                    snapshot_size_bytes: None,
                    snapshot_mtime_secs: None,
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
                if mb < min_mb {
                    continue;
                }
                if !path_matches_extensions(&p, &ext_filters) {
                    continue;
                }
                if let Some(min_age) = min_age_days {
                    let age = f["age_days"]
                        .as_u64()
                        .or_else(|| file_age_days(f["mtime"].as_str(), &p))
                        .unwrap_or(0);
                    if age < min_age {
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
                let (blocked, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => (None, false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (Some(r.message), is_ex)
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
                    blocked_reason: blocked,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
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
                if !ex || mb < min_mb {
                    continue;
                }
                let is_ai_model = repro.contains("AI Models");
                if is_ai_model && !prompt_mentions_ai_models(&pl) {
                    continue;
                }
                let (blocked, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &safety_ctx) {
                        Ok(_) => (None, false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (Some(r.message), is_ex)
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
                    blocked_reason: blocked,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
                });
            }
            if let Ok(temp_dir) = env::var("TEMP") {
                if Path::new(&temp_dir).exists() && is_allowlisted_cache_dir(Path::new(&temp_dir)) {
                    let mut t_bytes = 0u64;
                    let mut t_cnt = 0usize;
                    if let Ok(rd) = fs::read_dir(&temp_dir) {
                        for e in rd.flatten().take(500) {
                            if let Ok(m) = e.metadata() {
                                if m.is_file() {
                                    t_bytes += m.len();
                                    t_cnt += 1;
                                }
                            }
                        }
                    }
                    if t_cnt > 0 {
                        items.push(PlannedItem {
                            id: "TMP-001".to_string(),
                            kind: "run_cache_clean".to_string(),
                            label: format!("Windows User Temp ({} files)", t_cnt),
                            target: temp_dir,
                            size_mb: ((t_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0,
                            reason: "Transient temporary files safe to purge".to_string(),
                            risk: "safe".to_string(),
                            category: "Temp & Caches".to_string(),
                            excluded_by_rule: false,
                            exists_live: true,
                            blocked_reason: None,
                            snapshot_size_bytes: None,
                            snapshot_mtime_secs: None,
                        });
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
                if !ex || mb < min_mb {
                    continue;
                }
                let pg_cfg =
                    crate::project_guard::ProjectGuardConfig::from_settings(Some(data_dir));
                let pro_safety_ctx = SafetyContext {
                    settings_dir: Some(data_dir.to_path_buf()),
                    min_project_age_days_override: Some(pg_cfg.min_project_age_days),
                    ..Default::default()
                };
                let (blocked, excluded_by_rule) =
                    match check_deletable_with_context(Path::new(&p), &pro_safety_ctx) {
                        Ok(_) => (None, false),
                        Err(r) => {
                            let is_ex = r.code == "user_excluded";
                            if is_ex {
                                excluded_by_rules_count += 1;
                            }
                            (Some(r.message), is_ex)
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
                    blocked_reason: blocked,
                    snapshot_size_bytes: snap_sz,
                    snapshot_mtime_secs: snap_mtime,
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
                let dirty = repo["uncommitted_changes"].as_u64().unwrap_or(0)
                    + repo["untracked_files"].as_u64().unwrap_or(0);
                live_checked += 1;
                if dirty > 0 {
                    continue;
                }
                let path_obj = Path::new(repo_path);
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
                    let blocked = validate_safe_branch_delete(repo_path, &br)
                        .err()
                        .map(|s| s.to_string());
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
                        excluded_by_rule: false,
                        exists_live: path_obj.exists(),
                        blocked_reason: blocked,
                        snapshot_size_bytes: None,
                        snapshot_mtime_secs: None,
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
                        snapshot_size_bytes: None,
                        snapshot_mtime_secs: None,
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

    let safe_items: Vec<&PlannedItem> = items
        .iter()
        .filter(|i| i.blocked_reason.is_none() && i.kind != "info")
        .collect();
    let total_mb: f64 = safe_items.iter().map(|i| i.size_mb).sum();
    let blocked_cnt = items.iter().filter(|i| i.blocked_reason.is_some()).count();

    let stored = StoredPlan {
        plan_id: plan_id.clone(),
        section: section.to_string(),
        prompt: prompt.to_string(),
        created_at: Instant::now(),
        items: items.clone(),
    };

    let response = json!({
        "engine": "ATLAS Native Rust Smart Filter",
        "plan_id": plan_id,
        "expires_in_seconds": PLAN_TTL.as_secs(),
        "section": section,
        "prompt": prompt,
        "wants_mutation": wants_delete,
        "filters": {
            "min_mb": min_mb,
            "min_age_days": min_age_days,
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
        "items": items,
    });

    (stored, response)
}
