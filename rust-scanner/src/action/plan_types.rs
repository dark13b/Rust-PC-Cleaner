use super::PLAN_TTL;
use crate::paths::safe_read_json;
use crate::safety::normalize_path_lower;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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
    pub plan_id: String,
    pub section: String,
    pub prompt: String,
    pub created_at: Instant,
    pub items: Vec<PlannedItem>,
}

#[derive(Default)]
pub struct PlanStore {
    plans: HashMap<String, StoredPlan>,
}

impl PlanStore {
    pub fn prune_expired(&mut self) {
        self.plans.retain(|_, p| p.created_at.elapsed() <= PLAN_TTL);
    }

    pub fn insert(&mut self, plan: StoredPlan) {
        self.prune_expired();
        self.plans.insert(plan.plan_id.clone(), plan);
    }

    pub fn get_valid(&mut self, plan_id: &str) -> Option<StoredPlan> {
        self.prune_expired();
        self.plans.get(plan_id).cloned()
    }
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
    let Ok(meta) = fs::symlink_metadata(path) else {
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
