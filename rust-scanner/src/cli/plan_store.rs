use super::{EXIT_BLOCKED, EXIT_ERROR, EXIT_NOT_FOUND, EXIT_USAGE};
use crate::action::{PlanEvidence, PlannedItem, StoredPlan, PLAN_TTL};
use crate::paths::{atomic_write_json, safe_read_json};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

// ============================================================================
// Persistent Plan Store (for cross-process CLI + MCP -> CLI confirmation)
// ============================================================================

const ATLAS_PLAN_SCHEMA_VERSION: u32 = 1;
const PLAN_SIGNING_KEY_FILENAME: &str = ".plan_signing.key";
pub const MAX_PERSISTED_PLANS: usize = 32;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offending_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation_hint: Option<String>,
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
            block_code: it.block_code.clone(),
            offending_path: it.offending_path.clone(),
            remediation_hint: it.remediation_hint.clone(),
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
            block_code: p.block_code,
            offending_path: p.offending_path,
            remediation_hint: p.remediation_hint,
            snapshot_size_bytes: p.snapshot_size_bytes,
            snapshot_mtime_secs: p.snapshot_mtime_secs,
            duplicate_proof: p.duplicate_proof,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersistedPlan {
    #[serde(default)]
    pub atlas_plan_schema: u32,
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
    #[serde(default)]
    mac: String,
}

impl PersistedPlan {
    pub fn into_planned_items(self) -> Vec<PlannedItem> {
        self.items.into_iter().map(PlannedItem::from).collect()
    }

    pub(super) fn into_stored_plan(self) -> Option<StoredPlan> {
        let age = Duration::from_secs(unix_now_secs().saturating_sub(self.created_at_unix_secs));
        if age >= PLAN_TTL {
            return None;
        }
        let created_at = Instant::now().checked_sub(age)?;
        Some(StoredPlan {
            plan_id: self.plan_id,
            section: self.section,
            prompt: self.prompt,
            created_at,
            items: self.items.into_iter().map(PlannedItem::from).collect(),
            policy_revision: self.policy_revision,
            evidence: self.evidence,
            danger_challenge: None,
        })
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

fn signing_key_path(data_dir: &Path) -> PathBuf {
    data_dir.join(PLAN_SIGNING_KEY_FILENAME)
}

#[cfg(target_os = "windows")]
fn protect_key_bytes(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err("Windows DPAPI CryptProtectData failed for plan signing key".to_string());
    }
    let encrypted =
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut core::ffi::c_void);
    }
    Ok(encrypted)
}

#[cfg(target_os = "windows")]
fn unprotect_key_bytes(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err("Windows DPAPI CryptUnprotectData failed for plan signing key".to_string());
    }
    let plain =
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out_blob.pbData as *mut core::ffi::c_void);
    }
    Ok(plain)
}

#[cfg(not(target_os = "windows"))]
fn protect_key_bytes(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    Ok(plaintext.to_vec())
}

#[cfg(not(target_os = "windows"))]
fn unprotect_key_bytes(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    Ok(ciphertext.to_vec())
}

fn load_plan_signing_key(data_dir: &Path) -> Result<[u8; 32], String> {
    let raw = fs::read(signing_key_path(data_dir))
        .map_err(|e| format!("Plan signing key unavailable: {e}"))?;
    let plain = unprotect_key_bytes(&raw)?;
    plain
        .try_into()
        .map_err(|_| "Plan signing key has invalid length".to_string())
}

fn load_or_create_plan_signing_key(data_dir: &Path) -> Result<[u8; 32], String> {
    let path = signing_key_path(data_dir);
    if path.exists() {
        return load_plan_signing_key(data_dir);
    }
    fs::create_dir_all(data_dir).map_err(|e| format!("Failed to create data dir: {e}"))?;
    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key)
        .map_err(|e| format!("OS CSPRNG unavailable for plan signing key: {e}"))?;
    let protected = protect_key_bytes(&key)?;

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(&path) {
        Ok(mut f) => {
            f.write_all(&protected)
                .and_then(|()| f.sync_all())
                .map_err(|e| format!("Failed to write plan signing key: {e}"))?;
            Ok(key)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => load_plan_signing_key(data_dir),
        Err(e) => Err(format!("Failed to create plan signing key: {e}")),
    }
}

fn compute_plan_mac(key: &[u8; 32], plan: &PersistedPlan) -> Result<String, String> {
    let mut evidence_sorted: Vec<(&String, &PlanEvidence)> = plan.evidence.iter().collect();
    evidence_sorted.sort_by(|a, b| a.0.cmp(b.0));
    let payload = serde_json::to_vec(&(
        plan.atlas_plan_schema,
        &plan.plan_id,
        &plan.section,
        &plan.prompt,
        plan.created_at_unix_secs,
        plan.expires_at_unix_secs,
        &plan.items,
        &plan.policy_revision,
        &evidence_sorted,
    ))
    .map_err(|e| format!("Failed to canonicalize plan for MAC: {e}"))?;
    Ok(blake3::keyed_hash(key, &payload).to_hex().to_string())
}

fn mac_matches(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

fn is_atlas_plan_filename(path: &Path) -> bool {
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return false;
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(is_valid_plan_id)
}

fn is_atlas_plan_value(val: &serde_json::Value, stem: &str) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    obj.get("atlas_plan_schema")
        .and_then(|v| v.as_u64())
        .is_some()
        || obj.get("plan_id").and_then(|v| v.as_str()) == Some(stem)
}

/// Removes ONLY expired ATLAS-owned `plan_*.json` files in `<data_dir>/plans/`.
/// Never touches unrelated `.json` files.
pub fn prune_expired_persisted_plans(data_dir: &Path) -> usize {
    let dir = plans_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let now = unix_now_secs();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_atlas_plan_filename(&path) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(val) = safe_read_json(&path) else {
            continue;
        };
        if !is_atlas_plan_value(&val, stem) {
            continue;
        }
        let expired = serde_json::from_value::<PersistedPlan>(val)
            .map(|p| now >= p.expires_at_unix_secs)
            .unwrap_or(false);
        if expired && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Strictly read-only count of active unexpired ATLAS plan files in `<data_dir>/plans/`.
pub fn count_active_persisted_plans(data_dir: &Path) -> usize {
    let dir = plans_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let now = unix_now_secs();
    entries
        .flatten()
        .filter(|e| {
            let path = e.path();
            if !is_atlas_plan_filename(&path) {
                return false;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                return false;
            };
            let Some(val) = safe_read_json(&path) else {
                return false;
            };
            if !is_atlas_plan_value(&val, stem) {
                return false;
            }
            serde_json::from_value::<PersistedPlan>(val)
                .map(|p| now < p.expires_at_unix_secs)
                .unwrap_or(false)
        })
        .count()
}

fn enforce_persisted_plan_cap(data_dir: &Path) {
    let dir = plans_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let mut atlas_plans: Vec<(u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_atlas_plan_filename(&path) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(val) = safe_read_json(&path) else {
            continue;
        };
        if !is_atlas_plan_value(&val, stem) {
            continue;
        }
        let created = val
            .get("created_at_unix_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        atlas_plans.push((created, path));
    }
    if atlas_plans.len() < MAX_PERSISTED_PLANS {
        return;
    }
    atlas_plans.sort_by_key(|(created, _)| *created);
    let to_remove = atlas_plans.len() - (MAX_PERSISTED_PLANS - 1);
    for (_, path) in atlas_plans.into_iter().take(to_remove) {
        let _ = fs::remove_file(path);
    }
}

pub fn save_persisted_plan(data_dir: &Path, stored: &StoredPlan) -> Result<PathBuf, String> {
    if !is_valid_plan_id(&stored.plan_id) {
        return Err(format!("Invalid plan_id '{}'", stored.plan_id));
    }
    let dir = plans_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create plans directory: {}", e))?;
    let _ = prune_expired_persisted_plans(data_dir);
    enforce_persisted_plan_cap(data_dir);

    let key = load_or_create_plan_signing_key(data_dir)?;
    let now = unix_now_secs().saturating_sub(stored.created_at.elapsed().as_secs());
    let mut persisted = PersistedPlan {
        atlas_plan_schema: ATLAS_PLAN_SCHEMA_VERSION,
        plan_id: stored.plan_id.clone(),
        section: stored.section.clone(),
        prompt: stored.prompt.clone(),
        created_at_unix_secs: now,
        expires_at_unix_secs: now.saturating_add(PLAN_TTL.as_secs()),
        items: stored.items.iter().map(PersistedPlanItem::from).collect(),
        policy_revision: stored.policy_revision.clone(),
        evidence: stored.evidence.clone(),
        mac: String::new(),
    };
    persisted.mac = compute_plan_mac(&key, &persisted)?;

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
    if plan.atlas_plan_schema != ATLAS_PLAN_SCHEMA_VERSION
        || plan.plan_id != trimmed
        || plan.created_at_unix_secs > unix_now_secs()
        || plan.expires_at_unix_secs != plan.created_at_unix_secs.saturating_add(PLAN_TTL.as_secs())
    {
        return Err((
            EXIT_ERROR,
            "PLAN_CORRUPT",
            "Stored plan ID, schema, or deadline is invalid".to_string(),
        ));
    }

    let key = load_plan_signing_key(data_dir).map_err(|e| {
        (
            EXIT_BLOCKED,
            "PLAN_TAMPERED",
            format!("Persisted plan integrity key missing or unreadable: {e}"),
        )
    })?;
    let expected_mac = compute_plan_mac(&key, &plan).map_err(|e| {
        (
            EXIT_ERROR,
            "PLAN_CORRUPT",
            format!("Persisted plan integrity computation failed: {e}"),
        )
    })?;
    if !mac_matches(&plan.mac, &expected_mac) {
        return Err((
            EXIT_BLOCKED,
            "PLAN_TAMPERED",
            format!(
                "Persisted plan '{}' failed cryptographic integrity verification; re-run `atlas plan`",
                trimmed
            ),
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

/// Atomically verifies and consumes a persisted plan file so `--apply` cannot be replayed
/// or double-executed by concurrent CLI invocations.
pub fn consume_persisted_plan(
    data_dir: &Path,
    plan_id: &str,
) -> Result<PersistedPlan, (i32, &'static str, String)> {
    let plan = load_persisted_plan(data_dir, plan_id)?;
    let trimmed = plan_id.trim();
    let src = plans_dir(data_dir).join(format!("{}.json", trimmed));
    let mut rnd = [0u8; 8];
    let _ = getrandom::getrandom(&mut rnd);
    let claimed = plans_dir(data_dir).join(format!(
        "{}.{}.{:016x}.consumed",
        trimmed,
        std::process::id(),
        u64::from_le_bytes(rnd)
    ));
    if let Err(e) = fs::rename(&src, &claimed) {
        return Err((
            EXIT_NOT_FOUND,
            "PLAN_ALREADY_CONSUMED",
            format!(
                "Plan '{}' was already consumed or removed ({}); re-run `atlas plan`",
                trimmed, e
            ),
        ));
    }
    let _ = fs::remove_file(&claimed);
    Ok(plan)
}
