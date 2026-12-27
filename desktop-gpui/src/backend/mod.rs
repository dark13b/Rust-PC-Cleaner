mod actions;
mod config;
mod models;
pub mod phase5;
mod settings;
mod snapshot;
pub mod thumbnails;

#[allow(unused_imports)]
pub use phase5::*;

#[allow(unused_imports)]
pub use actions::{
    can_select_duplicate_copy, execute_recycle_preview, execute_recycle_preview_with_report,
    export_cleanup_plan_csv, export_files_csv, export_organizer_powershell_script,
    export_reg_key_backup, export_snapshot_json, export_standalone_html, inspect_live_path,
    inspect_live_path_complete, is_planned_item_actionable, launch_uninstaller, load_snapshot_diff,
    load_startup_overview, open_in_explorer, preview_cleaners_plan,
    preview_combined_duplicates_recycle, preview_duplicate_group_recycle,
    preview_duplicate_groups_recycle, preview_planner_selection, preview_recycle_paths,
    remove_reg_key_with_backup, sanitize_csv_formula, scan_leftovers_for_app,
    scan_orphaned_registry_keys, scan_perceptual_media, toggle_startup_item, undo_session,
    undo_single_item, undo_startup_item,
};
pub use config::LaunchConfig;
#[allow(unused_imports)]
pub use models::{
    AgeBucketItem, ApplicationsDataset, AtlasSnapshot, AuditHistoryEntry, CategoryItem,
    ClassificationItem, CleanupPlanActionItem, CleanupPlanDataset, ClutterCategorySummary,
    DriveItem, DuplicateFileEntry, DuplicateFolderItem, DuplicateGroupItem, FolderItem,
    ForgottenFileItem, ForgottenFilesDataset, InstalledAppItem, LargeFileItem, LivePathChild,
    LivePathInspection, OverlappingSoftwareItem, RecycleExecutionOutcome, RecycleLogEntry,
    RecyclePreview, SearchIndexFallbackInputs, SpecialBucketItem, StorageTreeNode, SummarySnapshot,
    UiPrefs, UnnecessaryFilesSummary,
};
#[allow(unused_imports)]
pub use settings::{
    disable_explorer_context_menu, enable_explorer_context_menu, generate_ai_metadata_preview,
    get_context_menu_status, ignore_dup_group, is_process_elevated, load_persisted_lang_code,
    load_ui_prefs, persist_settings, run_growth_check_now, save_persisted_lang_code, save_ui_prefs,
    toggle_ai_advisor, unignore_dup_group,
};
#[allow(unused_imports)]
pub use snapshot::{
    build_local_search_index, build_local_search_index_from_inputs, executable_safe_cleaners_bytes,
    is_executable_cleaner_item, is_guided_cli_cleaner_item, load_snapshot, prune_cleaners_report,
    run_category_rescan, run_cleaners_scan, run_cleaners_scan_with_age, run_full_storage_scan,
    run_full_storage_scan_cancellable, select_visible_cleaner_paths, CategoryScanOutcome,
    CLEANER_INITIAL_LIMIT,
};
