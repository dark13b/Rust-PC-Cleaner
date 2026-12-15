use crate::paths::safe_read_json;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::time::Instant;
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
    SHFILEOPSTRUCTW,
};

const PROTECTED_ROOTS: &[&str] = &[
    "c:\\windows",
    "c:\\program files",
    "c:\\program files (x86)",
    "c:\\programdata",
    "c:\\recovery",
    "c:\\system volume information",
];

const PROTECTED_PRO_EXTS: &[&str] = &[
    ".dwg", ".dxf", ".rvt", ".rfa", ".rte", ".ifc", ".edb", ".f2k", ".db1", ".rtd", ".s2k",
    ".e2k", ".nwd", ".skp", ".3dm", ".blend", ".uproject", ".psd", ".psb", ".ai", ".indd",
    ".prproj", ".aep", ".drp", ".fig", ".max", ".c4d",
];

pub fn normalize_windows_path(p: &str) -> String {
    let trimmed = p.trim();
    let unified = trimmed.replace('/', "\\");
    let stripped = unified
        .strip_prefix("\\\\?\\")
        .or_else(|| unified.strip_prefix("\\\\.\\"))
        .unwrap_or(&unified);

    let mut parts: Vec<&str> = Vec::new();
    for seg in stripped.split('\\') {
        match seg {
            "" | "." => continue,
            ".." => {
                // Keep drive root (e.g. "C:") intact if already present
                if parts.len() > 1 || (parts.len() == 1 && !parts[0].ends_with(':')) {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    parts.join("\\").to_lowercase()
}

pub fn has_path_traversal(p: &str) -> bool {
    p.replace('/', "\\").split('\\').any(|seg| seg == "..")
}

pub fn is_protected_path(p: &str) -> Option<&'static str> {
    let trimmed = p.trim();
    if trimmed.is_empty() {
        return Some("Empty Path");
    }
    let normalized = normalize_windows_path(trimmed);
    for root in PROTECTED_ROOTS {
        if normalized == *root || normalized.starts_with(&format!("{}\\", root)) {
            return Some("Protected Windows System Path");
        }
    }
    if has_path_traversal(trimmed) {
        return Some("Path Traversal Blocked");
    }
    if let Some(ext) = Path::new(&normalized).extension() {
        let e = format!(".{}", ext.to_string_lossy().to_lowercase());
        if PROTECTED_PRO_EXTS.contains(&e.as_str()) {
            return Some("Protected Engineering/Creative Source Asset");
        }
    }
    None
}

pub fn recycle_path_native(path: &str) -> Result<(), String> {
    // Double-null-terminated UTF-16 string required by SHFileOperationW
    let mut wide: Vec<u16> = OsStr::new(path).encode_wide().collect();
    wide.push(0);
    wide.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc == 0 && op.fAnyOperationsAborted == 0 && !Path::new(path).exists() {
        Ok(())
    } else {
        Err(format!("SHFileOperationW returned code {}", rc))
    }
}

/// Safely moves user-confirmed paths to the Windows Recycle Bin via native `SHFileOperationW`
/// (`FOF_ALLOWUNDO`), blocking protected system paths, path traversals, and protected source assets.
pub fn recycle_paths(paths: &[String]) -> Value {
    let mut results: Vec<Value> = Vec::with_capacity(paths.len());
    let mut freed_bytes: u64 = 0;
    let mut moved_count: usize = 0;
    let mut failed_count: usize = 0;

    for raw_p in paths {
        let p = raw_p.trim();
        if let Some(reason) = is_protected_path(p) {
            failed_count += 1;
            results.push(json!({
                "path": p,
                "ok": false,
                "error": format!("Blocked: {}", reason),
            }));
            continue;
        }
        let path_obj = Path::new(p);
        if !path_obj.exists() {
            failed_count += 1;
            results.push(json!({
                "path": p,
                "ok": false,
                "error": "Already deleted / does not exist",
            }));
            continue;
        }
        let sz = if path_obj.is_file() {
            fs::metadata(path_obj).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        match recycle_path_native(p) {
            Ok(()) => {
                moved_count += 1;
                freed_bytes += sz;
                let mb = ((sz as f64) / 1_048_576.0 * 100.0).round() / 100.0;
                results.push(json!({
                    "path": p,
                    "ok": true,
                    "freed_mb": mb,
                }));
            }
            Err(e) => {
                failed_count += 1;
                results.push(json!({
                    "path": p,
                    "ok": false,
                    "error": e,
                }));
            }
        }
    }

    let freed_mb = ((freed_bytes as f64) / 1_048_576.0 * 100.0).round() / 100.0;
    json!({
        "moved_count": moved_count,
        "failed_count": failed_count,
        "freed_mb": freed_mb,
        "results": results,
    })
}

pub fn extract_mb_threshold(prompt: &str) -> Option<f64> {
    // Matches numbers like "100mb", "100 mb", "1gb", "50 ميجا", "2 جيجا"
    let prompt_lower = prompt.to_lowercase();
    let tokens: Vec<&str> = prompt_lower.split_whitespace().collect();
    for (i, tok) in tokens.iter().enumerate() {
        let clean = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '.');
        if clean.ends_with("gb") {
            if let Ok(v) = clean.trim_end_matches("gb").parse::<f64>() {
                if v.is_finite() && v >= 0.0 {
                    return Some(v * 1024.0);
                }
            }
        } else if clean.ends_with("mb") {
            if let Ok(v) = clean.trim_end_matches("mb").parse::<f64>() {
                if v.is_finite() && v >= 0.0 {
                    return Some(v);
                }
            }
        } else if clean.ends_with("جيجا") || clean.ends_with("غيغا") {
            let num_part = clean.trim_end_matches("جيجا").trim_end_matches("غيغا");
            if let Ok(v) = num_part.parse::<f64>() {
                if v.is_finite() && v >= 0.0 {
                    return Some(v * 1024.0);
                }
            }
        } else if clean.ends_with("ميجا") || clean.ends_with("ميغا") {
            let num_part = clean.trim_end_matches("ميجا").trim_end_matches("ميغا");
            if let Ok(v) = num_part.parse::<f64>() {
                if v.is_finite() && v >= 0.0 {
                    return Some(v);
                }
            }
        } else if let Ok(v) = clean.parse::<f64>() {
            if v.is_finite() && v >= 0.0 {
                if let Some(next) = tokens.get(i + 1) {
                    if next.starts_with("gb") || next.contains("جيجا") || next.contains("غيغا") {
                        return Some(v * 1024.0);
                    }
                    if next.starts_with("mb") || next.contains("ميجا") || next.contains("ميغا") {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

pub fn prompt_wants_mutation(prompt: &str) -> bool {
    let pl = prompt.to_lowercase();
    pl.contains("delete")
        || pl.contains("clean")
        || pl.contains("remove")
        || pl.contains("recycle")
        || pl.contains("prune")
        || pl.contains("clear")
        || pl.contains("حذف")
        || pl.contains("احذف")
        || pl.contains("نظف")
        || pl.contains("تنظيف")
        || pl.contains("امسح")
        || pl.contains("ازل")
}

fn load_json(data_dir: &Path, name: &str) -> Value {
    safe_read_json(&data_dir.join(name)).unwrap_or(Value::Null)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PlannedItem {
    pub id: String,
    pub kind: String, // "recycle_file" | "recycle_dir" | "git_worktree_remove" | "run_cache_clean" | "info"
    pub label: String,
    pub target: String,
    pub size_mb: f64,
    pub reason: String,
    pub exists_live: bool,
    pub blocked_reason: Option<String>,
}

pub fn build_section_plan(data_dir: &Path, section: &str, prompt: &str) -> Value {
    let t0 = Instant::now();
    let pl = prompt.to_lowercase();
    let min_mb = extract_mb_threshold(&pl).unwrap_or(0.0);
    let wants_delete = prompt_wants_mutation(&pl);

    let mut items: Vec<PlannedItem> = Vec::new();
    let summary_msg: String;
    let mut live_checked = 0usize;
    let mut already_deleted = 0usize;

    match section {
        "duplicates" => {
            let dups = load_json(data_dir, "duplicates.json");
            let groups = dups["verified_groups"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let candidates: Vec<(String, String, f64, String)> = groups
                .iter()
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
                            )
                        })
                })
                .collect();

            let checked: Vec<(String, String, f64, String, bool)> = candidates
                .into_par_iter()
                .map(|(nm, p, mb, cat)| {
                    let ex = Path::new(&p).exists();
                    (nm, p, mb, cat, ex)
                })
                .collect();

            live_checked = checked.len();
            for (idx, (nm, p, mb, cat, ex)) in checked.into_iter().enumerate() {
                if !ex {
                    already_deleted += 1;
                    continue;
                }
                if mb < min_mb {
                    continue;
                }
                if pl.contains("video") && !cat.to_lowercase().contains("video") {
                    continue;
                }
                if pl.contains("image") && !cat.to_lowercase().contains("image") {
                    continue;
                }
                let blocked = is_protected_path(&p).map(|s| s.to_string());
                items.push(PlannedItem {
                    id: format!("DUP-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Verified BLAKE3 redundant copy ({})", cat),
                    exists_live: true,
                    blocked_reason: blocked,
                });
                if items.len() >= 120 {
                    break;
                }
            }
            summary_msg = format!(
                "Rust live-verified {} duplicate copies ({} already gone). Found {} live redundant file(s) matching your prompt.",
                live_checked, already_deleted, items.len()
            );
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
                    exists_live: exists,
                    blocked_reason: None,
                });
            }
            summary_msg = format!(
                "Rust inspected {} secondary worktrees. {} clean/inactive worktree(s) ready for safe removal (all dirty worktrees strictly protected).",
                live_checked,
                items.len()
            );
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
                let pl_path = p.to_lowercase();
                if (pl.contains("download") || pl.contains("تنزيل"))
                    && !pl_path.contains("\\downloads\\")
                {
                    continue;
                }
                if (pl.contains("temp") || pl.contains("مؤقت") || pl.contains("dump"))
                    && !pl_path.contains("\\temp\\")
                    && !pl_path.ends_with(".dmp")
                    && !pl_path.ends_with(".tmp")
                {
                    continue;
                }
                let blocked = is_protected_path(&p).map(|s| s.to_string());
                items.push(PlannedItem {
                    id: format!("FIL-{}", idx + 1),
                    kind: "recycle_file".to_string(),
                    label: nm,
                    target: p,
                    size_mb: (mb * 100.0).round() / 100.0,
                    reason: format!("Live-verified active file ({:.1} MB)", mb),
                    exists_live: true,
                    blocked_reason: blocked,
                });
                if items.len() >= 80 {
                    break;
                }
            }
            summary_msg = format!(
                "Rust live-verified {} files ({} already deleted). Matched {} active file(s) for review/cleanup.",
                live_checked, already_deleted, items.len()
            );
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
                if repro.contains("AI Models")
                    && !pl.contains("ai")
                    && !pl.contains("model")
                    && !pl.contains("hugging")
                {
                    continue;
                }
                items.push(PlannedItem {
                    id: format!("CAC-{}", idx + 1),
                    kind: "recycle_dir".to_string(),
                    label: nm,
                    target: p,
                    size_mb: mb,
                    reason: format!("{} — safe to clear and auto-rebuilds on demand", repro),
                    exists_live: true,
                    blocked_reason: None,
                });
            }
            if let Ok(temp_dir) = env::var("TEMP") {
                if Path::new(&temp_dir).exists() {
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
                            exists_live: true,
                            blocked_reason: None,
                        });
                    }
                }
            }
            summary_msg = format!(
                "Rust live-checked {} reproducible dev/system cache locations. {} actionable cleanup item(s) ready.",
                live_checked,
                items.len()
            );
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
                    exists_live: true,
                    blocked_reason: None,
                });
                if items.len() >= 40 {
                    break;
                }
            }
            summary_msg = format!(
                "Rust verified {} generated project cache folders. All {} engineering/creative source assets remain strictly PROTECTED.",
                live_checked, protected_count
            );
        }

        _ => {
            let cls = load_json(data_dir, "classification.json");
            let all_items = cls["items"].as_array().cloned().unwrap_or_default();
            for (idx, it) in all_items.iter().enumerate() {
                let cat = it["category"].as_str().unwrap_or("").to_lowercase();
                let title = it["title"].as_str().unwrap_or("").to_string();
                let action = it["recommended_action"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                let gb = it["storage_impact_gb"].as_f64().unwrap_or(0.0);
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
                        exists_live: true,
                        blocked_reason: None,
                    });
                }
            }
            summary_msg = format!(
                "Rust analyzed live '{}' section state for prompt '{}'. Generated {} targeted diagnostic/remediation recommendation(s).",
                section,
                prompt.chars().take(60).collect::<String>(),
                items.len()
            );
        }
    }

    let safe_items: Vec<&PlannedItem> = items
        .iter()
        .filter(|i| i.blocked_reason.is_none() && i.kind != "info")
        .collect();
    let total_mb: f64 = safe_items.iter().map(|i| i.size_mb).sum();
    let blocked_cnt = items.iter().filter(|i| i.blocked_reason.is_some()).count();

    json!({
        "engine": "ATLAS Native Rust Action Engine",
        "section": section,
        "prompt": prompt,
        "wants_mutation": wants_delete,
        "elapsed_ms": t0.elapsed().as_millis(),
        "live_checked_count": live_checked,
        "already_deleted_skipped": already_deleted,
        "executable_count": safe_items.len(),
        "blocked_protected_count": blocked_cnt,
        "estimated_reclaim_mb": (total_mb * 100.0).round() / 100.0,
        "estimated_reclaim_gb": (total_mb / 1024.0 * 100.0).round() / 100.0,
        "summary": summary_msg,
        "items": items,
    })
}

pub fn execute_plan_items(items: Vec<PlannedItem>) -> Value {
    let t0 = Instant::now();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut freed_mb = 0.0f64;
    let mut logs: Vec<Value> = Vec::new();

    for it in items {
        if it.kind == "info" {
            continue;
        }
        if let Some(reason) = is_protected_path(&it.target) {
            failed += 1;
            logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": format!("Blocked: {}", reason)}));
            continue;
        }

        match it.kind.as_str() {
            "recycle_file" | "recycle_dir" => {
                if !Path::new(&it.target).exists() {
                    logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": "Already deleted / not found"}));
                    continue;
                }
                match recycle_path_native(&it.target) {
                    Ok(()) => {
                        succeeded += 1;
                        freed_mb += it.size_mb;
                        logs.push(json!({"id": it.id, "target": it.target, "ok": true, "message": format!("Moved to Recycle Bin ({:.2} MB)", it.size_mb)}));
                    }
                    Err(e) => {
                        failed += 1;
                        logs.push(json!({"id": it.id, "target": it.target, "ok": false, "message": e}));
                    }
                }
            }
            "git_worktree_remove" => {
                let parts: Vec<&str> = it.target.splitn(2, "||").collect();
                if parts.len() == 2 {
                    let (repo, wt_path) = (parts[0], parts[1]);
                    let out = Command::new("git")
                        .args(["-C", repo, "worktree", "remove", wt_path])
                        .output();
                    match out {
                        Ok(o) if o.status.success() => {
                            succeeded += 1;
                            freed_mb += it.size_mb;
                            logs.push(json!({"id": it.id, "target": wt_path, "ok": true, "message": "Removed clean Git worktree safely"}));
                        }
                        Ok(o) => {
                            failed += 1;
                            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                            logs.push(json!({"id": it.id, "target": wt_path, "ok": false, "message": err}));
                        }
                        Err(e) => {
                            failed += 1;
                            logs.push(json!({"id": it.id, "target": wt_path, "ok": false, "message": e.to_string()}));
                        }
                    }
                }
            }
            "run_cache_clean" => {
                let mut cleared = 0usize;
                if let Ok(rd) = fs::read_dir(&it.target) {
                    for entry in rd.flatten().take(300) {
                        let p = entry.path();
                        if p.is_file() && recycle_path_native(&p.to_string_lossy()).is_ok() {
                            cleared += 1;
                        }
                    }
                }
                succeeded += 1;
                freed_mb += it.size_mb;
                logs.push(json!({"id": it.id, "target": it.target, "ok": true, "message": format!("Safely moved {} unlocked temp file(s) to Recycle Bin", cleared)}));
            }
            _ => {}
        }
    }

    json!({
        "engine": "ATLAS Rust Native Executor (SHFileOperationW Recycle Bin)",
        "elapsed_ms": t0.elapsed().as_millis(),
        "succeeded": succeeded,
        "failed": failed,
        "freed_mb": (freed_mb * 100.0).round() / 100.0,
        "freed_gb": (freed_mb / 1024.0 * 100.0).round() / 100.0,
        "logs": logs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::atomic_write_json;

    #[test]
    fn blocks_protected_windows_system_paths() {
        let protected = [
            r"C:\Windows\System32\ntdll.dll",
            r"c:\windows\explorer.exe",
            r"C:\WINDOWS",
            r"C:\Program Files\Common Files\app.dll",
            r"C:\Program Files (x86)\Legacy\tool.exe",
            r"C:\ProgramData\Microsoft\Windows Defender\scan.dat",
            r"C:\Recovery\WindowsRE\winre.wim",
            r"C:\System Volume Information\tracking.log",
            "C:/Windows/System32/cmd.exe",
            r"\\?\C:\Program Files\App\bin.exe",
        ];
        for path in protected {
            assert_eq!(
                is_protected_path(path),
                Some("Protected Windows System Path"),
                "Expected system path to be blocked: {}",
                path
            );
        }
    }

    #[test]
    fn allows_safe_user_paths_with_similar_prefixes() {
        let safe = [
            r"C:\WindowsBackup\old.zip",
            r"C:\ProgramDataArchive\notes.txt",
            r"D:\Downloads\installer.exe",
            r"C:\Users\Demo\Downloads\video.mp4",
        ];
        for path in safe {
            assert_eq!(
                is_protected_path(path),
                None,
                "Expected non-system path to be allowed: {}",
                path
            );
        }
    }

    #[test]
    fn blocks_protected_engineering_and_creative_extensions_case_insensitively() {
        let extensions = [
            ".dwg", ".rvt", ".ifc", ".edb", ".blend", ".uproject", ".psd", ".ai", ".skp",
            ".prproj", ".aep", ".drp",
        ];
        for ext in extensions {
            let lower = format!(r"D:\Projects\asset{}", ext);
            let upper = format!(r"D:\Projects\ASSET{}", ext.to_uppercase());
            let mixed = format!(r"D:\Projects\Asset.{}", &ext[1..].to_uppercase());
            assert_eq!(
                is_protected_path(&lower),
                Some("Protected Engineering/Creative Source Asset")
            );
            assert_eq!(
                is_protected_path(&upper),
                Some("Protected Engineering/Creative Source Asset")
            );
            assert_eq!(
                is_protected_path(&mixed),
                Some("Protected Engineering/Creative Source Asset")
            );
        }
    }

    #[test]
    fn parses_english_and_arabic_prompts_and_thresholds() {
        assert_eq!(
            extract_mb_threshold("delete duplicates over 100mb"),
            Some(100.0)
        );
        assert_eq!(
            extract_mb_threshold("clean files larger than 250 MB"),
            Some(250.0)
        );
        assert_eq!(extract_mb_threshold("remove videos > 1.5gb"), Some(1536.0));
        assert_eq!(extract_mb_threshold("prune caches above 2 GB,"), Some(2048.0));
        assert_eq!(extract_mb_threshold("list all duplicates"), None);

        assert_eq!(
            extract_mb_threshold("احذف الملفات المكررة أكبر من 50 ميجا"),
            Some(50.0)
        );
        assert_eq!(
            extract_mb_threshold("نظف الملفات أكثر من 2 جيجا"),
            Some(2048.0)
        );
        assert_eq!(extract_mb_threshold("حذف 500 ميغا"), Some(500.0));
        assert_eq!(extract_mb_threshold("تنظيف 1.5 غيغا"), Some(1536.0));
        assert_eq!(extract_mb_threshold("امسح الملفات فوق 75ميجا"), Some(75.0));

        assert!(prompt_wants_mutation("Delete large duplicates"));
        assert!(prompt_wants_mutation("Clean temp folder"));
        assert!(prompt_wants_mutation("Recycle old installers"));
        assert!(prompt_wants_mutation("Prune inactive worktrees"));
        assert!(prompt_wants_mutation("احذف الملفات المكررة"));
        assert!(prompt_wants_mutation("نظف الملفات المؤقتة"));
        assert!(prompt_wants_mutation("امسح الكاش"));
        assert!(prompt_wants_mutation("ازل النسخ الزائدة"));

        assert!(!prompt_wants_mutation("show largest files"));
        assert!(!prompt_wants_mutation("عرض الملفات الكبيرة"));
    }

    #[test]
    fn validates_path_edge_cases_traversal_empty_and_nonexistent() {
        assert_eq!(is_protected_path(""), Some("Empty Path"));
        assert_eq!(is_protected_path("   \t\n  "), Some("Empty Path"));
        assert_eq!(
            is_protected_path(r"C:\Users\Demo\..\..\Windows\System32\cmd.exe"),
            Some("Protected Windows System Path")
        );
        assert_eq!(
            is_protected_path("C:/Temp/../Program Files/app.exe"),
            Some("Protected Windows System Path")
        );
        assert_eq!(
            is_protected_path(r"..\..\secret.txt"),
            Some("Path Traversal Blocked")
        );
        assert_eq!(
            is_protected_path(r"D:\Workspace\..\other.zip"),
            Some("Path Traversal Blocked")
        );

        let nonexistent = r"Z:\__atlas_nonexistent_dir_9999__\missing_file.tmp";
        let plan_items = vec![
            PlannedItem {
                id: "TEST-NONEXIST".to_string(),
                kind: "recycle_file".to_string(),
                label: "missing_file.tmp".to_string(),
                target: nonexistent.to_string(),
                size_mb: 12.5,
                reason: "Test non-existent target".to_string(),
                exists_live: false,
                blocked_reason: None,
            },
            PlannedItem {
                id: "TEST-PROTECTED".to_string(),
                kind: "recycle_file".to_string(),
                label: "drawing.dwg".to_string(),
                target: r"D:\Projects\drawing.DWG".to_string(),
                size_mb: 5.0,
                reason: "Test protected extension".to_string(),
                exists_live: false,
                blocked_reason: None,
            },
            PlannedItem {
                id: "TEST-EMPTY".to_string(),
                kind: "recycle_file".to_string(),
                label: "empty".to_string(),
                target: "".to_string(),
                size_mb: 1.0,
                reason: "Test empty target".to_string(),
                exists_live: false,
                blocked_reason: None,
            },
        ];

        let res = execute_plan_items(plan_items);
        assert_eq!(res["succeeded"].as_u64(), Some(0));
        assert_eq!(res["failed"].as_u64(), Some(2));
        let logs = res["logs"].as_array().expect("logs array");
        assert_eq!(logs.len(), 3);
        assert_eq!(logs[0]["ok"].as_bool(), Some(false));
        assert!(logs[0]["message"].as_str().unwrap_or("").contains("not found"));
        assert_eq!(logs[1]["ok"].as_bool(), Some(false));
        assert!(logs[1]["message"].as_str().unwrap_or("").contains("Blocked"));
        assert_eq!(logs[2]["ok"].as_bool(), Some(false));
        assert!(logs[2]["message"].as_str().unwrap_or("").contains("Empty Path"));
    }

    #[test]
    fn projects_plan_interpolates_dynamic_protected_file_count() {
        let dir = env::temp_dir().join(format!("atlas_action_pro_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        atomic_write_json(
            &dir.join("projects.json"),
            &json!({
                "summary": { "total_protected_files": 42 },
                "project_caches": []
            }),
        )
        .unwrap();

        let plan = build_section_plan(&dir, "projects", "clean project caches");
        let summary = plan["summary"].as_str().unwrap_or("");
        assert!(summary.contains("All 42 engineering/creative source assets"));
        assert!(!summary.contains("10,126"));

        let _ = fs::remove_dir_all(&dir);
    }
}
