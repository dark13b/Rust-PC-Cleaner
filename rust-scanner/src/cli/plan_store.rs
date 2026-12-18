use super::{EXIT_ERROR, EXIT_NOT_FOUND, EXIT_USAGE};
use crate::action::{PlanEvidence, PlannedItem, StoredPlan, PLAN_TTL};
use crate::paths::{atomic_write_json, safe_read_json};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ============================================================================
// Persistent Plan Store (for cross-process CLI + MCP -> CLI confirmation)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedPlanItem {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub target: String,
    pub size_mb: f64,
    pub reason: String,
    pub risk: String,
    pub category: String,
    pub excluded_by_rule: bool,
    pub exists_live: bool,
    pub blocked_reason: Option<String>,
    pub snapshot_size_bytes: Option<u64>,
    pub snapshot_mtime_secs: Option<u64>,
    #[serde(default)]
    duplicate_proof: Option<crate::action::DuplicateProof>,
}

impl From<&PlannedItem> for PersistedPlanItem {
    fn from(it: &PlannedItem) -> Self {
        Self {
            id: it.id.clone(),
            kind: it.kind.clone(),
            label: it.label.clone(),
            target: it.target.clone(),
            size_mb: it.size_mb,
            reason: it.reason.clone(),
            risk: it.risk.clone(),
            category: it.category.clone(),
            excluded_by_rule: it.excluded_by_rule,
            exists_live: it.exists_live,
            blocked_reason: it.blocked_reason.clone(),
            snapshot_size_bytes: it.snapshot_size_bytes,
            snapshot_mtime_secs: it.snapshot_mtime_secs,
            duplicate_proof: it.duplicate_proof.clone(),
        }
    }
}

impl From<PersistedPlanItem> for PlannedItem {
    fn from(p: PersistedPlanItem) -> Self {
        Self {
            id: p.id,
            kind: p.kind,
            label: p.label,
            target: p.target,
            size_mb: p.size_mb,
            reason: p.reason,
            risk: p.risk,
            category: p.category,
            excluded_by_rule: p.excluded_by_rule,
            exists_live: p.exists_live,
            blocked_reason: p.blocked_reason,
            snapshot_size_bytes: p.snapshot_size_bytes,
            snapshot_mtime_secs: p.snapshot_mtime_secs,
            duplicate_proof: p.duplicate_proof,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersistedPlan {
    pub plan_id: String,
    pub section: String,
    pub prompt: String,
    pub created_at_unix_secs: u64,
    pub expires_at_unix_secs: u64,
    items: Vec<PersistedPlanItem>,
    #[serde(default)]
    policy_revision: Option<String>,
    #[serde(default)]
    evidence: HashMap<String, PlanEvidence>,
}

impl PersistedPlan {
    pub fn into_planned_items(self) -> Vec<PlannedItem> {
        self.items.into_iter().map(PlannedItem::from).collect()
    }

    pub(super) fn into_stored_plan(self) -> StoredPlan {
        let age = Duration::from_secs(unix_now_secs().saturating_sub(self.created_at_unix_secs));
        StoredPlan {
            plan_id: self.plan_id,
            section: self.section,
            prompt: self.prompt,
            created_at: Instant::now() - age,
            items: self.items.into_iter().map(PlannedItem::from).collect(),
            policy_revision: self.policy_revision,
            evidence: self.evidence,
        }
    }
}

pub(super) fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn is_valid_plan_id(plan_id: &str) -> bool {
    let trimmed = plan_id.trim();
    if !trimmed.starts_with("plan_") || trimmed.len() < 9 || trimmed.len() > 80 {
        return false;
    }
    trimmed[5..]
        .chars()
        .all(|c| c.is_ascii_hexdigit() || c == '_' || c == '-')
}

fn plans_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("plans")
}

pub fn prune_expired_persisted_plans(data_dir: &Path) -> usize {
    let dir = plans_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let now = unix_now_secs();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let expired = safe_read_json(&path)
            .and_then(|v| serde_json::from_value::<PersistedPlan>(v).ok())
            .map(|p| now >= p.expires_at_unix_secs)
            .unwrap_or(true);
        if expired && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub fn count_active_persisted_plans(data_dir: &Path) -> usize {
    let _ = prune_expired_persisted_plans(data_dir);
    let dir = plans_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("json"))
        .count()
}

pub fn save_persisted_plan(data_dir: &Path, stored: &StoredPlan) -> Result<PathBuf, String> {
    if !is_valid_plan_id(&stored.plan_id) {
        return Err(format!("Invalid plan_id '{}'", stored.plan_id));
    }
    let dir = plans_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create plans directory: {}", e))?;
    let _ = prune_expired_persisted_plans(data_dir);

    let now = unix_now_secs().saturating_sub(stored.created_at.elapsed().as_secs());
    let persisted = PersistedPlan {
        plan_id: stored.plan_id.clone(),
        section: stored.section.clone(),
        prompt: stored.prompt.clone(),
        created_at_unix_secs: now,
        expires_at_unix_secs: now.saturating_add(PLAN_TTL.as_secs()),
        items: stored.items.iter().map(PersistedPlanItem::from).collect(),
        policy_revision: stored.policy_revision.clone(),
        evidence: stored.evidence.clone(),
    };
    let path = dir.join(format!("{}.json", stored.plan_id));
    let val = serde_json::to_value(&persisted)
        .map_err(|e| format!("Failed to serialize persisted plan: {}", e))?;
    atomic_write_json(&path, &val)
        .map_err(|e| format!("Failed to write persisted plan '{}': {}", path.display(), e))?;
    Ok(path)
}

pub fn load_persisted_plan(
    data_dir: &Path,
    plan_id: &str,
) -> Result<PersistedPlan, (i32, &'static str, String)> {
    let trimmed = plan_id.trim();
    if !is_valid_plan_id(trimmed) {
        return Err((
            EXIT_USAGE,
            "INVALID_PLAN_ID",
            format!("Invalid plan_id '{}'", trimmed),
        ));
    }
    let path = plans_dir(data_dir).join(format!("{}.json", trimmed));
    if !path.exists() {
        return Err((
            EXIT_NOT_FOUND,
            "PLAN_NOT_FOUND",
            format!(
                "Plan '{}' not found or expired (plans expire after 15 minutes); re-run `atlas plan`",
                trimmed
            ),
        ));
    }
    let raw = safe_read_json(&path).ok_or_else(|| {
        (
            EXIT_ERROR,
            "PLAN_CORRUPT",
            format!("Plan '{}' could not be read", trimmed),
        )
    })?;
    let plan: PersistedPlan = serde_json::from_value(raw).map_err(|e| {
        (
            EXIT_ERROR,
            "PLAN_CORRUPT",
            format!("Plan '{}' failed to parse: {}", trimmed, e),
        )
    })?;
    if plan.plan_id != trimmed
        || plan.created_at_unix_secs > unix_now_secs()
        || plan.expires_at_unix_secs != plan.created_at_unix_secs.saturating_add(PLAN_TTL.as_secs())
    {
        return Err((
            EXIT_ERROR,
            "PLAN_CORRUPT",
            "Stored plan ID or deadline is invalid".to_string(),
        ));
    }
    let now = unix_now_secs();
    if now >= plan.expires_at_unix_secs {
        let _ = fs::remove_file(&path);
        return Err((
            EXIT_NOT_FOUND,
            "PLAN_EXPIRED",
            format!(
                "Plan '{}' expired (TTL is {}s); re-run `atlas plan`",
                trimmed,
                PLAN_TTL.as_secs()
            ),
        ));
    }
    Ok(plan)
}
