use super::PLAN_TTL;
use crate::paths::safe_read_json;
use crate::safety::normalize_path_lower;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const MAX_STORED_PLANS: usize = 64;

pub(super) fn file_age_days(mtime_iso: Option<&str>, path: &str) -> Option<u64> {
    let now_ts = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    if let Some(iso) = mtime_iso {
        if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
            let ts = dt.timestamp().max(0) as u64;
            return Some(now_ts.saturating_sub(ts) / 86400);
        }
    }
    let mtime = fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(now_ts.saturating_sub(mtime) / 86400)
}

pub(super) fn path_matches_extensions(path: &str, ext_filters: &[String]) -> bool {
    if ext_filters.is_empty() {
        return true;
    }
    Path::new(path)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .map(|ext| ext_filters.iter().any(|f| f == &ext))
        .unwrap_or(false)
}

pub(super) fn load_json(data_dir: &Path, name: &str) -> Value {
    safe_read_json(&data_dir.join(name)).unwrap_or(Value::Null)
}

fn default_risk_tier() -> String {
    "moderate".to_string()
}

fn default_item_category() -> String {
    "General".to_string()
}

/// Classifies a filesystem path into WS5 risk tiers: `"safe" | "moderate" | "advanced"`.
/// AI models, Downloads, old installers, and user-authored folders are always `"advanced"`.
pub fn classify_path_risk(path: &str) -> &'static str {
    let norm = normalize_path_lower(path);
    // Advanced: AI models, Downloads, installers, user-authored libraries
    if norm.contains("\\downloads\\")
        || norm.contains("\\documents\\")
        || norm.contains("\\desktop\\")
        || norm.contains("\\pictures\\")
        || norm.contains("\\videos\\")
        || norm.contains("\\music\\")
        || norm.contains("\\.ollama\\")
        || norm.contains("\\huggingface\\")
        || norm.contains("\\lm-studio\\")
        || norm.contains("\\comfyui\\")
        || norm.ends_with(".exe")
        || norm.ends_with(".msi")
        || norm.ends_with(".msix")
        || norm.ends_with(".iso")
        || norm.ends_with(".gguf")
        || norm.ends_with(".safetensors")
        || norm.ends_with(".ckpt")
    {
        return "advanced";
    }
    // Safe: transient temp/crash dumps and reproducible package caches
    if norm.contains("\\temp\\")
        || norm.contains("\\tmp\\")
        || norm.contains("\\crashdumps\\")
        || norm.contains("\\npm-cache\\")
        || norm.contains("\\pip\\cache\\")
        || norm.contains("\\uv\\cache\\")
        || norm.contains("\\yarn\\cache\\")
        || norm.contains("\\pnpm\\store\\")
        || norm.contains("\\inetcache\\")
        || norm.ends_with(".tmp")
        || norm.ends_with(".dmp")
        || norm.ends_with(".mdmp")
    {
        return "safe";
    }
    "moderate"
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PlannedItem {
    pub id: String,
    pub kind: String, // "recycle_file" | "recycle_dir" | "git_worktree_remove" | "git_branch_delete" | "run_cache_clean" | "info"
    pub label: String,
    pub target: String,
    pub size_mb: f64,
    pub reason: String,
    #[serde(default = "default_risk_tier")]
    pub risk: String, // "safe" | "moderate" | "advanced"
    #[serde(default = "default_item_category")]
    pub category: String,
    #[serde(default)]
    pub excluded_by_rule: bool,
    pub exists_live: bool,
    pub blocked_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offending_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation_hint: Option<String>,
    /// Server-side TOCTOU snapshot captured at plan creation time.
    #[serde(default, skip_serializing)]
    pub snapshot_size_bytes: Option<u64>,
    #[serde(default, skip_serializing)]
    pub snapshot_mtime_secs: Option<u64>,
    #[serde(skip)]
    pub(crate) duplicate_proof: Option<super::DuplicateProof>,
}

#[derive(Clone, Debug)]
pub struct StoredPlan {
    pub(crate) plan_id: String,
    pub(crate) section: String,
    pub(crate) prompt: String,
    pub(crate) created_at: Instant,
    pub items: Vec<PlannedItem>,
    pub(crate) policy_revision: Option<String>,
    pub(crate) evidence: HashMap<String, PlanEvidence>,
    pub(crate) danger_challenge: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PlanEvidence {
    item_digest: String,
    live: Option<PathEvidence>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct PathEvidence {
    volume: u32,
    file_id: u64,
    modified: u64,
    created: u64,
    size: u64,
    is_dir: bool,
}

impl PathEvidence {
    fn read(path: &Path) -> Option<Self> {
        let win_path = crate::safety::to_win32_path(path);
        let meta = fs::symlink_metadata(&win_path).ok()?;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            return None;
        }
        let (volume, file_id, _) = crate::scanner::query_hardlink_identity(&win_path)?;
        Some(Self {
            volume,
            file_id,
            modified: meta.last_write_time(),
            created: meta.creation_time(),
            size: meta.len(),
            is_dir: meta.is_dir(),
        })
    }
}

impl PlanEvidence {
    fn digest(item: &PlannedItem) -> String {
        let bytes = serde_json::to_vec(&(
            item,
            item.snapshot_size_bytes,
            item.snapshot_mtime_secs,
            &item.duplicate_proof,
        ))
        .expect("plan item is serializable");
        blake3::hash(&bytes).to_hex().to_string()
    }

    pub(crate) fn matches_item(&self, item: &PlannedItem) -> bool {
        self.item_digest == Self::digest(item)
    }

    pub(crate) fn matches_live_path(&self, item: &PlannedItem, expected_dir: bool) -> bool {
        self.live.as_ref().is_some_and(|expected| {
            expected.is_dir == expected_dir
                && PathEvidence::read(Path::new(&item.target)).as_ref() == Some(expected)
        })
    }
}

impl StoredPlan {
    pub(crate) fn new(
        plan_id: String,
        section: String,
        prompt: String,
        mut items: Vec<PlannedItem>,
        context: &crate::safety::SafetyContext,
    ) -> Self {
        let policy = context
            .policy
            .as_ref()
            .and_then(|value| value.as_ref().ok());
        let mut evidence = HashMap::with_capacity(items.len());
        for item in &mut items {
            let needs_path = matches!(
                item.kind.as_str(),
                "recycle_file"
                    | "recycle_dir"
                    | "recycle_duplicate"
                    | "compress_folder"
                    | "danger_delete_file"
                    | "danger_delete_dir"
            );
            let live = if needs_path && item.blocked_reason.is_none() {
                PathEvidence::read(Path::new(&item.target))
            } else {
                None
            };
            if item.kind != "info" && item.blocked_reason.is_none() {
                if policy.is_none() {
                    item.blocked_reason = context
                        .policy
                        .as_ref()
                        .and_then(|value| value.as_ref().err())
                        .cloned()
                        .or_else(|| Some("Safety policy could not be verified".to_string()));
                } else if needs_path && live.is_none() {
                    item.blocked_reason = Some("Target identity could not be captured".to_string());
                } else if matches!(
                    item.kind.as_str(),
                    "run_cache_clean"
                        | "package_cache_cmd"
                        | "dism_cleanup"
                        | "pnputil_delete_driver"
                ) {
                    item.blocked_reason = Some(
                        "This operation cannot identify an exact reversible selection".to_string(),
                    );
                }
            }
            evidence.insert(
                item.id.clone(),
                PlanEvidence {
                    item_digest: PlanEvidence::digest(item),
                    live,
                },
            );
        }
        Self {
            plan_id,
            section,
            prompt,
            items,
            created_at: Instant::now(),
            policy_revision: policy.map(|policy| policy.revision.clone()),
            evidence,
            danger_challenge: None,
        }
    }

    pub fn danger_challenge(&self) -> Option<&str> {
        self.danger_challenge.as_deref()
    }

    pub(crate) fn with_danger_challenge(mut self, challenge: String) -> Self {
        self.danger_challenge = Some(challenge);
        self
    }
}

#[derive(Default)]
pub struct PlanStore {
    plans: HashMap<String, StoredPlan>,
}

impl PlanStore {
    pub fn prune_expired(&mut self) {
        self.plans.retain(|_, p| p.created_at.elapsed() < PLAN_TTL);
    }

    pub fn insert(&mut self, plan: StoredPlan) {
        self.prune_expired();
        while self.plans.len() >= MAX_STORED_PLANS {
            let Some(oldest_key) = self
                .plans
                .iter()
                .min_by_key(|(_, p)| p.created_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.plans.remove(&oldest_key);
        }
        self.plans.insert(plan.plan_id.clone(), plan);
    }

    pub fn get_valid(&mut self, plan_id: &str) -> Option<StoredPlan> {
        self.prune_expired();
        self.plans.get(plan_id).cloned()
    }

    /// Atomically consumes a valid plan from the store (single-use execution guarantee).
    pub fn take_valid(&mut self, plan_id: &str) -> Result<StoredPlan, String> {
        self.prune_expired();
        self.plans.remove(plan_id).ok_or_else(|| {
            "Plan not found, already consumed, or expired; build a new preview".to_string()
        })
    }
}

pub fn generate_danger_challenge() -> String {
    let mut bytes = [0u8; 4];
    getrandom::getrandom(&mut bytes)
        .expect("OS CSPRNG unavailable for danger_challenge generation");
    format!(
        "DELETE-{:02X}{:02X}{:02X}{:02X}",
        bytes[0], bytes[1], bytes[2], bytes[3]
    )
}

pub fn generate_plan_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("OS CSPRNG unavailable for plan_id generation");
    let mut hex = String::with_capacity(37);
    hex.push_str("plan_");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

pub(super) fn capture_live_snapshot(path: &str) -> (Option<u64>, Option<u64>) {
    let win_path = crate::safety::to_win32_path(Path::new(path));
    let Ok(meta) = fs::symlink_metadata(&win_path) else {
        return (None, None);
    };
    let size = if meta.is_dir() {
        None
    } else {
        Some(meta.len())
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    (size, mtime)
}
