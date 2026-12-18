mod actions;
mod config;
mod models;
mod settings;
mod snapshot;

pub use actions::{
    can_select_duplicate_copy, execute_recycle_preview, preview_duplicate_group_recycle,
    preview_duplicate_groups_recycle, preview_recycle_paths, undo_session, undo_single_item,
};
pub use config::LaunchConfig;
pub use models::{AtlasSnapshot, RecyclePreview};
pub use settings::{
    generate_ai_metadata_preview, ignore_dup_group, persist_settings, toggle_ai_advisor,
};
pub use snapshot::{
    load_snapshot, prune_cleaners_report, run_cleaners_scan, run_full_storage_scan,
    select_visible_cleaner_paths, CLEANER_INITIAL_LIMIT,
};
