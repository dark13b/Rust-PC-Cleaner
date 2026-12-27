use crate::backend::{
    build_local_search_index_from_inputs, can_select_duplicate_copy,
    disable_explorer_context_menu,
    enable_explorer_context_menu, execute_recycle_preview_with_report, export_cleanup_plan_csv,
    export_files_csv, export_organizer_powershell_script, export_reg_key_backup,
    export_snapshot_json, export_standalone_html, generate_ai_metadata_preview,
    get_context_menu_status, ignore_dup_group, inspect_live_path, launch_uninstaller,
    load_persisted_lang_code, load_snapshot, load_snapshot_diff, load_startup_overview,
    open_in_explorer, p5_adb_corpses, p5_audit_packages, p5_execute_compress_algo,
    p5_export_plan_ps1, p5_export_winget_bundle_file, p5_load_dataset_json,
    p5_locks_context_menu_status, p5_locks_context_menu_toggle, p5_preview_compress_algo,
    p5_privacy_apply, p5_privacy_list, p5_privacy_revert, p5_profile_export_file,
    p5_profile_import_toml, p5_quarantine_list, p5_quarantine_purge_expired, p5_quarantine_restore,
    p5_quarantine_stage, p5_reboot_delete_list, p5_reboot_delete_queue, p5_sentinel_check_now,
    p5_sentinel_status, p5_sentinel_toggle, p5_space_story, persist_settings,
    preview_cleaners_plan, preview_combined_duplicates_recycle, preview_duplicate_group_recycle,
    preview_planner_selection, preview_recycle_paths, prune_cleaners_report,
    remove_reg_key_with_backup, run_category_rescan, run_cleaners_scan_with_age,
    run_full_storage_scan_cancellable, run_growth_check_now, save_persisted_lang_code,
    save_ui_prefs, scan_leftovers_for_app, scan_orphaned_registry_keys, scan_perceptual_media,
    select_visible_cleaner_paths,
    thumbnails::{load_thumbnail_render_image, ThumbnailCache},
    toggle_ai_advisor, toggle_startup_item, undo_session, undo_single_item, undo_startup_item,
    unignore_dup_group, AtlasSnapshot, CorpseReport, InstalledAppItem, LaunchConfig,
    LivePathInspection, PackageAuditReport, PrivacyBlueprintView, QuarantineListing,
    RecycleExecutionOutcome, RecyclePreview, ScheduledRebootDeletion, SpaceStory, UiPrefs,
    UninstallSentinelStatus,
};
use crate::i18n::{t, t_fmt, Lang};
use crate::nav::{
    clear_chrome_focus, current_chrome_focus, step_chrome_focus, ActivateFocused,
    ChromeFocusTarget, DismissModal, FocusNext, FocusPrev, NavAppsStartup, NavCleaners,
    NavDevWorkspace, NavDuplicates, NavFiles, NavForgotten, NavHistory, NavOverview, NavPlanner,
    NavSecurityPrivacy, NavSettings, NavStorage, NavSystemHealth, NavTab, QuitApp, ReloadData,
    ToggleCommandPalette, ToggleDarkMode, ToggleHighContrast, TreemapUp,
};
use crate::theme::{ChartPaletteId, ThemeMode, ThemePalette};
use crate::views::primitives::{clear_input_cursor, core_p5, rtl_row, set_input_cursor};
use crate::views::{
    self, aggregate_and_layout_treemap, filtered_palette_commands, resolve_current_entries,
    resolve_treemap_enter_action, step_treemap_index, step_treemap_zoom, treemap_layout_height,
    OrganizerCachedScan, PaletteAction, PrecisionFilterState, ToastNotification, ToastVariant,
    TreemapEnterAction,
};
use atlas_scanner::ai_advisor::{LlmProvider, MetadataPreview};
use atlas_scanner::cleaners::compress::{CompressExecutionResult, CompressPreview};
use atlas_scanner::cleaners::perceptual::{PerceptualAlgo, PerceptualConfig, PerceptualGroup};
use atlas_scanner::cleaners::AllCleanersReport;
use atlas_scanner::journal::RestoreSummary;
use atlas_scanner::platform::context_menu::ContextMenuStatus;
use atlas_scanner::platform::tray::GrowthAlertReport;
use atlas_scanner::search::{SearchIndex, SearchQuery, SearchRow};
use atlas_scanner::settings::AtlasSettings;
use atlas_scanner::snapshots::{DiffBaseline, SnapshotDiffResponse};
use atlas_scanner::startup::{
    LeftoverRegistryKey, LeftoverScanResult, RegBackupResult, StartupOverview, StartupToggleResult,
};
use gpui::{
    div, prelude::*, px, ClipboardItem, Context, FocusHandle, KeyDownEvent, SharedString, Window,
};
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) const TEXT_INPUT_MAX_CHARS: usize = 512;
pub(crate) const WINAPP2_INPUT_MAX_CHARS: usize = 16 * 1024;

pub(crate) fn is_multiline_input(field_id: &str) -> bool {
    field_id == "winapp2.ini"
}

pub(crate) fn max_chars_for_input(field_id: &str) -> usize {
    if is_multiline_input(field_id) {
        WINAPP2_INPUT_MAX_CHARS
    } else {
        TEXT_INPUT_MAX_CHARS
    }
}

/// Converts a character index (`0..=s.chars().count()`) to a valid UTF-8 byte offset.
pub(crate) fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
}

/// Allows normal printable keys AND Windows AltGr (`control && alt`) so DE/TR/ES/AR keyboards
/// can type `\`, `@`, `{`, `}`, `|` in GPUI text inputs while still blocking `Ctrl+<key>` shortcuts.
pub(crate) fn should_accept_text_input_char(control: bool, alt: bool, key_char: &str) -> bool {
    let modifier_ok = (!control && !alt) || (control && alt);
    modifier_ok && !key_char.is_empty() && !key_char.chars().any(char::is_control)
}

/// Appends printable characters into `buf` enforcing a strict total character cap (`max_chars`).
/// Returns `true` if at least one character was appended.
#[cfg(test)]
pub(crate) fn append_capped_chars(buf: &mut String, addition: &str, max_chars: usize) -> bool {
    let mut cursor = buf.chars().count();
    let mut sel_all = false;
    insert_text_at_cursor(buf, &mut cursor, &mut sel_all, addition, max_chars, false)
}

/// Inserts filtered characters at `cursor` (character index) enforcing `max_chars`.
/// When `allow_newlines` is true (e.g. `winapp2.ini`), normalizes `\r\n`/`\r` to `\n` and preserves `\n`.
/// UTF-8 char-boundary safe across Arabic, CJK, and emoji.
pub(crate) fn insert_text_at_cursor(
    buf: &mut String,
    cursor: &mut usize,
    selected_all: &mut bool,
    addition: &str,
    max_chars: usize,
    allow_newlines: bool,
) -> bool {
    let normalized;
    let src = if allow_newlines {
        normalized = addition.replace("\r\n", "\n").replace('\r', "\n");
        normalized.as_str()
    } else {
        addition
    };
    let filtered: String = src
        .chars()
        .filter(|&c| !c.is_control() || (allow_newlines && c == '\n'))
        .collect();
    if filtered.is_empty() {
        return false;
    }

    if *selected_all {
        buf.clear();
        *cursor = 0;
        *selected_all = false;
    }

    let current_chars = buf.chars().count();
    if current_chars >= max_chars {
        *cursor = (*cursor).min(current_chars);
        return false;
    }
    let remaining = max_chars - current_chars;
    let to_insert: String = filtered.chars().take(remaining).collect();
    let inserted_chars = to_insert.chars().count();
    if inserted_chars == 0 {
        return false;
    }
    let clamped_cursor = (*cursor).min(current_chars);
    let byte_idx = char_to_byte_idx(buf, clamped_cursor);
    buf.insert_str(byte_idx, &to_insert);
    *cursor = clamped_cursor + inserted_chars;
    true
}

/// Deletes the character immediately before `cursor` (Backspace), or clears all when `selected_all`.
pub(crate) fn delete_before_cursor(
    buf: &mut String,
    cursor: &mut usize,
    selected_all: &mut bool,
) -> bool {
    if *selected_all {
        *selected_all = false;
        if buf.is_empty() {
            *cursor = 0;
            return false;
        }
        buf.clear();
        *cursor = 0;
        return true;
    }
    let len = buf.chars().count();
    let pos = (*cursor).min(len);
    if pos == 0 {
        *cursor = 0;
        return false;
    }
    let start = char_to_byte_idx(buf, pos - 1);
    let end = char_to_byte_idx(buf, pos);
    buf.replace_range(start..end, "");
    *cursor = pos - 1;
    true
}

/// Deletes the character at `cursor` (Delete key), or clears all when `selected_all`.
pub(crate) fn delete_at_cursor(
    buf: &mut String,
    cursor: &mut usize,
    selected_all: &mut bool,
) -> bool {
    if *selected_all {
        *selected_all = false;
        if buf.is_empty() {
            *cursor = 0;
            return false;
        }
        buf.clear();
        *cursor = 0;
        return true;
    }
    let len = buf.chars().count();
    let pos = (*cursor).min(len);
    if pos >= len {
        *cursor = len;
        return false;
    }
    let start = char_to_byte_idx(buf, pos);
    let end = char_to_byte_idx(buf, pos + 1);
    buf.replace_range(start..end, "");
    *cursor = pos;
    true
}

pub(crate) fn move_cursor_left(cursor: &mut usize, len: usize, selected_all: &mut bool) {
    if *selected_all {
        *selected_all = false;
        *cursor = 0;
    } else {
        *cursor = (*cursor).min(len).saturating_sub(1);
    }
}

pub(crate) fn move_cursor_right(cursor: &mut usize, len: usize, selected_all: &mut bool) {
    if *selected_all {
        *selected_all = false;
        *cursor = len;
    } else {
        *cursor = ((*cursor).min(len) + 1).min(len);
    }
}

pub(crate) fn move_cursor_home(cursor: &mut usize, selected_all: &mut bool) {
    *selected_all = false;
    *cursor = 0;
}

pub(crate) fn move_cursor_end(cursor: &mut usize, len: usize, selected_all: &mut bool) {
    *selected_all = false;
    *cursor = len;
}

/// Deterministic navigation transition when a user clicks a tab or deep link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabTransition {
    /// Navigate directly to `target` without changing mode.
    Navigate(NavTab),
    /// Simple Mode routes Settings inside "Undo & Settings" (History sub-tab 2).
    SimpleSettingsInHistory,
    /// Deep-link targets an Advanced-only tab while in Simple Mode: auto-enable Advanced Mode and navigate.
    AutoSwitchToAdvanced(NavTab),
}

pub(crate) fn resolve_tab_transition(advanced_mode: bool, target: NavTab) -> TabTransition {
    if !advanced_mode && !NavTab::SIMPLE_MODE_TABS.contains(&target) {
        if target == NavTab::Settings {
            TabTransition::SimpleSettingsInHistory
        } else {
            TabTransition::AutoSwitchToAdvanced(target)
        }
    } else {
        TabTransition::Navigate(target)
    }
}

/// Validates a new exclusion path or glob before persisting to `settings.json`.
pub(crate) fn validate_exclusion_rule(
    raw: &str,
    existing: &[String],
) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a folder path or glob pattern (e.g. D:\\Work or *.psd).");
    }
    if trimmed.len() < 2 {
        return Err("Exclusion rule must be at least 2 characters.");
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|'))
    {
        return Err("Exclusion contains invalid path characters (< > \" |).");
    }
    if existing
        .iter()
        .any(|rule| rule.trim().eq_ignore_ascii_case(trimmed))
    {
        return Err("This exclusion rule is already configured.");
    }
    Ok(trimmed.to_string())
}

/// Validates an optional `atlas-profile.toml` path before attempting import.
pub(crate) fn validate_profile_import_path(raw: &str) -> Result<(), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err("Profile path contains invalid characters.");
    }
    if !trimmed.to_ascii_lowercase().ends_with(".toml") {
        return Err("Profile file must use a .toml extension (e.g. atlas-profile.toml).");
    }
    Ok(())
}

/// Extracts a valid Windows drive root (e.g. `C:\`) strictly requiring `<ASCII-letter>:\` or `<ASCII-letter>:/`.
/// Returns `None` for UNC paths (`\\server\share`), relative paths, or malformed strings.
pub(crate) fn extract_windows_drive_root(path: &str) -> Option<String> {
    let trimmed = path.trim();
    let b = trimmed.as_bytes();
    let valid_drive = (b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/'))
        || (b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':');
    if valid_drive {
        Some(format!("{}:\\", (b[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

/// Prunes recycled paths from perceptual duplicate selections/groups and app leftover selections/scan.
pub(crate) fn prune_recycled_media_and_leftovers(
    recycled_lower: &HashSet<String>,
    selected_perceptual_paths: &mut HashMap<String, HashSet<String>>,
    perceptual_groups: &mut Vec<PerceptualGroup>,
    selected_leftover_paths: &mut HashSet<String>,
    leftover_scan: &mut Option<LeftoverScanResult>,
) {
    for paths in selected_perceptual_paths.values_mut() {
        paths.retain(|p| !recycled_lower.contains(&p.trim().to_ascii_lowercase()));
    }
    selected_perceptual_paths.retain(|_, paths| !paths.is_empty());

    for group in perceptual_groups.iter_mut() {
        group
            .items
            .retain(|it| !recycled_lower.contains(&it.path.trim().to_ascii_lowercase()));
    }
    perceptual_groups.retain(|g| g.items.len() >= 2);

    selected_leftover_paths.retain(|p| !recycled_lower.contains(&p.trim().to_ascii_lowercase()));

    if let Some(scan) = leftover_scan.as_mut() {
        scan.files
            .retain(|f| !recycled_lower.contains(&f.path.trim().to_ascii_lowercase()));
        scan.total_deletable_bytes = scan
            .files
            .iter()
            .filter(|f| f.deletable)
            .map(|f| f.size_bytes)
            .fold(0u64, u64::saturating_add);
    }
}

fn format_panic_payload(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        format!("Unexpected background error: {s}")
    } else if let Some(s) = payload.downcast_ref::<String>() {
        format!("Unexpected background error: {s}")
    } else {
        "Unexpected background panic — state unlocked safely.".to_string()
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct StatusNotice {
    pub is_error: bool,
    pub message: SharedString,
}

#[derive(Clone, Debug)]
pub struct PendingStartupToggle {
    pub scope: String,
    pub name: String,
    pub command: String,
    pub next_enable: bool,
    pub requires_admin: bool,
}

#[derive(Clone, Debug)]
pub struct PendingRestoreRequest {
    pub session_id: Option<String>,
    pub item_ids: Vec<String>,
    pub item_paths: Vec<String>,
    pub total_bytes: u64,
}

#[allow(dead_code)]
pub struct AtlasDesktopApp {
    pub config: LaunchConfig,
    pub focus_handle: FocusHandle,
    pub active_tab: NavTab,
    pub lang: Lang,
    pub theme_mode: ThemeMode,
    pub high_contrast: bool,
    pub chart_palette: ChartPaletteId,
    pub advanced_mode: bool,
    pub lang_menu_open: bool,

    // Native text input state (usable across all views & modals)
    pub active_input: Option<String>,
    pub input_values: HashMap<String, String>,
    pub input_cursors: HashMap<String, usize>,
    pub input_selected_all: Option<String>,
    pub input_errors: HashMap<String, String>,

    // Core data snapshot & scan lifecycle
    pub initial_loading: bool,
    pub simple_tip_dismissed: bool,
    pub space_story: Option<SpaceStory>,
    pub os_high_contrast: bool,
    pub has_explicit_hc_pref: bool,
    pub snapshot: AtlasSnapshot,
    pub snapshot_generation: u64,
    pub search_index_generation: u64,
    pub latest_settings_rev: Arc<std::sync::atomic::AtomicU64>,
    pub latest_prefs_rev: Arc<std::sync::atomic::AtomicU64>,
    pub persist_io_lock: Arc<Mutex<()>>,
    pub quarantine_busy: bool,
    pub modal_preview_limit: usize,
    pub modal_logs_limit: usize,
    pub cleaner_expanded_limit: usize,
    pub perceptual_visible_limit: usize,
    pub audio_visible_limit: usize,
    pub cleaners_report: Option<AllCleanersReport>,
    pub busy_label: Option<SharedString>,
    pub active_scan_cancellable: bool,
    pub scan_live_log: Option<SharedString>,
    pub scan_cancel_flag: Arc<AtomicBool>,
    pub toast_seq: u64,
    pub toast_queue: views::ToastQueue,
    pub notice: Option<StatusNotice>,
    pub copied_flash_key: Option<String>,
    pub copied_flash_seq: u64,
    pub hold_purge: views::HoldConfirmState,

    // Selections
    pub selected_storage_paths: HashSet<String>,
    pub selected_cleaner_paths: HashSet<String>,
    pub selected_file_paths: HashSet<String>,
    pub selected_forgotten_paths: HashSet<String>,
    /// Selected paths per duplicate group hash (strictly enforced to keep >= 1 copy).
    pub selected_dup_paths: HashMap<String, HashSet<String>>,
    pub selected_perceptual_paths: HashMap<String, HashSet<String>>,

    // Modals & Inspector Drawer
    pub pending_preview: Option<RecyclePreview>,
    pub last_recycle_outcome: Option<RecycleExecutionOutcome>,
    pub recycle_modal_open: bool,
    pub recycle_executing: bool,
    pub recycle_logs_expanded: bool,
    pub pending_restore: Option<PendingRestoreRequest>,
    pub last_restore_summary: Option<RestoreSummary>,
    pub restore_modal_open: bool,
    pub restore_executing: bool,
    pub quarantine_purge_gate: views::modals::QuarantinePurgeGate,
    pub command_palette_open: bool,
    pub command_palette_selected: usize,
    pub search_index: Option<Arc<SearchIndex>>,
    pub palette_file_results: Vec<SearchRow>,
    pub palette_search_seq: u64,
    pub palette_searching: bool,
    pub inspector_path: Option<String>,
    pub inspector_data: Option<LivePathInspection>,
    pub inspector_loading: bool,
    pub inspector_request_id: u64,
    pub pending_startup_toggle: Option<PendingStartupToggle>,
    pub compress_confirm_open: bool,
    pub thumbnail_cache: ThumbnailCache,

    // Storage / Disk Map / Treemap / What Grew
    pub focused_drive: Option<String>,
    pub storage_drill_path: Option<String>,
    pub storage_live_children: Option<LivePathInspection>,
    pub storage_view_table: bool,
    pub treemap_hovered_idx: Option<usize>,
    pub treemap_selected_idx: usize,
    pub treemap_zoom_pct: u16,
    pub inspected_folder_path: Option<String>,
    pub what_grew_baseline: DiffBaseline,
    pub what_grew_diff: Option<SnapshotDiffResponse>,

    // Overview / Quick Clean UI toggles
    pub overview_domains_expanded: bool,
    pub overview_class_table: bool,
    pub overview_compress_expanded: bool,

    // File Intelligence & Forgotten Files
    pub files_category_filter: String,
    pub files_sort_by: String,
    pub files_live_status: HashMap<String, bool>,
    pub files_visible_limit: usize,
    pub forgotten_view_table: bool,
    pub forgotten_visible_limit: usize,
    pub apps_visible_limit: usize,

    // Duplicates (Exact + Perceptual + Folders)
    pub dup_sub_tab: u8,
    pub dup_sort_by: String,
    pub dup_sort_asc: bool,
    pub dup_visible_limit: usize,
    pub dup_expanded_groups: HashSet<String>,
    pub perceptual_algo: PerceptualAlgo,
    pub perceptual_max_distance: u32,
    pub perceptual_include_videos: bool,
    pub perceptual_groups: Vec<PerceptualGroup>,

    // Cleaners / LZX Compression / Smart Organizer
    pub cleaners_sub_tab: u8,
    pub cleaners_min_age_days: u64,
    pub cleaners_expanded_cats: HashSet<String>,
    pub compress_min_age_days: u64,
    pub compress_preview: Option<CompressPreview>,
    pub compress_result: Option<CompressExecutionResult>,
    pub organizer_mode: String,
    pub organizer_cached_scan: Option<OrganizerCachedScan>,
    pub organizer_cached_error: Option<String>,

    // Apps, Startup & Uninstaller Leftovers
    pub startup_overview: Option<StartupOverview>,
    pub last_startup_toggle: Option<StartupToggleResult>,
    pub uninstall_modal_app: Option<InstalledAppItem>,
    pub leftover_scan: Option<LeftoverScanResult>,
    pub selected_leftover_paths: HashSet<String>,
    pub orphaned_reg_keys: Vec<LeftoverRegistryKey>,
    pub last_reg_backup: Option<RegBackupResult>,

    // History & Snapshots
    pub history_sub_tab: u8,
    pub history_expanded_sessions: HashSet<String>,
    pub history_collapsed_sessions: HashSet<String>,

    // Cleanup Planner
    pub planner_risk_filter: String,
    pub planner_confidence_filter: String,
    pub planner_selected_actions: HashSet<String>,
    pub planner_view_table: bool,

    // Settings & Integrations
    pub context_menu_status: ContextMenuStatus,
    pub locks_menu_status: ContextMenuStatus,
    pub last_growth_report: Option<GrowthAlertReport>,
    pub confirm_clear_last_exclusion: bool,
    pub ai_metadata_preview: Option<MetadataPreview>,

    // Advanced Mode navigation & Phase 5 System state
    pub dev_sub_tab: u8,
    pub health_sub_tab: u8,
    pub privacy_blueprints: Vec<PrivacyBlueprintView>,
    pub privacy_preview_open: HashSet<String>,
    pub sentinel_status: Option<UninstallSentinelStatus>,
    pub package_audit: Option<(PackageAuditReport, serde_json::Value)>,
    pub adb_corpse_report: Option<CorpseReport>,
    pub quarantine_listing: Option<QuarantineListing>,
    pub quarantine_ttl_days: u64,
    pub reboot_delete_queue: Vec<ScheduledRebootDeletion>,

    // Cached Advanced Mode dataset JSONs loaded off-thread via safe_read_json
    pub projects_json: serde_json::Value,
    pub git_repos_json: serde_json::Value,
    pub worktrees_json: serde_json::Value,
    pub ai_workspaces_json: serde_json::Value,
    pub hardware_health_json: serde_json::Value,
    pub os_health_json: serde_json::Value,
    pub system_inventory_json: serde_json::Value,
    pub performance_json: serde_json::Value,
    pub security_json: serde_json::Value,
}

struct AdvancedJsonBundle {
    projects: serde_json::Value,
    git_repos: serde_json::Value,
    worktrees: serde_json::Value,
    ai_workspaces: serde_json::Value,
    hardware_health: serde_json::Value,
    os_health: serde_json::Value,
    system_inventory: serde_json::Value,
    performance: serde_json::Value,
    security: serde_json::Value,
}

fn load_advanced_json_bundle(data_dir: &Path) -> AdvancedJsonBundle {
    AdvancedJsonBundle {
        projects: p5_load_dataset_json(data_dir, "projects"),
        git_repos: p5_load_dataset_json(data_dir, "git_repos"),
        worktrees: p5_load_dataset_json(data_dir, "worktrees"),
        ai_workspaces: p5_load_dataset_json(data_dir, "ai_workspaces"),
        hardware_health: p5_load_dataset_json(data_dir, "hardware_health"),
        os_health: p5_load_dataset_json(data_dir, "os_health"),
        system_inventory: p5_load_dataset_json(data_dir, "system_inventory"),
        performance: p5_load_dataset_json(data_dir, "performance"),
        security: p5_load_dataset_json(data_dir, "security"),
    }
}

#[allow(dead_code)]
impl AtlasDesktopApp {
    pub fn new(config: LaunchConfig, cx: &mut Context<Self>) -> Self {
        let initial_tab = if config.focus_path.is_some() {
            NavTab::Storage
        } else {
            NavTab::Overview
        };
        let focus_handle = cx.focus_handle();
        let data_dir = config.data_dir.clone();
        let server_url = config.server_url.clone();
        let ipc_pipe = config.ipc_pipe.clone();
        let focus_path_boot = config.focus_path.clone();
        let check_locks_boot = config.check_locks_path.clone();

        // Phase 1 startup (B24): load only the fast overview snapshot & OS high-contrast state
        // so the UI becomes interactive immediately, then load optional/advanced panels in Phase 2.
        let data_dir_p2 = data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let snap =
                            load_snapshot(&data_dir, server_url.as_deref(), ipc_pipe.as_deref());
                        let os_hc = crate::single_instance::detect_windows_high_contrast();
                        let explicit_hc =
                            atlas_scanner::paths::safe_read_json(&data_dir.join("settings.json"))
                                .and_then(|v| v.get("high_contrast").cloned())
                                .is_some();
                        (snap, os_hc, explicit_hc)
                    }))
                })
                .await;
            let mut expected_gen: Option<u64> = None;
            let _ = this.update(cx, |app, cx| {
                app.initial_loading = false;
                app.busy_label = None;
                match outcome {
                    Ok((fresh, os_hc, explicit_hc)) => {
                        app.os_high_contrast = os_hc;
                        app.has_explicit_hc_pref = explicit_hc;
                        app.apply_loaded_snapshot(fresh, focus_path_boot.as_deref());
                        expected_gen = Some(app.snapshot_generation);
                        if let Some(lock_path) = check_locks_boot.clone() {
                            app.open_inspector(lock_path, cx);
                        }
                        app.rebuild_search_index_async(cx);
                    }
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });

            // Phase 2 startup (B24, A19): lazily load optional & advanced panels without blocking
            // startup, and drop stale completions if a newer scan/reload advanced `snapshot_generation`.
            let opt_outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let diff = load_snapshot_diff(&data_dir_p2, DiffBaseline::LastScan);
                        let ctx_menu = get_context_menu_status();
                        let locks_menu = p5_locks_context_menu_status();
                        let adv = load_advanced_json_bundle(&data_dir_p2);
                        let bps = p5_privacy_list(&data_dir_p2);
                        let story = p5_space_story(&data_dir_p2);
                        (diff, ctx_menu, locks_menu, adv, bps, story)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Some(gen) = expected_gen {
                    if app.snapshot_generation != gen {
                        return;
                    }
                }
                if let Ok((diff, ctx_menu, locks_menu, adv, bps, story)) = opt_outcome {
                    app.what_grew_diff = Some(diff);
                    app.context_menu_status = ctx_menu;
                    app.locks_menu_status = locks_menu;
                    app.apply_advanced_json_bundle(adv);
                    app.privacy_blueprints = bps;
                    app.space_story = Some(story);
                    cx.notify();
                }
            });
        })
        .detach();

        Self {
            config,
            focus_handle,
            active_tab: initial_tab,
            lang: Lang::En,
            theme_mode: ThemeMode::System,
            high_contrast: false,
            chart_palette: ChartPaletteId::Default,
            advanced_mode: false,
            lang_menu_open: false,
            active_input: None,
            input_values: HashMap::new(),
            input_cursors: HashMap::new(),
            input_selected_all: None,
            input_errors: HashMap::new(),
            initial_loading: true,
            simple_tip_dismissed: false,
            space_story: None,
            os_high_contrast: false,
            has_explicit_hc_pref: false,
            snapshot: AtlasSnapshot::empty(),
            snapshot_generation: 0,
            search_index_generation: 0,
            latest_settings_rev: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            latest_prefs_rev: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            persist_io_lock: Arc::new(Mutex::new(())),
            quarantine_busy: false,
            modal_preview_limit: 60,
            modal_logs_limit: 80,
            cleaner_expanded_limit: 200,
            perceptual_visible_limit: 50,
            audio_visible_limit: 50,
            cleaners_report: None,
            busy_label: Some("Loading ATLAS datasets...".into()),
            active_scan_cancellable: false,
            scan_live_log: None,
            scan_cancel_flag: Arc::new(AtomicBool::new(false)),
            toast_seq: 0,
            toast_queue: views::ToastQueue::default(),
            notice: None,
            copied_flash_key: None,
            copied_flash_seq: 0,
            hold_purge: views::HoldConfirmState::default(),
            selected_storage_paths: HashSet::new(),
            selected_cleaner_paths: HashSet::new(),
            selected_file_paths: HashSet::new(),
            selected_forgotten_paths: HashSet::new(),
            selected_dup_paths: HashMap::new(),
            selected_perceptual_paths: HashMap::new(),
            pending_preview: None,
            last_recycle_outcome: None,
            recycle_modal_open: false,
            recycle_executing: false,
            recycle_logs_expanded: false,
            pending_restore: None,
            last_restore_summary: None,
            restore_modal_open: false,
            restore_executing: false,
            quarantine_purge_gate: views::modals::QuarantinePurgeGate::default(),
            command_palette_open: false,
            command_palette_selected: 0,
            search_index: None,
            palette_file_results: Vec::new(),
            palette_search_seq: 0,
            palette_searching: false,
            inspector_path: None,
            inspector_data: None,
            inspector_loading: false,
            inspector_request_id: 0,
            pending_startup_toggle: None,
            compress_confirm_open: false,
            thumbnail_cache: ThumbnailCache::default(),
            focused_drive: None,
            storage_drill_path: None,
            storage_live_children: None,
            storage_view_table: false,
            treemap_hovered_idx: None,
            treemap_selected_idx: 0,
            treemap_zoom_pct: 100,
            inspected_folder_path: None,
            what_grew_baseline: DiffBaseline::LastScan,
            what_grew_diff: None,
            overview_domains_expanded: false,
            overview_class_table: false,
            overview_compress_expanded: false,
            files_category_filter: "All".to_string(),
            files_sort_by: "size".to_string(),
            files_live_status: HashMap::new(),
            files_visible_limit: 80,
            forgotten_view_table: false,
            forgotten_visible_limit: 80,
            apps_visible_limit: 80,
            dup_sub_tab: 0,
            dup_sort_by: "size".to_string(),
            dup_sort_asc: false,
            dup_visible_limit: 25,
            dup_expanded_groups: HashSet::new(),
            perceptual_algo: PerceptualAlgo::DHash,
            perceptual_max_distance: 10,
            perceptual_include_videos: false,
            perceptual_groups: Vec::new(),
            cleaners_sub_tab: 0,
            cleaners_min_age_days: 7,
            cleaners_expanded_cats: HashSet::new(),
            compress_min_age_days: 90,
            compress_preview: None,
            compress_result: None,
            organizer_mode: "category".to_string(),
            organizer_cached_scan: None,
            organizer_cached_error: None,
            startup_overview: None,
            last_startup_toggle: None,
            uninstall_modal_app: None,
            leftover_scan: None,
            selected_leftover_paths: HashSet::new(),
            orphaned_reg_keys: Vec::new(),
            last_reg_backup: None,
            history_sub_tab: 0,
            history_expanded_sessions: HashSet::new(),
            history_collapsed_sessions: HashSet::new(),
            planner_risk_filter: "all".to_string(),
            planner_confidence_filter: "all".to_string(),
            planner_selected_actions: HashSet::new(),
            planner_view_table: false,
            context_menu_status: ContextMenuStatus {
                supported: cfg!(target_os = "windows"),
                registered: false,
                registry_path: String::new(),
                label: "Analyze Folder with ATLAS".to_string(),
            },
            locks_menu_status: ContextMenuStatus {
                supported: cfg!(target_os = "windows"),
                registered: false,
                registry_path: String::new(),
                label: "Inspect Locks with ATLAS".to_string(),
            },
            last_growth_report: None,
            confirm_clear_last_exclusion: false,
            ai_metadata_preview: None,
            dev_sub_tab: 0,
            health_sub_tab: 0,
            privacy_blueprints: Vec::new(),
            privacy_preview_open: HashSet::new(),
            sentinel_status: None,
            package_audit: None,
            adb_corpse_report: None,
            quarantine_listing: None,
            quarantine_ttl_days: 14,
            reboot_delete_queue: Vec::new(),
            projects_json: serde_json::Value::Null,
            git_repos_json: serde_json::Value::Null,
            worktrees_json: serde_json::Value::Null,
            ai_workspaces_json: serde_json::Value::Null,
            hardware_health_json: serde_json::Value::Null,
            os_health_json: serde_json::Value::Null,
            system_inventory_json: serde_json::Value::Null,
            performance_json: serde_json::Value::Null,
            security_json: serde_json::Value::Null,
        }
    }

    fn apply_advanced_json_bundle(&mut self, adv: AdvancedJsonBundle) {
        self.projects_json = adv.projects;
        self.git_repos_json = adv.git_repos;
        self.worktrees_json = adv.worktrees;
        self.ai_workspaces_json = adv.ai_workspaces;
        self.hardware_health_json = adv.hardware_health;
        self.os_health_json = adv.os_health;
        self.system_inventory_json = adv.system_inventory;
        self.performance_json = adv.performance;
        self.security_json = adv.security;
    }

    fn apply_loaded_snapshot(&mut self, fresh: AtlasSnapshot, focus_path: Option<&str>) {
        let lang_code = load_persisted_lang_code(&self.config.data_dir, &fresh.ui_prefs);
        self.lang = Lang::from_code(&lang_code);
        self.theme_mode = ThemeMode::from_str_lossy(&fresh.ui_prefs.theme_mode);
        self.high_contrast = if self.has_explicit_hc_pref {
            fresh.settings.high_contrast
        } else {
            self.os_high_contrast || fresh.settings.high_contrast
        };
        self.chart_palette = fresh
            .settings
            .chart_palette
            .as_deref()
            .map(ChartPaletteId::from_str_lossy)
            .unwrap_or(ChartPaletteId::Default);
        self.advanced_mode = fresh.settings.advanced_mode;
        if !self.advanced_mode && !NavTab::SIMPLE_MODE_TABS.contains(&self.active_tab) {
            self.active_tab = NavTab::Overview;
        }
        if self.advanced_mode && self.history_sub_tab == 2 {
            self.history_sub_tab = 0;
        }
        if self.cleaners_report.is_none() {
            if let Some(cached) = fresh.cleaners_cached.clone() {
                self.cleaners_report = Some(cached);
            }
        }
        if let Some(fp) = focus_path {
            let clean = fp.trim_end_matches("\\.").to_string();
            self.storage_drill_path = Some(clean.clone());
            self.focused_drive = extract_windows_drive_root(&clean);
        } else if self.storage_drill_path.is_none() {
            if let Some(largest) = fresh.hierarchy.iter().max_by_key(|n| n.bytes) {
                self.focused_drive = Some(largest.path.clone());
                self.storage_drill_path = Some(largest.path.clone());
            } else if let Some(first_drive) = fresh.drives.first() {
                self.focused_drive = Some(first_drive.root.clone());
            }
        }
        self.snapshot = fresh;
        self.snapshot_generation = self.snapshot_generation.wrapping_add(1);
    }

    /// Handles a structured Explorer activation request forwarded from a secondary instance (A28).
    pub fn handle_activation_request(
        &mut self,
        req: crate::single_instance::ActivationRequest,
        cx: &mut Context<Self>,
    ) {
        match req {
            crate::single_instance::ActivationRequest::FocusOnly => {}
            crate::single_instance::ActivationRequest::FocusPath(path) => {
                let clean = path.trim().trim_end_matches("\\.").to_string();
                if !clean.is_empty() {
                    self.active_tab = NavTab::Storage;
                    self.storage_drill_path = Some(clean.clone());
                    self.focused_drive = extract_windows_drive_root(&clean);
                    cx.notify();
                }
            }
            crate::single_instance::ActivationRequest::CheckLocks(path) => {
                let clean = path.trim().trim_end_matches("\\.").to_string();
                if !clean.is_empty() {
                    self.open_inspector(clean, cx);
                    cx.notify();
                }
            }
        }
    }

    fn persist_settings_async(
        &mut self,
        prev: AtlasSettings,
        next: AtlasSettings,
        cx: &mut Context<Self>,
    ) {
        let rev = self.latest_settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
        let latest_rev = self.latest_settings_rev.clone();
        let data_dir = self.config.data_dir.clone();
        let io_lock = self.persist_io_lock.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let _guard = io_lock.lock().unwrap_or_else(|e| e.into_inner());
                        if latest_rev.load(Ordering::Acquire) != rev {
                            return Ok(None);
                        }
                        persist_settings(&data_dir, next).map(Some)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.latest_settings_rev.load(Ordering::Acquire) != rev {
                    return;
                }
                match res {
                    Ok(Ok(Some(saved))) => app.snapshot.settings = saved,
                    Ok(Ok(None)) => return,
                    Ok(Err(e)) => {
                        app.snapshot.settings = prev;
                        app.push_toast(ToastVariant::Error, e, cx);
                    }
                    Err(p) => {
                        app.snapshot.settings = prev;
                        app.push_toast(ToastVariant::Error, format_panic_payload(p), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_ui_prefs_async(&mut self, prev: UiPrefs, next: UiPrefs, cx: &mut Context<Self>) {
        let rev = self.latest_prefs_rev.fetch_add(1, Ordering::AcqRel) + 1;
        let latest_rev = self.latest_prefs_rev.clone();
        let data_dir = self.config.data_dir.clone();
        let io_lock = self.persist_io_lock.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let _guard = io_lock.lock().unwrap_or_else(|e| e.into_inner());
                        if latest_rev.load(Ordering::Acquire) != rev {
                            return Ok(None);
                        }
                        save_ui_prefs(&data_dir, &next).map(Some)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.latest_prefs_rev.load(Ordering::Acquire) != rev {
                    return;
                }
                match res {
                    Ok(Ok(Some(saved))) => app.snapshot.ui_prefs = saved,
                    Ok(Ok(None)) => return,
                    Ok(Err(e)) => {
                        app.snapshot.ui_prefs = prev;
                        app.push_toast(ToastVariant::Error, e, cx);
                    }
                    Err(p) => {
                        app.snapshot.ui_prefs = prev;
                        app.push_toast(ToastVariant::Error, format_panic_payload(p), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Serialized paired persistence for `settings.json` + `ui_prefs.json` with disk & in-memory
    /// rollback on failure so mode changes never diverge across files or finish out of order (B08).
    fn persist_settings_and_prefs_async(
        &mut self,
        prev_settings: AtlasSettings,
        next_settings: AtlasSettings,
        prev_prefs: UiPrefs,
        next_prefs: UiPrefs,
        cx: &mut Context<Self>,
    ) {
        let s_rev = self.latest_settings_rev.fetch_add(1, Ordering::AcqRel) + 1;
        let p_rev = self.latest_prefs_rev.fetch_add(1, Ordering::AcqRel) + 1;
        let latest_s = self.latest_settings_rev.clone();
        let latest_p = self.latest_prefs_rev.clone();
        let data_dir = self.config.data_dir.clone();
        let io_lock = self.persist_io_lock.clone();
        let prev_s_bg = prev_settings.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let _guard = io_lock.lock().unwrap_or_else(|e| e.into_inner());
                        if latest_s.load(Ordering::Acquire) != s_rev
                            || latest_p.load(Ordering::Acquire) != p_rev
                        {
                            return Ok(None);
                        }
                        let saved_settings = persist_settings(&data_dir, next_settings)?;
                        match save_ui_prefs(&data_dir, &next_prefs) {
                            Ok(saved_prefs) => Ok(Some((saved_settings, saved_prefs))),
                            Err(e) => {
                                let _ = persist_settings(&data_dir, prev_s_bg);
                                Err(e)
                            }
                        }
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.latest_settings_rev.load(Ordering::Acquire) != s_rev
                    || app.latest_prefs_rev.load(Ordering::Acquire) != p_rev
                {
                    return;
                }
                match res {
                    Ok(Ok(Some((saved_s, saved_p)))) => {
                        app.snapshot.settings = saved_s;
                        app.snapshot.ui_prefs = saved_p;
                    }
                    Ok(Ok(None)) => return,
                    Ok(Err(e)) => {
                        app.advanced_mode = prev_settings.advanced_mode;
                        app.snapshot.settings = prev_settings;
                        app.snapshot.ui_prefs = prev_prefs;
                        app.push_toast(ToastVariant::Error, e, cx);
                    }
                    Err(p) => {
                        app.advanced_mode = prev_settings.advanced_mode;
                        app.snapshot.settings = prev_settings;
                        app.snapshot.ui_prefs = prev_prefs;
                        app.push_toast(ToastVariant::Error, format_panic_payload(p), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn palette(&self) -> ThemePalette {
        ThemePalette::resolve(
            self.theme_mode,
            self.high_contrast,
            self.chart_palette,
            self.snapshot.settings.font_scale,
        )
        .with_rtl(self.lang.is_rtl())
    }

    pub fn any_modal_open(&self) -> bool {
        self.recycle_modal_open
            || self.recycle_executing
            || self.pending_preview.is_some()
            || self.last_recycle_outcome.is_some()
            || self.restore_modal_open
            || self.restore_executing
            || self.pending_restore.is_some()
            || self.last_restore_summary.is_some()
            || self.quarantine_purge_gate.is_open()
            || self.command_palette_open
            || self.inspector_path.is_some()
            || self.pending_startup_toggle.is_some()
            || self.compress_confirm_open
            || self.uninstall_modal_app.is_some()
    }

    // --- Toast & Notice helpers ---

    pub fn push_toast(
        &mut self,
        variant: ToastVariant,
        msg: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.push_toast_inner(variant, msg, None, cx);
    }

    pub fn push_toast_with_action(
        &mut self,
        variant: ToastVariant,
        msg: impl Into<SharedString>,
        action: views::primitives::ToastAction,
        cx: &mut Context<Self>,
    ) {
        self.push_toast_inner(variant, msg, Some(action), cx);
    }

    fn push_toast_inner(
        &mut self,
        variant: ToastVariant,
        msg: impl Into<SharedString>,
        action: Option<views::primitives::ToastAction>,
        cx: &mut Context<Self>,
    ) {
        let message: SharedString = msg.into();
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        let mut toast = ToastNotification::new(seq, variant, message.clone());
        if let Some(act) = action {
            toast = toast.with_action(act);
        }
        self.toast_queue.push(toast);
        self.notice = Some(StatusNotice {
            is_error: matches!(variant, ToastVariant::Error),
            message,
        });
        // Keep Error toasts sticky until explicitly dismissed by the user (or Esc).
        if matches!(variant, ToastVariant::Error) {
            return;
        }
        let duration_ms = match variant {
            ToastVariant::Warning => 6000,
            ToastVariant::Success => 3600,
            ToastVariant::Error => return,
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(duration_ms))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.toast_queue.dismiss(seq) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.toast_queue.dismiss(id) {
            if self.toast_queue.is_empty() {
                self.notice = None;
            }
            cx.notify();
        }
    }

    pub fn set_notice(&mut self, is_error: bool, msg: impl Into<SharedString>) {
        let message: SharedString = msg.into();
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let variant = if is_error {
            ToastVariant::Error
        } else {
            ToastVariant::Success
        };
        self.toast_queue.push(ToastNotification::new(
            self.toast_seq,
            variant,
            message.clone(),
        ));
        self.notice = Some(StatusNotice { is_error, message });
    }

    // --- Native Text Input Engine ---

    pub fn input_value(&self, id: &str) -> &str {
        self.input_values.get(id).map(String::as_str).unwrap_or("")
    }

    pub fn input_cursor(&self, id: &str) -> usize {
        let len = self.input_value(id).chars().count();
        self.input_cursors.get(id).copied().unwrap_or(len).min(len)
    }

    pub fn input_error(&self, id: &str) -> Option<&str> {
        self.input_errors.get(id).map(String::as_str)
    }

    pub fn set_input_error(&mut self, id: &str, err: impl Into<String>, cx: &mut Context<Self>) {
        self.input_errors.insert(id.to_string(), err.into());
        cx.notify();
    }

    pub fn clear_input_error(&mut self, id: &str) {
        self.input_errors.remove(id);
    }

    pub fn set_input_value(&mut self, id: &str, value: String, cx: &mut Context<Self>) {
        let end = value.chars().count();
        self.input_values.insert(id.to_string(), value);
        self.input_cursors.insert(id.to_string(), end);
        set_input_cursor(id, Some(end));
        self.input_errors.remove(id);
        if self.input_selected_all.as_deref() == Some(id) {
            self.input_selected_all = None;
        }
        cx.notify();
    }

    pub fn focus_input(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.input_value(id).chars().count();
        self.active_input = Some(id.to_string());
        let cursor = *self.input_cursors.entry(id.to_string()).or_insert(len);
        set_input_cursor(id, Some(cursor.min(len)));
        self.input_selected_all = None;
        clear_chrome_focus();
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub fn blur_input(&mut self, cx: &mut Context<Self>) {
        if self.active_input.take().is_some() {
            self.input_selected_all = None;
            cx.notify();
        }
    }

    pub fn clear_input(&mut self, id: &str, cx: &mut Context<Self>) {
        self.input_values.remove(id);
        self.input_cursors.remove(id);
        clear_input_cursor(id);
        self.input_errors.remove(id);
        if self.input_selected_all.as_deref() == Some(id) {
            self.input_selected_all = None;
        }
        if id == "palette.query" {
            self.command_palette_selected = 0;
            self.schedule_palette_file_search(cx);
        }
        cx.notify();
    }

    pub fn read_precision_filter(&self, prefix: &str) -> PrecisionFilterState {
        PrecisionFilterState {
            ext_include: self
                .input_value(&format!("{prefix}.ext_include"))
                .to_string(),
            ext_exclude: self
                .input_value(&format!("{prefix}.ext_exclude"))
                .to_string(),
            min_mb: self.input_value(&format!("{prefix}.min_mb")).to_string(),
            max_mb: self.input_value(&format!("{prefix}.max_mb")).to_string(),
            min_age_days: self.input_value(&format!("{prefix}.min_age")).to_string(),
            max_age_days: self.input_value(&format!("{prefix}.max_age")).to_string(),
            folder_scope: self
                .input_value(&format!("{prefix}.folder_scope"))
                .to_string(),
            pattern: self.input_value(&format!("{prefix}.pattern")).to_string(),
        }
    }

    pub fn reset_precision_filter(&mut self, prefix: &str, cx: &mut Context<Self>) {
        for suffix in [
            "ext_include",
            "ext_exclude",
            "min_mb",
            "max_mb",
            "min_age",
            "max_age",
            "folder_scope",
            "pattern",
        ] {
            self.input_values.remove(&format!("{prefix}.{suffix}"));
        }
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let key_lower = ks.key.to_ascii_lowercase();

        if self.command_palette_open {
            match key_lower.as_str() {
                "down" => {
                    let count = filtered_palette_commands(self).len();
                    if count > 0 {
                        self.command_palette_selected = (self.command_palette_selected + 1) % count;
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "up" => {
                    let count = filtered_palette_commands(self).len();
                    if count > 0 {
                        self.command_palette_selected = if self.command_palette_selected == 0 {
                            count - 1
                        } else {
                            self.command_palette_selected - 1
                        };
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    let cmds = filtered_palette_commands(self);
                    let idx = self
                        .command_palette_selected
                        .min(cmds.len().saturating_sub(1));
                    if let Some(cmd) = cmds.get(idx) {
                        self.execute_palette_action(cmd.action.clone(), cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if let Some(field_id) = self.active_input.clone() {
            let max_chars = max_chars_for_input(&field_id);
            let multiline = is_multiline_input(&field_id);
            let mut sel_all = self.input_selected_all.as_deref() == Some(field_id.as_str());

            if ks.modifiers.control && !ks.modifiers.alt && key_lower == "a" {
                let len = self.input_value(&field_id).chars().count();
                self.input_cursors.insert(field_id.clone(), len);
                set_input_cursor(&field_id, Some(len));
                self.input_selected_all = if len > 0 { Some(field_id) } else { None };
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if ks.modifiers.control && !ks.modifiers.alt && key_lower == "c" {
                let val = self.input_value(&field_id).to_string();
                if !val.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(val));
                }
                cx.stop_propagation();
                return;
            }
            if ks.modifiers.control && !ks.modifiers.alt && key_lower == "v" {
                if let Some(item) = cx.read_from_clipboard() {
                    if let Some(text) = item.text() {
                        let entry = self.input_values.entry(field_id.clone()).or_default();
                        let mut cursor = self
                            .input_cursors
                            .get(&field_id)
                            .copied()
                            .unwrap_or_else(|| entry.chars().count());
                        let changed = insert_text_at_cursor(
                            entry,
                            &mut cursor,
                            &mut sel_all,
                            &text,
                            max_chars,
                            multiline,
                        );
                        self.input_cursors.insert(field_id.clone(), cursor);
                        set_input_cursor(&field_id, Some(cursor));
                        self.input_selected_all = if sel_all {
                            Some(field_id.clone())
                        } else {
                            None
                        };
                        if changed {
                            self.input_errors.remove(&field_id);
                            if self.command_palette_open {
                                self.command_palette_selected = 0;
                                self.schedule_palette_file_search(cx);
                            }
                        }
                        cx.notify();
                    }
                }
                cx.stop_propagation();
                return;
            }
            if ks.modifiers.control
                && !ks.modifiers.alt
                && (key_lower == "u" || key_lower == "backspace")
            {
                self.input_values.remove(&field_id);
                self.input_cursors.insert(field_id.clone(), 0);
                set_input_cursor(&field_id, Some(0));
                self.input_selected_all = None;
                self.input_errors.remove(&field_id);
                if self.command_palette_open {
                    self.command_palette_selected = 0;
                    self.schedule_palette_file_search(cx);
                }
                cx.notify();
                cx.stop_propagation();
                return;
            }
            match key_lower.as_str() {
                "left" => {
                    let len = self.input_value(&field_id).chars().count();
                    let mut cursor = self.input_cursors.get(&field_id).copied().unwrap_or(len);
                    move_cursor_left(&mut cursor, len, &mut sel_all);
                    self.input_cursors.insert(field_id.clone(), cursor);
                    set_input_cursor(&field_id, Some(cursor));
                    self.input_selected_all = None;
                    cx.notify();
                    cx.stop_propagation();
                }
                "right" => {
                    let len = self.input_value(&field_id).chars().count();
                    let mut cursor = self.input_cursors.get(&field_id).copied().unwrap_or(len);
                    move_cursor_right(&mut cursor, len, &mut sel_all);
                    self.input_cursors.insert(field_id.clone(), cursor);
                    set_input_cursor(&field_id, Some(cursor));
                    self.input_selected_all = None;
                    cx.notify();
                    cx.stop_propagation();
                }
                "home" => {
                    let mut cursor = self.input_cursor(&field_id);
                    move_cursor_home(&mut cursor, &mut sel_all);
                    self.input_cursors.insert(field_id.clone(), cursor);
                    set_input_cursor(&field_id, Some(cursor));
                    self.input_selected_all = None;
                    cx.notify();
                    cx.stop_propagation();
                }
                "end" => {
                    let len = self.input_value(&field_id).chars().count();
                    let mut cursor = self.input_cursor(&field_id);
                    move_cursor_end(&mut cursor, len, &mut sel_all);
                    self.input_cursors.insert(field_id.clone(), cursor);
                    set_input_cursor(&field_id, Some(cursor));
                    self.input_selected_all = None;
                    cx.notify();
                    cx.stop_propagation();
                }
                "backspace" => {
                    if let Some(val) = self.input_values.get_mut(&field_id) {
                        let mut cursor = self
                            .input_cursors
                            .get(&field_id)
                            .copied()
                            .unwrap_or_else(|| val.chars().count());
                        let changed = delete_before_cursor(val, &mut cursor, &mut sel_all);
                        self.input_cursors.insert(field_id.clone(), cursor);
                        set_input_cursor(&field_id, Some(cursor));
                        self.input_selected_all = None;
                        if changed {
                            self.input_errors.remove(&field_id);
                            if self.command_palette_open {
                                self.command_palette_selected = 0;
                                self.schedule_palette_file_search(cx);
                            }
                        }
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
                "delete" => {
                    if let Some(val) = self.input_values.get_mut(&field_id) {
                        let mut cursor = self
                            .input_cursors
                            .get(&field_id)
                            .copied()
                            .unwrap_or_else(|| val.chars().count());
                        let changed = delete_at_cursor(val, &mut cursor, &mut sel_all);
                        self.input_cursors.insert(field_id.clone(), cursor);
                        set_input_cursor(&field_id, Some(cursor));
                        self.input_selected_all = None;
                        if changed {
                            self.input_errors.remove(&field_id);
                            if self.command_palette_open {
                                self.command_palette_selected = 0;
                                self.schedule_palette_file_search(cx);
                            }
                        }
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
                "enter" => {
                    if multiline {
                        let entry = self.input_values.entry(field_id.clone()).or_default();
                        let mut cursor = self
                            .input_cursors
                            .get(&field_id)
                            .copied()
                            .unwrap_or_else(|| entry.chars().count());
                        insert_text_at_cursor(
                            entry,
                            &mut cursor,
                            &mut sel_all,
                            "\n",
                            max_chars,
                            true,
                        );
                        self.input_cursors.insert(field_id.clone(), cursor);
                        set_input_cursor(&field_id, Some(cursor));
                        self.input_selected_all = None;
                    } else if field_id == "settings.exclusion" {
                        let rule = self.input_value("settings.exclusion").to_string();
                        if self.add_exclusion_rule(rule, cx) {
                            self.clear_input("settings.exclusion", cx);
                        }
                    } else if field_id == "compress.folder" {
                        let folder = self.input_value("compress.folder").to_string();
                        self.trigger_compress_preview(folder, cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                }
                "space" if !ks.modifiers.control && !ks.modifiers.alt => {
                    let entry = self.input_values.entry(field_id.clone()).or_default();
                    let mut cursor = self
                        .input_cursors
                        .get(&field_id)
                        .copied()
                        .unwrap_or_else(|| entry.chars().count());
                    let changed = insert_text_at_cursor(
                        entry,
                        &mut cursor,
                        &mut sel_all,
                        " ",
                        max_chars,
                        multiline,
                    );
                    self.input_cursors.insert(field_id.clone(), cursor);
                    set_input_cursor(&field_id, Some(cursor));
                    self.input_selected_all = None;
                    if changed {
                        self.input_errors.remove(&field_id);
                        if self.command_palette_open {
                            self.command_palette_selected = 0;
                            self.schedule_palette_file_search(cx);
                        }
                    }
                    cx.notify();
                    cx.stop_propagation();
                }
                _ => {
                    if let Some(ch) = &ks.key_char {
                        if should_accept_text_input_char(ks.modifiers.control, ks.modifiers.alt, ch)
                        {
                            let entry = self.input_values.entry(field_id.clone()).or_default();
                            let mut cursor = self
                                .input_cursors
                                .get(&field_id)
                                .copied()
                                .unwrap_or_else(|| entry.chars().count());
                            let changed = insert_text_at_cursor(
                                entry,
                                &mut cursor,
                                &mut sel_all,
                                ch,
                                max_chars,
                                multiline,
                            );
                            self.input_cursors.insert(field_id.clone(), cursor);
                            set_input_cursor(&field_id, Some(cursor));
                            self.input_selected_all = None;
                            if changed {
                                self.input_errors.remove(&field_id);
                                if self.command_palette_open {
                                    self.command_palette_selected = 0;
                                    self.schedule_palette_file_search(cx);
                                }
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }
                }
            }
        } else if self.active_tab == NavTab::Storage
            && !self.any_modal_open()
            && current_chrome_focus().is_none()
        {
            if key_lower == "backspace" && !ks.modifiers.control && !ks.modifiers.alt {
                self.drill_storage_up(cx);
                cx.stop_propagation();
            } else if !self.storage_view_table && !ks.modifiers.control && !ks.modifiers.alt {
                match key_lower.as_str() {
                    "right" | "down" => {
                        self.step_treemap_selection(1, cx);
                        cx.stop_propagation();
                    }
                    "left" | "up" => {
                        self.step_treemap_selection(-1, cx);
                        cx.stop_propagation();
                    }
                    "enter" => {
                        self.activate_selected_treemap_tile(cx);
                        cx.stop_propagation();
                    }
                    "+" | "=" => {
                        self.zoom_treemap(true, cx);
                        cx.stop_propagation();
                    }
                    "-" | "_" => {
                        self.zoom_treemap(false, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn step_focus(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.any_modal_open() {
            return;
        }
        if self.active_input.take().is_some() {
            self.input_selected_all = None;
        }
        let _ = step_chrome_focus(self.advanced_mode, forward);
        cx.notify();
    }

    pub fn activate_chrome_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.any_modal_open() {
            return;
        }
        let Some(target) = current_chrome_focus() else {
            return;
        };
        match target {
            ChromeFocusTarget::NavTab(tab) => self.set_tab(tab, cx),
            ChromeFocusTarget::TopbarDriveFocus => {
                let drives: Vec<String> = self
                    .snapshot
                    .drives
                    .iter()
                    .map(|d| d.root.clone())
                    .collect();
                if drives.is_empty() {
                    self.set_focused_drive(None, cx);
                } else {
                    let next = match &self.focused_drive {
                        None => Some(drives[0].clone()),
                        Some(cur) => {
                            let idx = drives
                                .iter()
                                .position(|d| d.eq_ignore_ascii_case(cur))
                                .unwrap_or(0);
                            if idx + 1 < drives.len() {
                                Some(drives[idx + 1].clone())
                            } else {
                                None
                            }
                        }
                    };
                    self.set_focused_drive(next, cx);
                }
            }
            ChromeFocusTarget::TopbarPalette => self.open_command_palette(window, cx),
            ChromeFocusTarget::TopbarDarkToggle => self.toggle_dark_mode(cx),
            ChromeFocusTarget::TopbarHighContrast => self.toggle_high_contrast(cx),
            ChromeFocusTarget::TopbarLangMenu => {
                self.lang_menu_open = !self.lang_menu_open;
                cx.notify();
            }
            ChromeFocusTarget::TopbarScan => {
                if self.busy_label.is_none() {
                    self.trigger_storage_scan(cx);
                }
            }
        }
    }

    // --- Navigation, Mode, Language & Theme controls ---

    pub fn set_tab(&mut self, tab: NavTab, cx: &mut Context<Self>) {
        match resolve_tab_transition(self.advanced_mode, tab) {
            TabTransition::SimpleSettingsInHistory => {
                self.active_tab = NavTab::History;
                self.history_sub_tab = 2;
                self.lang_menu_open = false;
                cx.notify();
                return;
            }
            TabTransition::AutoSwitchToAdvanced(target) => {
                self.advanced_mode = true;
                if self.history_sub_tab == 2 {
                    self.history_sub_tab = 0;
                }
                let prev_settings = self.snapshot.settings.clone();
                let mut next_settings = prev_settings.clone();
                next_settings.advanced_mode = true;
                let prev_prefs = self.snapshot.ui_prefs.clone();
                let mut prefs = prev_prefs.clone();
                prefs.advanced_mode = true;
                self.snapshot.settings = next_settings.clone();
                self.snapshot.ui_prefs = prefs.clone();
                self.persist_settings_and_prefs_async(
                    prev_settings,
                    next_settings,
                    prev_prefs,
                    prefs,
                    cx,
                );
                let tab_name = target.label_for(self.lang, true).to_string();
                let msg = t_fmt(
                    self.lang,
                    "toast.switchedAdvancedForTab",
                    &[("tab", tab_name)],
                );
                self.push_toast(ToastVariant::Success, msg, cx);
            }
            TabTransition::Navigate(_) => {}
        }
        self.active_tab = tab;
        self.lang_menu_open = false;
        if tab == NavTab::AppsStartup {
            if self.startup_overview.is_none() {
                self.refresh_startup_overview(cx);
            }
            if self.sentinel_status.is_none() {
                self.refresh_sentinel_status(cx);
            }
        }
        if tab == NavTab::SecurityPrivacy && self.privacy_blueprints.is_empty() {
            self.refresh_privacy_blueprints(cx);
        }
        if tab == NavTab::History && self.history_sub_tab == 3 && self.quarantine_listing.is_none()
        {
            self.refresh_quarantine_and_reboot(cx);
        }
        if tab == NavTab::Duplicates {
            let paths: Vec<String> = self
                .perceptual_groups
                .iter()
                .flat_map(|g| g.items.iter().map(|it| it.path.clone()))
                .chain(
                    self.snapshot
                        .duplicate_groups
                        .iter()
                        .filter(|g| self.dup_expanded_groups.contains(&g.hash))
                        .flat_map(|g| g.files.iter().map(|f| f.path.clone())),
                )
                .take(32)
                .collect();
            if !paths.is_empty() {
                self.request_thumbnails(paths, cx);
            }
        }
        cx.notify();
    }

    pub fn set_advanced_mode(&mut self, advanced: bool, cx: &mut Context<Self>) {
        let prev_settings = self.snapshot.settings.clone();
        let mut next_settings = prev_settings.clone();
        next_settings.advanced_mode = advanced;
        let prev_prefs = self.snapshot.ui_prefs.clone();
        let mut prefs = prev_prefs.clone();
        prefs.advanced_mode = advanced;
        self.snapshot.settings = next_settings.clone();
        self.snapshot.ui_prefs = prefs.clone();
        self.advanced_mode = advanced;
        if !advanced && !NavTab::SIMPLE_MODE_TABS.contains(&self.active_tab) {
            if self.active_tab == NavTab::Settings {
                self.active_tab = NavTab::History;
                self.history_sub_tab = 2;
            } else {
                self.active_tab = NavTab::Overview;
            }
        } else if advanced && self.history_sub_tab == 2 {
            self.history_sub_tab = 0;
        }
        self.persist_settings_and_prefs_async(
            prev_settings,
            next_settings,
            prev_prefs,
            prefs,
            cx,
        );
        let msg = if advanced {
            t(self.lang, "toast.modeAdvanced")
        } else {
            t(self.lang, "toast.modeSimple")
        };
        self.push_toast(ToastVariant::Success, msg, cx);
        cx.notify();
    }

    pub fn set_lang(&mut self, lang: Lang, cx: &mut Context<Self>) {
        self.lang_menu_open = false;
        let prev_lang = self.lang;
        let prev_prefs = self.snapshot.ui_prefs.clone();
        let mut prefs = prev_prefs.clone();
        prefs.lang = lang.code().to_string();
        self.lang = lang;
        self.snapshot.ui_prefs = prefs.clone();
        let rev = self.latest_prefs_rev.fetch_add(1, Ordering::AcqRel) + 1;
        let latest_rev = self.latest_prefs_rev.clone();
        let data_dir = self.config.data_dir.clone();
        let io_lock = self.persist_io_lock.clone();
        let code = lang.code().to_string();
        let prev_p_bg = prev_prefs.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let _guard = io_lock.lock().unwrap_or_else(|e| e.into_inner());
                        if latest_rev.load(Ordering::Acquire) != rev {
                            return Ok(None);
                        }
                        let saved = save_ui_prefs(&data_dir, &prefs)?;
                        if let Err(e) = save_persisted_lang_code(&data_dir, &code) {
                            let _ = save_ui_prefs(&data_dir, &prev_p_bg);
                            return Err(e);
                        }
                        Ok::<Option<UiPrefs>, String>(Some(saved))
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.latest_prefs_rev.load(Ordering::Acquire) != rev {
                    return;
                }
                match res {
                    Ok(Ok(Some(saved))) => app.snapshot.ui_prefs = saved,
                    Ok(Ok(None)) => return,
                    Ok(Err(e)) => {
                        app.lang = prev_lang;
                        app.snapshot.ui_prefs = prev_prefs;
                        app.push_toast(ToastVariant::Error, e, cx);
                    }
                    Err(p) => {
                        app.lang = prev_lang;
                        app.snapshot.ui_prefs = prev_prefs;
                        app.push_toast(ToastVariant::Error, format_panic_payload(p), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        let msg = t_fmt(
            lang,
            "toast.langChanged",
            &[("lang", lang.label().to_string())],
        );
        self.push_toast(ToastVariant::Success, msg, cx);
        cx.notify();
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        let prev_prefs = self.snapshot.ui_prefs.clone();
        let mut prefs = prev_prefs.clone();
        prefs.theme_mode = mode.as_str().to_string();
        self.theme_mode = mode;
        self.snapshot.ui_prefs = prefs.clone();
        self.save_ui_prefs_async(prev_prefs, prefs, cx);
        let msg = match mode {
            ThemeMode::Dark => t(self.lang, "toast.darkEnabled").to_string(),
            ThemeMode::Light => t(self.lang, "toast.lightEnabled").to_string(),
            ThemeMode::System => format!("Theme mode: {}", mode.label()),
        };
        self.push_toast(ToastVariant::Success, msg, cx);
        cx.notify();
    }

    pub fn toggle_dark_mode(&mut self, cx: &mut Context<Self>) {
        let next = if self.palette().is_dark && !self.high_contrast {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        let prev_st = self.snapshot.settings.clone();
        let mut st = prev_st.clone();
        st.high_contrast = false;
        self.high_contrast = false;
        self.has_explicit_hc_pref = true;
        self.snapshot.settings = st.clone();
        self.persist_settings_async(prev_st, st, cx);
        self.set_theme_mode(next, cx);
    }

    pub fn toggle_high_contrast(&mut self, cx: &mut Context<Self>) {
        let next_hc = !self.high_contrast;
        let prev_st = self.snapshot.settings.clone();
        let mut st = prev_st.clone();
        st.high_contrast = next_hc;
        self.high_contrast = next_hc;
        self.has_explicit_hc_pref = true;
        self.snapshot.settings = st.clone();
        self.persist_settings_async(prev_st, st, cx);
        let msg = if self.high_contrast {
            t(self.lang, "toast.hcEnabled")
        } else {
            t(self.lang, "toast.hcDisabled")
        };
        self.push_toast(ToastVariant::Success, msg, cx);
        cx.notify();
    }

    pub fn set_chart_palette(&mut self, palette: ChartPaletteId, cx: &mut Context<Self>) {
        let prev_st = self.snapshot.settings.clone();
        let mut st = prev_st.clone();
        st.chart_palette = Some(palette.as_str().to_string());
        self.chart_palette = palette;
        self.snapshot.settings = st.clone();
        self.persist_settings_async(prev_st, st, cx);
        self.push_toast(
            ToastVariant::Success,
            format!("Chart palette: {}", palette.label()),
            cx,
        );
        cx.notify();
    }

    pub fn set_font_scale(&mut self, scale: u16, cx: &mut Context<Self>) {
        let prev_st = self.snapshot.settings.clone();
        let mut next = prev_st.clone();
        let clamped = scale.clamp(90, 150);
        next.font_scale = clamped;
        self.snapshot.settings = next.clone();
        self.persist_settings_async(prev_st, next, cx);
        self.push_toast(
            ToastVariant::Success,
            format!("Font scale saved ({clamped}%)."),
            cx,
        );
        cx.notify();
    }

    pub fn adjust_font_scale(&mut self, delta: i16, cx: &mut Context<Self>) {
        let updated = (self.snapshot.settings.font_scale as i16 + delta).clamp(90, 150) as u16;
        self.set_font_scale(updated, cx);
    }

    // --- Command Palette ---

    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command_palette_open = true;
        self.command_palette_selected = 0;
        self.palette_file_results.clear();
        self.palette_searching = false;
        self.palette_search_seq = self.palette_search_seq.wrapping_add(1);
        self.input_values.remove("palette.query");
        self.active_input = Some("palette.query".to_string());
        self.lang_menu_open = false;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    pub fn close_command_palette(&mut self, cx: &mut Context<Self>) {
        self.command_palette_open = false;
        self.palette_file_results.clear();
        self.palette_searching = false;
        self.palette_search_seq = self.palette_search_seq.wrapping_add(1);
        if self.active_input.as_deref() == Some("palette.query") {
            self.active_input = None;
        }
        cx.notify();
    }

    pub fn rebuild_search_index_async(&mut self, cx: &mut Context<Self>) {
        self.search_index_generation = self.search_index_generation.wrapping_add(1);
        let gen = self.search_index_generation;
        let data_dir = self.config.data_dir.clone();
        // B11: O(1) Arc clone of fallback inputs precomputed on the background snapshot loader thread.
        let inputs = Arc::clone(&self.snapshot.search_fallback_inputs);
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        Arc::new(build_local_search_index_from_inputs(&data_dir, &inputs))
                    }))
                })
                .await;
            let _ = this.update(cx, |app, _cx| {
                if app.search_index_generation != gen {
                    return;
                }
                if let Ok(idx) = outcome {
                    app.search_index = Some(idx);
                }
            });
        })
        .detach();
    }

    pub fn schedule_palette_file_search(&mut self, cx: &mut Context<Self>) {
        self.palette_search_seq = self.palette_search_seq.wrapping_add(1);
        let seq = self.palette_search_seq;
        let raw = self.input_value("palette.query").trim().to_string();
        let should_search = raw.chars().count() >= 2 || raw.contains(':') || raw.contains("*.");
        if !should_search {
            self.palette_file_results.clear();
            self.palette_searching = false;
            return;
        }
        let Some(index) = self.search_index.clone() else {
            self.palette_file_results.clear();
            self.palette_searching = false;
            return;
        };
        self.palette_searching = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;
            let still_current = this
                .read_with(cx, |app, _| {
                    app.palette_search_seq == seq && app.command_palette_open
                })
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let page = cx
                .background_executor()
                .spawn(async move {
                    SearchQuery::parse(&raw, "")
                        .ok()
                        .map(|q| index.search(&q, 0, 12).items)
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.palette_search_seq != seq || !app.command_palette_open {
                    return;
                }
                app.palette_searching = false;
                app.palette_file_results = page;
                let max_idx = filtered_palette_commands(app).len().saturating_sub(1);
                app.command_palette_selected = app.command_palette_selected.min(max_idx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn execute_palette_action(&mut self, action: PaletteAction, cx: &mut Context<Self>) {
        self.close_command_palette(cx);
        match action {
            PaletteAction::Navigate(tab) => {
                if !self.advanced_mode && !NavTab::SIMPLE_MODE_TABS.contains(&tab) {
                    if tab == NavTab::Settings {
                        self.set_tab(NavTab::Settings, cx);
                        return;
                    }
                    self.set_advanced_mode(true, cx);
                }
                self.set_tab(tab, cx);
            }
            PaletteAction::ToggleMode => self.set_advanced_mode(!self.advanced_mode, cx),
            PaletteAction::RescanStorage => self.trigger_storage_scan(cx),
            PaletteAction::ToggleDark => self.toggle_dark_mode(cx),
            PaletteAction::ToggleHighContrast => self.toggle_high_contrast(cx),
            PaletteAction::SetLang(lang) => self.set_lang(lang, cx),
            PaletteAction::InspectPath(path) => self.open_inspector(path, cx),
            PaletteAction::FocusStorageDir(path) => self.focus_storage_path(path, cx),
        }
    }

    // --- Bounded Thumbnail Loader (#146) ---

    pub fn request_thumbnails(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        for path in paths {
            if self.thumbnail_cache.should_request(&path) {
                self.spawn_thumbnail_load(path, cx);
            } else {
                self.thumbnail_cache.enqueue(path);
            }
        }
    }

    fn spawn_thumbnail_load(&mut self, path: String, cx: &mut Context<Self>) {
        self.thumbnail_cache.inflight.insert(path.clone());
        let key = path.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| load_thumbnail_render_image(&path)))
                        .ok()
                        .flatten()
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.thumbnail_cache.inflight.remove(&key);
                match loaded {
                    Some(img) => app.thumbnail_cache.insert(key, img),
                    None => {
                        app.thumbnail_cache.failed.insert(key);
                    }
                }
                while app.thumbnail_cache.inflight.len()
                    < crate::backend::thumbnails::THUMBNAIL_MAX_INFLIGHT
                {
                    let Some(next) = app.thumbnail_cache.pop_pending() else {
                        break;
                    };
                    app.spawn_thumbnail_load(next, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Confirmation Gates (#143) ---

    pub fn open_startup_confirm(&mut self, pending: PendingStartupToggle, cx: &mut Context<Self>) {
        self.pending_startup_toggle = Some(pending);
        cx.notify();
    }

    pub fn close_startup_confirm(&mut self, cx: &mut Context<Self>) {
        self.pending_startup_toggle = None;
        cx.notify();
    }

    pub fn confirm_startup_toggle(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_startup_toggle.take() else {
            return;
        };
        self.trigger_startup_toggle(pending.scope, pending.name, pending.next_enable, cx);
    }

    pub fn open_compress_confirm(&mut self, cx: &mut Context<Self>) {
        if self.compress_preview.is_some() {
            self.compress_confirm_open = true;
            cx.notify();
        }
    }

    pub fn close_compress_confirm(&mut self, cx: &mut Context<Self>) {
        self.compress_confirm_open = false;
        cx.notify();
    }

    pub fn confirm_compress_execute(&mut self, cx: &mut Context<Self>) {
        self.compress_confirm_open = false;
        if let Some(prev) = self.compress_preview.as_ref() {
            let folder = prev.canonical_path.clone();
            self.trigger_compress_execute(folder, cx);
        } else {
            cx.notify();
        }
    }

    // --- Clipboard & Explorer & Favorites ---

    pub fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.push_toast(
            ToastVariant::Success,
            t(self.lang, "toast.copiedClipboard"),
            cx,
        );
        cx.notify();
    }

    /// Copies text to clipboard and flashes a timed `✓` swap state for `key` (1.8s, #8).
    pub fn copy_text_for(&mut self, key: &str, text: String, cx: &mut Context<Self>) {
        self.copied_flash_seq = self.copied_flash_seq.wrapping_add(1);
        let seq = self.copied_flash_seq;
        self.copied_flash_key = Some(key.to_string());
        self.copy_text(text, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.copied_flash_seq == seq {
                    app.copied_flash_key = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_path_in_explorer(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Err(err) = open_in_explorer(path) {
            self.push_toast(ToastVariant::Error, err, cx);
            cx.notify();
        }
    }

    pub fn toggle_favorite(&mut self, path: String, cx: &mut Context<Self>) {
        let prev_prefs = self.snapshot.ui_prefs.clone();
        let mut prefs = prev_prefs.clone();
        if let Some(pos) = prefs
            .favorites
            .iter()
            .position(|p| p.eq_ignore_ascii_case(&path))
        {
            prefs.favorites.remove(pos);
        } else {
            prefs.favorites.push(path);
        }
        self.snapshot.ui_prefs = prefs.clone();
        self.save_ui_prefs_async(prev_prefs, prefs, cx);
        cx.notify();
    }

    pub fn is_favorite(&self, path: &str) -> bool {
        self.snapshot
            .ui_prefs
            .favorites
            .iter()
            .any(|p| p.eq_ignore_ascii_case(path))
    }

    // --- Inspector Drawer ---

    pub fn open_inspector(&mut self, path: String, cx: &mut Context<Self>) {
        self.inspector_request_id = self.inspector_request_id.wrapping_add(1);
        let req_id = self.inspector_request_id;
        self.inspector_path = Some(path.clone());
        self.inspector_loading = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { catch_unwind(AssertUnwindSafe(|| inspect_live_path(&path))) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.inspector_request_id != req_id || app.inspector_path.is_none() {
                    return;
                }
                app.inspector_loading = false;
                match outcome {
                    Ok(info) => app.inspector_data = Some(info),
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector_request_id = self.inspector_request_id.wrapping_add(1);
        self.inspector_path = None;
        self.inspector_data = None;
        self.inspector_loading = false;
        cx.notify();
    }

    // --- Storage Navigation & What Grew ---

    pub fn set_focused_drive(&mut self, drive: Option<String>, cx: &mut Context<Self>) {
        self.focused_drive = drive.clone();
        self.storage_drill_path = drive;
        self.storage_live_children = None;
        self.treemap_hovered_idx = None;
        self.treemap_selected_idx = 0;
        cx.notify();
    }

    pub fn focus_storage_path(&mut self, path: String, cx: &mut Context<Self>) {
        let clean = path.trim().trim_end_matches("\\.").to_string();
        if let Some(drv) = extract_windows_drive_root(&clean) {
            self.focused_drive = Some(drv);
        }
        self.storage_drill_path = Some(clean.clone());
        self.inspected_folder_path = Some(clean.clone());
        self.treemap_hovered_idx = None;
        self.treemap_selected_idx = 0;
        self.active_tab = NavTab::Storage;
        // Load live children fallback in background for deep folders beyond depth-4 tree
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { catch_unwind(AssertUnwindSafe(|| inspect_live_path(&clean))) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Ok(info) = outcome {
                    if app.storage_drill_path.as_deref() == Some(info.path.as_str()) {
                        app.storage_live_children = Some(info);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn drill_storage_up(&mut self, cx: &mut Context<Self>) {
        if let Some(current) = &self.storage_drill_path {
            let p = Path::new(current);
            if let Some(parent) = p.parent() {
                let parent_str = parent.to_string_lossy().to_string();
                if !parent_str.is_empty() && parent_str != *current {
                    self.focus_storage_path(parent_str, cx);
                    return;
                }
            }
            self.storage_drill_path = None;
            self.storage_live_children = None;
            self.treemap_selected_idx = 0;
            cx.notify();
        }
    }

    pub fn step_treemap_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let (_, entries) = resolve_current_entries(self);
        let h = treemap_layout_height(self.treemap_zoom_pct);
        let lang = self.lang;
        let tiles = aggregate_and_layout_treemap(&entries, 1000.0, h, |n| {
            t_fmt(lang, "storage.otherBucket", &[("count", n.to_string())])
        });
        if !tiles.is_empty() {
            self.treemap_selected_idx =
                step_treemap_index(self.treemap_selected_idx, tiles.len(), delta);
            self.treemap_hovered_idx = None;
            cx.notify();
        }
    }

    pub fn activate_selected_treemap_tile(&mut self, cx: &mut Context<Self>) {
        let (_, entries) = resolve_current_entries(self);
        let h = treemap_layout_height(self.treemap_zoom_pct);
        let lang = self.lang;
        let tiles = aggregate_and_layout_treemap(&entries, 1000.0, h, |n| {
            t_fmt(lang, "storage.otherBucket", &[("count", n.to_string())])
        });
        if let Some(tile) = tiles.get(self.treemap_selected_idx.min(tiles.len().saturating_sub(1)))
        {
            match resolve_treemap_enter_action(tile) {
                TreemapEnterAction::DrillDir(path) => self.focus_storage_path(path, cx),
                TreemapEnterAction::InspectFile(path) => self.open_inspector(path, cx),
                TreemapEnterAction::None => {}
            }
        }
    }

    pub fn zoom_treemap(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        self.treemap_zoom_pct = step_treemap_zoom(self.treemap_zoom_pct, zoom_in);
        cx.notify();
    }

    pub fn reset_treemap_zoom(&mut self, cx: &mut Context<Self>) {
        self.treemap_zoom_pct = 100;
        cx.notify();
    }

    pub fn refresh_what_grew(&mut self, baseline: DiffBaseline, cx: &mut Context<Self>) {
        self.what_grew_baseline = baseline;
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| load_snapshot_diff(&data_dir, baseline)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Ok(diff) = outcome {
                    app.what_grew_diff = Some(diff);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn clear_stale_selections_on_reload(&mut self) {
        self.selected_storage_paths.clear();
        self.selected_dup_paths.clear();
        self.selected_file_paths.clear();
        self.selected_forgotten_paths.clear();
        self.selected_perceptual_paths.clear();
        self.selected_leftover_paths.clear();
        self.planner_selected_actions.clear();
        self.input_values.remove("planner._touched");
        self.files_live_status.clear();
        self.pending_preview = None;
        self.inspected_folder_path = None;
    }

    pub fn inspect_storage_folder(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.inspected_folder_path = path;
        cx.notify();
    }

    pub fn toggle_cleaner_category_expanded(&mut self, cleaner: &str, cx: &mut Context<Self>) {
        if !self.cleaners_expanded_cats.remove(cleaner) {
            self.cleaners_expanded_cats.insert(cleaner.to_string());
        }
        cx.notify();
    }

    pub fn toggle_history_session_expanded(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if !self.history_expanded_sessions.remove(session_id) {
            self.history_expanded_sessions
                .insert(session_id.to_string());
        }
        cx.notify();
    }

    // --- Snapshot Reload & Scans (with cancellation) ---

    pub fn cancel_active_scan(&mut self, cx: &mut Context<Self>) {
        if !self.active_scan_cancellable {
            return;
        }
        self.scan_cancel_flag.store(true, Ordering::Release);
        self.scan_live_log = Some("Cancellation requested — stopping scan...".into());
        self.push_toast(
            ToastVariant::Warning,
            t(self.lang, "toast.scanCancelled"),
            cx,
        );
        cx.notify();
    }

    pub fn reload_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Refreshing ATLAS data...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        let ipc_pipe = self.config.ipc_pipe.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let snap =
                            load_snapshot(&data_dir, server_url.as_deref(), ipc_pipe.as_deref());
                        let diff = load_snapshot_diff(&data_dir, DiffBaseline::LastScan);
                        let adv = load_advanced_json_bundle(&data_dir);
                        let story = p5_space_story(&data_dir);
                        (snap, diff, adv, story)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok((fresh, diff, adv, story)) => {
                        app.space_story = Some(story);
                        app.apply_loaded_snapshot(fresh, None);
                        app.what_grew_diff = Some(diff);
                        app.apply_advanced_json_bundle(adv);
                        app.clear_stale_selections_on_reload();
                        app.rebuild_search_index_async(cx);
                        let msg = t(app.lang, "toast.reloaded");
                        app.push_toast(ToastVariant::Success, msg, cx);
                    }
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_storage_scan(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.scan_cancel_flag.store(false, Ordering::Release);
        self.active_scan_cancellable = true;
        self.busy_label = Some("Running native Rust storage scan...".into());
        self.scan_live_log = Some("Indexing local volumes...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        let ipc_pipe = self.config.ipc_pipe.clone();
        let cancel = self.scan_cancel_flag.clone();
        let baseline = self.what_grew_baseline;
        let log_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let done_flag = Arc::new(AtomicBool::new(false));
        let log_bg = log_slot.clone();
        let log_ui = log_slot;
        let done_ui = done_flag.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mut last_seen: Option<String> = None;
            while !done_ui.load(Ordering::Relaxed) {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let latest = log_ui.lock().ok().and_then(|g| g.clone());
                if latest.is_some() && latest != last_seen {
                    last_seen = latest.clone();
                    let _ = this.update(cx, |app, cx| {
                        if app.active_scan_cancellable {
                            app.scan_live_log = latest.map(SharedString::from);
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        let res = run_full_storage_scan_cancellable(&data_dir, &cancel, |line| {
                            if let Ok(mut guard) = log_bg.lock() {
                                *guard = Some(line);
                            }
                        });
                        // A16/A19: only publish a new snapshot generation when the scan succeeded;
                        // preserve the previous valid generation on failure/cancellation.
                        let refreshed = if res.is_ok() {
                            let snap = load_snapshot(
                                &data_dir,
                                server_url.as_deref(),
                                ipc_pipe.as_deref(),
                            );
                            let diff = load_snapshot_diff(&data_dir, baseline);
                            let adv = load_advanced_json_bundle(&data_dir);
                            let story = p5_space_story(&data_dir);
                            Some((snap, diff, adv, story))
                        } else {
                            None
                        };
                        (res, refreshed)
                    }));
                    done_flag.store(true, Ordering::Relaxed);
                    result
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.active_scan_cancellable = false;
                app.busy_label = None;
                app.scan_live_log = None;
                match outcome {
                    Ok((res, refreshed)) => {
                        if let Some((snap, diff, adv, story)) = refreshed {
                            app.space_story = Some(story);
                            app.apply_loaded_snapshot(snap, None);
                            app.what_grew_diff = Some(diff);
                            app.apply_advanced_json_bundle(adv);
                            app.clear_stale_selections_on_reload();
                            app.rebuild_search_index_async(cx);
                        }
                        match res {
                            Ok(msg) => app.push_toast(ToastVariant::Success, msg, cx),
                            Err(err) => app.push_toast(ToastVariant::Warning, err, cx),
                        }
                    }
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_category_rescan(&mut self, category: &str, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.scan_cancel_flag.store(false, Ordering::Release);
        self.active_scan_cancellable = true;
        let cat = category.to_string();
        self.busy_label = Some(format!("Running {cat} audit...").into());
        self.scan_live_log = Some(format!("Scanning {cat} datasets...").into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        let ipc_pipe = self.config.ipc_pipe.clone();
        let cancel = self.scan_cancel_flag.clone();
        let log_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let done_flag = Arc::new(AtomicBool::new(false));
        let log_bg = log_slot.clone();
        let log_ui = log_slot;
        let done_ui = done_flag.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mut last_seen: Option<String> = None;
            while !done_ui.load(Ordering::Relaxed) {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let latest = log_ui.lock().ok().and_then(|g| g.clone());
                if latest.is_some() && latest != last_seen {
                    last_seen = latest.clone();
                    let _ = this.update(cx, |app, cx| {
                        if app.active_scan_cancellable {
                            app.scan_live_log = latest.map(SharedString::from);
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();

        let baseline = self.what_grew_baseline;
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        let res = run_category_rescan(&data_dir, &cat, &cancel, |line| {
                            if let Ok(mut guard) = log_bg.lock() {
                                *guard = Some(line);
                            }
                        });
                        // A16/A19: unify post-scan refresh across snapshot, diff, advanced panels,
                        // and search index on the same generation; preserve previous generation on error.
                        let refreshed = if res.is_ok() {
                            let snap = load_snapshot(
                                &data_dir,
                                server_url.as_deref(),
                                ipc_pipe.as_deref(),
                            );
                            let diff = load_snapshot_diff(&data_dir, baseline);
                            let adv = load_advanced_json_bundle(&data_dir);
                            let story = p5_space_story(&data_dir);
                            Some((snap, diff, adv, story))
                        } else {
                            None
                        };
                        (res, refreshed)
                    }));
                    done_flag.store(true, Ordering::Relaxed);
                    result
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.active_scan_cancellable = false;
                app.busy_label = None;
                app.scan_live_log = None;
                match outcome {
                    Ok((res, refreshed)) => {
                        if let Some((snap, diff, adv, story)) = refreshed {
                            app.space_story = Some(story);
                            app.apply_loaded_snapshot(snap, None);
                            app.what_grew_diff = Some(diff);
                            app.apply_advanced_json_bundle(adv);
                            app.clear_stale_selections_on_reload();
                            app.rebuild_search_index_async(cx);
                        }
                        match res {
                            Ok(outcome) => {
                                let variant = if outcome.warnings.is_empty() {
                                    ToastVariant::Success
                                } else {
                                    ToastVariant::Warning
                                };
                                app.push_toast(variant, outcome.message, cx);
                            }
                            Err(err) => app.push_toast(ToastVariant::Warning, err, cx),
                        }
                    }
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Cleaners, LZX Compression & Smart Organizer ---

    pub fn trigger_cleaners_scan(&mut self, cx: &mut Context<Self>) {
        let min_age = self.cleaners_min_age_days;
        self.trigger_cleaners_scan_with_age(min_age, cx);
    }

    pub fn trigger_cleaners_scan_with_age(&mut self, min_age_days: u64, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.cleaners_min_age_days = min_age_days;
        self.busy_label = Some("Scanning safe cleaners...".into());
        cx.notify();

        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        run_cleaners_scan_with_age(&data_dir, Some(min_age_days))
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(report)) => {
                        app.cleaners_expanded_cats.clear();
                        app.selected_cleaner_paths = select_visible_cleaner_paths(
                            &report,
                            &app.cleaners_expanded_cats,
                            true,
                        );
                        let summary = format!(
                            "Cleaners scan found {} items ({:.1} MB reclaimable); {} visible safe item(s) preselected.",
                            report.total_items,
                            report.total_cleanable_mb,
                            app.selected_cleaner_paths.len()
                        );
                        app.cleaners_report = Some(report);
                        app.push_toast(ToastVariant::Success, summary, cx);
                    }
                    Ok(Err(err)) => {
                        app.push_toast(ToastVariant::Error, format!("Cleaners scan failed: {err}"), cx);
                    }
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_cleaners_plan_preview(&mut self, category: Option<String>, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Building cleaners plan preview...".into());
        let data_dir = self.config.data_dir.clone();
        let min_age = Some(self.cleaners_min_age_days);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        preview_cleaners_plan(&data_dir, category.as_deref(), min_age)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(preview)) => {
                        app.pending_preview = Some(preview);
                        app.last_recycle_outcome = None;
                        app.recycle_modal_open = true;
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Previews ONLY the cleaner categories and/or redundant live duplicate copies mapped from
    /// the user's currently checked Cleanup Planner actions.
    pub fn open_planner_selected_preview(
        &mut self,
        cleaner_categories: Vec<String>,
        include_duplicates: bool,
        source_label: String,
        cx: &mut Context<Self>,
    ) {
        if self.busy_label.is_some() {
            return;
        }
        let mut extra_paths: Vec<String> = Vec::new();
        if include_duplicates {
            for group in &self.snapshot.duplicate_groups {
                let live_files: Vec<_> = group
                    .files
                    .iter()
                    .filter(|f| self.files_live_status.get(&f.path) != Some(&false))
                    .collect();
                if live_files.len() < 2 {
                    continue;
                }
                let keep_idx = live_files
                    .iter()
                    .position(|f| f.is_recommended_keep)
                    .unwrap_or(0);
                for (idx, f) in live_files.iter().enumerate() {
                    if idx != keep_idx {
                        extra_paths.push(f.path.clone());
                    }
                }
            }
        }
        if cleaner_categories.is_empty() && extra_paths.is_empty() {
            self.push_toast(
                ToastVariant::Warning,
                "Selected planner actions require manual review in Files, Forgotten, or Cleaners (no automatic cleaner paths matched).",
                cx,
            );
            cx.notify();
            return;
        }

        self.busy_label = Some("Building scoped cleanup planner preview...".into());
        let data_dir = self.config.data_dir.clone();
        let min_age = Some(self.cleaners_min_age_days);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        preview_planner_selection(
                            &data_dir,
                            &cleaner_categories,
                            &extra_paths,
                            min_age,
                            &source_label,
                        )
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(preview)) => {
                        app.pending_preview = Some(preview);
                        app.last_recycle_outcome = None;
                        app.recycle_modal_open = true;
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Warning, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_compress_preview(&mut self, folder: String, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        let algo = core_p5().compress_algo;
        self.busy_label = Some(
            format!(
                "Analyzing folder for NTFS {} compression...",
                algo.as_cli_flag()
            )
            .into(),
        );
        let data_dir = self.config.data_dir.clone();
        let min_age = self.compress_min_age_days;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_preview_compress_algo(&data_dir, Path::new(&folder), min_age, algo)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(prev)) => {
                        app.compress_preview = Some(prev);
                        app.compress_result = None;
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_compress_execute(&mut self, folder: String, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        let algo = core_p5().compress_algo;
        self.busy_label =
            Some(format!("Running NTFS {} compact.exe...", algo.as_cli_flag()).into());
        let data_dir = self.config.data_dir.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_execute_compress_algo(
                            &data_dir,
                            Path::new(&folder),
                            algo,
                            false,
                            false,
                            true,
                        )
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(res)) => {
                        let variant = if res.ok {
                            ToastVariant::Success
                        } else {
                            ToastVariant::Error
                        };
                        app.push_toast(variant, res.message.clone(), cx);
                        app.compress_result = Some(res);
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_compress_undo(&mut self, folder: String, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        let algo = core_p5().compress_algo;
        self.busy_label = Some("Decompressing folder (compact.exe /U)...".into());
        let data_dir = self.config.data_dir.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_execute_compress_algo(
                            &data_dir,
                            Path::new(&folder),
                            algo,
                            false,
                            true,
                            true,
                        )
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(res)) => {
                        let variant = if res.ok {
                            ToastVariant::Success
                        } else {
                            ToastVariant::Error
                        };
                        app.push_toast(variant, res.message.clone(), cx);
                        app.compress_result = Some(res);
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn export_organizer_script(&mut self, script: String, cx: &mut Context<Self>) {
        match export_organizer_powershell_script(&self.config.data_dir, &script) {
            Ok(path) => self.push_toast(
                ToastVariant::Success,
                format!("Saved PowerShell organizer script: {}", path.display()),
                cx,
            ),
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    // --- Perceptual Media & Live Verification ---

    pub fn trigger_perceptual_scan(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Scanning perceptual similar media...".into());
        let cfg = PerceptualConfig {
            algorithm: self.perceptual_algo,
            max_distance: self.perceptual_max_distance,
            include_videos: self.perceptual_include_videos,
        };
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| scan_perceptual_media(&[], &cfg)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(groups) => {
                        let n = groups.len();
                        let thumb_paths: Vec<String> = groups
                            .iter()
                            .flat_map(|g| g.items.iter().map(|it| it.path.clone()))
                            .take(24)
                            .collect();
                        app.perceptual_groups = groups;
                        app.selected_perceptual_paths.clear();
                        if !thumb_paths.is_empty() {
                            app.request_thumbnails(thumb_paths, cx);
                        }
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Perceptual scan found {n} similar media group(s)."),
                            cx,
                        );
                    }
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn verify_paths_live(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|p| {
                            let exists = Path::new(&p).exists();
                            (p, exists)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let mut present = 0usize;
                let mut missing = 0usize;
                for (p, ok) in results {
                    if ok {
                        present += 1;
                    } else {
                        missing += 1;
                    }
                    app.files_live_status.insert(p, ok);
                }
                // Enforce keep-at-least-1 live copy across existing duplicate selections
                // after live verification discovers missing copies.
                for group in &app.snapshot.duplicate_groups {
                    if let Some(selected) = app.selected_dup_paths.get_mut(&group.hash) {
                        selected.retain(|p| app.files_live_status.get(p) != Some(&false));
                        let live_copies = group
                            .files
                            .iter()
                            .filter(|f| app.files_live_status.get(&f.path) != Some(&false))
                            .count();
                        if live_copies < 2 {
                            selected.clear();
                        } else if selected.len() >= live_copies {
                            if let Some(keep_path) = group
                                .files
                                .iter()
                                .find(|f| {
                                    app.files_live_status.get(&f.path) != Some(&false)
                                        && f.is_recommended_keep
                                })
                                .or_else(|| {
                                    group.files.iter().find(|f| {
                                        app.files_live_status.get(&f.path) != Some(&false)
                                    })
                                })
                                .map(|f| f.path.clone())
                            {
                                selected.remove(&keep_path);
                            }
                        }
                    }
                }
                app.selected_dup_paths.retain(|_, s| !s.is_empty());
                app.push_toast(
                    ToastVariant::Success,
                    format!("Verified live: {present} present, {missing} missing."),
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    // --- Recycle Preview & Execution (stays open post-execution) ---

    pub fn close_recycle_modal(&mut self, cx: &mut Context<Self>) {
        if self.recycle_executing {
            return;
        }
        self.recycle_modal_open = false;
        self.pending_preview = None;
        self.last_recycle_outcome = None;
        self.recycle_logs_expanded = false;
        cx.notify();
    }

    pub fn open_dry_run_preview(
        &mut self,
        paths: Vec<String>,
        source_label: &str,
        cx: &mut Context<Self>,
    ) {
        if self.busy_label.is_some() {
            self.push_toast(
                ToastVariant::Warning,
                "Another operation is currently in progress. Wait for it to finish before previewing.",
                cx,
            );
            cx.notify();
            return;
        }
        self.busy_label = Some("Building dry-run safety preview...".into());
        let data_dir = self.config.data_dir.clone();
        let label = source_label.to_string();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        preview_recycle_paths(&data_dir, &paths, &label)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(preview)) => {
                        app.pending_preview = Some(preview);
                        app.last_recycle_outcome = None;
                        app.recycle_logs_expanded = false;
                        app.recycle_modal_open = true;
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_duplicate_dry_run(&mut self, group_hash: &str, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            self.push_toast(
                ToastVariant::Warning,
                "Another operation is currently in progress.",
                cx,
            );
            cx.notify();
            return;
        }
        let selected: Vec<String> = self
            .selected_dup_paths
            .get(group_hash)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        if selected.is_empty() {
            self.push_toast(
                ToastVariant::Warning,
                "Select at least one duplicate copy first, or click 'Select Redundant'.",
                cx,
            );
            cx.notify();
            return;
        }
        self.busy_label = Some("Verifying duplicate safety guard...".into());
        let data_dir = self.config.data_dir.clone();
        let hash = group_hash.to_string();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        preview_duplicate_group_recycle(&data_dir, &hash, &selected)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(preview)) => {
                        app.pending_preview = Some(preview);
                        app.last_recycle_outcome = None;
                        app.recycle_modal_open = true;
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_all_duplicates_dry_run(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            self.push_toast(
                ToastVariant::Warning,
                "Another operation is currently in progress.",
                cx,
            );
            cx.notify();
            return;
        }
        self.busy_label = Some("Verifying duplicate selection safety guard...".into());
        let data_dir = self.config.data_dir.clone();
        let exact_selections = self.selected_dup_paths.clone();
        let perceptual_selections = self.selected_perceptual_paths.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        preview_combined_duplicates_recycle(
                            &data_dir,
                            &exact_selections,
                            &perceptual_selections,
                        )
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(preview)) => {
                        app.pending_preview = Some(preview);
                        app.last_recycle_outcome = None;
                        app.recycle_modal_open = true;
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(panic_err) => {
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_pending_recycle(&mut self, cx: &mut Context<Self>) {
        if self.recycle_executing || self.busy_label.is_some() {
            self.push_toast(
                ToastVariant::Warning,
                "Another operation is currently in progress.",
                cx,
            );
            cx.notify();
            return;
        }
        let Some(preview) = self.pending_preview.clone() else {
            return;
        };
        self.recycle_executing = true;
        self.busy_label = Some("Moving approved items to Recycle Bin...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        let ipc_pipe = self.config.ipc_pipe.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let res = execute_recycle_preview_with_report(&data_dir, &preview);
                        let snap =
                            load_snapshot(&data_dir, server_url.as_deref(), ipc_pipe.as_deref());
                        let story = p5_space_story(&data_dir);
                        (res, snap, story)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                app.recycle_executing = false;
                app.pending_preview = None;
                match outcome {
                    Ok((res, snap, story)) => {
                        app.space_story = Some(story);
                        app.snapshot = snap;
                        app.snapshot_generation = app.snapshot_generation.wrapping_add(1);
                        app.rebuild_search_index_async(cx);
                        match res {
                            Ok(exec) => {
                                let recycled_lower: HashSet<String> = exec
                                    .succeeded_paths
                                    .iter()
                                    .map(|p| p.trim().to_ascii_lowercase())
                                    .collect();
                                app.selected_storage_paths.retain(|p| {
                                    !recycled_lower.contains(&p.trim().to_ascii_lowercase())
                                });
                                app.selected_cleaner_paths.retain(|p| {
                                    !recycled_lower.contains(&p.trim().to_ascii_lowercase())
                                });
                                app.selected_file_paths.retain(|p| {
                                    !recycled_lower.contains(&p.trim().to_ascii_lowercase())
                                });
                                app.selected_forgotten_paths.retain(|p| {
                                    !recycled_lower.contains(&p.trim().to_ascii_lowercase())
                                });
                                for paths in app.selected_dup_paths.values_mut() {
                                    paths.retain(|p| {
                                        !recycled_lower.contains(&p.trim().to_ascii_lowercase())
                                    });
                                }
                                app.selected_dup_paths.retain(|_, paths| !paths.is_empty());
                                prune_recycled_media_and_leftovers(
                                    &recycled_lower,
                                    &mut app.selected_perceptual_paths,
                                    &mut app.perceptual_groups,
                                    &mut app.selected_leftover_paths,
                                    &mut app.leftover_scan,
                                );
                                if let Some(report) = app.cleaners_report.as_mut() {
                                    prune_cleaners_report(report, &exec.succeeded_paths);
                                }
                                let variant = if exec.succeeded_count == 0 {
                                    ToastVariant::Error
                                } else if exec.failed_count > 0 || exec.sync_warning.is_some() {
                                    ToastVariant::Warning
                                } else {
                                    ToastVariant::Success
                                };
                                if exec.succeeded_count > 0 {
                                    app.push_toast_with_action(
                                        variant,
                                        exec.summary_message.clone(),
                                        views::primitives::ToastAction::OpenHistory,
                                        cx,
                                    );
                                } else {
                                    app.push_toast(variant, exec.summary_message.clone(), cx);
                                }
                                app.recycle_logs_expanded = exec.failed_count > 0;
                                app.last_recycle_outcome = Some(exec);
                                app.recycle_modal_open = true;
                            }
                            Err(err) => {
                                app.recycle_modal_open = false;
                                app.push_toast(ToastVariant::Error, err, cx);
                            }
                        }
                    }
                    Err(panic_err) => {
                        app.recycle_modal_open = false;
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Restore Confirmation Modal & Undo ---

    pub fn open_restore_session_modal(&mut self, session_id: String, cx: &mut Context<Self>) {
        if let Some(session) = self
            .snapshot
            .history
            .sessions
            .iter()
            .find(|s| s.session_id == session_id)
        {
            let restorable: Vec<_> = session
                .items
                .iter()
                .filter(|it| it.restorable && !it.already_restored)
                .collect();
            let req = PendingRestoreRequest {
                session_id: Some(session_id),
                item_ids: restorable.iter().map(|i| i.item_id.clone()).collect(),
                item_paths: restorable.iter().map(|i| i.original_path.clone()).collect(),
                total_bytes: restorable.iter().map(|i| i.size).sum(),
            };
            self.pending_restore = Some(req);
            self.last_restore_summary = None;
            self.restore_modal_open = true;
            cx.notify();
        }
    }

    pub fn open_restore_item_modal(&mut self, item_id: String, cx: &mut Context<Self>) {
        for session in &self.snapshot.history.sessions {
            if let Some(it) = session.items.iter().find(|i| i.item_id == item_id) {
                self.pending_restore = Some(PendingRestoreRequest {
                    session_id: None,
                    item_ids: vec![it.item_id.clone()],
                    item_paths: vec![it.original_path.clone()],
                    total_bytes: it.size,
                });
                self.last_restore_summary = None;
                self.restore_modal_open = true;
                cx.notify();
                return;
            }
        }
    }

    pub fn close_restore_modal(&mut self, cx: &mut Context<Self>) {
        if self.restore_executing {
            return;
        }
        self.restore_modal_open = false;
        self.pending_restore = None;
        self.last_restore_summary = None;
        cx.notify();
    }

    pub fn confirm_pending_restore(&mut self, cx: &mut Context<Self>) {
        if self.restore_executing || self.busy_label.is_some() {
            return;
        }
        let Some(req) = self.pending_restore.clone() else {
            return;
        };
        self.restore_executing = true;
        self.busy_label = Some("Restoring files from Recycle Bin...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        let ipc_pipe = self.config.ipc_pipe.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let res = if let Some(sid) = req.session_id.as_deref() {
                            undo_session(&data_dir, sid)
                        } else if let Some(iid) = req.item_ids.first() {
                            undo_single_item(&data_dir, iid)
                        } else {
                            Err("No restorable items selected.".to_string())
                        };
                        let snap =
                            load_snapshot(&data_dir, server_url.as_deref(), ipc_pipe.as_deref());
                        let story = p5_space_story(&data_dir);
                        (res, snap, story)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                app.restore_executing = false;
                app.pending_restore = None;
                match outcome {
                    Ok((res, snap, story)) => {
                        app.space_story = Some(story);
                        app.snapshot = snap;
                        app.snapshot_generation = app.snapshot_generation.wrapping_add(1);
                        app.rebuild_search_index_async(cx);
                        match res {
                            Ok(summary) => {
                                let variant = if summary.failed_count > 0 {
                                    ToastVariant::Warning
                                } else {
                                    ToastVariant::Success
                                };
                                app.push_toast(
                                    variant,
                                    format!(
                                        "Undo complete: {} restored, {} failed.",
                                        summary.restored_count, summary.failed_count
                                    ),
                                    cx,
                                );
                                app.last_restore_summary = Some(summary);
                                app.restore_modal_open = true;
                            }
                            Err(e) => {
                                app.restore_modal_open = false;
                                app.push_toast(ToastVariant::Error, e, cx);
                            }
                        }
                    }
                    Err(panic_err) => {
                        app.restore_modal_open = false;
                        app.push_toast(ToastVariant::Error, format_panic_payload(panic_err), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_undo_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        self.open_restore_session_modal(session_id, cx);
    }

    pub fn trigger_undo_item(&mut self, item_id: String, cx: &mut Context<Self>) {
        self.open_restore_item_modal(item_id, cx);
    }

    // --- Duplicate & Selection helpers ---

    pub fn toggle_duplicate_path(
        &mut self,
        group_hash: &str,
        total_copies: usize,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .selected_dup_paths
            .entry(group_hash.to_string())
            .or_default();
        let is_selected = entry.contains(path);
        if !can_select_duplicate_copy(total_copies, entry.len(), is_selected) {
            self.push_toast(
                ToastVariant::Warning,
                "Keep-at-least-one guard: at least one copy in a duplicate group must remain untouched.",
                cx,
            );
            cx.notify();
            return;
        }
        if is_selected {
            entry.remove(path);
        } else {
            entry.insert(path.to_string());
        }
        cx.notify();
    }

    pub fn select_redundant_duplicates(&mut self, group_hash: &str, cx: &mut Context<Self>) {
        if let Some(group) = self
            .snapshot
            .duplicate_groups
            .iter()
            .find(|g| g.hash == group_hash)
        {
            let live_files: Vec<_> = group
                .files
                .iter()
                .filter(|f| self.files_live_status.get(&f.path) != Some(&false))
                .collect();
            if live_files.len() < 2 {
                self.selected_dup_paths.remove(group_hash);
                self.push_toast(
                    ToastVariant::Warning,
                    "Keep-at-least-one guard: fewer than 2 live copies remain in this duplicate group.",
                    cx,
                );
                cx.notify();
                return;
            }
            let keep_idx = live_files
                .iter()
                .position(|f| f.is_recommended_keep)
                .unwrap_or(0);
            let mut set = HashSet::new();
            for (idx, file) in live_files.iter().enumerate() {
                if idx != keep_idx {
                    set.insert(file.path.clone());
                }
            }
            self.selected_dup_paths.insert(group_hash.to_string(), set);
            cx.notify();
        }
    }

    pub fn ignore_duplicate_group(&mut self, group_hash: &str, cx: &mut Context<Self>) {
        match ignore_dup_group(&self.config.data_dir, group_hash) {
            Ok(updated_settings) => {
                self.snapshot.settings = updated_settings;
                self.snapshot
                    .duplicate_groups
                    .retain(|g| !g.hash.eq_ignore_ascii_case(group_hash));
                self.selected_dup_paths.remove(group_hash);
                self.push_toast(
                    ToastVariant::Success,
                    "Duplicate group added to permanent ignore list.",
                    cx,
                );
            }
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn unignore_duplicate_group(&mut self, group_hash: &str, cx: &mut Context<Self>) {
        match unignore_dup_group(&self.config.data_dir, group_hash) {
            Ok(updated_settings) => {
                self.snapshot.settings = updated_settings;
                self.push_toast(
                    ToastVariant::Success,
                    "Duplicate group removed from ignore list. Reload to display.",
                    cx,
                );
            }
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn toggle_cleaner_path(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.selected_cleaner_paths.remove(path) {
            self.selected_cleaner_paths.insert(path.to_string());
        }
        cx.notify();
    }

    pub fn clear_cleaner_selection(&mut self, cx: &mut Context<Self>) {
        self.selected_cleaner_paths.clear();
        cx.notify();
    }

    pub fn select_all_safe_cleaners(&mut self, cx: &mut Context<Self>) {
        self.selected_cleaner_paths.clear();
        if let Some(report) = &self.cleaners_report {
            self.selected_cleaner_paths =
                select_visible_cleaner_paths(report, &self.cleaners_expanded_cats, false);
        }
        cx.notify();
    }

    pub fn toggle_storage_path(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.selected_storage_paths.remove(path) {
            self.selected_storage_paths.insert(path.to_string());
        }
        cx.notify();
    }

    pub fn clear_storage_selection(&mut self, cx: &mut Context<Self>) {
        self.selected_storage_paths.clear();
        cx.notify();
    }

    pub fn select_all_redundant_duplicates(&mut self, cx: &mut Context<Self>) {
        let mut next: HashMap<String, HashSet<String>> = HashMap::new();
        for group in &self.snapshot.duplicate_groups {
            let live_files: Vec<_> = group
                .files
                .iter()
                .filter(|f| self.files_live_status.get(&f.path) != Some(&false))
                .collect();
            if live_files.len() < 2 {
                continue;
            }
            let keep_idx = live_files
                .iter()
                .position(|f| f.is_recommended_keep)
                .unwrap_or(0);
            let mut set = HashSet::new();
            for (idx, file) in live_files.iter().enumerate() {
                if idx != keep_idx {
                    set.insert(file.path.clone());
                }
            }
            if !set.is_empty() {
                next.insert(group.hash.clone(), set);
            }
        }
        self.selected_dup_paths = next;
        cx.notify();
    }

    pub fn clear_duplicate_selections(&mut self, cx: &mut Context<Self>) {
        self.selected_dup_paths.clear();
        self.selected_perceptual_paths.clear();
        cx.notify();
    }

    pub fn total_selected_duplicates(&self) -> (usize, usize) {
        let mut files = 0usize;
        let mut groups = 0usize;
        for set in self.selected_dup_paths.values() {
            if !set.is_empty() {
                files += set.len();
                groups += 1;
            }
        }
        (files, groups)
    }

    // --- Startup Manager & Uninstaller Leftovers ---

    pub fn refresh_startup_overview(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { catch_unwind(AssertUnwindSafe(load_startup_overview)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Ok(ov) = outcome {
                    app.startup_overview = Some(ov);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn trigger_startup_toggle(
        &mut self,
        scope: String,
        name: String,
        enable: bool,
        cx: &mut Context<Self>,
    ) {
        // Optimistic UI update: flip the matching startup entry immediately, rolling back on error.
        let mut prev_enabled: Option<bool> = None;
        if let Some(ov) = self.startup_overview.as_mut() {
            if let Some(entry) = ov
                .entries
                .iter_mut()
                .find(|e| e.scope == scope && e.name == name)
            {
                prev_enabled = Some(entry.enabled);
                entry.enabled = enable;
            }
        }
        cx.notify();

        let data_dir = self.config.data_dir.clone();
        let rollback_scope = scope.clone();
        let rollback_name = name.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let res = toggle_startup_item(&data_dir, &scope, &name, enable);
                        let ov = load_startup_overview();
                        (res, ov)
                    }))
                })
                .await;
            let _ =
                this.update(cx, |app, cx| {
                    match outcome {
                        Ok((Ok(toggle_res), ov)) => {
                            app.startup_overview = Some(ov);
                            let msg = format!(
                                "Startup '{}' {}.",
                                toggle_res.name,
                                if toggle_res.enabled {
                                    "enabled"
                                } else {
                                    "disabled"
                                }
                            );
                            app.last_startup_toggle = Some(toggle_res);
                            app.push_toast(ToastVariant::Success, msg, cx);
                        }
                        Ok((Err(e), ov)) => {
                            app.startup_overview = Some(ov);
                            if let (Some(prev), Some(curr)) =
                                (prev_enabled, app.startup_overview.as_mut())
                            {
                                if let Some(entry) = curr.entries.iter_mut().find(|en| {
                                    en.scope == rollback_scope && en.name == rollback_name
                                }) {
                                    entry.enabled = prev;
                                }
                            }
                            app.push_toast(ToastVariant::Error, e, cx);
                        }
                        Err(p) => {
                            if let (Some(prev), Some(curr)) =
                                (prev_enabled, app.startup_overview.as_mut())
                            {
                                if let Some(entry) = curr.entries.iter_mut().find(|en| {
                                    en.scope == rollback_scope && en.name == rollback_name
                                }) {
                                    entry.enabled = prev;
                                }
                            }
                            app.push_toast(ToastVariant::Error, format_panic_payload(p), cx);
                        }
                    }
                    cx.notify();
                });
        })
        .detach();
    }

    pub fn trigger_startup_undo(&mut self, item_id: String, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let res = undo_startup_item(&data_dir, &item_id);
                        let ov = load_startup_overview();
                        (res, ov)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok((Ok(res), ov)) => {
                        app.startup_overview = Some(ov);
                        app.last_startup_toggle = None;
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Reverted startup state for '{}'.", res.name),
                            cx,
                        );
                    }
                    Ok((Err(e), ov)) => {
                        app.startup_overview = Some(ov);
                        app.push_toast(ToastVariant::Error, e, cx);
                    }
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_launch_uninstall(
        &mut self,
        hive: String,
        subkey: String,
        cx: &mut Context<Self>,
    ) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        launch_uninstaller(&data_dir, &hive, &subkey)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(res)) => {
                        let stripped = if res.stripped_silent_flags.is_empty() {
                            String::new()
                        } else {
                            format!(
                                " (stripped silent flags: {})",
                                res.stripped_silent_flags.join(", ")
                            )
                        };
                        app.push_toast(
                            ToastVariant::Success,
                            format!(
                                "Launched interactive uninstaller for '{}'{stripped}.",
                                res.display_name
                            ),
                            cx,
                        );
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_scan_leftovers(
        &mut self,
        app_name: String,
        publisher: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        scan_leftovers_for_app(&data_dir, &app_name, publisher.as_deref())
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(scan) => {
                        app.selected_leftover_paths.clear();
                        app.push_toast(
                            ToastVariant::Success,
                            format!(
                                "Found {} leftover path(s) and {} registry key(s).",
                                scan.files.len(),
                                scan.registry_keys.len()
                            ),
                            cx,
                        );
                        app.leftover_scan = Some(scan);
                    }
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_scan_orphaned_keys(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| scan_orphaned_registry_keys(None)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(keys) => {
                        let n = keys.len();
                        app.orphaned_reg_keys = keys;
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Found {n} orphaned uninstall registry key(s)."),
                            cx,
                        );
                    }
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_export_reg_backup(
        &mut self,
        hive: String,
        subkey: String,
        cx: &mut Context<Self>,
    ) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        export_reg_key_backup(&data_dir, &hive, &subkey)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(backup)) => {
                        let path = backup.backup_path.clone();
                        app.last_reg_backup = Some(backup);
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Verified .reg backup exported to {path}"),
                            cx,
                        );
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_remove_reg_key(&mut self, hive: String, subkey: String, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        let hive_match = hive.clone();
        let subkey_match = subkey.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        remove_reg_key_with_backup(&data_dir, &hive, &subkey)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(res)) => {
                        app.orphaned_reg_keys
                            .retain(|k| !(k.hive == hive_match && k.subkey == subkey_match));
                        if let Some(scan) = app.leftover_scan.as_mut() {
                            scan.registry_keys
                                .retain(|k| !(k.hive == hive_match && k.subkey == subkey_match));
                        }
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Removed key with .reg backup at {}", res.backup_path),
                            cx,
                        );
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Settings, Exclusions, OS Integrations & Exports ---

    pub fn add_exclusion_rule(&mut self, rule: String, cx: &mut Context<Self>) -> bool {
        let trimmed = match validate_exclusion_rule(&rule, &self.snapshot.settings.exclusions) {
            Ok(valid) => {
                self.input_errors.remove("settings.exclusion");
                valid
            }
            Err(err) => {
                self.input_errors
                    .insert("settings.exclusion".to_string(), err.to_string());
                cx.notify();
                return false;
            }
        };
        let mut next = self.snapshot.settings.clone();
        next.exclusions.push(trimmed.clone());
        let ok = match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => {
                self.snapshot.settings = saved;
                self.confirm_clear_last_exclusion = false;
                self.push_toast(
                    ToastVariant::Success,
                    format!("Added exclusion rule: {trimmed}"),
                    cx,
                );
                true
            }
            Err(e) => {
                self.input_errors
                    .insert("settings.exclusion".to_string(), e.clone());
                self.push_toast(ToastVariant::Error, e, cx);
                false
            }
        };
        cx.notify();
        ok
    }

    pub fn remove_exclusion_rule(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.snapshot.settings.exclusions.len() == 1 && !self.confirm_clear_last_exclusion {
            self.confirm_clear_last_exclusion = true;
            self.push_toast(
                ToastVariant::Warning,
                "Click Remove once more to confirm clearing your final exclusion rule.",
                cx,
            );
            cx.notify();
            return;
        }
        let mut next = self.snapshot.settings.clone();
        if idx < next.exclusions.len() {
            next.exclusions.remove(idx);
        }
        self.confirm_clear_last_exclusion = false;
        match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => {
                self.snapshot.settings = saved;
                self.push_toast(ToastVariant::Success, "Exclusion rule removed.", cx);
            }
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn set_min_project_age(&mut self, days: u64, cx: &mut Context<Self>) {
        let mut next = self.snapshot.settings.clone();
        next.min_project_age_days = days.clamp(1, 3650);
        match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => {
                self.snapshot.settings = saved;
                self.push_toast(
                    ToastVariant::Success,
                    format!(
                        "Min project artifact age saved ({} days).",
                        days.clamp(1, 3650)
                    ),
                    cx,
                );
            }
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn set_tray_alert_threshold(&mut self, gb: u32, cx: &mut Context<Self>) {
        let mut next = self.snapshot.settings.clone();
        next.tray_alert_threshold_gb = gb.clamp(1, 500);
        match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => self.snapshot.settings = saved,
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn set_tray_alert_interval(&mut self, hours: u32, cx: &mut Context<Self>) {
        let mut next = self.snapshot.settings.clone();
        next.tray_alert_interval_hours = hours.clamp(1, 168);
        match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => self.snapshot.settings = saved,
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn toggle_context_menu(&mut self, enable: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        if enable {
                            enable_explorer_context_menu()
                        } else {
                            disable_explorer_context_menu()
                        }
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(status)) => {
                        let state = if status.registered {
                            "registered"
                        } else {
                            "removed"
                        };
                        app.context_menu_status = status;
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Explorer Context Menu (HKCU) {state}."),
                            cx,
                        );
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_growth_check(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        let threshold_gb = self.snapshot.settings.tray_alert_threshold_gb;
        let server_url = self.config.server_url.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        run_growth_check_now(&data_dir, threshold_gb, server_url.as_deref())
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(report) => {
                        let variant = if report.triggered {
                            ToastVariant::Warning
                        } else {
                            ToastVariant::Success
                        };
                        app.push_toast(variant, report.message.clone(), cx);
                        app.last_growth_report = Some(report);
                    }
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_reduced_motion(&mut self, cx: &mut Context<Self>) {
        let mut next = self.snapshot.settings.clone();
        next.reduced_motion = !next.reduced_motion;
        match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => {
                let state = if saved.reduced_motion { "ON" } else { "OFF" };
                self.snapshot.settings = saved;
                self.push_toast(
                    ToastVariant::Success,
                    format!("Reduced motion: {state}."),
                    cx,
                );
            }
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn toggle_tray_alerts(&mut self, cx: &mut Context<Self>) {
        let mut next = self.snapshot.settings.clone();
        next.tray_alerts_enabled = !next.tray_alerts_enabled;
        match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => {
                let state = if saved.tray_alerts_enabled {
                    "enabled"
                } else {
                    "disabled"
                };
                self.snapshot.settings = saved;
                self.push_toast(
                    ToastVariant::Success,
                    format!("Read-only tray growth alerts {state}."),
                    cx,
                );
            }
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn update_ai_advisor(
        &mut self,
        enabled: bool,
        provider: LlmProvider,
        cx: &mut Context<Self>,
    ) {
        match toggle_ai_advisor(&self.config.data_dir, enabled, provider) {
            Ok(cfg) => {
                self.snapshot.ai_config = cfg;
                self.push_toast(
                    ToastVariant::Success,
                    format!("AI Advisor saved (enabled: {enabled}, provider: {provider:?})."),
                    cx,
                );
            }
            Err(e) => self.push_toast(ToastVariant::Error, e, cx),
        }
        cx.notify();
    }

    pub fn build_ai_preview(&mut self, cx: &mut Context<Self>) {
        let targets: Vec<String> = self
            .snapshot
            .largest_dirs
            .iter()
            .take(8)
            .map(|d| d.path.clone())
            .collect();
        if targets.is_empty() {
            self.push_toast(
                ToastVariant::Warning,
                "No scanned folders yet. Run a storage scan first to build a metadata preview.",
                cx,
            );
        } else {
            self.ai_metadata_preview = Some(generate_ai_metadata_preview(&targets));
            self.push_toast(
                ToastVariant::Success,
                "Built local read-only metadata preview (names/sizes/ages only — zero file contents).",
                cx,
            );
        }
        cx.notify();
    }

    pub fn trigger_export_json(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        let snap = self.snapshot.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| export_snapshot_json(&data_dir, &snap)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(Ok(p)) => app.push_toast(
                        ToastVariant::Success,
                        format!("Exported JSON report: {}", p.display()),
                        cx,
                    ),
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_export_plan_csv(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        let snap = self.snapshot.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        export_cleanup_plan_csv(&data_dir, &snap)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(Ok(p)) => app.push_toast(
                        ToastVariant::Success,
                        format!("Exported Cleanup Plan CSV: {}", p.display()),
                        cx,
                    ),
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_export_files_csv(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        let files = self.snapshot.largest_files.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| export_files_csv(&data_dir, &files)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(Ok(p)) => app.push_toast(
                        ToastVariant::Success,
                        format!("Exported Files CSV: {}", p.display()),
                        cx,
                    ),
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_export_html(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        let snap = self.snapshot.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        export_standalone_html(&data_dir, &snap)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(Ok(p)) => app.push_toast(
                        ToastVariant::Success,
                        format!("Exported HTML report: {}", p.display()),
                        cx,
                    ),
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Phase 5 System Views & Settings Async Handlers ---

    pub fn refresh_privacy_blueprints(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { catch_unwind(AssertUnwindSafe(|| p5_privacy_list(&data_dir))) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(bps) => app.privacy_blueprints = bps,
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_apply_privacy_blueprint(&mut self, id: String, cx: &mut Context<Self>) {
        // Optimistic UI update + rollback on error
        let mut prev_applied: Option<bool> = None;
        if let Some(bp) = self.privacy_blueprints.iter_mut().find(|b| b.id == id) {
            prev_applied = Some(bp.is_applied);
            bp.is_applied = true;
        }
        cx.notify();

        let data_dir = self.config.data_dir.clone();
        let rollback_id = id.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| p5_privacy_apply(&data_dir, &id, true)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        app.push_toast(
                            ToastVariant::Success,
                            t(app.lang, "p5.privacyAppliedToast"),
                            cx,
                        );
                        app.refresh_privacy_blueprints(cx);
                    }
                    Ok(Err(e)) => {
                        if let Some(prev) = prev_applied {
                            if let Some(bp) = app
                                .privacy_blueprints
                                .iter_mut()
                                .find(|b| b.id == rollback_id)
                            {
                                bp.is_applied = prev;
                            }
                        }
                        app.push_toast(ToastVariant::Error, e, cx);
                    }
                    Err(p) => {
                        if let Some(prev) = prev_applied {
                            if let Some(bp) = app
                                .privacy_blueprints
                                .iter_mut()
                                .find(|b| b.id == rollback_id)
                            {
                                bp.is_applied = prev;
                            }
                        }
                        app.push_toast(ToastVariant::Error, format_panic_payload(p), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_revert_privacy_blueprint(&mut self, id: String, cx: &mut Context<Self>) {
        // Optimistic UI update + rollback on error
        let mut prev_applied: Option<bool> = None;
        if let Some(bp) = self.privacy_blueprints.iter_mut().find(|b| b.id == id) {
            prev_applied = Some(bp.is_applied);
            bp.is_applied = false;
        }
        cx.notify();

        let data_dir = self.config.data_dir.clone();
        let rollback_id = id.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| p5_privacy_revert(&data_dir, &id, true)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(_)) => {
                        app.push_toast(
                            ToastVariant::Success,
                            t(app.lang, "p5.privacyRevertedToast"),
                            cx,
                        );
                        app.refresh_privacy_blueprints(cx);
                    }
                    Ok(Err(e)) => {
                        if let Some(prev) = prev_applied {
                            if let Some(bp) = app
                                .privacy_blueprints
                                .iter_mut()
                                .find(|b| b.id == rollback_id)
                            {
                                bp.is_applied = prev;
                            }
                        }
                        app.push_toast(ToastVariant::Error, e, cx);
                    }
                    Err(p) => {
                        if let Some(prev) = prev_applied {
                            if let Some(bp) = app
                                .privacy_blueprints
                                .iter_mut()
                                .find(|b| b.id == rollback_id)
                            {
                                bp.is_applied = prev;
                            }
                        }
                        app.push_toast(ToastVariant::Error, format_panic_payload(p), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_sentinel_status(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { catch_unwind(AssertUnwindSafe(p5_sentinel_status)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(st) => app.sentinel_status = Some(st),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_sentinel_toggle(&mut self, enable: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| p5_sentinel_toggle(enable, true)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(st)) => {
                        let key = if st.enabled {
                            "p5.sentinelEnabledToast"
                        } else {
                            "p5.sentinelDisabledToast"
                        };
                        app.sentinel_status = Some(st);
                        app.push_toast(ToastVariant::Success, t(app.lang, key), cx);
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_sentinel_check_now(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let (tracked, events) = p5_sentinel_check_now();
                        (tracked, events, p5_sentinel_status())
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok((tracked, events, mut st)) => {
                        st.tracked_apps_count = tracked;
                        st.events = events;
                        let count = st.events.len();
                        app.sentinel_status = Some(st);
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Sentinel checked {tracked} app(s); {count} alert(s)."),
                            cx,
                        );
                    }
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_package_audit(&mut self, cx: &mut Context<Self>) {
        self.push_toast(ToastVariant::Success, "Auditing installed packages...", cx);
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { catch_unwind(AssertUnwindSafe(p5_audit_packages)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok((report, bundle)) => {
                        let total = report.total_packages;
                        app.package_audit = Some((report, bundle));
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Package audit complete: {total} package(s) detected."),
                            cx,
                        );
                    }
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_export_winget_bundle(&mut self, cx: &mut Context<Self>) {
        let Some((_, bundle)) = self
            .package_audit
            .as_ref()
            .map(|(r, b)| (r.total_packages, b.clone()))
        else {
            self.push_toast(
                ToastVariant::Warning,
                "Run package audit first before exporting apps-bundle.json.",
                cx,
            );
            cx.notify();
            return;
        };
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_export_winget_bundle_file(&data_dir, &bundle)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(out_path)) => app.push_toast(
                        ToastVariant::Success,
                        format!("Exported WinGet bundle: {}", out_path.display()),
                        cx,
                    ),
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_adb_corpse_scan(&mut self, serial: String, cx: &mut Context<Self>) {
        let serial_trim = serial.trim().to_string();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(
                    async move { catch_unwind(AssertUnwindSafe(|| p5_adb_corpses(&serial_trim))) },
                )
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(rep)) => {
                        let cnt = rep.corpses.len();
                        app.adb_corpse_report = Some(rep);
                        app.push_toast(
                            ToastVariant::Success,
                            format!("ADB CorpseFinder found {cnt} orphan folder(s)."),
                            cx,
                        );
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_quarantine_and_reboot(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let q = p5_quarantine_list(&data_dir);
                        let rb = p5_reboot_delete_list(&data_dir);
                        (q, rb)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok((q, rb)) => {
                        app.quarantine_listing = Some(q);
                        app.reboot_delete_queue = rb;
                    }
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_quarantine_stage(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if self.quarantine_busy {
            return;
        }
        self.quarantine_busy = true;
        let data_dir = self.config.data_dir.clone();
        let ttl = self.quarantine_ttl_days;
        let path_bufs: Vec<std::path::PathBuf> =
            paths.into_iter().map(std::path::PathBuf::from).collect();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_quarantine_stage(&data_dir, &path_bufs, ttl, true)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.quarantine_busy = false;
                match outcome {
                    Ok(Ok(res)) => {
                        let moved = res.moved.len();
                        let skipped = res.skipped.len();
                        let err_count = res.errors.len();
                        if moved == 0 && err_count > 0 {
                            let detail = res
                                .errors
                                .first()
                                .map(|(p, e)| format!("{p}: {e}"))
                                .unwrap_or_else(|| "Quarantine failed.".to_string());
                            app.push_toast(
                                ToastVariant::Error,
                                format!("Quarantine failed ({err_count} failed): {detail}"),
                                cx,
                            );
                        } else {
                            let variant = if err_count > 0 || moved == 0 {
                                ToastVariant::Warning
                            } else {
                                ToastVariant::Success
                            };
                            app.push_toast(
                                variant,
                                format!(
                                    "Quarantined {moved} item(s) ({skipped} skipped, {err_count} failed)."
                                ),
                                cx,
                            );
                        }
                        app.refresh_quarantine_and_reboot(cx);
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_quarantine_restore(&mut self, item_id: String, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_quarantine_restore(&data_dir, &[item_id], true)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok((restored, errors))) => {
                        if restored > 0 {
                            app.push_toast(
                                if errors.is_empty() {
                                    ToastVariant::Success
                                } else {
                                    ToastVariant::Warning
                                },
                                format!("Restored {restored} quarantined item(s)."),
                                cx,
                            );
                        } else if !errors.is_empty() {
                            app.push_toast(ToastVariant::Error, errors.join(" · "), cx);
                        }
                        app.refresh_quarantine_and_reboot(cx);
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_quarantine_purge_confirm(&mut self, cx: &mut Context<Self>) {
        let expired_count = self
            .quarantine_listing
            .as_ref()
            .map(|q| q.expired.len())
            .unwrap_or(0);
        self.hold_purge.cancel();
        if self.quarantine_purge_gate.request_purge(expired_count) {
            cx.notify();
        }
    }

    pub fn close_quarantine_purge_confirm(&mut self, cx: &mut Context<Self>) {
        self.hold_purge.cancel();
        if self.quarantine_purge_gate.cancel() {
            cx.notify();
        }
    }

    pub fn start_quarantine_purge_hold(&mut self, cx: &mut Context<Self>) {
        if !self.quarantine_purge_gate.confirm_open || self.quarantine_purge_gate.executing {
            return;
        }
        let gen = self.hold_purge.start(views::primitives::now_monotonic_ms());
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(views::HoldConfirmState::TICK_MS))
                .await;
            let mut keep_going = false;
            let updated = this.update(cx, |app, cx| {
                if !app.quarantine_purge_gate.confirm_open || app.quarantine_purge_gate.executing {
                    app.hold_purge.cancel();
                    return;
                }
                match app
                    .hold_purge
                    .tick(gen, views::primitives::now_monotonic_ms())
                {
                    Some(true) => {
                        app.confirm_quarantine_purge_expired(cx);
                    }
                    Some(false) => {
                        keep_going = true;
                        cx.notify();
                    }
                    None => {}
                }
            });
            if updated.is_err() || !keep_going {
                break;
            }
        })
        .detach();
    }

    pub fn cancel_quarantine_purge_hold(&mut self, cx: &mut Context<Self>) {
        if self.hold_purge.holding || self.hold_purge.elapsed_ms > 0 {
            self.hold_purge.cancel();
            cx.notify();
        }
    }

    pub fn confirm_quarantine_purge_expired(&mut self, cx: &mut Context<Self>) {
        self.hold_purge.cancel();
        if !self.quarantine_purge_gate.confirm() {
            return;
        }
        cx.notify();
        self.trigger_quarantine_purge_expired(cx);
    }

    pub fn trigger_quarantine_purge_expired(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_quarantine_purge_expired(&data_dir, true)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.quarantine_purge_gate.finish();
                match outcome {
                    Ok(Ok(res)) => {
                        app.push_toast(
                            if res.ok {
                                ToastVariant::Success
                            } else {
                                ToastVariant::Warning
                            },
                            format!("Purged {} expired item(s).", res.purged_count),
                            cx,
                        );
                        app.refresh_quarantine_and_reboot(cx);
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_queue_reboot_delete(&mut self, path: String, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_reboot_delete_queue(&data_dir, Path::new(&path), true)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(entry)) => {
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Queued for delete on reboot: {}", entry.path),
                            cx,
                        );
                        app.refresh_quarantine_and_reboot(cx);
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_export_ps1_plan(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| p5_export_plan_ps1(&data_dir, &[])))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok((out_path, count, _))) => app.push_toast(
                        ToastVariant::Success,
                        format!(
                            "Exported PowerShell plan ({count} safe path(s)): {}",
                            out_path.display()
                        ),
                        cx,
                    ),
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_locks_context_menu(&mut self, enable: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        p5_locks_context_menu_toggle(enable, true)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(status)) => {
                        let key = if status.registered {
                            "p5.lockMenuToastOn"
                        } else {
                            "p5.lockMenuToastOff"
                        };
                        app.locks_menu_status = status;
                        app.push_toast(ToastVariant::Success, t(app.lang, key), cx);
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_export_profile_toml(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.config.data_dir.clone();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| p5_profile_export_file(&data_dir)))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok((out_path, _))) => app.push_toast(
                        ToastVariant::Success,
                        format!("Exported profile: {}", out_path.display()),
                        cx,
                    ),
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_import_profile_toml(&mut self, raw_path: String, cx: &mut Context<Self>) {
        if let Err(err) = validate_profile_import_path(&raw_path) {
            self.input_errors
                .insert("settings.profile_path".to_string(), err.to_string());
            cx.notify();
            return;
        }
        self.input_errors.remove("settings.profile_path");
        let data_dir = self.config.data_dir.clone();
        let trimmed = raw_path.trim().to_string();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let target = if trimmed.is_empty() {
                            let exported = data_dir.join("exports").join("atlas-profile.toml");
                            if exported.is_file() {
                                exported
                            } else {
                                data_dir.join("atlas-profile.toml")
                            }
                        } else {
                            std::path::PathBuf::from(&trimmed)
                        };
                        let toml = std::fs::read_to_string(&target)
                            .map_err(|e| format!("Could not read {}: {e}", target.display()))?;
                        p5_profile_import_toml(&data_dir, &toml, true)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(saved)) => {
                        let count = saved.exclusions.len();
                        app.snapshot.settings = saved;
                        app.push_toast(
                            ToastVariant::Success,
                            format!("Imported atlas-profile.toml ({count} exclusion rule(s))."),
                            cx,
                        );
                    }
                    Ok(Err(e)) => app.push_toast(ToastVariant::Error, e, cx),
                    Err(p) => app.push_toast(ToastVariant::Error, format_panic_payload(p), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for AtlasDesktopApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
        let is_rtl = self.lang.is_rtl();
        let chrome_focus_active = current_chrome_focus().is_some()
            && self.active_input.is_none()
            && !self.any_modal_open();
        let key_ctx = if chrome_focus_active {
            "AtlasDesktop AtlasChromeFocus"
        } else {
            "AtlasDesktop"
        };

        rtl_row(is_rtl)
            .key_context(key_ctx)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_key_down(event, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavOverview, _, cx| {
                this.set_tab(NavTab::Overview, cx);
            }))
            .on_action(cx.listener(|this, _: &NavCleaners, _, cx| {
                this.set_tab(NavTab::Cleaners, cx);
            }))
            .on_action(cx.listener(|this, _: &NavStorage, _, cx| {
                this.set_tab(NavTab::Storage, cx);
            }))
            .on_action(cx.listener(|this, _: &NavFiles, _, cx| {
                this.set_tab(NavTab::Files, cx);
            }))
            .on_action(cx.listener(|this, _: &NavDuplicates, _, cx| {
                this.set_tab(NavTab::Duplicates, cx);
            }))
            .on_action(cx.listener(|this, _: &NavForgotten, _, cx| {
                this.set_tab(NavTab::Forgotten, cx);
            }))
            .on_action(cx.listener(|this, _: &NavDevWorkspace, _, cx| {
                this.set_tab(NavTab::DevWorkspace, cx);
            }))
            .on_action(cx.listener(|this, _: &NavAppsStartup, _, cx| {
                this.set_tab(NavTab::AppsStartup, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSystemHealth, _, cx| {
                this.set_tab(NavTab::SystemHealth, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSecurityPrivacy, _, cx| {
                this.set_tab(NavTab::SecurityPrivacy, cx);
            }))
            .on_action(cx.listener(|this, _: &NavPlanner, _, cx| {
                this.set_tab(NavTab::Planner, cx);
            }))
            .on_action(cx.listener(|this, _: &NavHistory, _, cx| {
                this.set_tab(NavTab::History, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSettings, _, cx| {
                this.set_tab(NavTab::Settings, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
                if this.command_palette_open {
                    this.close_command_palette(cx);
                } else {
                    this.open_command_palette(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleDarkMode, _, cx| {
                this.toggle_dark_mode(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleHighContrast, _, cx| {
                this.toggle_high_contrast(cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadData, _, cx| {
                this.reload_snapshot(cx);
            }))
            .on_action(cx.listener(|this, _: &TreemapUp, _, cx| {
                if this.active_input.is_none()
                    && !this.any_modal_open()
                    && this.active_tab == NavTab::Storage
                {
                    this.drill_storage_up(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusNext, _, cx| {
                this.step_focus(true, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusPrev, _, cx| {
                this.step_focus(false, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateFocused, window, cx| {
                this.activate_chrome_focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &DismissModal, _, cx| {
                core_p5().tooltip_warmup.dismiss_all();
                if this.command_palette_open {
                    this.close_command_palette(cx);
                } else if this.recycle_modal_open
                    || this.pending_preview.is_some()
                    || this.last_recycle_outcome.is_some()
                {
                    if !this.recycle_executing {
                        this.close_recycle_modal(cx);
                    }
                } else if this.restore_modal_open
                    || this.pending_restore.is_some()
                    || this.last_restore_summary.is_some()
                {
                    if !this.restore_executing {
                        this.close_restore_modal(cx);
                    }
                } else if this.quarantine_purge_gate.is_open() {
                    this.close_quarantine_purge_confirm(cx);
                } else if this.inspector_path.is_some() {
                    this.close_inspector(cx);
                } else if this.pending_startup_toggle.is_some() {
                    this.close_startup_confirm(cx);
                } else if this.compress_confirm_open {
                    this.close_compress_confirm(cx);
                } else if this.uninstall_modal_app.is_some() {
                    this.uninstall_modal_app = None;
                    cx.notify();
                } else if this.lang_menu_open {
                    this.lang_menu_open = false;
                    cx.notify();
                } else if this.active_input.is_some() {
                    this.blur_input(cx);
                } else if current_chrome_focus().is_some() {
                    clear_chrome_focus();
                    cx.notify();
                } else {
                    core_p5().tooltip_warmup.dismiss_all();
                    this.toast_queue.dismiss_top();
                    if this.toast_queue.is_empty() {
                        this.notice = None;
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|_, _: &QuitApp, _, cx| {
                cx.quit();
            }))
            .relative()
            .size_full()
            .bg(palette.bg_app)
            .text_color(palette.text_primary)
            .child(views::render_sidebar(self, palette, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .child(views::render_topbar(self, palette, cx))
                    .child(views::render_status_banners(self, palette, cx))
                    .child(
                        div()
                            .id("atlas-main-scroll")
                            .flex_1()
                            .overflow_y_scroll()
                            .p(px(24.0))
                            .child({
                                // B09: avoid rebuilding the full underlying page behind blocking modals
                                let modal_blocking = self.recycle_modal_open
                                    || self.restore_modal_open
                                    || self.compress_confirm_open
                                    || self.pending_startup_toggle.is_some()
                                    || self.uninstall_modal_app.is_some();
                                if modal_blocking {
                                    div().size_full().into_any_element()
                                } else {
                                    views::render_active_view(self, palette, cx).into_any_element()
                                }
                            }),
                    )
                    .when_some(
                        views::render_selection_action_bar(self, palette, cx),
                        |el, bar| el.child(bar),
                    ),
            )
            .when_some(
                views::render_language_popover(self, palette, cx),
                |el, pop| el.child(pop),
            )
            .when_some(
                if !self.lang_menu_open && !self.any_modal_open() {
                    views::render_active_tooltip_overlay(palette)
                } else {
                    None
                },
                |el, tt| el.child(tt),
            )
            .when(!self.toast_queue.is_empty(), |el| {
                el.child(views::render_toast_stack(
                    &self.toast_queue,
                    self.lang,
                    palette,
                    cx,
                ))
            })
            .when_some(
                views::render_inspector_drawer(self, palette, cx),
                |el, d| el.child(d),
            )
            .when_some(views::render_dry_run_modal(self, palette, cx), |el, m| {
                el.child(m)
            })
            .when_some(
                views::render_restore_confirm_modal(self, palette, cx),
                |el, m| el.child(m),
            )
            .when_some(
                views::render_startup_confirm_modal(self, palette, cx),
                |el, m| el.child(m),
            )
            .when_some(
                views::render_compress_confirm_modal(self, palette, cx),
                |el, m| el.child(m),
            )
            .when_some(
                views::modals::render_quarantine_purge_confirm_modal(self, palette, cx),
                |el, m| el.child(m),
            )
            .when_some(
                views::modals::render_uninstall_confirm_modal(self, palette, cx),
                |el, m| el.child(m),
            )
            .when_some(
                views::render_command_palette_modal(self, palette, cx),
                |el, m| el.child(m),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_panic_payload_handles_str_string_and_unknown() {
        let msg_str = format_panic_payload(Box::new("scanner boom"));
        assert!(msg_str.contains("scanner boom"));

        let msg_owned = format_panic_payload(Box::new(String::from("owned boom")));
        assert!(msg_owned.contains("owned boom"));

        let msg_other = format_panic_payload(Box::new(42usize));
        assert!(msg_other.contains("unlocked safely"));
    }

    #[test]
    fn text_input_accepts_altgr_and_enforces_512_char_cap() {
        // Windows AltGr arrives as control=true, alt=true — must accept \ and @
        assert!(should_accept_text_input_char(true, true, "\\"));
        assert!(should_accept_text_input_char(true, true, "@"));
        assert!(should_accept_text_input_char(false, false, "a"));
        // Regular Ctrl / Alt shortcuts must remain rejected
        assert!(!should_accept_text_input_char(true, false, "a"));
        assert!(!should_accept_text_input_char(false, true, "a"));
        assert!(!should_accept_text_input_char(true, true, "\n"));

        let mut buf = "x".repeat(510);
        assert!(append_capped_chars(&mut buf, "abcde", TEXT_INPUT_MAX_CHARS));
        assert_eq!(buf.chars().count(), 512);
        assert!(buf.ends_with("ab"));
        // Space or paste after hitting cap must not exceed 512
        assert!(!append_capped_chars(&mut buf, " ", TEXT_INPUT_MAX_CHARS));
        assert_eq!(buf.chars().count(), 512);
    }

    #[test]
    fn extract_windows_drive_root_rejects_unc_and_relative_paths() {
        assert_eq!(
            extract_windows_drive_root(r"C:\Users\Demo"),
            Some("C:\\".to_string())
        );
        assert_eq!(
            extract_windows_drive_root("d:/Games/Steam"),
            Some("D:\\".to_string())
        );
        assert_eq!(extract_windows_drive_root(r"\\server\share\folder"), None);
        assert_eq!(extract_windows_drive_root(r"relative\path\file"), None);
        assert_eq!(extract_windows_drive_root("日本語\\path"), None);
    }

    #[test]
    fn prune_recycled_media_and_leftovers_clears_all_four_structures() {
        use atlas_scanner::cleaners::perceptual::PerceptualMediaItem;
        use atlas_scanner::startup::LeftoverFileEntry;

        let recycled: HashSet<String> = HashSet::from([
            r"c:\photos\dup_b.jpg".to_string(),
            r"c:\appdata\oldapp\cache".to_string(),
        ]);

        let mut selected_perc: HashMap<String, HashSet<String>> = HashMap::from([(
            "g1".to_string(),
            HashSet::from([r"C:\Photos\dup_b.jpg".to_string()]),
        )]);
        let mut perc_groups = vec![PerceptualGroup {
            group_id: "g1".to_string(),
            algorithm: PerceptualAlgo::DHash,
            max_distance: 10,
            items: vec![
                PerceptualMediaItem {
                    path: r"C:\Photos\dup_a.jpg".to_string(),
                    media_kind: "image".to_string(),
                    format: "jpg".to_string(),
                    width: 1920,
                    height: 1080,
                    size_bytes: 1000,
                    modified: None,
                    age_days: None,
                    hash: 1,
                    distance_to_primary: 0,
                    is_primary: true,
                },
                PerceptualMediaItem {
                    path: r"C:\Photos\dup_b.jpg".to_string(),
                    media_kind: "image".to_string(),
                    format: "jpg".to_string(),
                    width: 1920,
                    height: 1080,
                    size_bytes: 1000,
                    modified: None,
                    age_days: None,
                    hash: 2,
                    distance_to_primary: 1,
                    is_primary: false,
                },
            ],
        }];

        let mut selected_leftovers = HashSet::from([
            r"C:\AppData\OldApp\cache".to_string(),
            r"C:\AppData\OldApp\logs".to_string(),
        ]);
        let mut leftover_scan = Some(LeftoverScanResult {
            app_name: "OldApp".to_string(),
            publisher: None,
            files: vec![
                LeftoverFileEntry {
                    path: r"C:\AppData\OldApp\cache".to_string(),
                    root_label: "LocalAppData".to_string(),
                    is_dir: true,
                    size_bytes: 4000,
                    file_count: 10,
                    deletable: true,
                    block_reason: None,
                    risk: "safe".to_string(),
                },
                LeftoverFileEntry {
                    path: r"C:\AppData\OldApp\logs".to_string(),
                    root_label: "LocalAppData".to_string(),
                    is_dir: true,
                    size_bytes: 1500,
                    file_count: 3,
                    deletable: true,
                    block_reason: None,
                    risk: "safe".to_string(),
                },
            ],
            registry_keys: vec![],
            total_deletable_bytes: 5500,
        });

        prune_recycled_media_and_leftovers(
            &recycled,
            &mut selected_perc,
            &mut perc_groups,
            &mut selected_leftovers,
            &mut leftover_scan,
        );

        assert!(selected_perc.is_empty());
        assert!(perc_groups.is_empty());
        assert_eq!(selected_leftovers.len(), 1);
        assert!(selected_leftovers.contains(r"C:\AppData\OldApp\logs"));
        let scan = leftover_scan.unwrap();
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.total_deletable_bytes, 1500);
    }

    #[test]
    fn confirmation_gates_store_expected_startup_and_compress_state() {
        let pending = PendingStartupToggle {
            scope: "HKCU".to_string(),
            name: "OneDrive".to_string(),
            command: r"C:\Windows\System32\cmd.exe".to_string(),
            next_enable: false,
            requires_admin: false,
        };
        assert_eq!(pending.scope, "HKCU");
        assert!(!pending.next_enable);
        assert!(!pending.requires_admin);
        let cloned = pending.clone();
        assert_eq!(cloned.name, "OneDrive");
    }

    #[test]
    fn winapp2_multiline_paste_preserves_newlines_and_allows_16kib() {
        assert!(is_multiline_input("winapp2.ini"));
        assert!(!is_multiline_input("settings.exclusion"));
        assert_eq!(max_chars_for_input("winapp2.ini"), WINAPP2_INPUT_MAX_CHARS);
        assert_eq!(
            max_chars_for_input("settings.exclusion"),
            TEXT_INPUT_MAX_CHARS
        );

        let mut buf = String::new();
        let mut cursor = 0usize;
        let mut sel_all = false;
        let sample =
            "[App Cache*]\r\nLangSecRef=3021\r\nFileKey1=%LocalAppData%\\App\\Cache|*.*|RECURSE\n";
        assert!(insert_text_at_cursor(
            &mut buf,
            &mut cursor,
            &mut sel_all,
            sample,
            max_chars_for_input("winapp2.ini"),
            is_multiline_input("winapp2.ini"),
        ));
        assert!(buf.contains('\n'));
        assert!(!buf.contains('\r'));
        assert_eq!(buf.lines().count(), 3);
        assert_eq!(cursor, buf.chars().count());

        // Exceeds 512 chars easily up to 16 KiB cap
        let mut big = String::new();
        let mut big_cursor = 0usize;
        let mut big_sel = false;
        let payload = "A".repeat(WINAPP2_INPUT_MAX_CHARS + 500);
        assert!(insert_text_at_cursor(
            &mut big,
            &mut big_cursor,
            &mut big_sel,
            &payload,
            WINAPP2_INPUT_MAX_CHARS,
            true,
        ));
        assert_eq!(big.chars().count(), WINAPP2_INPUT_MAX_CHARS);
    }

    #[test]
    fn simple_mode_deep_link_auto_switches_to_advanced() {
        assert_eq!(
            resolve_tab_transition(false, NavTab::Planner),
            TabTransition::AutoSwitchToAdvanced(NavTab::Planner)
        );
        assert_eq!(
            resolve_tab_transition(false, NavTab::Cleaners),
            TabTransition::AutoSwitchToAdvanced(NavTab::Cleaners)
        );
        assert_eq!(
            resolve_tab_transition(false, NavTab::Settings),
            TabTransition::SimpleSettingsInHistory
        );
        assert_eq!(
            resolve_tab_transition(false, NavTab::Storage),
            TabTransition::Navigate(NavTab::Storage)
        );
        assert_eq!(
            resolve_tab_transition(true, NavTab::Planner),
            TabTransition::Navigate(NavTab::Planner)
        );
    }

    #[test]
    fn text_input_cursor_editing_handles_utf8_navigation_delete_and_select_all() {
        let mut buf = "C:\\مجلد\\日本語".to_string();
        let mut cursor = buf.chars().count();
        let mut sel_all = false;

        // Move left twice (before 本語) and insert ASCII + CJK safely on UTF-8 boundary
        move_cursor_left(&mut cursor, buf.chars().count(), &mut sel_all);
        move_cursor_left(&mut cursor, buf.chars().count(), &mut sel_all);
        assert!(insert_text_at_cursor(
            &mut buf,
            &mut cursor,
            &mut sel_all,
            "_",
            TEXT_INPUT_MAX_CHARS,
            false
        ));
        assert_eq!(buf, "C:\\مجلد\\日_本語");

        // Delete forward removes '本'
        assert!(delete_at_cursor(&mut buf, &mut cursor, &mut sel_all));
        assert_eq!(buf, "C:\\مجلد\\日_語");

        // Backspace removes '_'
        assert!(delete_before_cursor(&mut buf, &mut cursor, &mut sel_all));
        assert_eq!(buf, "C:\\مجلد\\日語");

        // Home + Delete removes 'C'
        move_cursor_home(&mut cursor, &mut sel_all);
        assert_eq!(cursor, 0);
        assert!(delete_at_cursor(&mut buf, &mut cursor, &mut sel_all));
        assert_eq!(buf, ":\\مجلد\\日語");

        // End + insert appends '!'
        move_cursor_end(&mut cursor, buf.chars().count(), &mut sel_all);
        assert!(insert_text_at_cursor(
            &mut buf,
            &mut cursor,
            &mut sel_all,
            "!",
            TEXT_INPUT_MAX_CHARS,
            false
        ));
        assert_eq!(buf, ":\\مجلد\\日語!");

        // Ctrl+A followed by typing replaces entire text
        sel_all = true;
        assert!(insert_text_at_cursor(
            &mut buf,
            &mut cursor,
            &mut sel_all,
            "D:\\Clean",
            TEXT_INPUT_MAX_CHARS,
            false
        ));
        assert_eq!(buf, "D:\\Clean");
        assert!(!sel_all);
    }

    #[test]
    fn exclusion_and_profile_path_validation_reject_invalid_and_duplicates() {
        let existing = vec![r"D:\Work".to_string()];
        assert!(validate_exclusion_rule("   ", &existing).is_err());
        assert!(validate_exclusion_rule("x", &existing).is_err());
        assert!(validate_exclusion_rule(r"d:\work", &existing).is_err());
        assert!(validate_exclusion_rule("bad|path", &existing).is_err());
        assert_eq!(
            validate_exclusion_rule("  *.psd ", &existing),
            Ok("*.psd".to_string())
        );

        assert!(validate_profile_import_path("").is_ok());
        assert!(validate_profile_import_path(r"C:\atlas\atlas-profile.toml").is_ok());
        assert!(validate_profile_import_path(r"C:\atlas\notes.txt").is_err());
        assert!(validate_profile_import_path(r"C:\atlas\bad|file.toml").is_err());
    }
}
