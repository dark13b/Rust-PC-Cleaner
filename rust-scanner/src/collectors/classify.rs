use super::round_dp;
use crate::paths::{atomic_write_json, ensure_data_dirs, safe_read_json};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
/// Native Rust port of `06_classify_and_plan.py`:
/// computes ATLAS health scores, disjoint `cleanup_plan.json`, `classification.json`,
/// `summary.json`, and `snapshots/` -> `audit_history.json`.
pub fn collect_classify_and_plan(data_dir: &Path, on_log: &impl Fn(String)) -> Result<(), String> {
    let _ = ensure_data_dirs(data_dir);
    let now = Utc::now().to_rfc3339();

    let load = |name: &str| safe_read_json(&data_dir.join(name)).unwrap_or_else(|| json!({}));
    let sys_inv = load("system_inventory.json");
    let hw = load("hardware_health.json");
    let perf = load("performance.json");
    let storage = load("storage.json");
    let dups = load("duplicates.json");
    let projects = load("projects.json");
    let unnecessary = load("unnecessary_files.json");
    let git_repos = load("git_repos.json");
    let worktrees = load("worktrees.json");
    let ai_ws = load("ai_workspaces.json");
    let dev_deps = load("dev_dependencies.json");
    let apps = load("applications.json");
    let os_h = load("os_health.json");
    let sec = load("security.json");

    let mut items: Vec<Value> = Vec::new();
    let mut cleanup_actions: Vec<Value> = Vec::new();

    let mut push_item = |classification: &str,
                         title: String,
                         category: &str,
                         severity: &str,
                         confidence: &str,
                         storage_gb: f64,
                         perf_impact: &str,
                         risk: &str,
                         action: String,
                         evidence: String,
                         deps: &str,
                         reversible: &str,
                         phase: &str| {
        let id = format!("ATL-{:03}", items.len() + 1);
        items.push(json!({
            "id": id,
            "classification": classification,
            "title": title,
            "category": category,
            "severity": severity,
            "confidence": confidence,
            "storage_impact_gb": round_dp(storage_gb, 3),
            "performance_impact": perf_impact,
            "risk_level": risk,
            "recommended_action": action,
            "evidence": evidence,
            "dependencies": deps,
            "reversibility": reversible,
            "timeline": phase,
        }));
    };

    // 1. Critical / Review issues
    if let Some(drives) = storage["drives"].as_array() {
        for drv in drives {
            let used_pct = drv["used_percent"].as_f64().unwrap_or(0.0);
            if drv["drive"].as_str() == Some("C:") && used_pct >= 90.0 {
                push_item(
                    "Critical Issue",
                    format!(
                        "System drive C: is {:.1}% full (only {:.1} GB free)",
                        used_pct,
                        drv["free_gb"].as_f64().unwrap_or(0.0)
                    ),
                    "Storage",
                    "Critical",
                    "High",
                    0.0,
                    "High â€” Severe SSD write amplification, Windows Update failures, and pagefile throttling",
                    "Low (cleanup)",
                    "Free at least 80-120 GB on C: via low-risk cache/duplicate/temp cleanup and archiving.".to_string(),
                    format!(
                        "C: used {:.1} GB / {:.1} GB ({:.1}%)",
                        drv["used_gb"].as_f64().unwrap_or(0.0),
                        drv["total_gb"].as_f64().unwrap_or(0.0),
                        used_pct
                    ),
                    "Windows OS, Pagefile, SSD wear leveling",
                    "N/A",
                    "Immediate Actions",
                );
            }
        }
    }

    for (src_arr, cat_name, dep_label) in [
        (hw["issues"].as_array(), "Hardware", "Hardware"),
        (
            os_h["issues"].as_array(),
            "Operating System",
            "Windows OS / Drivers",
        ),
        (sec["issues"].as_array(), "Security", "System Security"),
    ] {
        if let Some(arr) = src_arr {
            for iss in arr {
                let sev = iss["severity"].as_str().unwrap_or("Medium");
                let is_crit = sev == "Critical" || sev == "High";
                push_item(
                    if is_crit {
                        "Critical Issue"
                    } else {
                        "Review Required"
                    },
                    iss["title"].as_str().unwrap_or("Issue").to_string(),
                    cat_name,
                    sev,
                    "High",
                    0.0,
                    "Medium",
                    "Low",
                    iss["recommendation"].as_str().unwrap_or("").to_string(),
                    iss["evidence"].as_str().unwrap_or("").to_string(),
                    dep_label,
                    "Reversible",
                    if is_crit {
                        "Immediate Actions"
                    } else {
                        "This Week"
                    },
                );
            }
        }
    }

    // 2. Protected professional assets
    let pro_files = projects["summary"]["total_protected_files"]
        .as_u64()
        .unwrap_or(0);
    let pro_gb = projects["summary"]["total_protected_gb"]
        .as_f64()
        .unwrap_or(0.0);
    if pro_files > 0 {
        push_item(
            "Protected",
            format!(
                "{} Professional Engineering, BIM, 3D & Creative Source Files",
                pro_files
            ),
            "Professional Assets",
            "Info",
            "High",
            pro_gb,
            "None",
            "Critical if deleted",
            "Protect and maintain off-machine backups; never auto-delete regardless of age."
                .to_string(),
            format!(
                "{} recognized asset formats across local drives",
                projects["summary"]["total_asset_types"]
                    .as_u64()
                    .unwrap_or(0)
            ),
            "Original source designs & engineering models",
            "Irreversible if deleted",
            "Long-Term Maintenance",
        );
    }

    // 3. Disjoint cleanup actions
    let mut special_map: HashMap<String, (u64, f64)> = HashMap::new();
    if let Some(sb) = storage["special_buckets"].as_array() {
        for b in sb {
            if let Some(name) = b["bucket"].as_str() {
                special_map.insert(
                    name.to_string(),
                    (
                        b["count"].as_u64().unwrap_or(0),
                        b["gb"].as_f64().unwrap_or(0.0),
                    ),
                );
            }
        }
    }

    let mut add_cleanup = |title: String,
                           bucket_type: &str,
                           risk: &str,
                           risk_tier: &str,
                           timeline: &str,
                           gb: f64,
                           confidence: &str,
                           what_changes: &str,
                           why: &str,
                           perf_benefit: &str,
                           risks: &str,
                           reversible: &str,
                           evidence: String,
                           count_label: String| {
        if gb <= 0.005 {
            return;
        }
        let id = format!("CLN-{:03}", cleanup_actions.len() + 1);
        cleanup_actions.push(json!({
            "id": id,
            "title": title,
            "category": bucket_type,
            "risk": risk,
            "risk_tier": risk_tier,
            "timeline": timeline,
            "recoverable_gb": round_dp(gb, 3),
            "confidence": confidence,
            "what_changes": what_changes,
            "why_recommended": why,
            "performance_benefit": perf_benefit,
            "risks": risks,
            "reversibility": reversible,
            "evidence": evidence,
            "item_count": count_label,
            "approval_required": true,
        }));
        let cls_lbl = if risk == "safe" {
            "Safe Cleanup Candidate"
        } else if risk == "advanced" {
            "Advanced Review Required"
        } else {
            "Review Required"
        };
        push_item(
            cls_lbl,
            title,
            bucket_type,
            if gb >= 5.0 { "Medium" } else { "Low" },
            confidence,
            gb,
            perf_benefit,
            risk,
            what_changes.to_string(),
            evidence,
            "None (disjoint bucket)",
            reversible,
            timeline,
        );
    };

    let unnec = &unnecessary["categories"];
    let temp_gb = unnec["temp_files"]["gb"].as_f64().unwrap_or(0.0);
    let dump_gb = unnec["crash_dumps"]["gb"].as_f64().unwrap_or(0.0);
    if temp_gb + dump_gb > 0.01 {
        let cnt = unnec["temp_files"]["count"].as_u64().unwrap_or(0)
            + unnec["crash_dumps"]["count"].as_u64().unwrap_or(0);
        add_cleanup(
            "Clear User Temp Files & Old Crash Dumps".to_string(),
            "Cache & Temp Cleanup",
            "safe",
            "Low-Risk",
            "Quick Wins",
            temp_gb + dump_gb,
            "High",
            "Removes files in AppData\\Local\\Temp and old .dmp/.mdmp crash dumps.",
            "Temporary files and old dumps are safe to purge after inspection.",
            "Frees system drive C: space immediately",
            "Very low (skip any currently locked files)",
            "Not reversible (reproducible/transient data)",
            format!("Temp: {:.2} GB, Dumps: {:.2} GB", temp_gb, dump_gb),
            format!("{} files", cnt),
        );
    }

    if let Some((rb_cnt, rb_gb)) = special_map.get("Recycle Bin").copied() {
        if rb_gb > 0.01 {
            add_cleanup(
                "Empty Windows Recycle Bin".to_string(),
                "Cache & Temp Cleanup",
                "moderate",
                "Moderate-Risk",
                "Quick Wins",
                rb_gb,
                "High",
                "Permanently clears already-deleted items sitting in $Recycle.Bin.",
                "Items were previously sent to Recycle Bin by the user.",
                "Immediate free space recovery",
                "Moderate â€” verify nothing needed is inside before emptying",
                "Not reversible once emptied",
                format!("{} items consuming {:.2} GB", rb_cnt, rb_gb),
                format!("{} items", rb_cnt),
            );
        }
    }

    if let Some(caches) = dev_deps["package_and_model_caches"].as_array() {
        let pkg_gb: f64 = caches
            .iter()
            .filter(|c| {
                !c["reproducibility"]
                    .as_str()
                    .unwrap_or("")
                    .contains("AI Models")
            })
            .map(|c| c["size_gb"].as_f64().unwrap_or(0.0))
            .sum();
        if pkg_gb > 0.05 {
            add_cleanup(
                "Prune Reproducible Package Manager Caches (npm/pnpm/pip/uv/cargo/bun/nuget)"
                    .to_string(),
                "Dev Environment Cleanup",
                "safe",
                "Low-Risk",
                "Quick Wins",
                pkg_gb,
                "High",
                "Clears local package download caches via native package manager commands.",
                "100% reproducible from public registries on next install.",
                "Significant C: drive relief",
                "Very low (slower next offline install)",
                "Fully reproducible via package managers",
                format!("{:.2} GB across package manager caches", pkg_gb),
                format!("{} caches", caches.len()),
            );
        }
        let ai_gb: f64 = caches
            .iter()
            .filter(|c| {
                c["reproducibility"]
                    .as_str()
                    .unwrap_or("")
                    .contains("AI Models")
            })
            .map(|c| c["size_gb"].as_f64().unwrap_or(0.0))
            .sum();
        if ai_gb > 0.1 {
            add_cleanup(
                "Review & Prune Unused Local AI Model Caches (HuggingFace / Ollama)".to_string(),
                "AI Model Caches",
                "advanced",
                "Advanced",
                "This Week",
                ai_gb,
                "Medium",
                "Removes unused local LLM/diffusion weights while keeping active models.",
                "AI weights are large to re-download and must be explicitly selected.",
                "Major storage relief on primary drive",
                "Advanced â€” requires re-downloading large weights if needed again",
                "Re-downloadable from HuggingFace/Ollama",
                format!("{:.2} GB in local AI model stores", ai_gb),
                "AI model stores".to_string(),
            );
        }
    }

    let dup_gb = dups["summary"]["total_recoverable_gb"]
        .as_f64()
        .unwrap_or(0.0);
    let dup_cnt = dups["summary"]["verified_redundant_files"]
        .as_u64()
        .unwrap_or(0);
    if dup_gb > 0.05 {
        add_cleanup(
            "Remove Verified Exact Duplicate Files (BLAKE3 Confirmed)".to_string(),
            "Duplicate Removal",
            "safe",
            "Low-Risk",
            "Quick Wins",
            dup_gb,
            "High",
            "Moves redundant byte-identical copies to Recycle Bin while keeping the primary recommended copy.",
            "Every group is verified via full BLAKE3 cryptographic content hash.",
            "Direct disk space recovery with zero data loss",
            "Low when using Recycle Bin / quarantine",
            "Reversible via Recycle Bin",
            format!(
                "{} verified groups, {} redundant files",
                dups["summary"]["verified_groups_count"].as_u64().unwrap_or(0),
                dup_cnt
            ),
            format!("{} files", dup_cnt),
        );
    }

    let inst_gb = unnec["obsolete_installers"]["gb"].as_f64().unwrap_or(0.0);
    let inc_gb = unnec["incomplete_downloads"]["gb"].as_f64().unwrap_or(0.0);
    if inst_gb + inc_gb > 0.05 {
        let cnt = unnec["obsolete_installers"]["count"].as_u64().unwrap_or(0)
            + unnec["incomplete_downloads"]["count"].as_u64().unwrap_or(0);
        add_cleanup(
            "Remove Obsolete Installers (>30d) & Incomplete Downloads".to_string(),
            "Downloads & Installers",
            "advanced",
            "Advanced",
            "This Week",
            inst_gb + inc_gb,
            "High",
            "Moves old .exe/.msi installers in Downloads and .crdownload/.part files to Recycle Bin.",
            "Downloads and installers are user-initiated files and require explicit opt-in.",
            "Cleans Downloads and frees C: drive space",
            "Advanced â€” review before removing installers you may want offline",
            "Reversible via Recycle Bin",
            format!("Installers: {:.2} GB, Partial: {:.2} GB", inst_gb, inc_gb),
            format!("{} files", cnt),
        );
    }

    let arch_gb = unnec["old_archives_downloads"]["gb"]
        .as_f64()
        .unwrap_or(0.0);
    if arch_gb > 0.1 {
        let cnt = unnec["old_archives_downloads"]["count"]
            .as_u64()
            .unwrap_or(0);
        add_cleanup(
            "Archive or Remove Old Compressed Archives (>90d) in Downloads".to_string(),
            "Downloads & Installers",
            "advanced",
            "Advanced",
            "This Week",
            arch_gb,
            "Medium",
            "Move large old .zip/.rar/.7z/.iso files out of Downloads or remove if already extracted.",
            "Downloads archives may contain user-authored or unique files; opt-in only.",
            "Frees primary drive space",
            "Advanced â€” verify contents are extracted or backed up first",
            "Reversible via Recycle Bin",
            format!("{} archives totaling {:.2} GB", cnt, arch_gb),
            format!("{} files", cnt),
        );
    }

    let pcache_gb = projects["summary"]["project_cache_gb"]
        .as_f64()
        .unwrap_or(0.0);
    if pcache_gb > 0.2 {
        let cnt = projects["summary"]["project_cache_dirs_count"]
            .as_u64()
            .unwrap_or(0);
        add_cleanup(
            "Clean Reproducible Project Caches (Intermediate / DerivedDataCache / Media Cache)".to_string(),
            "Dev Environment Cleanup",
            "moderate",
            "Moderate-Risk",
            "This Week",
            pcache_gb,
            "Medium",
            "Removes generated build/render caches for inactive creative/Unreal projects while keeping all source files intact.",
            "Generated caches can be rebuilt from source projects.",
            "Recovers substantial space without touching source assets",
            "Moderate â€” next project open will rebuild shaders/caches",
            "Reproducible from project source",
            format!("{} cache directories totaling {:.2} GB", cnt, pcache_gb),
            format!("{} dirs", cnt),
        );
    }

    let wt_inactive = worktrees["summary"]["inactive_or_completed_worktrees"]
        .as_u64()
        .unwrap_or(0);
    if wt_inactive > 0 {
        let wt_mb: f64 = worktrees["worktrees"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|w| {
                        !w["is_primary"].as_bool().unwrap_or(true)
                            && matches!(
                                w["status"].as_str().unwrap_or(""),
                                "Completed (Merged)"
                                    | "Inactive / Abandoned"
                                    | "Missing / Orphaned"
                            )
                    })
                    .map(|w| w["size_mb"].as_f64().unwrap_or(0.0))
                    .sum()
            })
            .unwrap_or(0.0);
        add_cleanup(
            format!("Clean Up {} Inactive/Merged Git Worktree(s)", wt_inactive),
            "Git Worktree Cleanup",
            "moderate",
            "Moderate-Risk",
            "This Week",
            (wt_mb / 1024.0).max(0.01),
            "High",
            "Runs `git worktree remove` only on verified merged/clean worktrees after approval.",
            "Eliminates redundant working trees and stale worktree metadata.",
            "Reduces dev clutter and frees disk space",
            "Moderate â€” verify unique commits first",
            "Branches remain in Git history if merged",
            format!("{} inactive/completed secondary worktrees", wt_inactive),
            format!("{} worktrees", wt_inactive),
        );
    }

    let safe_gb = round_dp(
        cleanup_actions
            .iter()
            .filter(|a| a["risk"].as_str() == Some("safe"))
            .map(|a| a["recoverable_gb"].as_f64().unwrap_or(0.0))
            .sum(),
        2,
    );
    let mod_risk_gb = round_dp(
        cleanup_actions
            .iter()
            .filter(|a| a["risk"].as_str() == Some("moderate"))
            .map(|a| a["recoverable_gb"].as_f64().unwrap_or(0.0))
            .sum(),
        2,
    );
    let advanced_gb = round_dp(
        cleanup_actions
            .iter()
            .filter(|a| a["risk"].as_str() == Some("advanced"))
            .map(|a| a["recoverable_gb"].as_f64().unwrap_or(0.0))
            .sum(),
        2,
    );
    let low_risk_gb = safe_gb;
    let archive_gb = advanced_gb;
    let total_rec_gb = round_dp(safe_gb + mod_risk_gb + advanced_gb, 2);

    // Health scores
    let c_used = storage["drives"]
        .as_array()
        .and_then(|arr| arr.iter().find(|d| d["drive"].as_str() == Some("C:")))
        .and_then(|d| d["used_percent"].as_f64())
        .unwrap_or(50.0);
    let storage_score = (100.0 - (c_used - 65.0).max(0.0) * 2.2).clamp(15.0, 100.0) as i64;

    let hw_issues = hw["issues"].as_array().map(|a| a.len()).unwrap_or(0) as i64;
    let hw_lim = hw["limitations"].as_array().map(|a| a.len()).unwrap_or(0);
    let hardware_score = (100 - hw_issues * 15 - if hw_lim > 0 { 5 } else { 0 }).max(40);

    let os_issues = os_h["issues"].as_array().map(|a| a.len()).unwrap_or(0) as i64;
    let os_score = (100 - os_issues * 12).max(30);

    let sec_issues = sec["issues"].as_array().map(|a| a.len()).unwrap_or(0) as i64;
    let sec_lim = sec["limitations"].as_array().map(|a| a.len()).unwrap_or(0);
    let security_score = (100 - sec_issues * 15 - if sec_lim > 0 { 5 } else { 0 }).max(35);

    let avg_ram = perf["averages"]["ram_percent"].as_f64().unwrap_or(50.0);
    let perf_score = (100.0 - (avg_ram - 65.0).max(0.0) * 1.4).clamp(30.0, 100.0) as i64;

    let dirty_repos = git_repos["summary"]["dirty_repositories"]
        .as_i64()
        .unwrap_or(0);
    let stale_branches = git_repos["summary"]["total_stale_branches"]
        .as_i64()
        .unwrap_or(0);
    let dev_penalties = (dirty_repos * 2 + stale_branches + (wt_inactive as i64) * 3).min(40);
    let dev_score = (100 - dev_penalties).max(40);

    let overall_score = (storage_score as f64 * 0.25
        + hardware_score as f64 * 0.15
        + os_score as f64 * 0.15
        + security_score as f64 * 0.20
        + perf_score as f64 * 0.15
        + dev_score as f64 * 0.10)
        .round() as i64;

    let mut missing_notes: Vec<Value> = Vec::new();
    for doc in [&hw, &os_h, &sec] {
        if let Some(arr) = doc["limitations"].as_array() {
            missing_notes.extend(arr.iter().cloned());
        }
    }

    let health_scores = json!({
        "overall": overall_score,
        "storage": storage_score,
        "hardware": hardware_score,
        "os_software": os_score,
        "security": security_score,
        "performance": perf_score,
        "dev_environment": dev_score,
        "methodology": "Weighted average: Storage (25%), Security (20%), Hardware (15%), OS/Software (15%), Performance (15%), Dev Environment (10%).",
        "missing_data_notes": missing_notes,
    });

    let abandoned_scratch = ai_ws["scratch_projects"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|p| p["status"].as_str() == Some("Abandoned Candidate"))
                .count() as u64
        })
        .unwrap_or(0);
    let abandoned_total = git_repos["summary"]["inactive_repos_count"]
        .as_u64()
        .unwrap_or(0)
        + abandoned_scratch;

    let machine_name = sys_inv["hostname"]
        .as_str()
        .unwrap_or("Windows-PC")
        .to_string();
    let machine_model = format!(
        "{} {}",
        sys_inv["computer"]["Manufacturer"].as_str().unwrap_or(""),
        sys_inv["computer"]["Model"].as_str().unwrap_or("")
    )
    .trim()
    .to_string();
    let os_caption = sys_inv["os"]["Caption"]
        .as_str()
        .unwrap_or("Microsoft Windows")
        .to_string();

    let crit_total = items
        .iter()
        .filter(|i| i["classification"].as_str() == Some("Critical Issue"))
        .count();

    let kpis = json!({
        "drives_scanned": storage["summary"]["drives_scanned"].as_u64().unwrap_or(0),
        "files_inspected": storage["summary"]["total_files_inspected"].as_u64().unwrap_or(0),
        "total_capacity_gb": storage["summary"]["total_capacity_gb"].as_f64().unwrap_or(0.0),
        "total_used_gb": storage["summary"]["total_used_gb"].as_f64().unwrap_or(0.0),
        "total_free_gb": storage["summary"]["total_free_gb"].as_f64().unwrap_or(0.0),
        "estimated_recoverable_gb": total_rec_gb,
        "low_risk_recoverable_gb": low_risk_gb,
        "moderate_risk_recoverable_gb": mod_risk_gb,
        "archive_recoverable_gb": archive_gb,
        "verified_duplicate_files": dup_cnt,
        "verified_duplicate_groups": dups["summary"]["verified_groups_count"].as_u64().unwrap_or(0),
        "git_repos_total": git_repos["summary"]["total_repositories"].as_u64().unwrap_or(0),
        "inactive_worktrees": wt_inactive,
        "stale_branches": stale_branches,
        "abandoned_projects": abandoned_total,
        "protected_pro_files": pro_files,
        "system_issues": os_issues,
        "hardware_issues": hw_issues,
        "security_issues": sec_issues,
        "critical_issues_total": crit_total,
        "installed_apps": apps["summary"]["total_installed_apps"].as_u64().unwrap_or(0),
        "winget_updates": apps["summary"]["updates_available_count"].clone(),
        "avg_cpu_percent": perf["averages"]["cpu_percent"].as_f64().unwrap_or(0.0),
        "avg_ram_percent": avg_ram,
    });

    let summary = json!({
        "generated_at": now,
        "machine_name": machine_name,
        "machine_model": machine_model,
        "os_caption": os_caption,
        "health_scores": health_scores,
        "kpis": kpis,
        "audit_coverage": {
            "drives_accessible": storage["summary"]["drives_scanned"].as_u64().unwrap_or(0),
            "inaccessible_dirs": storage["summary"]["inaccessible_dirs_count"].as_u64().unwrap_or(0),
            "cloud_only_skipped": storage["summary"]["cloud_only_files_skipped"].as_u64().unwrap_or(0),
            "admin_elevated": crate::mft::is_elevated(),
            "limitations_count": health_scores["missing_data_notes"].as_array().map(|a| a.len()).unwrap_or(0),
        },
    });

    atomic_write_json(
        &data_dir.join("classification.json"),
        &json!({"generated_at": now, "items": items}),
    )
    .map_err(|e| format!("Failed to write classification.json: {}", e))?;

    atomic_write_json(
        &data_dir.join("cleanup_plan.json"),
        &json!({
            "generated_at": now,
            "totals": {
                "total_recoverable_gb": total_rec_gb,
                "safe_gb": safe_gb,
                "moderate_gb": mod_risk_gb,
                "advanced_gb": advanced_gb,
                "low_risk_gb": low_risk_gb,
                "moderate_risk_gb": mod_risk_gb,
                "archive_gb": archive_gb,
            },
            "actions": cleanup_actions,
        }),
    )
    .map_err(|e| format!("Failed to write cleanup_plan.json: {}", e))?;

    atomic_write_json(&data_dir.join("summary.json"), &summary)
        .map_err(|e| format!("Failed to write summary.json: {}", e))?;

    // Save snapshot & rebuild audit_history.json
    let snap_dir = data_dir.join("snapshots");
    let _ = fs::create_dir_all(&snap_dir);
    let snap_id = Utc::now().format("%Y%m%d_%H%M%S").to_string();
    let snap_payload = json!({
        "snapshot_id": snap_id,
        "timestamp": now,
        "health_scores": health_scores,
        "kpis": kpis,
    });
    let _ = atomic_write_json(
        &snap_dir.join(format!("snapshot_{}.json", snap_id)),
        &snap_payload,
    );

    let mut snap_files: Vec<PathBuf> = fs::read_dir(&snap_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("snapshot_") && n.ends_with(".json"))
                .unwrap_or(false)
        })
        .collect();
    snap_files.sort();
    snap_files.reverse();

    let history: Vec<Value> = snap_files
        .into_iter()
        .take(30)
        .filter_map(|p| safe_read_json(&p))
        .collect();
    atomic_write_json(
        &data_dir.join("audit_history.json"),
        &json!({"snapshots": history}),
    )
    .map_err(|e| format!("Failed to write audit_history.json: {}", e))?;

    on_log(format!(
        "[RUST] Classification & Plan complete: Overall Health {}/100, {:.2} GB recoverable ({} actions).",
        overall_score,
        total_rec_gb,
        cleanup_actions.len()
    ));
    Ok(())
}
