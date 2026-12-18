use crate::backend::{
    can_select_duplicate_copy, execute_recycle_preview, generate_ai_metadata_preview,
    ignore_dup_group, load_snapshot, persist_settings, preview_duplicate_group_recycle,
    preview_duplicate_groups_recycle, preview_recycle_paths, prune_cleaners_report,
    run_cleaners_scan, run_full_storage_scan, select_visible_cleaner_paths, toggle_ai_advisor,
    undo_session, undo_single_item, AtlasSnapshot, LaunchConfig, RecyclePreview,
};
use crate::nav::{
    DismissModal, NavCleaners, NavDuplicates, NavHistory, NavOverview, NavSettings, NavStorage,
    NavTab, QuitApp, ReloadData, ToggleHighContrast,
};
use crate::theme::ThemePalette;
use crate::views;
use atlas_scanner::ai_advisor::{LlmProvider, MetadataPreview};
use atlas_scanner::cleaners::AllCleanersReport;
use gpui::{div, prelude::*, px, Context, FocusHandle, SharedString, Window};
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};

fn format_panic_payload(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        format!("Unexpected background error: {s}")
    } else if let Some(s) = payload.downcast_ref::<String>() {
        format!("Unexpected background error: {s}")
    } else {
        "Unexpected background panic — state unlocked safely.".to_string()
    }
}

#[derive(Clone, Debug)]
pub struct StatusNotice {
    pub is_error: bool,
    pub message: SharedString,
}

pub struct AtlasDesktopApp {
    pub config: LaunchConfig,
    pub focus_handle: FocusHandle,
    pub active_tab: NavTab,
    pub high_contrast: bool,
    pub snapshot: AtlasSnapshot,
    pub cleaners_report: Option<AllCleanersReport>,
    pub selected_storage_paths: HashSet<String>,
    pub selected_cleaner_paths: HashSet<String>,
    /// Selected paths per duplicate group hash (strictly enforced to keep >= 1 copy).
    pub selected_dup_paths: HashMap<String, HashSet<String>>,
    /// Folder path inspected via Storage Explorer Treemap click (read-only, UI-08).
    pub inspected_folder_path: Option<String>,
    /// Cleaner categories expanded past `CLEANER_INITIAL_LIMIT` (UI-06).
    pub cleaners_expanded_cats: HashSet<String>,
    /// History sessions expanded past the initial 10 items (UI-10).
    pub history_expanded_sessions: HashSet<String>,
    pub pending_preview: Option<RecyclePreview>,
    pub ai_metadata_preview: Option<MetadataPreview>,
    pub busy_label: Option<SharedString>,
    pub notice: Option<StatusNotice>,
}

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

        // Offload startup snapshot + loopback probe off the GPUI UI thread (UI-11)
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        load_snapshot(&data_dir, server_url.as_deref())
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(fresh) => {
                        app.snapshot = fresh;
                    }
                    Err(panic_err) => {
                        app.set_notice(true, format_panic_payload(panic_err));
                    }
                }
                cx.notify();
            });
        })
        .detach();

        Self {
            config,
            focus_handle,
            active_tab: initial_tab,
            high_contrast: false,
            snapshot: AtlasSnapshot::empty(),
            cleaners_report: None,
            selected_storage_paths: HashSet::new(),
            selected_cleaner_paths: HashSet::new(),
            selected_dup_paths: HashMap::new(),
            inspected_folder_path: None,
            cleaners_expanded_cats: HashSet::new(),
            history_expanded_sessions: HashSet::new(),
            pending_preview: None,
            ai_metadata_preview: None,
            busy_label: Some("Loading ATLAS datasets...".into()),
            notice: None,
        }
    }

    pub fn clear_stale_selections_on_reload(&mut self) {
        self.selected_storage_paths.clear();
        self.selected_dup_paths.clear();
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

    pub fn palette(&self) -> ThemePalette {
        ThemePalette::for_mode(self.high_contrast)
    }

    pub fn set_tab(&mut self, tab: NavTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        cx.notify();
    }

    pub fn set_notice(&mut self, is_error: bool, msg: impl Into<SharedString>) {
        self.notice = Some(StatusNotice {
            is_error,
            message: msg.into(),
        });
    }

    pub fn toggle_high_contrast(&mut self, cx: &mut Context<Self>) {
        self.high_contrast = !self.high_contrast;
        let mode = if self.high_contrast {
            "WCAG AAA High-Contrast mode enabled"
        } else {
            "ATLAS Warm Light theme restored"
        };
        self.set_notice(false, mode);
        cx.notify();
    }

    pub fn reload_snapshot(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Refreshing ATLAS data...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        load_snapshot(&data_dir, server_url.as_deref())
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(fresh) => {
                        app.snapshot = fresh;
                        app.clear_stale_selections_on_reload();
                        app.set_notice(false, "Reloaded latest ATLAS datasets.");
                    }
                    Err(panic_err) => {
                        app.set_notice(true, format_panic_payload(panic_err));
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
        self.busy_label = Some("Running native Rust storage scan...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let res = run_full_storage_scan(&data_dir);
                        let snap = load_snapshot(&data_dir, server_url.as_deref());
                        (res, snap)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok((res, snap)) => {
                        app.snapshot = snap;
                        app.clear_stale_selections_on_reload();
                        match res {
                            Ok(msg) => app.set_notice(false, msg),
                            Err(err) => app.set_notice(true, err),
                        }
                    }
                    Err(panic_err) => {
                        app.set_notice(true, format_panic_payload(panic_err));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_cleaners_scan(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Scanning safe cleaners...".into());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { catch_unwind(AssertUnwindSafe(run_cleaners_scan)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(report)) => {
                        app.cleaners_expanded_cats.clear();
                        // Only preselect visible rendered safe items (UI-06), never hidden rows >15 or blocked items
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
                        app.set_notice(false, summary);
                    }
                    Ok(Err(err)) => {
                        app.set_notice(true, format!("Cleaners scan failed: {err}"));
                    }
                    Err(panic_err) => {
                        app.set_notice(true, format_panic_payload(panic_err));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_dry_run_preview(
        &mut self,
        paths: Vec<String>,
        source_label: &str,
        cx: &mut Context<Self>,
    ) {
        if self.busy_label.is_some() {
            self.set_notice(
                true,
                "Another operation is currently in progress. Wait for it to finish before previewing.",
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
                        app.notice = None;
                    }
                    Ok(Err(e)) => app.set_notice(true, e),
                    Err(panic_err) => app.set_notice(true, format_panic_payload(panic_err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_duplicate_dry_run(&mut self, group_hash: &str, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            self.set_notice(
                true,
                "Another operation is currently in progress. Wait for it to finish before previewing.",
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
            self.set_notice(
                true,
                "Select at least one duplicate copy first, or click 'Select Redundant'.",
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
                        app.notice = None;
                    }
                    Ok(Err(e)) => app.set_notice(true, e),
                    Err(panic_err) => app.set_notice(true, format_panic_payload(panic_err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_all_duplicates_dry_run(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            self.set_notice(
                true,
                "Another operation is currently in progress. Wait for it to finish before previewing.",
            );
            cx.notify();
            return;
        }
        self.busy_label = Some("Verifying duplicate selection safety guard...".into());
        let data_dir = self.config.data_dir.clone();
        let selections = self.selected_dup_paths.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        preview_duplicate_groups_recycle(&data_dir, &selections)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok(Ok(preview)) => {
                        app.pending_preview = Some(preview);
                        app.notice = None;
                    }
                    Ok(Err(e)) => app.set_notice(true, e),
                    Err(panic_err) => app.set_notice(true, format_panic_payload(panic_err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_pending_recycle(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            self.set_notice(
                true,
                "Another operation is currently in progress. Wait for it to finish first.",
            );
            cx.notify();
            return;
        }
        let Some(preview) = self.pending_preview.take() else {
            return;
        };
        self.busy_label = Some("Moving approved items to Recycle Bin...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let res = execute_recycle_preview(&data_dir, &preview);
                        let snap = load_snapshot(&data_dir, server_url.as_deref());
                        (res, snap)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok((res, snap)) => {
                        app.snapshot = snap;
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
                                for paths in app.selected_dup_paths.values_mut() {
                                    paths.retain(|p| {
                                        !recycled_lower.contains(&p.trim().to_ascii_lowercase())
                                    });
                                }
                                app.selected_dup_paths.retain(|_, paths| !paths.is_empty());
                                if let Some(report) = app.cleaners_report.as_mut() {
                                    prune_cleaners_report(report, &exec.succeeded_paths);
                                }
                                app.set_notice(exec.sync_warning.is_some(), exec.summary_message);
                            }
                            Err(err) => app.set_notice(true, err),
                        }
                    }
                    Err(panic_err) => app.set_notice(true, format_panic_payload(panic_err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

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
            self.set_notice(
                true,
                "Keep-at-least-one guard: at least one copy in a duplicate group must remain untouched.",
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
            let keep_idx = group
                .files
                .iter()
                .position(|f| f.is_recommended_keep)
                .unwrap_or(0);
            let mut set = HashSet::new();
            for (idx, file) in group.files.iter().enumerate() {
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
                self.set_notice(false, "Duplicate group added to permanent ignore list.");
            }
            Err(e) => self.set_notice(true, e),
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
            if group.files.len() < 2 {
                continue;
            }
            let keep_idx = group
                .files
                .iter()
                .position(|f| f.is_recommended_keep)
                .unwrap_or(0);
            let mut set = HashSet::new();
            for (idx, file) in group.files.iter().enumerate() {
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

    pub fn trigger_undo_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Restoring files from Recycle Bin...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let res = undo_session(&data_dir, &session_id);
                        let snap = load_snapshot(&data_dir, server_url.as_deref());
                        (res, snap)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok((res, snap)) => {
                        app.snapshot = snap;
                        match res {
                            Ok(summary) => app.set_notice(
                                false,
                                format!(
                                    "Undo complete: {} restored, {} failed.",
                                    summary.restored_count, summary.failed_count
                                ),
                            ),
                            Err(e) => app.set_notice(true, e),
                        }
                    }
                    Err(panic_err) => app.set_notice(true, format_panic_payload(panic_err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_undo_item(&mut self, item_id: String, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Restoring item from Recycle Bin...".into());
        let data_dir = self.config.data_dir.clone();
        let server_url = self.config.server_url.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    catch_unwind(AssertUnwindSafe(|| {
                        let res = undo_single_item(&data_dir, &item_id);
                        let snap = load_snapshot(&data_dir, server_url.as_deref());
                        (res, snap)
                    }))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                match outcome {
                    Ok((res, snap)) => {
                        app.snapshot = snap;
                        match res {
                            Ok(summary) => app.set_notice(
                                false,
                                format!(
                                    "Item restore: {} restored, {} failed.",
                                    summary.restored_count, summary.failed_count
                                ),
                            ),
                            Err(e) => app.set_notice(true, e),
                        }
                    }
                    Err(panic_err) => app.set_notice(true, format_panic_payload(panic_err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn adjust_font_scale(&mut self, delta: i16, cx: &mut Context<Self>) {
        let mut next = self.snapshot.settings.clone();
        let updated = (next.font_scale as i16 + delta).clamp(90, 150) as u16;
        next.font_scale = updated;
        match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => {
                self.snapshot.settings = saved;
                self.set_notice(false, format!("Font scale saved ({}%).", updated));
            }
            Err(e) => self.set_notice(true, e),
        }
        cx.notify();
    }

    pub fn toggle_reduced_motion(&mut self, cx: &mut Context<Self>) {
        let mut next = self.snapshot.settings.clone();
        next.reduced_motion = !next.reduced_motion;
        match persist_settings(&self.config.data_dir, next) {
            Ok(saved) => {
                let state = if saved.reduced_motion { "ON" } else { "OFF" };
                self.snapshot.settings = saved;
                self.set_notice(false, format!("Reduced motion: {}.", state));
            }
            Err(e) => self.set_notice(true, e),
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
                self.set_notice(false, format!("Read-only tray growth alerts {}.", state));
            }
            Err(e) => self.set_notice(true, e),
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
                self.set_notice(
                    false,
                    format!(
                        "AI Advisor saved (enabled: {}, provider: {:?}).",
                        enabled, provider
                    ),
                );
            }
            Err(e) => self.set_notice(true, e),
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
            self.set_notice(
                true,
                "No scanned folders yet. Run a storage scan first to build a metadata preview.",
            );
        } else {
            self.ai_metadata_preview = Some(generate_ai_metadata_preview(&targets));
            self.set_notice(
                false,
                "Built local read-only metadata preview (names/sizes/ages only — zero file contents).",
            );
        }
        cx.notify();
    }
}

impl Render for AtlasDesktopApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();

        div()
            .key_context("AtlasDesktop")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &NavOverview, _, cx| {
                this.set_tab(NavTab::Overview, cx);
            }))
            .on_action(cx.listener(|this, _: &NavStorage, _, cx| {
                this.set_tab(NavTab::Storage, cx);
            }))
            .on_action(cx.listener(|this, _: &NavDuplicates, _, cx| {
                this.set_tab(NavTab::Duplicates, cx);
            }))
            .on_action(cx.listener(|this, _: &NavCleaners, _, cx| {
                this.set_tab(NavTab::Cleaners, cx);
            }))
            .on_action(cx.listener(|this, _: &NavHistory, _, cx| {
                this.set_tab(NavTab::History, cx);
            }))
            .on_action(cx.listener(|this, _: &NavSettings, _, cx| {
                this.set_tab(NavTab::Settings, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleHighContrast, _, cx| {
                this.toggle_high_contrast(cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadData, _, cx| {
                this.reload_snapshot(cx);
            }))
            .on_action(cx.listener(|this, _: &DismissModal, _, cx| {
                this.pending_preview = None;
                this.notice = None;
                cx.notify();
            }))
            .on_action(cx.listener(|_, _: &QuitApp, _, cx| {
                cx.quit();
            }))
            .relative()
            .flex()
            .flex_row()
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
                            .child(views::render_active_view(self, palette, cx)),
                    )
                    .when_some(
                        views::render_selection_action_bar(self, palette, cx),
                        |el, bar| el.child(bar),
                    ),
            )
            .when_some(self.pending_preview.clone(), |el, preview| {
                el.child(views::render_dry_run_modal(
                    preview,
                    self.busy_label.is_some(),
                    palette,
                    cx,
                ))
            })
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
}
