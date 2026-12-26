mod approval;
pub mod cold_archive;
mod danger;
pub mod delete_on_reboot;
pub mod duplicate_proof;
mod executor;
mod git_safety;
pub mod hardlink_dedup;
pub mod organizer_exec;
mod plan_types;
mod planner;
mod prompt_parser;
pub mod quarantine;
pub(crate) mod receipts;
pub mod recovery_center;
mod recycle;
#[cfg(test)]
mod tests;

use crate::safety::{self, check_path_syntactic, normalize_path_lower};
use std::time::Duration;

#[allow(dead_code)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x08000000;
pub const PLAN_TTL: Duration = Duration::from_secs(15 * 60);

pub use approval::{execute_approved_selection, ApprovalError, ApprovedSelection, PlanRoute};
pub use danger::{
    execute_approved_danger_delete, expected_danger_confirmation_phrase,
    permanent_delete_paths_with_journal, verify_danger_confirmation_phrase,
};
pub(crate) use duplicate_proof::DuplicateProof;
#[cfg(test)]
pub(crate) use executor::execute_plan_items;
pub use git_safety::{list_safe_merged_branches, validate_safe_branch_delete};
pub(crate) use plan_types::PlanEvidence;
pub use plan_types::{
    classify_path_risk, generate_danger_challenge, generate_plan_id, PlanStore, PlannedItem,
    StoredPlan, MAX_STORED_PLANS,
};
pub(crate) use planner::build_section_plan_with_minimum_age;
pub use planner::{
    build_danger_delete_plan, build_duplicate_recycle_plan, build_recycle_plan_for_paths,
    build_recycle_plan_for_paths_with_data_dir, build_section_plan, build_section_plan_with_store,
    MAX_DANGER_PLAN_PATHS,
};
pub use prompt_parser::{
    extract_age_days_threshold, extract_extension_filters, extract_mb_threshold,
    extract_size_threshold_bytes, prompt_mentions_branches, prompt_mentions_cache,
    prompt_mentions_downloads, prompt_mentions_duplicates, prompt_mentions_temp,
    prompt_mentions_worktrees, prompt_wants_mutation,
};
pub use receipts::{
    list_active_receipts, lookup_recorded_operation_result, operation_id_for_plan,
    query_operation_status, reconcile_stale_receipts, ActiveReceiptView, OperationRecord,
    OperationState,
};
pub use recycle::{
    allowlisted_cache_dirs, is_allowlisted_cache_dir, query_volume_free_bytes, recycle_path_native,
    recycle_paths, recycle_paths_with_data_dir, recycle_paths_with_journal,
};

/// Consistent eligibility check for cleaner/recycle plan items (A06):
/// only non-info recycle items (`recycle_file`, `recycle_dir`, `recycle_duplicate`)
/// that exist live, are unblocked, and are not excluded by user rules.
pub fn is_cleaner_plan_item_actionable(item: &PlannedItem) -> bool {
    item.kind != "info"
        && matches!(
            item.kind.as_str(),
            "recycle_file" | "recycle_dir" | "recycle_duplicate"
        )
        && item.exists_live
        && item.blocked_reason.is_none()
        && !item.excluded_by_rule
}

pub fn normalize_windows_path(p: &str) -> String {
    normalize_path_lower(p)
}

pub fn has_path_traversal(p: &str) -> bool {
    safety::has_path_traversal(p)
}

pub fn is_protected_path(p: &str) -> Option<&'static str> {
    let reason = check_path_syntactic(p)?;
    match reason.code {
        "empty_path" => Some("Empty Path"),
        "path_traversal" => Some("Path Traversal Blocked"),
        "protected_pro_asset" => Some("Protected Engineering/Creative Source Asset"),
        "protected_drive_root" => Some("Protected Drive Root"),
        "protected_profile_root" => Some("Protected Profile Root"),
        "protected_known_folder" => Some("Protected Known Folder"),
        "protected_ai_agent_data" | "protected_ai_agent_memory" => Some("Protected AI-Agent Data"),
        _ => Some("Protected Windows System Path"),
    }
}
