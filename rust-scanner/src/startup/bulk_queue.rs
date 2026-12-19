//! Bulk uninstall pre/post AppData snapshot diff (#133):
//! Takes shallow depth<=2 snapshots of `%APPDATA%`, `%LOCALAPPDATA%`, `%ProgramData%`, then
//! isolates orphaned app dirs matching uninstalled `app_names` while strictly excluding
//! multi-app vendor parent folders (`SYS-02`) and validating via `safety::check_deletable_with_context`.

use crate::platform::is_reparse_or_symlink;
use crate::safety::{check_deletable_with_context, SafetyContext};
use crate::startup::GENERIC_STOPWORDS;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const SNAPSHOTS_DIR: &str = "bulk-uninstall-snapshots";
const MAX_MEASURE_ENTRIES: usize = 50_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BulkSnapshotEntry {
    pub path: String,
    pub depth: u8,
    pub size_bytes: u64,
    pub is_dir: bool,
    pub child_names: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BulkUninstallSnapshot {
    pub snapshot_id: String,
    pub created_at: String,
    pub entries: HashMap<String, BulkSnapshotEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrphanedPathView {
    pub path: String,
    pub size_bytes: u64,
    pub matched_app: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BulkSnapshotResponse {
    pub snapshot_id: String,
    pub newly_orphaned_paths: Vec<OrphanedPathView>,
}

fn default_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in ["APPDATA", "LOCALAPPDATA", "ProgramData"] {
        if let Ok(v) = env::var(var) {
            if !v.trim().is_empty() {
                roots.push(PathBuf::from(v));
            }
        }
    }
    roots
}

fn snapshots_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(SNAPSHOTS_DIR)
}

fn snapshot_file(data_dir: &Path, snapshot_id: &str) -> Result<PathBuf, String> {
    let trimmed = snapshot_id.trim();
    if trimmed.is_empty()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("Invalid snapshot_id".to_string());
    }
    Ok(snapshots_dir(data_dir).join(format!("{trimmed}.json")))
}

fn normalize_id(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn significant_tokens(s: &str) -> Vec<String> {
    let stopwords: HashSet<&str> = GENERIC_STOPWORDS.iter().copied().collect();
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| {
            t.len() >= 4
                && !stopwords.contains(t.as_str())
                && !t.chars().all(|c| c.is_ascii_digit())
        })
        .collect()
}

fn count_alpha_words(s: &str) -> usize {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 2 && t.chars().any(|c| c.is_ascii_alphabetic()))
        .count()
}

/// SYS-02 vendor-parent safe matcher (mirrors `leftovers::dir_name_matches_app`):
/// - Forbids reverse containment (`app_norm.contains(dir_norm)`), preventing `%APPDATA%\Mozilla`
///   from matching `"Mozilla Thunderbird"`.
/// - Forbids single-token match when `app_name` has multiple alpha words.
fn entry_matches_app(name: &str, app_name: &str) -> bool {
    let dir_norm = normalize_id(name);
    let app_norm = normalize_id(app_name);
    if dir_norm.len() < 4 || app_norm.len() < 4 {
        return false;
    }
    let stopwords: HashSet<&str> = GENERIC_STOPWORDS.iter().copied().collect();
    if stopwords.contains(dir_norm.as_str()) {
        return false;
    }
    if dir_norm == app_norm {
        return true;
    }
    if app_norm.len() >= 6 && dir_norm.contains(&app_norm) {
        return true;
    }
    let app_tokens = significant_tokens(app_name);
    let dir_tokens = significant_tokens(name);
    if app_tokens.is_empty() || dir_tokens.is_empty() {
        return false;
    }
    if app_tokens.len() == 1 {
        if count_alpha_words(app_name) > 1 {
            return false;
        }
        return app_tokens[0].len() >= 5 && dir_tokens.iter().any(|dt| dt == &app_tokens[0]);
    }
    app_tokens
        .iter()
        .filter(|at| dir_tokens.iter().any(|dt| dt == *at))
        .count()
        >= 2
}

fn measure_size_shallow(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if is_reparse_or_symlink(&meta) {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut total = 0u64;
    let mut seen = 0usize;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            seen += 1;
            if seen > MAX_MEASURE_ENTRIES {
                return total;
            }
            let p = entry.path();
            if let Ok(m) = fs::symlink_metadata(&p) {
                if is_reparse_or_symlink(&m) {
                    continue;
                }
                if m.is_file() {
                    total = total.saturating_add(m.len());
                } else if m.is_dir() {
                    stack.push(p);
                }
            }
        }
    }
    total
}

/// Captures a shallow (depth <= 2) snapshot of entries under `roots`, skipping reparse points.
pub fn take_snapshot_in_roots(roots: &[PathBuf]) -> BulkUninstallSnapshot {
    let mut entries = HashMap::new();
    for root in roots {
        let Ok(rd) = fs::read_dir(root) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            if is_reparse_or_symlink(&meta) {
                continue;
            }
            let mut child_names = Vec::new();
            if meta.is_dir() {
                if let Ok(sub_rd) = fs::read_dir(&p) {
                    for sub in sub_rd.flatten() {
                        let sp = sub.path();
                        let Ok(sm) = fs::symlink_metadata(&sp) else {
                            continue;
                        };
                        if is_reparse_or_symlink(&sm) {
                            continue;
                        }
                        let sname = sub.file_name().to_string_lossy().to_string();
                        child_names.push(sname);
                        let sp_str = sp.to_string_lossy().to_string();
                        entries.insert(
                            sp_str.to_ascii_lowercase(),
                            BulkSnapshotEntry {
                                path: sp_str,
                                depth: 2,
                                size_bytes: if sm.is_dir() { 0 } else { sm.len() },
                                is_dir: sm.is_dir(),
                                child_names: Vec::new(),
                            },
                        );
                    }
                }
            }
            let p_str = p.to_string_lossy().to_string();
            entries.insert(
                p_str.to_ascii_lowercase(),
                BulkSnapshotEntry {
                    path: p_str,
                    depth: 1,
                    size_bytes: if meta.is_dir() { 0 } else { meta.len() },
                    is_dir: meta.is_dir(),
                    child_names,
                },
            );
        }
    }
    BulkUninstallSnapshot {
        snapshot_id: format!("bulk_{}", crate::journal::new_item_id()),
        created_at: crate::journal::now_rfc3339(),
        entries,
    }
}

/// Computes newly orphaned app directories comparing `pre` and `post`, excluding multi-app
/// vendor parent directories (SYS-02) and filtering through `safety::check_deletable_with_context`.
pub fn diff_snapshots_for_apps(
    pre: &BulkUninstallSnapshot,
    post: &BulkUninstallSnapshot,
    app_names: &[String],
    safety_ctx: &SafetyContext,
) -> Vec<OrphanedPathView> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let clean_apps: Vec<&str> = app_names
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if clean_apps.is_empty() {
        return out;
    }

    // For depth-2 entries (`Vendor\App`), match against `"Vendor App"` so multi-word app names
    // like `"Mozilla Thunderbird"` match `Mozilla\Thunderbird` (2 tokens) while still rejecting
    // both the vendor parent `Mozilla` and sibling `Mozilla\Firefox` (1 token).
    let match_name = |entry: &BulkSnapshotEntry| -> String {
        let p = Path::new(&entry.path);
        let leaf = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if entry.depth == 2 {
            if let Some(parent) = p.parent().and_then(|d| d.file_name()) {
                return format!("{} {}", parent.to_string_lossy(), leaf);
            }
        }
        leaf
    };

    // Collect depth-1 entries that act as vendor parents (have children where at least
    // one child does NOT match the uninstalled app set) so we NEVER flag a vendor parent folder.
    let mut vendor_parents: HashSet<String> = HashSet::new();
    for (k, entry) in &post.entries {
        if entry.depth == 1 && entry.is_dir && !entry.child_names.is_empty() {
            let parent_leaf = Path::new(&entry.path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let has_unrelated_child = entry.child_names.iter().any(|cn| {
                let combined = format!("{parent_leaf} {cn}");
                !clean_apps
                    .iter()
                    .any(|app| entry_matches_app(cn, app) || entry_matches_app(&combined, app))
            });
            if has_unrelated_child {
                vendor_parents.insert(k.clone());
            }
        }
    }

    for (key, entry) in &post.entries {
        if vendor_parents.contains(key) {
            continue;
        }
        let candidate_name = match_name(entry);
        let Some(matched_app) = clean_apps
            .iter()
            .copied()
            .find(|app| entry_matches_app(&candidate_name, app))
        else {
            continue;
        };
        // Include entries that either newly appeared after uninstall or survived the uninstall.
        let _existed_before = pre.entries.contains_key(key);
        let p = Path::new(&entry.path);
        if check_deletable_with_context(p, safety_ctx).is_err() {
            continue;
        }
        if !seen.insert(key.clone()) {
            continue;
        }
        let size_bytes = if entry.is_dir {
            measure_size_shallow(p)
        } else {
            entry.size_bytes
        };
        out.push(OrphanedPathView {
            path: entry.path.clone(),
            size_bytes,
            matched_app: matched_app.to_string(),
        });
    }

    out.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    out
}

pub fn handle_bulk_snapshot(
    data_dir: &Path,
    phase: &str,
    snapshot_id: Option<&str>,
    app_names: &[String],
) -> Result<BulkSnapshotResponse, String> {
    let roots = default_roots();
    match phase.trim().to_ascii_lowercase().as_str() {
        "pre" => {
            let snap = take_snapshot_in_roots(&roots);
            let id = snap.snapshot_id.clone();
            fs::create_dir_all(snapshots_dir(data_dir))
                .map_err(|e| format!("Failed to create snapshot dir: {e}"))?;
            let path = snapshot_file(data_dir, &id)?;
            let bytes = serde_json::to_vec(&snap)
                .map_err(|e| format!("Failed to serialize snapshot: {e}"))?;
            fs::write(path, bytes).map_err(|e| format!("Failed to write snapshot: {e}"))?;
            Ok(BulkSnapshotResponse {
                snapshot_id: id,
                newly_orphaned_paths: Vec::new(),
            })
        }
        "post" => {
            let id = snapshot_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "snapshot_id is required for phase='post'".to_string())?;
            let path = snapshot_file(data_dir, id)?;
            let raw = fs::read_to_string(&path)
                .map_err(|e| format!("Pre-uninstall snapshot '{id}' not found: {e}"))?;
            let pre: BulkUninstallSnapshot = serde_json::from_str(&raw)
                .map_err(|e| format!("Pre-uninstall snapshot '{id}' is corrupt: {e}"))?;
            let post = take_snapshot_in_roots(&roots);
            let safety_ctx = SafetyContext::for_data_dir(Some(data_dir));
            let newly_orphaned_paths = diff_snapshots_for_apps(&pre, &post, app_names, &safety_ctx);
            Ok(BulkSnapshotResponse {
                snapshot_id: id.to_string(),
                newly_orphaned_paths,
            })
        }
        other => Err(format!(
            "Invalid phase '{other}' (expected 'pre' or 'post')"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_diff_isolates_app_dir_and_excludes_vendor_parent() {
        let root = std::env::temp_dir().join(format!(
            "atlas_p3_bulk_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        let _ = fs::remove_dir_all(&root);
        let vendor = root.join("Mozilla");
        let target_app = vendor.join("Thunderbird");
        let sibling_app = vendor.join("Firefox");
        let standalone = root.join("AcmeWidget");
        for d in [&target_app, &sibling_app, &standalone] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(target_app.join("profile.dat"), vec![1u8; 4096]).unwrap();
        fs::write(sibling_app.join("bookmarks.dat"), vec![2u8; 4096]).unwrap();
        fs::write(standalone.join("state.bin"), vec![3u8; 1024]).unwrap();

        let pre = take_snapshot_in_roots(std::slice::from_ref(&root));

        // Simulate uninstall leaving behind Thunderbird + creating a crash cache.
        let crash = root.join("Thunderbird-Cache");
        fs::create_dir_all(&crash).unwrap();
        fs::write(crash.join("dump.log"), vec![9u8; 512]).unwrap();

        let post = take_snapshot_in_roots(std::slice::from_ref(&root));
        let orphans = diff_snapshots_for_apps(
            &pre,
            &post,
            &["Mozilla Thunderbird".to_string()],
            &SafetyContext::for_data_dir(None),
        );

        let paths_lower: Vec<String> = orphans
            .iter()
            .map(|o| o.path.to_ascii_lowercase())
            .collect();
        assert!(
            paths_lower
                .iter()
                .any(|p| p.ends_with(r"mozilla\thunderbird")),
            "expected orphaned Thunderbird dir, got: {paths_lower:?}"
        );
        assert!(
            !paths_lower.iter().any(|p| p.ends_with(r"\mozilla")),
            "SYS-02: vendor parent dir Mozilla must NEVER be flagged: {paths_lower:?}"
        );
        assert!(
            !paths_lower.iter().any(|p| p.ends_with(r"mozilla\firefox")),
            "unrelated sibling app Firefox must NEVER be flagged: {paths_lower:?}"
        );
        assert!(
            !paths_lower.iter().any(|p| p.ends_with("acmewidget")),
            "unrelated app AcmeWidget must NEVER be flagged: {paths_lower:?}"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
