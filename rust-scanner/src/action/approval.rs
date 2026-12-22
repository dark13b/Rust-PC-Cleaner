use super::plan_types::{PlanEvidence, PlannedItem, StoredPlan};
use super::PLAN_TTL;
use crate::safety::{check_deletable_for_permanent_delete, PreviewBins, SafetyContext};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;
use subtle::ConstantTimeEq;

/// The operation permitted by the entry point that presented the preview.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PlanRoute {
    Recycle,
    Section,
    Compress,
    Cli,
    DangerDelete,
}

#[derive(Clone, Copy)]
enum Action {
    RecycleFile,
    RecycleDirectory,
    RecycleDuplicate,
    Compress,
    RemoveWorktree,
    DeleteBranch,
    DangerDeleteFile,
    DangerDeleteDirectory,
}

impl Action {
    fn parse(item: &PlannedItem) -> Option<Self> {
        match item.kind.as_str() {
            "recycle_file" => Some(Self::RecycleFile),
            "recycle_dir" => Some(Self::RecycleDirectory),
            "recycle_duplicate" => Some(Self::RecycleDuplicate),
            "compress_folder" => Some(Self::Compress),
            "git_worktree_remove" if item.target.contains("||") => Some(Self::RemoveWorktree),
            "git_branch_delete" if item.target.contains("||") => Some(Self::DeleteBranch),
            "danger_delete_file" => Some(Self::DangerDeleteFile),
            "danger_delete_dir" => Some(Self::DangerDeleteDirectory),
            _ => None,
        }
    }

    fn allowed_on(self, route: PlanRoute) -> bool {
        match self {
            Self::RecycleFile | Self::RecycleDirectory | Self::RecycleDuplicate => {
                matches!(
                    route,
                    PlanRoute::Recycle | PlanRoute::Section | PlanRoute::Cli
                )
            }
            Self::Compress => route == PlanRoute::Compress,
            Self::RemoveWorktree | Self::DeleteBranch => {
                matches!(route, PlanRoute::Cli | PlanRoute::Section)
            }
            Self::DangerDeleteFile | Self::DangerDeleteDirectory => {
                route == PlanRoute::DangerDelete
            }
        }
    }
}

#[derive(Debug)]
pub struct ApprovalError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for ApprovalError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

fn error(code: &'static str, message: impl Into<String>) -> ApprovalError {
    ApprovalError {
        code,
        message: message.into(),
    }
}

/// A validated, exact selection from a stored server or local plan.
///
/// ```compile_fail
/// let _: atlas_scanner::action::ApprovedSelection =
///     serde_json::from_str(r#"{"plan_id":"plan_forged","items":[]}"#).unwrap();
/// ```
pub struct ApprovedSelection {
    plan_id: String,
    deadline: Instant,
    policy_revision: String,
    data_dir: PathBuf,
    rows: Vec<(PlannedItem, PlanEvidence, Action)>,
}

impl StoredPlan {
    pub fn plan_id(&self) -> &str {
        &self.plan_id
    }

    /// Constant-time verification of the random per-plan Danger Mode confirmation token.
    pub fn verify_danger_challenge(&self, typed: &str) -> bool {
        let Some(expected) = self.danger_challenge.as_deref() else {
            return false;
        };
        let t = typed.trim();
        t.len() == expected.len() && bool::from(t.as_bytes().ct_eq(expected.as_bytes()))
    }

    /// Approves a Danger Mode permanent-deletion plan after verifying `danger_mode_enabled`,
    /// the random per-plan CSPRNG challenge, plan TTL, policy revision, and item integrity.
    pub fn approve_danger(
        &self,
        requested_plan_id: &str,
        item_ids: &[String],
        challenge: &str,
        data_dir: &Path,
    ) -> Result<ApprovedSelection, ApprovalError> {
        let policy = crate::settings::SafetyPolicy::load(data_dir)
            .map_err(|message| error("INVALID_SAFETY_POLICY", message))?;
        if !policy.settings.danger_mode_enabled {
            return Err(error(
                "DANGER_MODE_DISABLED",
                "Danger Mode is disabled. Enable it explicitly in Settings before using permanent delete.",
            ));
        }
        if !self.verify_danger_challenge(challenge) {
            return Err(error(
                "INVALID_CONFIRMATION_PHRASE",
                "Invalid confirmation challenge for this Danger Mode plan.",
            ));
        }
        self.approve(
            requested_plan_id,
            item_ids,
            PlanRoute::DangerDelete,
            data_dir,
        )
    }

    pub fn approve(
        &self,
        requested_plan_id: &str,
        item_ids: &[String],
        route: PlanRoute,
        data_dir: &Path,
    ) -> Result<ApprovedSelection, ApprovalError> {
        self.approve_at(requested_plan_id, item_ids, route, data_dir, Instant::now())
    }

    fn approve_at(
        &self,
        requested_plan_id: &str,
        item_ids: &[String],
        route: PlanRoute,
        data_dir: &Path,
        now: Instant,
    ) -> Result<ApprovedSelection, ApprovalError> {
        if requested_plan_id != self.plan_id {
            return Err(error(
                "PLAN_ID_MISMATCH",
                "Requested plan ID does not match the stored plan",
            ));
        }
        let deadline = self.created_at + PLAN_TTL;
        if now >= deadline {
            return Err(error("PLAN_EXPIRED", "Plan expired; build a new preview"));
        }
        if item_ids.is_empty() {
            return Err(error("NO_ITEMS_SELECTED", "Select at least one plan item"));
        }

        let mut eligible = HashMap::with_capacity(self.items.len());
        for item in &self.items {
            if eligible.insert(item.id.as_str(), item).is_some() {
                return Err(error(
                    "DUPLICATE_PLAN_ITEM",
                    format!("Duplicate item ID '{}' in plan", item.id),
                ));
            }
        }
        let mut seen = HashSet::with_capacity(item_ids.len());
        let mut rows = Vec::with_capacity(item_ids.len());
        for id in item_ids {
            if !seen.insert(id) {
                return Err(error(
                    "DUPLICATE_ITEM_ID",
                    format!("Item ID '{id}' was selected twice"),
                ));
            }
            let item = eligible.get(id.as_str()).ok_or_else(|| {
                error(
                    "FORGED_ITEM_ID",
                    format!(
                        "Unknown or forged item ID '{id}' for plan '{}'",
                        self.plan_id
                    ),
                )
            })?;
            let proof = self
                .evidence
                .get(id)
                .filter(|proof| proof.matches_item(item))
                .ok_or_else(|| {
                    error(
                        "PLAN_ITEM_CHANGED",
                        format!("Item '{id}' differs from the stored preview"),
                    )
                })?;
            let action = Action::parse(item)
                .filter(|action| action.allowed_on(route))
                .ok_or_else(|| {
                    error(
                        "WRONG_ACTION_KIND",
                        format!("Action '{}' cannot run through this entry point", item.kind),
                    )
                })?;
            rows.push(((*item).clone(), proof.clone(), action));
        }

        let policy = crate::settings::SafetyPolicy::load(data_dir)
            .map_err(|message| error("INVALID_SAFETY_POLICY", message))?;
        if self.policy_revision.as_deref() != Some(&policy.revision) {
            return Err(error(
                "SAFETY_POLICY_CHANGED",
                "Safety settings changed; build a new preview",
            ));
        }
        Ok(ApprovedSelection {
            plan_id: self.plan_id.clone(),
            deadline,
            policy_revision: policy.revision,
            data_dir: data_dir.to_path_buf(),
            rows,
        })
    }
}

impl ApprovedSelection {
    pub(crate) fn plan_id(&self) -> &str {
        &self.plan_id
    }

    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    pub(crate) fn is_danger_delete(&self) -> bool {
        !self.rows.is_empty()
            && self.rows.iter().all(|(_, _, action)| {
                matches!(
                    action,
                    Action::DangerDeleteFile | Action::DangerDeleteDirectory
                )
            })
    }

    pub(crate) fn evidence_and_is_dir(&self, item_id: &str) -> Option<(&PlanEvidence, bool)> {
        self.rows
            .iter()
            .find(|(item, _, _)| item.id == item_id)
            .map(|(_, proof, action)| {
                (
                    proof,
                    matches!(
                        action,
                        Action::RecycleDirectory | Action::Compress | Action::DangerDeleteDirectory
                    ),
                )
            })
    }

    pub(crate) fn revalidate(
        &self,
        ctx: &SafetyContext,
    ) -> Result<Vec<PlannedItem>, ApprovalError> {
        self.revalidate_with_progress(ctx, &|_| {})
    }

    fn revalidate_with_progress(
        &self,
        ctx: &SafetyContext,
        report: &dyn Fn(CleanupProgress),
    ) -> Result<Vec<PlannedItem>, ApprovalError> {
        if Instant::now() >= self.deadline {
            return Err(error("PLAN_EXPIRED", "Plan expired; build a new preview"));
        }
        let policy = ctx
            .policy
            .as_ref()
            .ok_or_else(|| {
                error(
                    "INVALID_SAFETY_POLICY",
                    "Safety policy was not loaded in context",
                )
            })?
            .as_ref()
            .map_err(|msg| error("INVALID_SAFETY_POLICY", msg.clone()))?;
        if policy.revision != self.policy_revision {
            return Err(error(
                "SAFETY_POLICY_CHANGED",
                "Safety settings changed; build a new preview",
            ));
        }
        // Preflight only. The executor always queries live bin state for every effect.
        let mut bins = PreviewBins::default();
        let total = self.rows.len();
        Ok(self
            .rows
            .iter()
            .enumerate()
            .map(|(index, (item, proof, action))| {
                let mut item = item.clone();
                item.blocked_reason = live_block(&item, proof, *action, ctx, &mut bins);
                report(CleanupProgress {
                    total,
                    checked: index + 1,
                    ..Default::default()
                });
                item
            })
            .collect())
    }

    pub fn preview(&self) -> Result<Vec<PlannedItem>, ApprovalError> {
        self.revalidate(&SafetyContext::for_data_dir(Some(&self.data_dir)))
    }
}

fn live_block(
    item: &PlannedItem,
    proof: &PlanEvidence,
    action: Action,
    ctx: &SafetyContext,
    bins: &mut PreviewBins,
) -> Option<String> {
    if let Some(reason) = &item.blocked_reason {
        return Some(reason.clone());
    }
    if item.excluded_by_rule || !item.exists_live {
        return Some("Item was excluded or missing in the reviewed preview".to_string());
    }
    match action {
        Action::RecycleFile
        | Action::RecycleDirectory
        | Action::RecycleDuplicate
        | Action::Compress
        | Action::DangerDeleteFile
        | Action::DangerDeleteDirectory => {
            let expected_dir = matches!(
                action,
                Action::RecycleDirectory | Action::Compress | Action::DangerDeleteDirectory
            );
            if !proof.matches_live_path(item, expected_dir) {
                return Some("Target identity, type, size, or modification time changed; build a new preview".to_string());
            }
            if matches!(
                action,
                Action::DangerDeleteFile | Action::DangerDeleteDirectory
            ) {
                return check_deletable_for_permanent_delete(Path::new(&item.target), ctx)
                    .err()
                    .map(|reason| reason.message);
            }
            if !matches!(action, Action::Compress) {
                return bins
                    .check(Path::new(&item.target), ctx)
                    .err()
                    .map(|reason| reason.message);
            }
        }
        Action::RemoveWorktree | Action::DeleteBranch => {
            let Some((repo, target)) = item.target.split_once("||") else {
                return Some(
                    "Invalid git action target format (missing '||' separator)".to_string(),
                );
            };
            let Some(policy) = ctx.policy.as_ref().and_then(|result| result.as_ref().ok()) else {
                return Some("Safety policy could not be verified".to_string());
            };
            for path in [repo, target]
                .into_iter()
                .take(if matches!(action, Action::DeleteBranch) {
                    1
                } else {
                    2
                })
            {
                let normalized = crate::safety::normalize_path_lower(path.trim());
                if let Err(reason) =
                    crate::settings::check_exclusions_list(&normalized, &policy.settings.exclusions)
                {
                    return Some(reason.message);
                }
            }
            if matches!(action, Action::RemoveWorktree) {
                if let Err(reason) = crate::project_guard::validate_worktree_removal_with_data_dir(
                    repo.trim(),
                    target.trim(),
                    ctx.data_dir.as_deref(),
                ) {
                    return Some(reason.message_en);
                }
            }
            if matches!(action, Action::DeleteBranch) {
                if let Err(reason) =
                    super::git_safety::validate_safe_branch_delete(repo.trim(), target.trim())
                {
                    return Some(reason.to_string());
                }
            }
        }
    }
    None
}

/// Transient UI counters only. The recorded outcome remains authoritative.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct CleanupProgress {
    pub total: usize,
    pub checked: usize,
    pub processed: usize,
    pub failed: usize,
}

pub fn execute_approved_selection(selection: ApprovedSelection) -> Value {
    execute_approved_selection_with_progress(selection, &|_| {})
}

pub fn execute_approved_selection_with_progress(
    selection: ApprovedSelection,
    report: &dyn Fn(CleanupProgress),
) -> Value {
    if selection.is_danger_delete() {
        return super::danger::execute_approved_danger_delete(selection, None);
    }
    let ctx = SafetyContext::for_data_dir(Some(&selection.data_dir));
    let items = match selection.revalidate_with_progress(&ctx, report) {
        Ok(items) => items,
        Err(err) => return json!({"error": err.message, "code": err.code}),
    };
    let evidence: HashMap<_, _> = selection
        .rows
        .iter()
        .map(|(item, proof, action)| (item.id.as_str(), (proof, *action)))
        .collect();
    let check_immediate = |item: &PlannedItem| {
        let Some(&(proof, action)) = evidence.get(item.id.as_str()) else {
            return Some("Missing approval evidence for plan item".to_string());
        };
        let directory = match action {
            Action::RecycleFile | Action::RecycleDuplicate | Action::DangerDeleteFile => {
                Some(false)
            }
            Action::RecycleDirectory | Action::Compress | Action::DangerDeleteDirectory => {
                Some(true)
            }
            Action::RemoveWorktree | Action::DeleteBranch => None,
        };
        if Instant::now() >= selection.deadline {
            return Some("Plan expired; build a new preview".to_string());
        }
        directory
            .filter(|is_dir| !proof.matches_live_path(item, *is_dir))
            .map(|_| {
                "Target identity, type, size, or modification time changed; build a new preview"
                    .to_string()
            })
    };
    super::executor::execute_plan_items_with_journal(
        items,
        Some(&selection.data_dir),
        Some(&selection.plan_id),
        Some(&check_immediate),
        report,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{build_recycle_plan_for_paths_with_data_dir, generate_plan_id};
    use std::{fs, time::Duration};

    fn fixture_path() -> PathBuf {
        let root = std::env::temp_dir().join(generate_plan_id());
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn approval_checks_exact_ids_route_and_expiry_without_mutating() {
        let root = fixture_path();
        let file = root.join("candidate.tmp");
        fs::write(&file, b"synthetic").unwrap();
        let data = root.join("data");
        let (mut plan, _) = build_recycle_plan_for_paths_with_data_dir(
            &[file.to_string_lossy().into_owned()],
            Some(&data),
        );
        let id = plan.plan_id().to_string();
        let ids = vec![plan.items[0].id.clone()];
        let check = |plan: &StoredPlan, requested: &str, ids: &[String], route, seconds| {
            plan.approve_at(
                requested,
                ids,
                route,
                &data,
                plan.created_at + Duration::from_secs(seconds),
            )
            .map(|_| ())
            .map_err(|err| err.code)
        };
        assert_eq!(check(&plan, &id, &ids, PlanRoute::Recycle, 899), Ok(()));
        for seconds in [900, 901] {
            assert_eq!(
                check(&plan, &id, &ids, PlanRoute::Recycle, seconds),
                Err("PLAN_EXPIRED")
            );
        }
        assert_eq!(
            check(&plan, "wrong", &ids, PlanRoute::Recycle, 0),
            Err("PLAN_ID_MISMATCH")
        );
        assert_eq!(
            check(
                &plan,
                &id,
                &[ids[0].clone(), ids[0].clone()],
                PlanRoute::Recycle,
                0
            ),
            Err("DUPLICATE_ITEM_ID")
        );
        assert_eq!(
            check(&plan, &id, &ids, PlanRoute::Compress, 0),
            Err("WRONG_ACTION_KIND")
        );
        plan.items[0].target.push_str(".other");
        assert_eq!(
            check(&plan, &id, &ids, PlanRoute::Recycle, 0),
            Err("PLAN_ITEM_CHANGED")
        );
        assert!(file.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn approval_rechecks_policy_and_file_identity() {
        let root = fixture_path();
        let data = root.join("data");
        let file = root.join("original.tmp");
        let replacement = root.join("replacement.tmp");
        fs::write(&file, b"old").unwrap();
        fs::write(&replacement, b"new").unwrap();
        let ctx = SafetyContext::for_data_dir(Some(&data));
        let plan = StoredPlan::new(
            generate_plan_id(),
            "recycle".to_string(),
            "test".to_string(),
            vec![PlannedItem {
                id: "REC-1".to_string(),
                kind: "recycle_file".to_string(),
                label: "test".to_string(),
                target: file.to_string_lossy().into_owned(),
                size_mb: 0.0,
                reason: "test".to_string(),
                risk: "safe".to_string(),
                category: "test".to_string(),
                excluded_by_rule: false,
                exists_live: true,
                blocked_reason: None,
                block_code: None,
                offending_path: None,
                remediation_hint: None,
                snapshot_size_bytes: Some(3),
                snapshot_mtime_secs: None,
                duplicate_proof: None,
            }],
            &ctx,
        );
        let ids = vec!["REC-1".to_string()];
        let selection = plan
            .approve(plan.plan_id(), &ids, PlanRoute::Recycle, &data)
            .unwrap();
        fs::remove_file(&file).unwrap();
        fs::rename(replacement, &file).unwrap();
        let reviewed = selection.preview().unwrap();
        assert!(reviewed[0]
            .blocked_reason
            .as_ref()
            .unwrap()
            .contains("identity"));

        fs::create_dir_all(&data).unwrap();
        fs::write(
            data.join("settings.json"),
            br#"{"project_guard":{"min_project_age_days":30}}"#,
        )
        .unwrap();
        assert_eq!(
            selection.preview().unwrap_err().code,
            "SAFETY_POLICY_CHANGED"
        );
        fs::write(data.join("settings.json"), "{").unwrap();
        assert_eq!(
            selection.preview().unwrap_err().code,
            "INVALID_SAFETY_POLICY"
        );
        assert_eq!(fs::read(&file).unwrap(), b"new");
        fs::remove_dir_all(root).unwrap();
    }
}
