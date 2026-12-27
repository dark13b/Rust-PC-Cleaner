use crate::paths::{atomic_write_json, safe_read_json};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

static SYNC_LOCK: Mutex<()> = Mutex::new(());

/// Normalize a Windows path for case-insensitive, separator-agnostic matching.
pub fn norm_win_path(path: &str) -> String {
    let mut p = path.trim().replace('/', "\\");
    if p.is_empty() {
        return String::new();
    }
    if let Some(rest) = p
        .strip_prefix("\\\\?\\")
        .or_else(|| p.strip_prefix("\\\\.\\"))
    {
        p = rest.to_string();
    }
    let has_unc = p.starts_with("\\\\");
    let mut rest = if has_unc {
        p[2..].to_string()
    } else {
        p.clone()
    };
    while rest.contains("\\\\") {
        rest = rest.replace("\\\\", "\\");
    }
    let mut out = if has_unc {
        format!("\\\\{}", rest)
    } else {
        rest
    };
    while out.len() > 3 && out.ends_with('\\') {
        out.pop();
    }
    out.to_lowercase()
}

/// O(path depth) ancestor lookup against `recycled_set` with zero allocations (B23).
fn is_recycled(path: &str, recycled_set: &HashSet<String>) -> bool {
    let np = norm_win_path(path);
    if np.is_empty() {
        return false;
    }
    if recycled_set.contains(&np) {
        return true;
    }
    let mut cur = np.as_str();
    while let Some(pos) = cur.rfind('\\') {
        cur = &cur[..pos];
        if cur.len() <= 2 {
            break;
        }
        if recycled_set.contains(cur) {
            return true;
        }
    }
    false
}

fn round_dp(v: f64, dp: i32) -> f64 {
    let factor = 10f64.powi(dp);
    (v * factor).round() / factor
}

fn entry_size_bytes(entry: &Value, mb_key: &str) -> u64 {
    if let Some(b) = entry.get("bytes").and_then(|v| v.as_u64()) {
        if b > 0 {
            return b;
        }
    }
    if let Some(b) = entry.get("bytes").and_then(|v| v.as_f64()) {
        if b > 0.0 {
            return b.round() as u64;
        }
    }
    let mb = entry.get(mb_key).and_then(|v| v.as_f64()).unwrap_or(0.0);
    (mb * 1_048_576.0).round().max(0.0) as u64
}

/// Incrementally update `storage.json`, `duplicates.json`, `forgotten_files.json`, and
/// `summary.json` after files or directories are moved to the Recycle Bin so dashboard KPIs
/// update live without a full rescan. Thread-safe via mutex + atomic temp-file/rename.
pub fn sync_after_recycle(recycled_paths: &[String], data_dir: &Path) -> Value {
    let recycled_set: HashSet<String> = recycled_paths
        .iter()
        .map(|p| norm_win_path(p))
        .filter(|p| !p.is_empty())
        .collect();

    if recycled_set.is_empty() {
        return json!({
            "updated_files": [],
            "removed_paths_count": 0,
            "pruned_duplicate_groups": 0,
            "freed_bytes_synced": 0,
        });
    }

    let _guard = SYNC_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let mut updated_files: Vec<String> = Vec::new();
    let mut unique_removed_bytes: HashMap<String, u64> = HashMap::new();
    let mut pruned_groups: usize = 0;
    let mut dups_changed = false;
    let mut new_dup_summary: Option<Value> = None;
    let mut prev_dup_recoverable_bytes: u64 = 0;
    let mut new_dup_recoverable_bytes: u64 = 0;

    // 1. Update storage.json
    let storage_path = data_dir.join("storage.json");
    if let Some(mut storage) = safe_read_json(&storage_path) {
        if storage.is_object() {
            let mut storage_changed = false;
            let mut removed_largest_count: u64 = 0;
            let mut removed_largest_bytes: u64 = 0;

            if let Some(largest) = storage
                .get("largest_files")
                .and_then(|v| v.as_array())
                .cloned()
            {
                let mut kept = Vec::with_capacity(largest.len());
                for entry in largest {
                    let ep = entry.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    if !ep.is_empty() && is_recycled(ep, &recycled_set) {
                        let sz = entry_size_bytes(&entry, "mb");
                        let np = norm_win_path(ep);
                        unique_removed_bytes
                            .entry(np)
                            .and_modify(|v| *v = (*v).max(sz))
                            .or_insert(sz);
                        removed_largest_count += 1;
                        removed_largest_bytes += sz;
                        storage_changed = true;
                    } else {
                        kept.push(entry);
                    }
                }
                if storage_changed {
                    storage["largest_files"] = Value::Array(kept);
                }
            }

            if let Some(buckets) = storage
                .get_mut("special_buckets")
                .and_then(|v| v.as_array_mut())
            {
                for bucket in buckets.iter_mut() {
                    let Some(examples) = bucket.get("examples").and_then(|v| v.as_array()).cloned()
                    else {
                        continue;
                    };
                    let mut kept_ex = Vec::with_capacity(examples.len());
                    let mut b_rem_cnt: u64 = 0;
                    let mut b_rem_bytes: u64 = 0;
                    for ex in examples {
                        let ep = ex.get("path").and_then(|v| v.as_str()).unwrap_or("");
                        if !ep.is_empty() && is_recycled(ep, &recycled_set) {
                            let sz = entry_size_bytes(&ex, "size_mb");
                            let np = norm_win_path(ep);
                            unique_removed_bytes
                                .entry(np)
                                .and_modify(|v| *v = (*v).max(sz))
                                .or_insert(sz);
                            b_rem_cnt += 1;
                            b_rem_bytes += sz;
                        } else {
                            kept_ex.push(ex);
                        }
                    }
                    if b_rem_cnt > 0 {
                        bucket["examples"] = Value::Array(kept_ex);
                        if let Some(c) = bucket.get("count").and_then(|v| v.as_u64()) {
                            bucket["count"] = json!(c.saturating_sub(b_rem_cnt));
                        }
                        if let Some(b) = bucket.get("bytes").and_then(|v| v.as_u64()) {
                            let new_b = b.saturating_sub(b_rem_bytes);
                            bucket["bytes"] = json!(new_b);
                            bucket["gb"] = json!(round_dp((new_b as f64) / 1_073_741_824.0, 3));
                        }
                        storage_changed = true;
                    }
                }
            }

            if storage_changed && (removed_largest_count > 0 || removed_largest_bytes > 0) {
                let removed_gb = (removed_largest_bytes as f64) / 1_073_741_824.0;
                if let Some(s_sum) = storage.get_mut("summary").and_then(|v| v.as_object_mut()) {
                    if let Some(v) = s_sum.get("total_files_inspected").and_then(|v| v.as_u64()) {
                        s_sum.insert(
                            "total_files_inspected".to_string(),
                            json!(v.saturating_sub(removed_largest_count)),
                        );
                    }
                    if let Some(v) = s_sum.get("total_scanned_gb").and_then(|v| v.as_f64()) {
                        s_sum.insert(
                            "total_scanned_gb".to_string(),
                            json!(round_dp((v - removed_gb).max(0.0), 3)),
                        );
                    }
                    // Moving items into the Windows Recycle Bin on the same volume does NOT
                    // physically reclaim disk space (A17); do not fabricate total_used_gb /
                    // total_free_gb changes here.
                }
            }

            if storage_changed && atomic_write_json(&storage_path, &storage).is_ok() {
                updated_files.push("storage.json".to_string());
            }
        }
    }

    // 2. Update duplicates.json
    let dups_path = data_dir.join("duplicates.json");
    if let Some(mut dups) = safe_read_json(&dups_path) {
        if dups.is_object() {
            if let Some(groups) = dups
                .get("verified_groups")
                .and_then(|v| v.as_array())
                .cloned()
            {
                prev_dup_recoverable_bytes = dups
                    .get("summary")
                    .and_then(|s| s.get("total_recoverable_bytes"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or_else(|| {
                        groups
                            .iter()
                            .map(|g| {
                                g.get("recoverable_bytes")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0)
                            })
                            .sum()
                    });

                let mut new_groups = Vec::with_capacity(groups.len());
                for mut g in groups {
                    let Some(files) = g.get("files").and_then(|v| v.as_array()).cloned() else {
                        new_groups.push(g);
                        continue;
                    };
                    let fsize_bytes = g
                        .get("file_size_bytes")
                        .and_then(|v| v.as_u64())
                        .filter(|&b| b > 0)
                        .unwrap_or_else(|| {
                            let mb = g
                                .get("file_size_mb")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0);
                            (mb * 1_048_576.0).round().max(0.0) as u64
                        });

                    let mut kept_files = Vec::with_capacity(files.len());
                    let mut removed_in_group = 0usize;
                    for f in files {
                        let fp = f.get("path").and_then(|v| v.as_str()).unwrap_or("");
                        if !fp.is_empty() && is_recycled(fp, &recycled_set) {
                            let np = norm_win_path(fp);
                            unique_removed_bytes
                                .entry(np)
                                .and_modify(|v| *v = (*v).max(fsize_bytes))
                                .or_insert(fsize_bytes);
                            removed_in_group += 1;
                        } else {
                            kept_files.push(f);
                        }
                    }

                    if removed_in_group > 0 {
                        dups_changed = true;
                        if kept_files.len() < 2 {
                            pruned_groups += 1;
                            continue;
                        }
                        let rec_bytes = fsize_bytes * ((kept_files.len() - 1) as u64);
                        if !kept_files.iter().any(|f| {
                            f.get("is_recommended_keep")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false)
                        }) {
                            if let Some(first) = kept_files.get_mut(0) {
                                first["is_recommended_keep"] = json!(true);
                                let keep_p = first
                                    .get("path")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                g["recommended_keep"] = json!(keep_p);
                            }
                        }
                        g["copies"] = json!(kept_files.len());
                        g["recoverable_bytes"] = json!(rec_bytes);
                        g["recoverable_mb"] = json!(round_dp((rec_bytes as f64) / 1_048_576.0, 2));
                        g["files"] = Value::Array(kept_files);
                        new_groups.push(g);
                    } else {
                        new_groups.push(g);
                    }
                }

                if dups_changed {
                    dups["verified_groups"] = Value::Array(new_groups);
                }
            }

            if let Some(near) = dups
                .get("near_duplicates")
                .and_then(|v| v.as_array())
                .cloned()
            {
                let mut new_near = Vec::with_capacity(near.len());
                let mut near_changed = false;
                for mut ng in near {
                    let Some(files) = ng.get("files").and_then(|v| v.as_array()).cloned() else {
                        new_near.push(ng);
                        continue;
                    };
                    let orig_len = files.len();
                    let kept_nf: Vec<Value> = files
                        .into_iter()
                        .filter(|f| {
                            let fp = f.get("path").and_then(|v| v.as_str()).unwrap_or("");
                            fp.is_empty() || !is_recycled(fp, &recycled_set)
                        })
                        .collect();
                    if kept_nf.len() != orig_len {
                        near_changed = true;
                        if kept_nf.len() < 2 {
                            continue;
                        }
                        let total_mb: f64 = kept_nf
                            .iter()
                            .map(|f| f.get("size_mb").and_then(|v| v.as_f64()).unwrap_or(0.0))
                            .sum();
                        ng["count"] = json!(kept_nf.len());
                        ng["total_mb"] = json!(round_dp(total_mb, 2));
                        ng["files"] = Value::Array(kept_nf);
                    }
                    new_near.push(ng);
                }
                if near_changed {
                    dups["near_duplicates"] = Value::Array(new_near);
                    dups_changed = true;
                }
            }

            if let Some(dup_folders) = dups
                .get("duplicate_folders")
                .and_then(|v| v.as_array())
                .cloned()
            {
                let mut new_df = Vec::with_capacity(dup_folders.len());
                let mut df_changed = false;
                for mut fg in dup_folders {
                    let Some(folders) = fg.get("folders").and_then(|v| v.as_array()).cloned()
                    else {
                        new_df.push(fg);
                        continue;
                    };
                    let orig_len = folders.len();
                    let kept_folders: Vec<Value> = folders
                        .into_iter()
                        .filter(|f| {
                            let fp = f.as_str().unwrap_or("");
                            fp.is_empty() || !is_recycled(fp, &recycled_set)
                        })
                        .collect();
                    if kept_folders.len() != orig_len {
                        df_changed = true;
                        if kept_folders.len() < 2 {
                            pruned_groups += 1;
                            continue;
                        }
                        let total_bytes =
                            fg.get("total_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
                        let rec_bytes = total_bytes.saturating_mul((kept_folders.len() - 1) as u64);
                        fg["recoverable_bytes"] = json!(rec_bytes);
                        fg["recoverable_mb"] = json!(round_dp((rec_bytes as f64) / 1_048_576.0, 2));
                        fg["folders"] = Value::Array(kept_folders);
                    }
                    new_df.push(fg);
                }
                if df_changed {
                    dups["duplicate_folders"] = Value::Array(new_df);
                    dups_changed = true;
                }
            }

            if dups_changed {
                let vgroups = dups
                    .get("verified_groups")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                new_dup_recoverable_bytes = vgroups
                    .iter()
                    .map(|g| {
                        g.get("recoverable_bytes")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0)
                    })
                    .sum();
                let redundant_files: usize = vgroups
                    .iter()
                    .map(|g| {
                        g.get("files")
                            .and_then(|v| v.as_array())
                            .map(|a| a.len().saturating_sub(1))
                            .unwrap_or(0)
                    })
                    .sum();
                let near_len = dups
                    .get("near_duplicates")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len());

                let df_summary = dups
                    .get("duplicate_folders")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        let rec: u64 = arr
                            .iter()
                            .map(|g| {
                                g.get("recoverable_bytes")
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0)
                            })
                            .sum();
                        (arr.len(), rec)
                    });

                if !dups.get("summary").map(|v| v.is_object()).unwrap_or(false) {
                    dups["summary"] = json!({});
                }
                if let Some(d_sum) = dups.get_mut("summary").and_then(|v| v.as_object_mut()) {
                    d_sum.insert("verified_groups_count".to_string(), json!(vgroups.len()));
                    d_sum.insert(
                        "verified_redundant_files".to_string(),
                        json!(redundant_files),
                    );
                    d_sum.insert(
                        "total_recoverable_bytes".to_string(),
                        json!(new_dup_recoverable_bytes),
                    );
                    d_sum.insert(
                        "total_recoverable_gb".to_string(),
                        json!(round_dp(
                            (new_dup_recoverable_bytes as f64) / 1_073_741_824.0,
                            3
                        )),
                    );
                    if let Some(nl) = near_len {
                        d_sum.insert("near_duplicate_groups_count".to_string(), json!(nl));
                    }
                    if let Some((df_len, df_rec)) = df_summary {
                        d_sum.insert("duplicate_folder_groups_count".to_string(), json!(df_len));
                        d_sum.insert(
                            "duplicate_folders_recoverable_bytes".to_string(),
                            json!(df_rec),
                        );
                        d_sum.insert(
                            "duplicate_folders_recoverable_gb".to_string(),
                            json!(round_dp((df_rec as f64) / 1_073_741_824.0, 3)),
                        );
                    }
                }
                new_dup_summary = dups.get("summary").cloned();

                if atomic_write_json(&dups_path, &dups).is_ok() {
                    updated_files.push("duplicates.json".to_string());
                }
            }
        }
    }

    // 3. Update forgotten_files.json
    let forgotten_path = data_dir.join("forgotten_files.json");
    if let Some(mut forgotten) = safe_read_json(&forgotten_path) {
        if let Some(list) = forgotten
            .get("large_forgotten_files")
            .and_then(|v| v.as_array())
            .cloned()
        {
            let mut kept_f = Vec::with_capacity(list.len());
            let mut f_changed = false;
            for entry in list {
                let ep = entry.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if !ep.is_empty() && is_recycled(ep, &recycled_set) {
                    let sz = entry_size_bytes(&entry, "mb");
                    let np = norm_win_path(ep);
                    unique_removed_bytes
                        .entry(np)
                        .and_modify(|v| *v = (*v).max(sz))
                        .or_insert(sz);
                    f_changed = true;
                } else {
                    kept_f.push(entry);
                }
            }
            if f_changed {
                forgotten["large_forgotten_files"] = Value::Array(kept_f);
                if atomic_write_json(&forgotten_path, &forgotten).is_ok() {
                    updated_files.push("forgotten_files.json".to_string());
                }
            }
        }
    }

    // 4. Update cached KPIs in summary.json
    let summary_path = data_dir.join("summary.json");
    if let Some(mut summary) = safe_read_json(&summary_path) {
        if let Some(kpis) = summary.get_mut("kpis").and_then(|v| v.as_object_mut()) {
            let mut summary_changed = false;
            let total_unique_removed_files = unique_removed_bytes.len() as u64;
            let total_unique_removed_bytes: u64 = unique_removed_bytes.values().sum();
            let total_unique_removed_gb = (total_unique_removed_bytes as f64) / 1_073_741_824.0;

            if dups_changed {
                if let Some(ref ds) = new_dup_summary {
                    if kpis.contains_key("verified_duplicate_files") {
                        kpis.insert(
                            "verified_duplicate_files".to_string(),
                            ds["verified_redundant_files"].clone(),
                        );
                        summary_changed = true;
                    }
                    if kpis.contains_key("verified_duplicate_groups") {
                        kpis.insert(
                            "verified_duplicate_groups".to_string(),
                            ds["verified_groups_count"].clone(),
                        );
                        summary_changed = true;
                    }
                }
            }

            let dup_rec_delta_gb = if dups_changed {
                (prev_dup_recoverable_bytes.saturating_sub(new_dup_recoverable_bytes) as f64)
                    / 1_073_741_824.0
            } else {
                0.0
            };
            let recoverable_delta_gb = dup_rec_delta_gb.max(total_unique_removed_gb);

            if total_unique_removed_files > 0 {
                if let Some(v) = kpis.get("files_inspected").and_then(|v| v.as_u64()) {
                    kpis.insert(
                        "files_inspected".to_string(),
                        json!(v.saturating_sub(total_unique_removed_files)),
                    );
                    summary_changed = true;
                }
                // Moving to Recycle Bin does not physically free volume space (A17);
                // keep total_used_gb and total_free_gb untouched.
            }

            if recoverable_delta_gb > 0.0 {
                let mut new_est_rec: Option<f64> = None;
                if let Some(v) = kpis
                    .get("estimated_recoverable_gb")
                    .and_then(|v| v.as_f64())
                {
                    let updated = round_dp((v - recoverable_delta_gb).max(0.0), 2);
                    kpis.insert("estimated_recoverable_gb".to_string(), json!(updated));
                    new_est_rec = Some(updated);
                    summary_changed = true;
                }
                // Only clamp low_risk_recoverable_gb if it would exceed estimated_recoverable_gb;
                // do not assume every recycled item belonged to the low-risk bucket (A17).
                if let (Some(est), Some(low)) = (
                    new_est_rec,
                    kpis.get("low_risk_recoverable_gb").and_then(|v| v.as_f64()),
                ) {
                    if low > est {
                        kpis.insert("low_risk_recoverable_gb".to_string(), json!(est));
                        summary_changed = true;
                    }
                }
            }

            if summary_changed && atomic_write_json(&summary_path, &summary).is_ok() {
                updated_files.push("summary.json".to_string());
            }
        }
    }

    let moved_bytes = unique_removed_bytes.values().sum::<u64>();
    json!({
        "updated_files": updated_files,
        "removed_paths_count": unique_removed_bytes.len(),
        "pruned_duplicate_groups": pruned_groups,
        "recycled_bytes_synced": moved_bytes,
        "bytes_moved_to_recycle_bin": moved_bytes,
        "freed_bytes_synced": 0,
    })
}

/// Reconciles cached datasets after items are restored from Recycle Bin or organizer undo (A18).
/// Updates `storage.json` and `summary.json` with live restored file metadata and marks
/// derived reports as needing refresh so UI/API consumers never silently serve stale post-recycle state.
pub fn sync_after_restore(restored_paths: &[String], data_dir: &Path) -> Value {
    let unique_paths: Vec<String> = {
        let mut seen = HashSet::new();
        restored_paths
            .iter()
            .filter(|p| {
                let norm = norm_win_path(p);
                !norm.is_empty() && seen.insert(norm)
            })
            .cloned()
            .collect()
    };
    if unique_paths.is_empty() {
        return json!({
            "updated_files": [],
            "restored_paths_count": 0,
            "restored_bytes_synced": 0,
        });
    }

    let mut restored_bytes: u64 = 0;
    let mut existing_count: u64 = 0;
    for p in &unique_paths {
        if let Ok(meta) = std::fs::symlink_metadata(crate::safety::to_win32_path(Path::new(p))) {
            existing_count += 1;
            if meta.is_file() {
                restored_bytes = restored_bytes.saturating_add(meta.len());
            }
        }
    }

    let _guard = SYNC_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut updated_files = Vec::new();
    let restored_gb = (restored_bytes as f64) / 1_073_741_824.0;

    let storage_path = data_dir.join("storage.json");
    if let Some(mut storage) = safe_read_json(&storage_path) {
        if let Some(s_sum) = storage.get_mut("summary").and_then(|v| v.as_object_mut()) {
            if let Some(v) = s_sum.get("total_files_inspected").and_then(|v| v.as_u64()) {
                s_sum.insert(
                    "total_files_inspected".to_string(),
                    json!(v.saturating_add(existing_count)),
                );
            }
            if let Some(v) = s_sum.get("total_scanned_gb").and_then(|v| v.as_f64()) {
                s_sum.insert(
                    "total_scanned_gb".to_string(),
                    json!(round_dp(v + restored_gb, 3)),
                );
            }
            s_sum.insert("needs_rescan_after_restore".to_string(), json!(true));
            if atomic_write_json(&storage_path, &storage).is_ok() {
                updated_files.push("storage.json".to_string());
            }
        }
    }

    let summary_path = data_dir.join("summary.json");
    if let Some(mut summary) = safe_read_json(&summary_path) {
        if let Some(kpis) = summary.get_mut("kpis").and_then(|v| v.as_object_mut()) {
            if let Some(v) = kpis.get("files_inspected").and_then(|v| v.as_u64()) {
                kpis.insert(
                    "files_inspected".to_string(),
                    json!(v.saturating_add(existing_count)),
                );
            }
            kpis.insert("needs_rescan_after_restore".to_string(), json!(true));
            kpis.insert(
                "last_restore_at".to_string(),
                json!(crate::journal::now_rfc3339()),
            );
            if atomic_write_json(&summary_path, &summary).is_ok() {
                updated_files.push("summary.json".to_string());
            }
        }
    }

    json!({
        "updated_files": updated_files,
        "restored_paths_count": existing_count,
        "restored_bytes_synced": restored_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn make_temp_dir(label: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("atlas_sync_test_{}_{}", label, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn sync_prunes_duplicate_groups_and_updates_storage_forgotten_and_summary() {
        let dir = make_temp_dir("full");
        let gb_bytes: u64 = 1_073_741_824;

        atomic_write_json(
            &dir.join("storage.json"),
            &json!({
                "summary": {
                    "total_files_inspected": 100,
                    "total_scanned_gb": 50.0,
                    "total_used_gb": 100.0,
                    "total_free_gb": 200.0
                },
                "largest_files": [
                    {"path": "D:\\Videos\\dup_copy.mp4", "bytes": gb_bytes, "mb": 1024.0},
                    {"path": "D:\\Videos\\keep.mp4", "bytes": gb_bytes, "mb": 1024.0}
                ],
                "special_buckets": []
            }),
        )
        .unwrap();

        atomic_write_json(
            &dir.join("duplicates.json"),
            &json!({
                "summary": {
                    "verified_groups_count": 1,
                    "verified_redundant_files": 1,
                    "total_recoverable_bytes": gb_bytes,
                    "total_recoverable_gb": 1.0
                },
                "verified_groups": [{
                    "file_size_bytes": gb_bytes,
                    "file_size_mb": 1024.0,
                    "copies": 2,
                    "recoverable_bytes": gb_bytes,
                    "recoverable_mb": 1024.0,
                    "recommended_keep": "D:\\Videos\\keep.mp4",
                    "files": [
                        {"path": "D:\\Videos\\keep.mp4", "is_recommended_keep": true},
                        {"path": "D:\\Videos\\dup_copy.mp4", "is_recommended_keep": false}
                    ]
                }],
                "near_duplicates": []
            }),
        )
        .unwrap();

        atomic_write_json(
            &dir.join("forgotten_files.json"),
            &json!({
                "large_forgotten_files": [
                    {"path": "D:\\Videos\\dup_copy.mp4", "bytes": gb_bytes, "mb": 1024.0}
                ]
            }),
        )
        .unwrap();

        atomic_write_json(
            &dir.join("summary.json"),
            &json!({
                "kpis": {
                    "files_inspected": 100,
                    "total_used_gb": 100.0,
                    "total_free_gb": 200.0,
                    "estimated_recoverable_gb": 5.0,
                    "low_risk_recoverable_gb": 3.0,
                    "verified_duplicate_files": 1,
                    "verified_duplicate_groups": 1
                }
            }),
        )
        .unwrap();

        // Use mixed slashes & case to verify path normalization
        let res = sync_after_recycle(&["d:/videos/DUP_COPY.MP4".to_string()], &dir);
        assert_eq!(res["removed_paths_count"].as_u64(), Some(1));
        assert_eq!(res["pruned_duplicate_groups"].as_u64(), Some(1));
        assert_eq!(res["recycled_bytes_synced"].as_u64(), Some(gb_bytes));
        assert_eq!(res["freed_bytes_synced"].as_u64(), Some(0));

        let dups = safe_read_json(&dir.join("duplicates.json")).unwrap();
        assert_eq!(dups["verified_groups"].as_array().unwrap().len(), 0);
        assert_eq!(dups["summary"]["verified_groups_count"].as_u64(), Some(0));
        assert_eq!(
            dups["summary"]["verified_redundant_files"].as_u64(),
            Some(0)
        );

        let storage = safe_read_json(&dir.join("storage.json")).unwrap();
        assert_eq!(storage["largest_files"].as_array().unwrap().len(), 1);
        assert_eq!(
            storage["summary"]["total_files_inspected"].as_u64(),
            Some(99)
        );

        let forgotten = safe_read_json(&dir.join("forgotten_files.json")).unwrap();
        assert_eq!(
            forgotten["large_forgotten_files"].as_array().unwrap().len(),
            0
        );

        let summary = safe_read_json(&dir.join("summary.json")).unwrap();
        assert_eq!(
            summary["kpis"]["verified_duplicate_groups"].as_u64(),
            Some(0)
        );
        assert_eq!(summary["kpis"]["files_inspected"].as_u64(), Some(99));
        assert_eq!(
            summary["kpis"]["estimated_recoverable_gb"].as_f64(),
            Some(4.0)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_handles_missing_files_and_empty_input_gracefully() {
        let dir = make_temp_dir("empty");
        let res = sync_after_recycle(&["C:\\DoesNotExist\\foo.tmp".to_string()], &dir);
        assert_eq!(res["updated_files"].as_array().unwrap().len(), 0);
        assert_eq!(res["removed_paths_count"].as_u64(), Some(0));

        let res2 = sync_after_recycle(&[], &dir);
        assert_eq!(res2["removed_paths_count"].as_u64(), Some(0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_updates_special_buckets_kpis_and_leaves_no_tmp_files() {
        let dir = make_temp_dir("buckets_atomic");
        let gb: u64 = 1_073_741_824;
        let file_a = r"D:\Downloads\BigArchive.zip";
        let file_b = r"D:\Downloads\KeepMe.iso";

        atomic_write_json(
            &dir.join("storage.json"),
            &json!({
                "summary": {
                    "total_files_inspected": 1000,
                    "total_scanned_gb": 50.0,
                    "total_used_gb": 200.0,
                    "total_free_gb": 100.0
                },
                "largest_files": [
                    {"path": file_a, "name": "BigArchive.zip", "bytes": 2 * gb, "mb": 2048.0, "gb": 2.0},
                    {"path": file_b, "name": "KeepMe.iso", "bytes": gb, "mb": 1024.0, "gb": 1.0}
                ],
                "special_buckets": [
                    {
                        "bucket": "Downloads",
                        "count": 10,
                        "bytes": 5 * gb,
                        "gb": 5.0,
                        "examples": [{"path": file_a, "size_mb": 2048.0}]
                    }
                ]
            }),
        )
        .unwrap();

        atomic_write_json(
            &dir.join("summary.json"),
            &json!({
                "kpis": {
                    "files_inspected": 1000,
                    "total_used_gb": 200.0,
                    "total_free_gb": 100.0,
                    "estimated_recoverable_gb": 10.0,
                    "low_risk_recoverable_gb": 6.0,
                    "verified_duplicate_files": 0,
                    "verified_duplicate_groups": 0
                }
            }),
        )
        .unwrap();

        let res = sync_after_recycle(&[file_a.to_string()], &dir);
        assert_eq!(res["removed_paths_count"].as_u64(), Some(1));
        assert_eq!(res["recycled_bytes_synced"].as_u64(), Some(2 * gb));
        assert_eq!(res["freed_bytes_synced"].as_u64(), Some(0));

        // Ensure no leftover .tmp files exist in data_dir
        let tmp_files: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(tmp_files.is_empty());

        let storage = safe_read_json(&dir.join("storage.json")).unwrap();
        assert_eq!(storage["largest_files"].as_array().unwrap().len(), 1);
        assert_eq!(storage["largest_files"][0]["path"].as_str(), Some(file_b));
        assert_eq!(storage["summary"]["total_scanned_gb"].as_f64(), Some(48.0));
        // A17: Moving to Recycle Bin does not physically free disk space; total_used_gb & total_free_gb stay accurate.
        assert_eq!(storage["summary"]["total_used_gb"].as_f64(), Some(200.0));
        assert_eq!(storage["summary"]["total_free_gb"].as_f64(), Some(100.0));
        assert_eq!(storage["special_buckets"][0]["count"].as_u64(), Some(9));
        assert_eq!(
            storage["special_buckets"][0]["examples"]
                .as_array()
                .unwrap()
                .len(),
            0
        );

        let summary = safe_read_json(&dir.join("summary.json")).unwrap();
        assert_eq!(summary["kpis"]["total_used_gb"].as_f64(), Some(200.0));
        assert_eq!(summary["kpis"]["total_free_gb"].as_f64(), Some(100.0));
        assert_eq!(
            summary["kpis"]["estimated_recoverable_gb"].as_f64(),
            Some(8.0)
        );
        // A17: low_risk_recoverable_gb is not blindly reduced when removed item risk is unknown.
        assert_eq!(
            summary["kpis"]["low_risk_recoverable_gb"].as_f64(),
            Some(6.0)
        );

        // A18: sync_after_restore marks datasets for rescan and updates inspected counts.
        let restored_file = dir.join("restored_sample.bin");
        fs::write(&restored_file, vec![0u8; 4096]).unwrap();
        let restore_sync = sync_after_restore(
            &[restored_file.to_string_lossy().to_string()],
            &dir,
        );
        assert_eq!(restore_sync["restored_paths_count"].as_u64(), Some(1));
        assert_eq!(restore_sync["restored_bytes_synced"].as_u64(), Some(4096));
        let summary_after = safe_read_json(&dir.join("summary.json")).unwrap();
        assert_eq!(
            summary_after["kpis"]["needs_rescan_after_restore"].as_bool(),
            Some(true)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_promotes_new_recommended_keep_and_prunes_near_duplicates() {
        let dir = make_temp_dir("dup_retention");
        let mb: u64 = 1_048_576;
        let f_size_1 = 512 * mb;
        let f_size_2 = 256 * mb;

        atomic_write_json(
            &dir.join("duplicates.json"),
            &json!({
                "summary": {
                    "verified_groups_count": 2,
                    "verified_redundant_files": 3,
                    "total_recoverable_bytes": f_size_1 + 2 * f_size_2,
                    "total_recoverable_gb": 1.0,
                    "near_duplicate_groups_count": 1
                },
                "verified_groups": [
                    {
                        "hash_sha256": "aaa111",
                        "file_size_bytes": f_size_1,
                        "file_size_mb": 512.0,
                        "copies": 2,
                        "recoverable_bytes": f_size_1,
                        "recoverable_mb": 512.0,
                        "recommended_keep": r"D:\Media\clip.mp4",
                        "files": [
                            {"name": "clip.mp4", "path": r"D:\Media\clip.mp4", "is_recommended_keep": true},
                            {"name": "clip_copy.mp4", "path": r"D:\Downloads\clip_copy.mp4", "is_recommended_keep": false}
                        ]
                    },
                    {
                        "hash_sha256": "bbb222",
                        "file_size_bytes": f_size_2,
                        "file_size_mb": 256.0,
                        "copies": 3,
                        "recoverable_bytes": 2 * f_size_2,
                        "recoverable_mb": 512.0,
                        "recommended_keep": r"D:\Docs\report.pdf",
                        "files": [
                            {"name": "report.pdf", "path": r"D:\Docs\report.pdf", "is_recommended_keep": true},
                            {"name": "report_1.pdf", "path": r"D:\Downloads\report_1.pdf", "is_recommended_keep": false},
                            {"name": "report_2.pdf", "path": r"D:\Temp\report_2.pdf", "is_recommended_keep": false}
                        ]
                    }
                ],
                "near_duplicates": [
                    {
                        "normalized_name": "draft.pdf",
                        "count": 2,
                        "total_mb": 40.0,
                        "files": [
                            {"path": r"D:\Docs\draft_v1.pdf", "size_mb": 20.0},
                            {"path": r"D:\Docs\draft_v2.pdf", "size_mb": 20.0}
                        ]
                    }
                ]
            }),
        )
        .unwrap();

        let res = sync_after_recycle(
            &[
                r"D:\Downloads\clip_copy.mp4".to_string(),
                r"D:\Docs\report.pdf".to_string(),
                r"D:\Docs\draft_v1.pdf".to_string(),
            ],
            &dir,
        );
        assert_eq!(res["pruned_duplicate_groups"].as_u64(), Some(1));

        let dups = safe_read_json(&dir.join("duplicates.json")).unwrap();
        assert_eq!(dups["verified_groups"].as_array().unwrap().len(), 1);
        let remaining = &dups["verified_groups"][0];
        assert_eq!(remaining["hash_sha256"].as_str(), Some("bbb222"));
        assert_eq!(remaining["copies"].as_u64(), Some(2));
        assert_eq!(remaining["recoverable_bytes"].as_u64(), Some(f_size_2));
        assert_eq!(
            remaining["recommended_keep"].as_str(),
            Some(r"D:\Downloads\report_1.pdf")
        );
        assert_eq!(
            remaining["files"][0]["is_recommended_keep"].as_bool(),
            Some(true)
        );
        assert_eq!(dups["near_duplicates"].as_array().unwrap().len(), 0);
        assert_eq!(
            dups["summary"]["near_duplicate_groups_count"].as_u64(),
            Some(0)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_matches_extended_prefix_and_directory_without_sibling_collision() {
        let dir = make_temp_dir("dir_prefix");
        let gb: u64 = 1_073_741_824;
        let mb: u64 = 1_048_576;

        atomic_write_json(
            &dir.join("storage.json"),
            &json!({
                "summary": {"total_files_inspected": 50, "total_scanned_gb": 10.0},
                "largest_files": [
                    {"path": r"C:\Users\Demo\Downloads\VIDEO.MP4", "bytes": gb, "mb": 1024.0},
                    {"path": r"D:\Cache\BuildOut\nested\blob.bin", "bytes": 512 * mb, "mb": 512.0},
                    {"path": r"D:\Cache\BuildOutOther\keep.bin", "bytes": 512 * mb, "mb": 512.0}
                ]
            }),
        )
        .unwrap();

        atomic_write_json(
            &dir.join("duplicates.json"),
            &json!({
                "summary": {
                    "verified_groups_count": 1,
                    "verified_redundant_files": 1,
                    "total_recoverable_bytes": gb,
                    "total_recoverable_gb": 1.0
                },
                "verified_groups": [{
                    "file_size_bytes": gb,
                    "copies": 2,
                    "recoverable_bytes": gb,
                    "files": [
                        {"path": r"D:\Library\video.mp4", "is_recommended_keep": true},
                        {"path": r"C:\Users\Demo\Downloads\VIDEO.MP4", "is_recommended_keep": false}
                    ]
                }]
            }),
        )
        .unwrap();

        let res = sync_after_recycle(
            &[
                r"\\?\c:/users/demo/downloads/video.mp4".to_string(),
                "d:/cache/buildout/".to_string(),
            ],
            &dir,
        );
        assert_eq!(res["removed_paths_count"].as_u64(), Some(2));
        assert_eq!(res["recycled_bytes_synced"].as_u64(), Some(gb + 512 * mb));
        assert_eq!(res["freed_bytes_synced"].as_u64(), Some(0));

        let storage = safe_read_json(&dir.join("storage.json")).unwrap();
        let remaining: Vec<&str> = storage["largest_files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["path"].as_str())
            .collect();
        assert_eq!(remaining, vec![r"D:\Cache\BuildOutOther\keep.bin"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_tolerates_corrupt_storage_and_partial_duplicates_json() {
        let dir = make_temp_dir("corrupt_partial");
        fs::write(dir.join("storage.json"), "{corrupt json").unwrap();
        atomic_write_json(
            &dir.join("duplicates.json"),
            &json!({
                "verified_groups": [{
                    "file_size_mb": 100.0,
                    "files": [
                        {"path": r"D:\A\x.bin", "is_recommended_keep": true},
                        {"path": r"D:\B\x.bin", "is_recommended_keep": false}
                    ]
                }]
            }),
        )
        .unwrap();

        let res = sync_after_recycle(&[r"d:\b\x.bin".to_string()], &dir);
        assert_eq!(res["updated_files"], json!(["duplicates.json"]));
        assert_eq!(res["pruned_duplicate_groups"].as_u64(), Some(1));

        let dups = safe_read_json(&dir.join("duplicates.json")).unwrap();
        assert_eq!(dups["verified_groups"].as_array().unwrap().len(), 0);
        assert_eq!(dups["summary"]["verified_groups_count"].as_u64(), Some(0));
        assert_eq!(dups["summary"]["total_recoverable_bytes"].as_u64(), Some(0));

        let _ = fs::remove_dir_all(&dir);
    }
}
