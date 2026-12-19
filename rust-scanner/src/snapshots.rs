use crate::paths::{atomic_write_json, ensure_data_dirs, safe_read_json};
use crate::sync::norm_win_path;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum number of snapshots retained in `<data_dir>/snapshots/`.
pub const MAX_SNAPSHOTS: usize = 12;

/// Folders strictly larger than 500 MiB are retained in compact snapshots regardless of depth.
pub const LARGE_FOLDER_THRESHOLD_BYTES: u64 = 500 * 1024 * 1024;

/// Top N directory levels retained in compact snapshots regardless of size.
pub const TOP_LEVELS_MAX_DEPTH: usize = 3;

/// Maximum number of growth rows returned by `/api/snapshots/diff`.
pub const TOP_DIFF_LIMIT: usize = 20;

/// Maximum number of folder deltas (including shrinking/removed) returned by `/api/snapshots/compare`.
pub const COMPARE_DIFF_LIMIT: usize = 200;

const WEEK_SECS: i64 = 7 * 24 * 60 * 60;
const SNAPSHOT_FILE_PREFIX: &str = "snapshot_";
const SNAPSHOT_FILE_EXT: &str = ".json";

static SNAPSHOT_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotFolder {
    pub path: String,
    pub bytes: u64,
    pub files: u64,
    pub depth: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageSnapshot {
    pub id: String,
    pub created_at: String,
    pub created_at_unix: i64,
    pub total_bytes: u64,
    pub folder_count: usize,
    pub folders: Vec<SnapshotFolder>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffBaseline {
    LastScan,
    LastWeek,
}

impl DiffBaseline {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("last_scan") => Ok(Self::LastScan),
            Some("last_week") => Ok(Self::LastWeek),
            Some(other) => Err(format!(
                "Invalid baseline '{}'; expected 'last_scan' or 'last_week'",
                other
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::LastScan => "last_scan",
            Self::LastWeek => "last_week",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FolderGrowthEntry {
    pub path: String,
    pub name: String,
    pub previous_bytes: u64,
    pub current_bytes: u64,
    pub delta_bytes: u64,
    pub delta_mb: f64,
    pub delta_gb: f64,
    pub current_gb: f64,
    pub previous_gb: f64,
    pub percent_change: Option<f64>,
    pub files: u64,
    pub depth: usize,
    pub is_new: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotDiffResponse {
    pub baseline: String,
    pub available: bool,
    pub snapshot_count: usize,
    pub baseline_snapshot_id: Option<String>,
    pub baseline_timestamp: Option<String>,
    pub current_snapshot_id: Option<String>,
    pub current_timestamp: Option<String>,
    pub total_delta_bytes: i64,
    pub total_delta_gb: f64,
    pub total_positive_delta_bytes: u64,
    pub entries: Vec<FolderGrowthEntry>,
    pub note: Option<String>,
}

fn round_dp(v: f64, dp: i32) -> f64 {
    let f = 10f64.powi(dp);
    (v * f).round() / f
}

fn bytes_to_gb(b: u64) -> f64 {
    round_dp((b as f64) / 1_073_741_824.0, 3)
}

fn bytes_to_mb(b: u64) -> f64 {
    round_dp((b as f64) / 1_048_576.0, 2)
}

fn signed_bytes_to_gb(b: i64) -> f64 {
    round_dp((b as f64) / 1_073_741_824.0, 3)
}

/// Computes directory depth relative to the drive/share root.
///
/// Examples:
/// - `C:\` or `C:` -> 0
/// - `C:\Users` -> 1
/// - `C:\Users\Alice` -> 2
/// - `C:\Users\Alice\Downloads` -> 3
/// - `C:\Users\Alice\Downloads\Big` -> 4
pub fn folder_depth(path: &str) -> usize {
    let mut p = path.trim().replace('/', "\\");
    if let Some(rest) = p
        .strip_prefix("\\\\?\\")
        .or_else(|| p.strip_prefix("\\\\.\\"))
    {
        p = rest.to_string();
    }
    let bytes = p.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = p[2..].trim_matches('\\');
        if rest.is_empty() {
            return 0;
        }
        return rest.split('\\').filter(|s| !s.is_empty()).count();
    }
    if let Some(unc) = p.strip_prefix("\\\\") {
        let parts: Vec<&str> = unc.split('\\').filter(|s| !s.is_empty()).collect();
        // \\server\share is depth 0
        return parts.len().saturating_sub(2);
    }
    let trimmed = p.trim_matches('\\');
    if trimmed.is_empty() {
        0
    } else {
        trimmed.split('\\').filter(|s| !s.is_empty()).count()
    }
}

/// Returns `true` if a folder should be kept in a compact snapshot:
/// top 3 levels (`depth <= 3`) OR size strictly greater than 500 MiB.
#[inline]
pub fn should_include_in_snapshot(depth: usize, bytes: u64) -> bool {
    depth <= TOP_LEVELS_MAX_DEPTH || bytes > LARGE_FOLDER_THRESHOLD_BYTES
}

/// Builds a compact `StorageSnapshot` from raw `(path, bytes, files)` folder entries.
pub fn build_compact_snapshot<I>(entries: I, created_at: DateTime<Utc>) -> StorageSnapshot
where
    I: IntoIterator<Item = (String, u64, u64)>,
{
    let mut dedup: HashMap<String, SnapshotFolder> = HashMap::new();

    for (raw_path, bytes, files) in entries {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            continue;
        }
        let depth = folder_depth(trimmed);
        if !should_include_in_snapshot(depth, bytes) {
            continue;
        }
        let norm = norm_win_path(trimmed);
        if norm.is_empty() {
            continue;
        }
        dedup
            .entry(norm)
            .and_modify(|existing| {
                if bytes > existing.bytes {
                    existing.bytes = bytes;
                    existing.files = files;
                }
            })
            .or_insert_with(|| SnapshotFolder {
                path: trimmed.to_string(),
                bytes,
                files,
                depth,
            });
    }

    let mut folders: Vec<SnapshotFolder> = dedup.into_values().collect();
    folders.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| b.bytes.cmp(&a.bytes))
            .then_with(|| a.path.cmp(&b.path))
    });

    let total_bytes = compute_non_overlapping_total(&folders);
    let unix_secs = created_at.timestamp();
    let unix_ms = created_at.timestamp_millis();
    let seq = SNAPSHOT_SEQ.fetch_add(1, Ordering::Relaxed) % 10_000;
    let id = format!("snap_{}_{:04}", unix_ms.max(0), seq);

    StorageSnapshot {
        id,
        created_at: created_at.to_rfc3339(),
        created_at_unix: unix_secs,
        total_bytes,
        folder_count: folders.len(),
        folders,
    }
}

/// Computes total bytes without double-counting nested folders.
/// Uses `depth == 0` drive roots when present; otherwise sums folders that have no ancestor in the set.
fn compute_non_overlapping_total(folders: &[SnapshotFolder]) -> u64 {
    let root_sum: u64 = folders
        .iter()
        .filter(|f| f.depth == 0)
        .map(|f| f.bytes)
        .fold(0u64, u64::saturating_add);
    if root_sum > 0 {
        return root_sum;
    }

    let norm_paths: Vec<String> = folders.iter().map(|f| norm_win_path(&f.path)).collect();
    let mut total: u64 = 0;
    for (idx, f) in folders.iter().enumerate() {
        let np = &norm_paths[idx];
        let has_ancestor = norm_paths.iter().enumerate().any(|(j, other)| {
            if j == idx || other.is_empty() || other.len() >= np.len() {
                return false;
            }
            if other.ends_with('\\') {
                np.starts_with(other.as_str())
            } else {
                np.starts_with(other.as_str()) && np.as_bytes().get(other.len()) == Some(&b'\\')
            }
        });
        if !has_ancestor {
            total = total.saturating_add(f.bytes);
        }
    }
    total
}

fn snapshots_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("snapshots")
}

/// Atomically writes a compact snapshot into `<data_dir>/snapshots/` and prunes oldest
/// snapshots so at most `MAX_SNAPSHOTS` (12) remain.
pub fn save_snapshot(
    data_dir: &Path,
    snapshot: &StorageSnapshot,
) -> std::io::Result<(PathBuf, usize)> {
    ensure_data_dirs(data_dir)?;
    let dir = snapshots_dir(data_dir);
    let fname = format!(
        "{}{}{}",
        SNAPSHOT_FILE_PREFIX, snapshot.id, SNAPSHOT_FILE_EXT
    );
    let target = dir.join(fname);
    let val = serde_json::to_value(snapshot)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    atomic_write_json(&target, &val)?;
    let pruned = prune_snapshots(data_dir, MAX_SNAPSHOTS)?;
    Ok((target, pruned))
}

/// Convenience helper for storage scans: builds a compact snapshot from `(path, bytes, files)`
/// entries, writes it atomically, and enforces 12-snapshot retention.
pub fn save_snapshot_from_entries<I>(
    data_dir: &Path,
    entries: I,
    created_at: DateTime<Utc>,
) -> std::io::Result<(StorageSnapshot, usize)>
where
    I: IntoIterator<Item = (String, u64, u64)>,
{
    let snap = build_compact_snapshot(entries, created_at);
    let (_, pruned) = save_snapshot(data_dir, &snap)?;
    Ok((snap, pruned))
}

fn list_snapshot_files(data_dir: &Path) -> Vec<(PathBuf, StorageSnapshot)> {
    let dir = snapshots_dir(data_dir);
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut items: Vec<(PathBuf, StorageSnapshot)> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with(SNAPSHOT_FILE_PREFIX) || !name.ends_with(SNAPSHOT_FILE_EXT) {
            continue;
        }
        if let Some(val) = safe_read_json(&path) {
            if let Ok(snap) = serde_json::from_value::<StorageSnapshot>(val) {
                items.push((path, snap));
            }
        }
    }
    items.sort_by(|a, b| {
        a.1.created_at_unix
            .cmp(&b.1.created_at_unix)
            .then_with(|| a.1.id.cmp(&b.1.id))
            .then_with(|| a.0.cmp(&b.0))
    });
    items
}

/// Keeps only the newest `max_keep` snapshot files in `<data_dir>/snapshots/`, removing the oldest.
pub fn prune_snapshots(data_dir: &Path, max_keep: usize) -> std::io::Result<usize> {
    let items = list_snapshot_files(data_dir);
    if items.len() <= max_keep {
        return Ok(0);
    }
    let to_remove = items.len() - max_keep;
    let mut removed = 0usize;
    for (path, _) in items.into_iter().take(to_remove) {
        if fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Loads all stored snapshots sorted oldest-to-newest.
pub fn load_snapshots(data_dir: &Path) -> Vec<StorageSnapshot> {
    list_snapshot_files(data_dir)
        .into_iter()
        .map(|(_, s)| s)
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotSummaryItem {
    pub id: String,
    pub created_at: String,
    pub total_bytes: u64,
    pub folder_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SnapshotCompareDelta {
    pub path: String,
    pub name: String,
    pub previous_bytes: u64,
    pub current_bytes: u64,
    pub delta_bytes: i64,
    pub delta_mb: f64,
    pub delta_gb: f64,
    pub current_gb: f64,
    pub previous_gb: f64,
    pub percent_change: Option<f64>,
    pub files: u64,
    pub depth: usize,
    pub is_new: bool,
    pub is_removed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotCompareResponse {
    pub baseline: String,
    pub target: String,
    pub available: bool,
    pub snapshot_count: usize,
    pub baseline_snapshot_id: Option<String>,
    pub baseline_timestamp: Option<String>,
    pub current_snapshot_id: Option<String>,
    pub current_timestamp: Option<String>,
    pub total_delta_bytes: i64,
    pub total_delta_gb: f64,
    pub total_positive_delta_bytes: u64,
    pub total_negative_delta_bytes: u64,
    pub entries: Vec<SnapshotCompareDelta>,
    pub note: Option<String>,
}

/// Lists compact summaries for all stored snapshots (oldest-to-newest).
pub fn list_snapshots(data_dir: &Path) -> Vec<SnapshotSummaryItem> {
    load_snapshots(data_dir)
        .into_iter()
        .map(|s| SnapshotSummaryItem {
            id: s.id,
            created_at: s.created_at,
            total_bytes: s.total_bytes,
            folder_count: s.folder_count,
        })
        .collect()
}

/// Compares any two snapshots (`base` = `<id|last_scan|last_week>`, `target` = `<id|latest>`),
/// returning up to 200 folder deltas sorted by absolute change including shrinking & removed folders.
pub fn compare_snapshots_by_id(
    data_dir: &Path,
    base_sel: &str,
    target_sel: &str,
) -> SnapshotCompareResponse {
    let snapshots = load_snapshots(data_dir);
    let count = snapshots.len();
    if count < 2 {
        let current = snapshots.last();
        return SnapshotCompareResponse {
            baseline: base_sel.to_string(),
            target: target_sel.to_string(),
            available: false,
            snapshot_count: count,
            baseline_snapshot_id: None,
            baseline_timestamp: None,
            current_snapshot_id: current.map(|s| s.id.clone()),
            current_timestamp: current.map(|s| s.created_at.clone()),
            total_delta_bytes: 0,
            total_delta_gb: 0.0,
            total_positive_delta_bytes: 0,
            total_negative_delta_bytes: 0,
            entries: Vec::new(),
            note: Some(
                "At least 2 storage scans are required to compare folder deltas.".to_string(),
            ),
        };
    }

    let target_trim = target_sel.trim();
    let current = if target_trim.is_empty() || target_trim.eq_ignore_ascii_case("latest") {
        &snapshots[count - 1]
    } else if let Some(found) = snapshots.iter().find(|s| s.id == target_trim) {
        found
    } else {
        return SnapshotCompareResponse {
            baseline: base_sel.to_string(),
            target: target_sel.to_string(),
            available: false,
            snapshot_count: count,
            baseline_snapshot_id: None,
            baseline_timestamp: None,
            current_snapshot_id: None,
            current_timestamp: None,
            total_delta_bytes: 0,
            total_delta_gb: 0.0,
            total_positive_delta_bytes: 0,
            total_negative_delta_bytes: 0,
            entries: Vec::new(),
            note: Some(format!("Target snapshot '{}' not found.", target_trim)),
        };
    };

    let base_trim = base_sel.trim();
    let (base, note) = if base_trim.is_empty() || base_trim.eq_ignore_ascii_case("last_scan") {
        let prior = snapshots
            .iter()
            .rev()
            .find(|s| s.id != current.id && s.created_at_unix <= current.created_at_unix)
            .unwrap_or(&snapshots[0]);
        (prior, None)
    } else if base_trim.eq_ignore_ascii_case("last_week") {
        let want_ts = current.created_at_unix.saturating_sub(WEEK_SECS);
        let chosen = snapshots
            .iter()
            .filter(|s| s.id != current.id)
            .min_by_key(|s| (s.created_at_unix.abs_diff(want_ts), s.created_at_unix))
            .unwrap_or(&snapshots[0]);
        let span_secs = current
            .created_at_unix
            .saturating_sub(chosen.created_at_unix);
        let note = if span_secs < WEEK_SECS - 3600 {
            Some(
                "No snapshot is 7 days old yet; comparing against the oldest available snapshot."
                    .to_string(),
            )
        } else {
            None
        };
        (chosen, note)
    } else if let Some(found) = snapshots.iter().find(|s| s.id == base_trim) {
        (found, None)
    } else {
        return SnapshotCompareResponse {
            baseline: base_sel.to_string(),
            target: target_sel.to_string(),
            available: false,
            snapshot_count: count,
            baseline_snapshot_id: None,
            baseline_timestamp: None,
            current_snapshot_id: Some(current.id.clone()),
            current_timestamp: Some(current.created_at.clone()),
            total_delta_bytes: 0,
            total_delta_gb: 0.0,
            total_positive_delta_bytes: 0,
            total_negative_delta_bytes: 0,
            entries: Vec::new(),
            note: Some(format!("Baseline snapshot '{}' not found.", base_trim)),
        };
    };

    let mut base_map: HashMap<String, &SnapshotFolder> = HashMap::with_capacity(base.folders.len());
    for f in &base.folders {
        if f.depth == 0 {
            continue;
        }
        let key = norm_win_path(&f.path);
        if !key.is_empty() {
            base_map.insert(key, f);
        }
    }

    let mut seen_keys = std::collections::HashSet::with_capacity(current.folders.len());
    let mut entries: Vec<SnapshotCompareDelta> = Vec::new();
    let folder_name = |path: &str| {
        Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path.to_string())
    };
    let signed_mb = |b: i64| round_dp((b as f64) / 1_048_576.0, 2);

    for f in &current.folders {
        if f.depth == 0 {
            continue;
        }
        let key = norm_win_path(&f.path);
        if key.is_empty() {
            continue;
        }
        seen_keys.insert(key.clone());
        let prev_opt = base_map.get(&key).copied();
        let prev_bytes = prev_opt.map(|p| p.bytes).unwrap_or(0);
        let delta_bytes = (i128::from(f.bytes) - i128::from(prev_bytes))
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        if delta_bytes == 0 {
            continue;
        }
        let percent_change =
            (prev_bytes > 0).then(|| round_dp((delta_bytes as f64 / prev_bytes as f64) * 100.0, 1));
        entries.push(SnapshotCompareDelta {
            path: f.path.clone(),
            name: folder_name(&f.path),
            previous_bytes: prev_bytes,
            current_bytes: f.bytes,
            delta_bytes,
            delta_mb: signed_mb(delta_bytes),
            delta_gb: signed_bytes_to_gb(delta_bytes),
            current_gb: bytes_to_gb(f.bytes),
            previous_gb: bytes_to_gb(prev_bytes),
            percent_change,
            files: f.files,
            depth: f.depth,
            is_new: prev_opt.is_none(),
            is_removed: false,
        });
    }

    for (key, bf) in base_map {
        if seen_keys.contains(&key) || bf.bytes == 0 {
            continue;
        }
        let delta_bytes = -(bf.bytes.min(i64::MAX as u64) as i64);
        entries.push(SnapshotCompareDelta {
            path: bf.path.clone(),
            name: folder_name(&bf.path),
            previous_bytes: bf.bytes,
            current_bytes: 0,
            delta_bytes,
            delta_mb: signed_mb(delta_bytes),
            delta_gb: signed_bytes_to_gb(delta_bytes),
            current_gb: 0.0,
            previous_gb: bytes_to_gb(bf.bytes),
            percent_change: Some(-100.0),
            files: 0,
            depth: bf.depth,
            is_new: false,
            is_removed: true,
        });
    }

    entries.sort_by(|a, b| {
        b.delta_bytes
            .unsigned_abs()
            .cmp(&a.delta_bytes.unsigned_abs())
            .then_with(|| a.path.cmp(&b.path))
    });
    entries.truncate(COMPARE_DIFF_LIMIT);

    let total_delta_bytes = (i128::from(current.total_bytes) - i128::from(base.total_bytes))
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
    let total_positive_delta_bytes = entries
        .iter()
        .filter(|e| e.delta_bytes > 0)
        .map(|e| e.delta_bytes as u64)
        .fold(0u64, u64::saturating_add);
    let total_negative_delta_bytes = entries
        .iter()
        .filter(|e| e.delta_bytes < 0)
        .map(|e| e.delta_bytes.unsigned_abs())
        .fold(0u64, u64::saturating_add);

    SnapshotCompareResponse {
        baseline: base_sel.to_string(),
        target: target_sel.to_string(),
        available: true,
        snapshot_count: count,
        baseline_snapshot_id: Some(base.id.clone()),
        baseline_timestamp: Some(base.created_at.clone()),
        current_snapshot_id: Some(current.id.clone()),
        current_timestamp: Some(current.created_at.clone()),
        total_delta_bytes,
        total_delta_gb: signed_bytes_to_gb(total_delta_bytes),
        total_positive_delta_bytes,
        total_negative_delta_bytes,
        entries,
        note,
    }
}

/// Computes the top-20 folders by positive size delta between the selected baseline
/// (`last_scan` or `last_week`) and the latest snapshot.
pub fn compute_snapshot_diff(data_dir: &Path, baseline: DiffBaseline) -> SnapshotDiffResponse {
    let snapshots = load_snapshots(data_dir);
    let count = snapshots.len();

    if count < 2 {
        let current = snapshots.last();
        return SnapshotDiffResponse {
            baseline: baseline.as_str().to_string(),
            available: false,
            snapshot_count: count,
            baseline_snapshot_id: None,
            baseline_timestamp: None,
            current_snapshot_id: current.map(|s| s.id.clone()),
            current_timestamp: current.map(|s| s.created_at.clone()),
            total_delta_bytes: 0,
            total_delta_gb: 0.0,
            total_positive_delta_bytes: 0,
            entries: Vec::new(),
            note: Some(
                "At least 2 storage scans are required to compare folder growth.".to_string(),
            ),
        };
    }

    let current = &snapshots[count - 1];
    let prior = &snapshots[..count - 1];

    let (base, note) = match baseline {
        DiffBaseline::LastScan => (&prior[prior.len() - 1], None),
        DiffBaseline::LastWeek => {
            let target = current.created_at_unix.saturating_sub(WEEK_SECS);
            // Pick the prior snapshot closest in time to 7 days before `current`
            // (ties prefer the older snapshot). Uses `abs_diff` so extreme timestamps never panic.
            let chosen = prior
                .iter()
                .min_by_key(|s| {
                    let dist = s.created_at_unix.abs_diff(target);
                    (dist, s.created_at_unix)
                })
                .expect("prior is non-empty when count >= 2");
            let span_secs = current
                .created_at_unix
                .saturating_sub(chosen.created_at_unix);
            let note = if span_secs < WEEK_SECS - 3600 {
                Some("No snapshot is 7 days old yet; comparing against the oldest available snapshot.".to_string())
            } else {
                None
            };
            (chosen, note)
        }
    };

    compute_diff_between(base, current, baseline, count, note)
}

fn compute_diff_between(
    base: &StorageSnapshot,
    current: &StorageSnapshot,
    baseline: DiffBaseline,
    snapshot_count: usize,
    note: Option<String>,
) -> SnapshotDiffResponse {
    let mut base_map: HashMap<String, u64> = HashMap::with_capacity(base.folders.len());
    for f in &base.folders {
        let key = norm_win_path(&f.path);
        if !key.is_empty() {
            base_map.insert(key, f.bytes);
        }
    }

    let mut entries: Vec<FolderGrowthEntry> = Vec::new();
    for f in &current.folders {
        // Exclude drive roots (depth 0) from actionable folder rows
        if f.depth == 0 {
            continue;
        }
        let key = norm_win_path(&f.path);
        if key.is_empty() {
            continue;
        }
        let prev_opt = base_map.get(&key).copied();
        let prev_bytes = prev_opt.unwrap_or(0);
        if f.bytes <= prev_bytes {
            continue;
        }
        let delta_bytes = f.bytes - prev_bytes;
        let is_new = prev_opt.is_none();
        let percent_change = if prev_bytes > 0 {
            Some(round_dp(
                (delta_bytes as f64 / prev_bytes as f64) * 100.0,
                1,
            ))
        } else {
            None
        };
        let name = Path::new(&f.path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| f.path.clone());

        entries.push(FolderGrowthEntry {
            path: f.path.clone(),
            name,
            previous_bytes: prev_bytes,
            current_bytes: f.bytes,
            delta_bytes,
            delta_mb: bytes_to_mb(delta_bytes),
            delta_gb: bytes_to_gb(delta_bytes),
            current_gb: bytes_to_gb(f.bytes),
            previous_gb: bytes_to_gb(prev_bytes),
            percent_change,
            files: f.files,
            depth: f.depth,
            is_new,
        });
    }

    entries.sort_by(|a, b| {
        b.delta_bytes
            .cmp(&a.delta_bytes)
            .then_with(|| b.current_bytes.cmp(&a.current_bytes))
            .then_with(|| a.path.cmp(&b.path))
    });
    entries.truncate(TOP_DIFF_LIMIT);

    let total_delta_bytes = (i128::from(current.total_bytes) - i128::from(base.total_bytes))
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
    let total_positive_delta_bytes = entries
        .iter()
        .map(|e| e.delta_bytes)
        .fold(0u64, u64::saturating_add);

    SnapshotDiffResponse {
        baseline: baseline.as_str().to_string(),
        available: true,
        snapshot_count,
        baseline_snapshot_id: Some(base.id.clone()),
        baseline_timestamp: Some(base.created_at.clone()),
        current_snapshot_id: Some(current.id.clone()),
        current_timestamp: Some(current.created_at.clone()),
        total_delta_bytes,
        total_delta_gb: signed_bytes_to_gb(total_delta_bytes),
        total_positive_delta_bytes,
        entries,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use std::env;

    fn make_temp_data_dir(label: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "atlas_ws10_{}_{}_{}",
            label,
            std::process::id(),
            SNAPSHOT_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn snapshot_filtering_keeps_top_3_levels_and_folders_over_500mb() {
        assert_eq!(folder_depth(r"C:\"), 0);
        assert_eq!(folder_depth(r"C:\Users"), 1);
        assert_eq!(folder_depth(r"C:\Users\Alice"), 2);
        assert_eq!(folder_depth(r"C:\Users\Alice\AppData"), 3);
        assert_eq!(folder_depth(r"C:\Users\Alice\AppData\Local"), 4);
        assert_eq!(folder_depth(r"C:\Users\Alice\AppData\Local\Temp"), 5);

        let now = Utc::now();
        let mb = 1024 * 1024;
        let entries = vec![
            (r"C:\".to_string(), 10_000 * mb, 5000),
            (r"C:\Users".to_string(), 5_000 * mb, 2000),
            (r"C:\Users\Alice".to_string(), 4_000 * mb, 1500),
            (r"C:\Users\Alice\SmallDepth3".to_string(), 10 * mb, 5), // depth 3, <= 500MB -> KEEP
            (
                r"C:\Users\Alice\AppData\SmallDepth4".to_string(),
                100 * mb,
                20,
            ), // depth 4, <= 500MB -> DROP
            (
                r"C:\Users\Alice\AppData\Exact500MB".to_string(),
                500 * mb,
                30,
            ), // depth 4, == 500MB -> DROP
            (
                r"C:\Users\Alice\AppData\BigDepth4".to_string(),
                501 * mb,
                40,
            ), // depth 4, > 500MB -> KEEP
            (
                r"C:\Users\Alice\AppData\Local\HugeDepth5".to_string(),
                2048 * mb,
                80,
            ), // depth 5, > 500MB -> KEEP
        ];

        let snap = build_compact_snapshot(entries, now);
        let kept_paths: Vec<&str> = snap.folders.iter().map(|f| f.path.as_str()).collect();

        assert!(kept_paths.contains(&r"C:\"));
        assert!(kept_paths.contains(&r"C:\Users"));
        assert!(kept_paths.contains(&r"C:\Users\Alice"));
        assert!(kept_paths.contains(&r"C:\Users\Alice\SmallDepth3"));
        assert!(kept_paths.contains(&r"C:\Users\Alice\AppData\BigDepth4"));
        assert!(kept_paths.contains(&r"C:\Users\Alice\AppData\Local\HugeDepth5"));

        assert!(!kept_paths.contains(&r"C:\Users\Alice\AppData\SmallDepth4"));
        assert!(!kept_paths.contains(&r"C:\Users\Alice\AppData\Exact500MB"));
        assert_eq!(snap.folder_count, 6);
        assert_eq!(snap.total_bytes, 10_000 * mb);
    }

    #[test]
    fn retention_pruning_keeps_only_last_12_snapshots() {
        let dir = make_temp_data_dir("retention");
        let base_time = Utc::now() - Duration::hours(20);
        let mb = 1024 * 1024;

        for i in 0..16u64 {
            let ts = base_time + Duration::hours(i as i64);
            let entries = vec![
                (r"C:\".to_string(), (1000 + i * 100) * mb, 100),
                (
                    r"C:\Users\Alice\Downloads".to_string(),
                    (100 + i * 50) * mb,
                    10,
                ),
            ];
            save_snapshot_from_entries(&dir, entries, ts).expect("save snapshot");
        }

        let loaded = load_snapshots(&dir);
        assert_eq!(loaded.len(), MAX_SNAPSHOTS);
        assert_eq!(loaded.len(), 12);

        // Oldest 4 (i=0..3) must be pruned; remaining should be i=4..15
        assert_eq!(loaded[0].total_bytes, (1000 + 4 * 100) * mb);
        assert_eq!(loaded[11].total_bytes, (1000 + 15 * 100) * mb);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn top_20_growth_diff_last_scan_and_last_week() {
        let dir = make_temp_data_dir("diff_calc");
        let now = Utc::now();
        let mb = 1024 * 1024;

        // Snapshot 1: 8 days ago
        let mut s1 = vec![(r"C:\".to_string(), 10_000 * mb, 1000)];
        for i in 1..=25u64 {
            s1.push((format!(r"C:\Data\Folder{:02}", i), 100 * mb, 10));
        }
        s1.push((r"C:\Data\Shrinking".to_string(), 900 * mb, 10));
        save_snapshot_from_entries(&dir, s1, now - Duration::days(8)).expect("save s1");

        // Snapshot 2: 1 day ago
        let mut s2 = vec![(r"C:\".to_string(), 15_000 * mb, 1200)];
        for i in 1..=25u64 {
            s2.push((format!(r"C:\Data\Folder{:02}", i), (100 + i * 10) * mb, 12));
        }
        s2.push((r"C:\Data\Shrinking".to_string(), 700 * mb, 8));
        save_snapshot_from_entries(&dir, s2, now - Duration::days(1)).expect("save s2");

        // Snapshot 3: now
        let mut s3 = vec![(r"C:\".to_string(), 20_000 * mb, 1500)];
        for i in 1..=25u64 {
            // Folder i grows by i * 20 MB since s2, and i * 30 MB since s1
            s3.push((format!(r"C:\Data\Folder{:02}", i), (100 + i * 30) * mb, 15));
        }
        s3.push((r"C:\Data\Shrinking".to_string(), 500 * mb, 5));
        save_snapshot_from_entries(&dir, s3, now).expect("save s3");

        // 1. last_scan compares s3 vs s2
        let diff_scan = compute_snapshot_diff(&dir, DiffBaseline::LastScan);
        assert!(diff_scan.available);
        assert_eq!(diff_scan.baseline, "last_scan");
        assert_eq!(diff_scan.snapshot_count, 3);
        assert_eq!(diff_scan.entries.len(), 20);
        assert_eq!(diff_scan.total_delta_bytes, (5_000 * mb) as i64);
        // Biggest grower should be Folder25 (+500 MB since s2)
        assert_eq!(diff_scan.entries[0].path, r"C:\Data\Folder25");
        assert_eq!(diff_scan.entries[0].delta_bytes, 25 * 20 * mb);
        // 20th entry should be Folder06 (+120 MB since s2)
        assert_eq!(diff_scan.entries[19].path, r"C:\Data\Folder06");
        assert_eq!(diff_scan.entries[19].delta_bytes, 6 * 20 * mb);
        // Shrinking folder must not appear
        assert!(!diff_scan
            .entries
            .iter()
            .any(|e| e.path.ends_with("Shrinking")));

        // 2. last_week compares s3 vs s1 (8 days ago is closest to 7 days ago vs 1 day ago)
        let diff_week = compute_snapshot_diff(&dir, DiffBaseline::LastWeek);
        assert!(diff_week.available);
        assert_eq!(diff_week.baseline, "last_week");
        assert_eq!(diff_week.entries.len(), 20);
        assert_eq!(diff_week.total_delta_bytes, (10_000 * mb) as i64);
        assert_eq!(diff_week.entries[0].path, r"C:\Data\Folder25");
        assert_eq!(diff_week.entries[0].delta_bytes, 25 * 30 * mb);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_with_fewer_than_two_snapshots_returns_unavailable() {
        let dir = make_temp_data_dir("single_snap");
        let empty_diff = compute_snapshot_diff(&dir, DiffBaseline::LastScan);
        assert!(!empty_diff.available);
        assert_eq!(empty_diff.snapshot_count, 0);
        assert!(empty_diff.entries.is_empty());

        save_snapshot_from_entries(&dir, vec![(r"C:\".to_string(), 1000, 1)], Utc::now())
            .expect("save single");

        let one_diff = compute_snapshot_diff(&dir, DiffBaseline::LastWeek);
        assert!(!one_diff.available);
        assert_eq!(one_diff.snapshot_count, 1);
        assert!(one_diff.current_timestamp.is_some());
        assert!(one_diff.baseline_timestamp.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extreme_corrupted_timestamps_and_bytes_do_not_panic() {
        let base = StorageSnapshot {
            id: "snap_min".to_string(),
            created_at: "1970-01-01T00:00:00Z".to_string(),
            created_at_unix: i64::MIN,
            total_bytes: u64::MAX,
            folder_count: 1,
            folders: vec![SnapshotFolder {
                path: r"C:\Work".to_string(),
                bytes: 10,
                files: 1,
                depth: 1,
            }],
        };
        let current = StorageSnapshot {
            id: "snap_max".to_string(),
            created_at: "2099-01-01T00:00:00Z".to_string(),
            created_at_unix: i64::MIN + 10,
            total_bytes: 0,
            folder_count: 1,
            folders: vec![SnapshotFolder {
                path: r"C:\Work".to_string(),
                bytes: 20,
                files: 2,
                depth: 1,
            }],
        };
        let diff = compute_diff_between(&base, &current, DiffBaseline::LastWeek, 2, None);
        assert!(diff.available);
        assert_eq!(diff.total_delta_bytes, i64::MIN);
    }

    #[test]
    fn list_and_compare_by_id_include_shrinking_and_removed_folders() {
        let dir = make_temp_data_dir("compare_by_id");
        let now = Utc::now();
        let mb = 1024 * 1024;
        let (s1, _) = save_snapshot_from_entries(
            &dir,
            vec![
                (r"C:\".into(), 1000 * mb, 100),
                (r"C:\Grow".into(), 100 * mb, 10),
                (r"C:\Shrink".into(), 400 * mb, 20),
                (r"C:\Gone".into(), 200 * mb, 5),
            ],
            now - Duration::days(2),
        )
        .unwrap();
        let (s2, _) = save_snapshot_from_entries(
            &dir,
            vec![
                (r"C:\".into(), 950 * mb, 90),
                (r"C:\Grow".into(), 350 * mb, 15),
                (r"C:\Shrink".into(), 100 * mb, 5),
                (r"C:\Added".into(), 50 * mb, 2),
            ],
            now,
        )
        .unwrap();

        let list = list_snapshots(&dir);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, s1.id);
        assert_eq!(list[1].id, s2.id);

        let cmp = compare_snapshots_by_id(&dir, &s1.id, &s2.id);
        assert!(cmp.available);
        assert_eq!(cmp.total_delta_bytes, -50 * (mb as i64));
        assert!(cmp
            .entries
            .iter()
            .any(|e| e.path == r"C:\Shrink" && e.delta_bytes == -300 * (mb as i64)));
        assert!(cmp
            .entries
            .iter()
            .any(|e| e.path == r"C:\Gone" && e.is_removed && e.delta_bytes == -200 * (mb as i64)));
        assert!(cmp
            .entries
            .iter()
            .any(|e| e.path == r"C:\Added" && e.is_new && e.delta_bytes == 50 * (mb as i64)));

        let missing = compare_snapshots_by_id(&dir, "no_such_id", "latest");
        assert!(!missing.available);
        let _ = fs::remove_dir_all(&dir);
    }
}
