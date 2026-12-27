use super::routes_actions::system_time_to_iso;
use super::{round_dp, unix_now_f64, AppState, ScanState, DATASETS, SIMPLE_DATASETS};
use crate::collectors::{
    collect_classify_and_plan, collect_git_and_dev_cancelable, collect_software_and_security,
    collect_system_full, collect_tools_registry,
};
use crate::paths::safe_read_json;
use crate::scanner::run_storage_scan_with_cancel;
use crate::settings::load_settings;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;
/// Loads `<data_dir>/<name>.json` through `AppState::dataset_cache`, automatically
/// invalidating and re-parsing whenever the file's `(mtime, size)` changes on disk.
pub(crate) fn load_dataset_cached(state: &AppState, name: &str) -> Option<Arc<Value>> {
    let fp = state.data_dir.join(format!("{}.json", name));
    let Ok(meta) = fs::metadata(&fp) else {
        state.dataset_cache.remove(name);
        return None;
    };
    let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
    let size = meta.len();

    if let Some(entry) = state.dataset_cache.get(name) {
        if entry.0 == mtime && entry.1 == size {
            return Some(Arc::clone(&entry.2));
        }
    }

    match safe_read_json(&fp) {
        Some(val) => {
            let arc = Arc::new(val);
            state
                .dataset_cache
                .insert(name.to_string(), (mtime, size, Arc::clone(&arc)));
            Some(arc)
        }
        None => {
            state.dataset_cache.remove(name);
            None
        }
    }
}

pub(super) async fn api_overview(State(state): State<Arc<AppState>>) -> Json<Value> {
    let st = Arc::clone(&state);
    let overview = tokio::task::spawn_blocking(move || {
        let summary = load_dataset_cached(&st, "summary")
            .map(|v| (*v).clone())
            .unwrap_or_else(|| json!({}));

        let storage = load_dataset_cached(&st, "storage");
        let storage_summary = match storage.as_deref() {
            Some(s) => {
                let sum = s.get("summary").cloned().unwrap_or_else(|| json!({}));
                let drives = s.get("drives").cloned().unwrap_or_else(|| json!([]));
                let drives_count = drives.as_array().map(|a| a.len()).unwrap_or(0);
                let largest_files_count = s
                    .get("largest_files")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                let largest_dirs_count = s
                    .get("largest_dirs")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                json!({
                    "generated_at": s.get("generated_at").cloned().unwrap_or(Value::Null),
                    "summary": sum,
                    "drives": drives,
                    "totals": {
                        "total_capacity_gb": sum.get("total_capacity_gb").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        "total_used_gb": sum.get("total_used_gb").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        "total_free_gb": sum.get("total_free_gb").and_then(|v| v.as_f64()).unwrap_or(0.0),
                        "total_scanned_gb": sum.get("total_scanned_gb").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    },
                    "counts": {
                        "drives": drives_count,
                        "files": sum.get("total_files_inspected").and_then(|v| v.as_u64()).unwrap_or(0),
                        "dirs": sum.get("total_dirs_inspected").and_then(|v| v.as_u64()).unwrap_or(0),
                        "largest_files": largest_files_count,
                        "largest_dirs": largest_dirs_count,
                    },
                })
            }
            None => json!({
                "generated_at": Value::Null,
                "summary": {},
                "drives": [],
                "totals": {
                    "total_capacity_gb": 0.0,
                    "total_used_gb": 0.0,
                    "total_free_gb": 0.0,
                    "total_scanned_gb": 0.0,
                },
                "counts": {
                    "drives": 0,
                    "files": 0,
                    "dirs": 0,
                    "largest_files": 0,
                    "largest_dirs": 0,
                },
            }),
        };

        let duplicates = load_dataset_cached(&st, "duplicates");
        let duplicates_summary = match duplicates.as_deref() {
            Some(d) => {
                let sum = d.get("summary").cloned().unwrap_or_else(|| json!({}));
                let group_count = sum
                    .get("verified_groups_count")
                    .and_then(|v| v.as_u64())
                    .unwrap_or_else(|| {
                        d.get("verified_groups")
                            .and_then(|v| v.as_array())
                            .map(|a| a.len() as u64)
                            .unwrap_or(0)
                    });
                let total_wasted_bytes = sum
                    .get("total_recoverable_bytes")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let folder_groups = sum
                    .get("duplicate_folder_groups_count")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                json!({
                    "generated_at": d.get("generated_at").cloned().unwrap_or(Value::Null),
                    "summary": sum,
                    "group_count": group_count,
                    "total_wasted_bytes": total_wasted_bytes,
                    "total_wasted_gb": round_dp((total_wasted_bytes as f64) / 1_073_741_824.0, 2),
                    "duplicate_folder_groups_count": folder_groups,
                })
            }
            None => json!({
                "generated_at": Value::Null,
                "summary": {},
                "group_count": 0,
                "total_wasted_bytes": 0,
                "total_wasted_gb": 0.0,
                "duplicate_folder_groups_count": 0,
            }),
        };

        let cleanup_plan = load_dataset_cached(&st, "cleanup_plan");
        let cleanup_summary = match cleanup_plan.as_deref() {
            Some(c) => json!({
                "generated_at": c.get("generated_at").cloned().unwrap_or(Value::Null),
                "totals": c.get("totals").cloned().unwrap_or_else(|| json!({})),
                "actions_count": c.get("actions").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "totals": {},
                "actions_count": 0,
            }),
        };

        let hardware = load_dataset_cached(&st, "hardware_health");
        let hardware_summary = match hardware.as_deref() {
            Some(h) => json!({
                "generated_at": h.get("generated_at").cloned().unwrap_or(Value::Null),
                "cpu_temperature_c": h.get("cpu_temperature_c").cloned().unwrap_or(Value::Null),
                "cpu_temp_status": h.get("cpu_temp_status").cloned().unwrap_or(Value::Null),
                "whea_errors_30d": h.get("whea_errors_30d").and_then(|v| v.as_u64()).unwrap_or(0),
                "issues_count": h.get("issues").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
                "gpus_count": h.get("gpus_nvidia").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
                "disks_count": h.get("disks_smart").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "cpu_temperature_c": Value::Null,
                "cpu_temp_status": Value::Null,
                "whea_errors_30d": 0,
                "issues_count": 0,
                "gpus_count": 0,
                "disks_count": 0,
            }),
        };

        let os_health = load_dataset_cached(&st, "os_health");
        let os_summary = match os_health.as_deref() {
            Some(o) => json!({
                "generated_at": o.get("generated_at").cloned().unwrap_or(Value::Null),
                "summary": o.get("summary").cloned().unwrap_or_else(|| json!({})),
                "issues_count": o.get("issues").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "summary": {},
                "issues_count": 0,
            }),
        };

        let security = load_dataset_cached(&st, "security");
        let security_summary = match security.as_deref() {
            Some(sec) => json!({
                "generated_at": sec.get("generated_at").cloned().unwrap_or(Value::Null),
                "summary": sec.get("summary").cloned().unwrap_or_else(|| json!({})),
                "issues_count": sec.get("issues").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "summary": {},
                "issues_count": 0,
            }),
        };

        let performance = load_dataset_cached(&st, "performance");
        let performance_summary = match performance.as_deref() {
            Some(p) => json!({
                "generated_at": p.get("generated_at").cloned().unwrap_or(Value::Null),
                "averages": p.get("averages").cloned().unwrap_or_else(|| json!({})),
                "total_processes": p.get("total_processes").and_then(|v| v.as_u64()).unwrap_or(0),
                "bottlenecks_count": p.get("bottlenecks").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            }),
            None => json!({
                "generated_at": Value::Null,
                "averages": {},
                "total_processes": 0,
                "bottlenecks_count": 0,
            }),
        };

        let settings = load_settings(&st.data_dir);
        let scan_state = st
            .scan_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        json!({
            "summary": summary,
            "storage_summary": storage_summary,
            "duplicates_summary": duplicates_summary,
            "cleanup_summary": cleanup_summary,
            "hardware_summary": hardware_summary,
            "os_summary": os_summary,
            "security_summary": security_summary,
            "performance_summary": performance_summary,
            "settings": settings,
            "scan_state": scan_state,
        })
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(overview)
}

#[derive(Deserialize, Default)]
pub(super) struct BundleQuery {
    scope: Option<String>,
}

pub(super) async fn api_bundle(
    State(state): State<Arc<AppState>>,
    Query(query): Query<BundleQuery>,
) -> Json<Value> {
    let st = Arc::clone(&state);
    let simple_only = query
        .scope
        .as_deref()
        .map(|s| s.trim().eq_ignore_ascii_case("simple"))
        .unwrap_or(false);
    let bundle = tokio::task::spawn_blocking(move || {
        let targets: &[&str] = if simple_only {
            SIMPLE_DATASETS
        } else {
            DATASETS
        };
        let mut map = serde_json::Map::with_capacity(targets.len());
        for ds in targets {
            let val = load_dataset_cached(&st, ds)
                .map(|arc| (*arc).clone())
                .unwrap_or_else(|| json!({}));
            map.insert((*ds).to_string(), val);
        }
        Value::Object(map)
    })
    .await
    .unwrap_or_else(|_| json!({}));

    Json(bundle)
}

#[derive(Deserialize, Default)]
pub(super) struct DatasetQuery {
    offset: Option<usize>,
    limit: Option<usize>,
    q: Option<String>,
    sort: Option<String>,
    min_mb: Option<f64>,
    ext: Option<String>,
    section: Option<String>,
}

impl DatasetQuery {
    fn has_query_params(&self) -> bool {
        self.offset.is_some()
            || self.limit.is_some()
            || self.q.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.sort.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.min_mb.is_some()
            || self.ext.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self
                .section
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }
}

fn resolve_dataset_array_field<'a>(
    dataset: &str,
    data: &'a Value,
    requested_section: Option<&str>,
) -> (&'a str, Vec<Value>) {
    if let Some(sec) = requested_section.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(obj) = data.as_object() {
            if let Some((k, arr)) = obj
                .get_key_value(sec)
                .and_then(|(k, v)| Some((k, v.as_array()?)))
            {
                return (k.as_str(), arr.clone());
            }
        }
    }

    let default_key = match dataset {
        "storage" => "largest_files",
        "duplicates" => "verified_groups",
        "forgotten_files" => "large_forgotten_files",
        "projects" => "assets_by_type",
        "applications" => "applications",
        "git_repos" => "repositories",
        "worktrees" => "worktrees",
        "ai_workspaces" => "workspaces",
        "dev_dependencies" => "environments",
        "cleanup_plan" => "actions",
        "classification" => "items",
        "tools_registry" => "tools",
        "audit_history" => "snapshots",
        "security" | "os_health" | "hardware_health" => "issues",
        "performance" => "top_ram_processes",
        _ => "",
    };

    if let Some(obj) = data.as_object() {
        if !default_key.is_empty() {
            if let Some((k, arr)) = obj
                .get_key_value(default_key)
                .and_then(|(k, v)| Some((k, v.as_array()?)))
            {
                return (k.as_str(), arr.clone());
            }
        }
        // Fallback: first array property in the dataset object
        for (k, v) in obj {
            if let Some(arr) = v.as_array() {
                return (k.as_str(), arr.clone());
            }
        }
    }

    ("items", Vec::new())
}

fn extract_item_size_mb(item: &Value) -> f64 {
    for key in [
        "size_mb",
        "mb",
        "total_mb",
        "recoverable_mb",
        "wasted_mb",
        "secondary_storage_mb",
        "ram_mb",
    ] {
        if let Some(v) = item.get(key).and_then(|x| x.as_f64()) {
            return v;
        }
    }
    for key in [
        "bytes",
        "size_bytes",
        "allocated_size",
        "recoverable_bytes",
        "total_bytes",
        "size",
    ] {
        if let Some(v) = item.get(key).and_then(|x| x.as_f64()) {
            return v / 1_048_576.0;
        }
    }
    for key in ["size_gb", "gb", "total_gb", "recoverable_gb"] {
        if let Some(v) = item.get(key).and_then(|x| x.as_f64()) {
            return v * 1024.0;
        }
    }
    0.0
}

fn extract_item_name(item: &Value) -> String {
    for key in ["name", "path", "title", "label", "repo", "folder", "ext"] {
        if let Some(s) = item.get(key).and_then(|x| x.as_str()) {
            return s.to_lowercase();
        }
    }
    String::new()
}

fn item_matches_query(item: &Value, q_lower: &str) -> bool {
    for key in [
        "path",
        "name",
        "title",
        "label",
        "publisher",
        "ext",
        "category",
        "repo",
        "branch",
        "folder",
        "hash",
        "tool",
        "reason",
    ] {
        if let Some(s) = item.get(key).and_then(|x| x.as_str()) {
            if s.to_lowercase().contains(q_lower) {
                return true;
            }
        }
    }
    if let Some(files) = item.get("files").and_then(|x| x.as_array()) {
        for f in files {
            if let Some(p) = f.as_str() {
                if p.to_lowercase().contains(q_lower) {
                    return true;
                }
            } else if let Some(p) = f.get("path").and_then(|x| x.as_str()) {
                if p.to_lowercase().contains(q_lower) {
                    return true;
                }
            }
        }
    }
    if let Some(folders) = item.get("folders").and_then(|x| x.as_array()) {
        for f in folders {
            if let Some(p) = f.as_str() {
                if p.to_lowercase().contains(q_lower) {
                    return true;
                }
            }
        }
    }
    false
}

fn item_matches_ext(item: &Value, ext_norm: &str) -> bool {
    if let Some(e) = item.get("ext").and_then(|x| x.as_str()) {
        if e.trim()
            .trim_start_matches('.')
            .eq_ignore_ascii_case(ext_norm)
        {
            return true;
        }
    }
    for key in ["path", "name"] {
        if let Some(s) = item.get(key).and_then(|x| x.as_str()) {
            if let Some(found_ext) = Path::new(s).extension().and_then(|x| x.to_str()) {
                if found_ext.eq_ignore_ascii_case(ext_norm) {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) async fn api_data(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<DatasetQuery>,
) -> (StatusCode, Json<Value>) {
    let clean = name.trim_matches('/').to_string();
    if !DATASETS.contains(&clean.as_str()) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Unknown dataset"})),
        );
    }

    let st = Arc::clone(&state);
    let clean_for_load = clean.clone();
    let result = tokio::task::spawn_blocking(move || {
        let Some(data) = load_dataset_cached(&st, &clean_for_load) else {
            return (
                StatusCode::NOT_FOUND,
                json!({"error": "Dataset not yet generated"}),
            );
        };

        if !query.has_query_params() {
            return (StatusCode::OK, (*data).clone());
        }

        let (section_name, mut items) =
            resolve_dataset_array_field(&clean_for_load, &data, query.section.as_deref());

        if let Some(q) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let q_lower = q.to_lowercase();
            items.retain(|it| item_matches_query(it, &q_lower));
        }

        if let Some(min_mb) = query.min_mb.filter(|v| v.is_finite() && *v > 0.0) {
            items.retain(|it| extract_item_size_mb(it) >= min_mb);
        }

        if let Some(ext) = query
            .ext
            .as_deref()
            .map(|s| s.trim().trim_start_matches('.'))
            .filter(|s| !s.is_empty())
        {
            items.retain(|it| item_matches_ext(it, ext));
        }

        if let Some(sort) = query
            .sort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match sort.to_lowercase().as_str() {
                "size" | "size_desc" => items.sort_by(|a, b| {
                    extract_item_size_mb(b)
                        .partial_cmp(&extract_item_size_mb(a))
                        .unwrap_or(std::cmp::Ordering::Equal)
                }),
                "size_asc" => items.sort_by(|a, b| {
                    extract_item_size_mb(a)
                        .partial_cmp(&extract_item_size_mb(b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                }),
                "name" | "name_asc" => items.sort_by_key(extract_item_name),
                "name_desc" => {
                    items.sort_by_key(|entry| std::cmp::Reverse(extract_item_name(entry)))
                }
                "age" | "age_desc" => items.sort_by(|a, b| {
                    b.get("age_days")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0)
                        .cmp(&a.get("age_days").and_then(|x| x.as_u64()).unwrap_or(0))
                }),
                "age_asc" => items.sort_by(|a, b| {
                    a.get("age_days")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(0)
                        .cmp(&b.get("age_days").and_then(|x| x.as_u64()).unwrap_or(0))
                }),
                "mtime_desc" => items.sort_by(|a, b| {
                    b.get("mtime")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .cmp(a.get("mtime").and_then(|x| x.as_str()).unwrap_or(""))
                }),
                "mtime_asc" => items.sort_by(|a, b| {
                    a.get("mtime")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .cmp(b.get("mtime").and_then(|x| x.as_str()).unwrap_or(""))
                }),
                _ => {}
            }
        }

        let total = items.len();
        let offset = query.offset.unwrap_or(0);
        let limit = query.limit.unwrap_or(100).clamp(1, 500);
        let page: Vec<Value> = items.into_iter().skip(offset).take(limit).collect();
        let has_more = offset.saturating_add(page.len()) < total;

        (
            StatusCode::OK,
            json!({
                "dataset": clean_for_load,
                "section": section_name,
                "generated_at": data.get("generated_at").cloned().unwrap_or(Value::Null),
                "summary": data.get("summary").cloned().unwrap_or(Value::Null),
                "total": total,
                "offset": offset,
                "limit": limit,
                "has_more": has_more,
                "items": page,
            }),
        )
    })
    .await;

    match result {
        Ok((status, body)) => (status, Json(body)),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to query dataset"})),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct IndexChildrenQuery {
    path: String,
    limit: Option<usize>,
}

pub(super) async fn api_index_children(
    State(state): State<Arc<AppState>>,
    Query(query): Query<IndexChildrenQuery>,
) -> (StatusCode, Json<Value>) {
    let target = match super::validate_local_fs_path(&query.path) {
        Ok(p) => p,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": msg})));
        }
    };
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let st = Arc::clone(&state);

    let result = tokio::task::spawn_blocking(move || {
        let snapshot = super::volume_cache::read_volumes(&st);
        let volume = crate::search::drive_key(&target)
            .and_then(|root| snapshot.volumes.get(&root.to_ascii_uppercase()));
        if let Some(volume) = volume {
            if let Some((total, entries)) = volume.listing().list_direct_children(&target, limit) {
                let children: Vec<Value> = entries
                    .into_iter()
                    .map(|e| {
                        let mtime_iso = if e.mtime > 0 {
                            DateTime::<Utc>::from_timestamp(e.mtime as i64, 0)
                                .map(|dt| dt.to_rfc3339())
                                .unwrap_or_default()
                        } else {
                            String::new()
                        };
                        json!({
                            "name": e.name,
                            "path": e.path,
                            "is_dir": e.is_dir,
                            "size_bytes": e.size_bytes,
                            "size_mb": round_dp((e.size_bytes as f64) / 1_048_576.0, 2),
                            "file_count": e.file_count,
                            "mtime": mtime_iso,
                        })
                    })
                    .collect();
                return Ok(json!({
                    "path": target,
                    "source": "volume_index",
                    "generation": snapshot.live.generation,
                    "revision": snapshot.live.revision,
                    "total": total,
                    "limit": limit,
                    "children": children,
                }));
            }
        }

        // 2. Fallback to live filesystem directory inspection (never follow reparse points/junctions)
        let p = Path::new(&target);
        let p_win = crate::safety::to_win32_path(p);
        let target_meta = match fs::symlink_metadata(&p_win) {
            Ok(m) => m,
            Err(_) => {
                return Err((
                    StatusCode::NOT_FOUND,
                    json!({"error": "Directory not found", "path": target}),
                ));
            }
        };
        if crate::platform::is_reparse_or_symlink(&target_meta) {
            return Err((
                StatusCode::BAD_REQUEST,
                json!({"error": "Refusing to inspect symlink or directory junction reparse point", "path": target}),
            ));
        }
        if !target_meta.is_dir() {
            return Err((
                StatusCode::NOT_FOUND,
                json!({"error": "Directory not found", "path": target}),
            ));
        }

        let mut raw_children: Vec<(u64, bool, String, Value)> = Vec::new();
        let rd = match fs::read_dir(&p_win) {
            Ok(r) => r,
            Err(e) => {
                return Err((
                    StatusCode::FORBIDDEN,
                    json!({"error": e.to_string(), "path": target}),
                ));
            }
        };

        for entry in rd.flatten().take(2000) {
            let child_buf = p.join(entry.file_name());
            let Ok(em) = fs::symlink_metadata(crate::safety::to_win32_path(&child_buf)) else {
                continue;
            };
            if crate::platform::is_reparse_or_symlink(&em) {
                continue;
            }
            let is_dir = em.is_dir();
            let size_bytes = if is_dir { 0 } else { em.len() };
            let name = entry.file_name().to_string_lossy().to_string();
            let child_path = child_buf.to_string_lossy().to_string();
            let mtime = system_time_to_iso(em.modified());
            let name_lower = name.to_lowercase();
            raw_children.push((
                size_bytes,
                is_dir,
                name_lower,
                json!({
                    "name": name,
                    "path": child_path,
                    "is_dir": is_dir,
                    "size_bytes": size_bytes,
                    "size_mb": round_dp((size_bytes as f64) / 1_048_576.0, 2),
                    "file_count": if is_dir { 0 } else { 1 },
                    "mtime": mtime,
                }),
            ));
        }

        raw_children.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        let total = raw_children.len();
        let children: Vec<Value> = raw_children
            .into_iter()
            .take(limit)
            .map(|(_, _, _, v)| v)
            .collect();

        Ok(json!({
            "path": target,
            "source": "live_fs",
            "total": total,
            "limit": limit,
            "children": children,
        }))
    })
    .await;

    match result {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)),
        Ok(Err((code, err_val))) => (code, Json(err_val)),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "Failed to inspect directory children"})),
        ),
    }
}

pub(super) async fn api_rescan_status(State(state): State<Arc<AppState>>) -> Json<ScanState> {
    let snapshot = state
        .scan_state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    Json(snapshot)
}

#[derive(Deserialize, Default)]
pub(super) struct RescanTriggerQuery {
    full: Option<bool>,
}

pub(super) fn should_run_full_rescan_all(advanced_mode: bool, full_override: Option<bool>) -> bool {
    full_override.unwrap_or(false) || advanced_mode
}

pub(super) async fn api_scan_cancel(
    State(state): State<Arc<AppState>>,
) -> (StatusCode, Json<Value>) {
    state
        .scan_cancel
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let (was_running, snapshot) = {
        let mut st = state.scan_state.lock().unwrap_or_else(|e| e.into_inner());
        let running = st.running;
        if running {
            st.cancelled = true;
            st.log_tail
                .push("[CANCEL] Scan cancellation requested by user...".to_string());
            if st.log_tail.len() > 40 {
                let drain = st.log_tail.len() - 40;
                st.log_tail.drain(0..drain);
            }
        }
        (running, st.clone())
    };

    (
        StatusCode::OK,
        Json(json!({
            "cancelled": was_running,
            "running": snapshot.running,
            "message": if was_running {
                "Scan cancellation requested"
            } else {
                "No scan is currently running"
            },
            "state": snapshot,
        })),
    )
}

pub(super) async fn api_rescan_trigger(
    State(state): State<Arc<AppState>>,
    AxumPath(category): AxumPath<String>,
    Query(query): Query<RescanTriggerQuery>,
) -> (StatusCode, Json<Value>) {
    let cat = category.trim_matches('/').to_string();
    let allowed = [
        "all", "tools", "system", "storage", "git", "software", "classify",
    ];
    if !allowed.contains(&cat.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("Invalid category: {}", cat)})),
        );
    }

    let data_dir_for_settings = state.data_dir.clone();
    let settings = tokio::task::spawn_blocking(move || load_settings(&data_dir_for_settings))
        .await
        .unwrap_or_default();
    let run_full_all = should_run_full_rescan_all(settings.advanced_mode, query.full);
    let scope = if cat == "all" && !run_full_all {
        "simple"
    } else {
        "full"
    };

    {
        let mut st = state.scan_state.lock().unwrap_or_else(|e| e.into_inner());
        if st.running {
            return (
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "A scan is already in progress",
                    "state": st.clone(),
                })),
            );
        }
        state
            .scan_cancel
            .store(false, std::sync::atomic::Ordering::SeqCst);
        st.running = true;
        st.category = Some(cat.clone());
        st.started_at = Some(unix_now_f64());
        st.finished_at = None;
        st.last_exit_code = None;
        st.last_error = None;
        st.cancelled = false;
        st.log_tail = vec![format!(
            "Starting native Rust read-only rescan: {} ({} scope)...",
            cat, scope
        )];
    }

    struct ScanStateGuard {
        state: Arc<AppState>,
        disarmed: bool,
    }

    impl Drop for ScanStateGuard {
        fn drop(&mut self) {
            if !self.disarmed {
                let mut st = self
                    .state
                    .scan_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                st.log_tail
                    .push("[ERROR] Rescan task aborted unexpectedly.".to_string());
                if st.log_tail.len() > 40 {
                    let drain = st.log_tail.len() - 40;
                    st.log_tail.drain(0..drain);
                }
                st.running = false;
                st.finished_at = Some(unix_now_f64());
                st.last_exit_code = Some(1);
                st.last_error = Some("Rescan task aborted unexpectedly.".to_string());
            }
        }
    }

    let bg_state = Arc::clone(&state);
    let bg_cat = cat.clone();
    tokio::task::spawn_blocking(move || {
        let mut guard = ScanStateGuard {
            state: Arc::clone(&bg_state),
            disarmed: false,
        };
        let is_cancelled = || {
            bg_state
                .scan_cancel
                .load(std::sync::atomic::Ordering::Acquire)
        };
        let check_cancel = || -> Result<(), String> {
            if is_cancelled() {
                Err("Scan cancelled by user".to_string())
            } else {
                Ok(())
            }
        };
        let push_log = |msg: String| {
            let mut st = bg_state
                .scan_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            st.log_tail.push(msg);
            if st.log_tail.len() > 40 {
                let drain = st.log_tail.len() - 40;
                st.log_tail.drain(0..drain);
            }
        };

        let data_dir = bg_state.data_dir.clone();
        let peer_aborted = std::sync::atomic::AtomicBool::new(false);
        let peer_aborted_ref = &peer_aborted;
        let res: Result<(), String> = check_cancel().and_then(|_| match bg_cat.as_str() {
            "tools" => collect_tools_registry(&data_dir, &push_log),
            "system" => collect_system_full(&data_dir, &push_log)
                .and_then(|_| check_cancel())
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "storage" => run_storage_scan_with_cancel(
                &data_dir,
                Some(Arc::clone(&bg_state.scan_cancel)),
                push_log,
            )
                .and_then(|_| check_cancel())
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "git" => {
                collect_git_and_dev_cancelable(&data_dir, Some(&bg_state.scan_cancel), &push_log)
                    .and_then(|_| check_cancel())
                    .and_then(|_| collect_classify_and_plan(&data_dir, &push_log))
            }
            "software" => collect_software_and_security(&data_dir, &push_log)
                .and_then(|_| check_cancel())
                .and_then(|_| collect_classify_and_plan(&data_dir, &push_log)),
            "classify" => collect_classify_and_plan(&data_dir, &push_log),
            "all" => {
                if run_full_all {
                    let (tools_res, sys_res, sw_res) = std::thread::scope(|s| {
                        let h_tools = s.spawn(|| collect_tools_registry(&data_dir, &push_log));
                        let h_sys = s.spawn(|| collect_system_full(&data_dir, &push_log));
                        let h_sw = s.spawn(|| collect_software_and_security(&data_dir, &push_log));
                        (
                            h_tools
                                .join()
                                .unwrap_or_else(|_| Err("tools thread panicked".to_string())),
                            h_sys
                                .join()
                                .unwrap_or_else(|_| Err("system thread panicked".to_string())),
                            h_sw.join()
                                .unwrap_or_else(|_| Err("software thread panicked".to_string())),
                        )
                    });
                    tools_res
                        .and(sys_res)
                        .and(sw_res)
                        .and_then(|_| check_cancel())
                        .and_then(|_| {
                            struct PeerAbortOnExit<'a> {
                                cancel: &'a std::sync::atomic::AtomicBool,
                                peer_aborted: &'a std::sync::atomic::AtomicBool,
                                armed: bool,
                            }
                            impl Drop for PeerAbortOnExit<'_> {
                                fn drop(&mut self) {
                                    if self.armed
                                        && !self
                                            .cancel
                                            .load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        self.peer_aborted
                                            .store(true, std::sync::atomic::Ordering::Release);
                                        self.cancel
                                            .store(true, std::sync::atomic::Ordering::Release);
                                    }
                                }
                            }

                            let cancel_ref = &bg_state.scan_cancel;
                            let data_dir_ref = &data_dir;
                            let push_log_ref = &push_log;
                            let (st_res, git_res) = std::thread::scope(|s| {
                                let c_st = Arc::clone(cancel_ref);
                                let h_st = s.spawn(move || {
                                    let mut guard = PeerAbortOnExit {
                                        cancel: cancel_ref,
                                        peer_aborted: peer_aborted_ref,
                                        armed: true,
                                    };
                                    let r = run_storage_scan_with_cancel(
                                        data_dir_ref,
                                        Some(c_st),
                                        push_log_ref,
                                    );
                                    if r.is_ok() {
                                        guard.armed = false;
                                    }
                                    r
                                });
                                let h_git = s.spawn(move || {
                                    let mut guard = PeerAbortOnExit {
                                        cancel: cancel_ref,
                                        peer_aborted: peer_aborted_ref,
                                        armed: true,
                                    };
                                    let r = collect_git_and_dev_cancelable(
                                        data_dir_ref,
                                        Some(cancel_ref),
                                        push_log_ref,
                                    );
                                    if r.is_ok() {
                                        guard.armed = false;
                                    }
                                    r
                                });
                                (
                                    h_st.join().unwrap_or_else(|_| {
                                        Err("storage thread panicked".to_string())
                                    }),
                                    h_git
                                        .join()
                                        .unwrap_or_else(|_| Err("git thread panicked".to_string())),
                                )
                            });
                            match (st_res, git_res) {
                                (Ok(()), Ok(())) => Ok(()),
                                (Err(st_e), Err(git_e))
                                    if peer_aborted_ref
                                        .load(std::sync::atomic::Ordering::Acquire)
                                        && st_e.contains("cancelled") =>
                                {
                                    Err(git_e)
                                }
                                (Err(st_e), _) => Err(st_e),
                                (Ok(()), Err(git_e)) => Err(git_e),
                            }
                        })
                        .and_then(|_| check_cancel())
                        .and_then(|_| collect_classify_and_plan(&data_dir, &push_log))
                } else {
                    push_log(
                        "[RUST] Simple Mode rescan: running storage + classification (pass ?full=true or enable Advanced Mode for full telemetry)"
                            .to_string(),
                    );
                    run_storage_scan_with_cancel(
                        &data_dir,
                        Some(Arc::clone(&bg_state.scan_cancel)),
                        push_log,
                    )
                        .and_then(|_| check_cancel())
                        .and_then(|_| collect_classify_and_plan(&data_dir, &push_log))
                }
            }
            _ => Err("Invalid category".to_string()),
        });

        let was_cancelled =
            is_cancelled() && !peer_aborted.load(std::sync::atomic::Ordering::Acquire);
        let (rc, last_error) = if was_cancelled {
            push_log(format!("[CANCELLED] Rescan '{}' stopped by user.", bg_cat));
            (130, Some("Scan cancelled by user".to_string()))
        } else {
            match res {
                Ok(()) => {
                    push_log(format!("[OK] Rescan '{}' completed cleanly.", bg_cat));
                    (0, None)
                }
                Err(e) => {
                    push_log(format!("[ERROR] Rescan '{}' failed: {}", bg_cat, e));
                    (1, Some(e))
                }
            }
        };

        let mut st = bg_state
            .scan_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        st.running = false;
        st.cancelled = was_cancelled;
        st.finished_at = Some(unix_now_f64());
        st.last_exit_code = Some(rc);
        st.last_error = last_error;
        guard.disarmed = true;
    });

    (
        StatusCode::OK,
        Json(json!({"started": true, "category": cat, "scope": scope})),
    )
}
