mod backend;
mod theme;
mod views;

use atlas_scanner::ai_advisor::{LlmProvider, MetadataPreview};
use atlas_scanner::cleaners::AllCleanersReport;
use backend::{
    can_select_duplicate_copy, execute_recycle_preview, generate_ai_metadata_preview,
    ignore_dup_group, load_snapshot, persist_settings, preview_duplicate_group_recycle,
    preview_duplicate_groups_recycle, preview_recycle_paths, prune_cleaners_report,
    run_cleaners_scan, run_full_storage_scan, toggle_ai_advisor, undo_session, undo_single_item,
    AtlasSnapshot, LaunchConfig, RecyclePreview,
};
use gpui::{
    actions, div, prelude::*, px, size, App, Application, Bounds, Context, FocusHandle, KeyBinding,
    SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use std::collections::{HashMap, HashSet};
use std::env;
use theme::ThemePalette;

actions!(
    atlas_desktop,
    [
        NavOverview,
        NavStorage,
        NavDuplicates,
        NavCleaners,
        NavHistory,
        NavSettings,
        ToggleHighContrast,
        ReloadData,
        DismissModal,
        QuitApp,
    ]
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavTab {
    Overview,
    Storage,
    Duplicates,
    Cleaners,
    History,
    Settings,
}

impl NavTab {
    pub const ALL: [NavTab; 6] = [
        NavTab::Overview,
        NavTab::Storage,
        NavTab::Duplicates,
        NavTab::Cleaners,
        NavTab::History,
        NavTab::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            NavTab::Overview => "Command Center",
            NavTab::Storage => "Storage Explorer",
            NavTab::Duplicates => "Duplicate Finder",
            NavTab::Cleaners => "Cleaners & Organizer",
            NavTab::History => "History & Undo",
            NavTab::Settings => "Settings & AI",
        }
    }

    pub fn section_group(self) -> &'static str {
        match self {
            NavTab::Overview | NavTab::Storage | NavTab::Duplicates => "DISCOVERY & STORAGE",
            NavTab::Cleaners | NavTab::History => "CLEANUP & SAFETY",
            NavTab::Settings => "SYSTEM",
        }
    }

    pub fn icon_glyph(self) -> &'static str {
        match self {
            NavTab::Overview => "◉",
            NavTab::Storage => "◫",
            NavTab::Duplicates => "⧉",
            NavTab::Cleaners => "✦",
            NavTab::History => "↺",
            NavTab::Settings => "⚙",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            NavTab::Overview => "Ctrl+1",
            NavTab::Storage => "Ctrl+2",
            NavTab::Duplicates => "Ctrl+3",
            NavTab::Cleaners => "Ctrl+4",
            NavTab::History => "Ctrl+5",
            NavTab::Settings => "Ctrl+6",
        }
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
        let snapshot = load_snapshot(&config.data_dir, config.server_url.as_deref());
        let focus_handle = cx.focus_handle();

        Self {
            config,
            focus_handle,
            active_tab: initial_tab,
            high_contrast: false,
            snapshot,
            cleaners_report: None,
            selected_storage_paths: HashSet::new(),
            selected_cleaner_paths: HashSet::new(),
            selected_dup_paths: HashMap::new(),
            pending_preview: None,
            ai_metadata_preview: None,
            busy_label: None,
            notice: None,
        }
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
            let fresh = cx
                .background_executor()
                .spawn(async move { load_snapshot(&data_dir, server_url.as_deref()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.snapshot = fresh;
                app.busy_label = None;
                app.set_notice(false, "Reloaded latest ATLAS datasets.");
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
                    let res = run_full_storage_scan(&data_dir);
                    let snap = load_snapshot(&data_dir, server_url.as_deref());
                    (res, snap)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                app.snapshot = outcome.1;
                match outcome.0 {
                    Ok(msg) => app.set_notice(false, msg),
                    Err(err) => app.set_notice(true, err),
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
            let report = cx
                .background_executor()
                .spawn(async move { run_cleaners_scan() })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                app.selected_cleaner_paths.clear();
                for cat in &report.reports {
                    for item in &cat.items {
                        if item.preselected
                            && !item.info_only
                            && !item.requires_admin
                            && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir")
                        {
                            app.selected_cleaner_paths.insert(item.path.clone());
                        }
                    }
                }
                let summary = format!(
                    "Cleaners scan found {} items ({:.1} MB reclaimable).",
                    report.total_items, report.total_cleanable_mb
                );
                app.cleaners_report = Some(report);
                app.set_notice(false, summary);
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
        match preview_recycle_paths(&self.config.data_dir, &paths, source_label) {
            Ok(preview) => {
                self.pending_preview = Some(preview);
                self.notice = None;
            }
            Err(e) => self.set_notice(true, e),
        }
        cx.notify();
    }

    pub fn open_duplicate_dry_run(&mut self, group_hash: &str, cx: &mut Context<Self>) {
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
        match preview_duplicate_group_recycle(&self.config.data_dir, group_hash, &selected) {
            Ok(preview) => {
                self.pending_preview = Some(preview);
                self.notice = None;
            }
            Err(e) => self.set_notice(true, e),
        }
        cx.notify();
    }

    pub fn open_all_duplicates_dry_run(&mut self, cx: &mut Context<Self>) {
        match preview_duplicate_groups_recycle(&self.config.data_dir, &self.selected_dup_paths) {
            Ok(preview) => {
                self.pending_preview = Some(preview);
                self.notice = None;
            }
            Err(e) => self.set_notice(true, e),
        }
        cx.notify();
    }

    pub fn confirm_pending_recycle(&mut self, cx: &mut Context<Self>) {
        if self.busy_label.is_some() {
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
                    let res = execute_recycle_preview(&data_dir, &preview);
                    let snap = load_snapshot(&data_dir, server_url.as_deref());
                    (res, snap)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                app.snapshot = outcome.1;
                match outcome.0 {
                    Ok(exec) => {
                        let recycled_lower: HashSet<String> = exec
                            .succeeded_paths
                            .iter()
                            .map(|p| p.trim().to_ascii_lowercase())
                            .collect();
                        app.selected_storage_paths
                            .retain(|p| !recycled_lower.contains(&p.trim().to_ascii_lowercase()));
                        app.selected_cleaner_paths
                            .retain(|p| !recycled_lower.contains(&p.trim().to_ascii_lowercase()));
                        for paths in app.selected_dup_paths.values_mut() {
                            paths.retain(|p| {
                                !recycled_lower.contains(&p.trim().to_ascii_lowercase())
                            });
                        }
                        app.selected_dup_paths.retain(|_, paths| !paths.is_empty());
                        if let Some(report) = app.cleaners_report.as_mut() {
                            prune_cleaners_report(report, &exec.succeeded_paths);
                        }
                        app.set_notice(false, exec.summary_message);
                    }
                    Err(err) => app.set_notice(true, err),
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
            for cat in &report.reports {
                for item in &cat.items {
                    if item.risk == "safe"
                        && !item.info_only
                        && !item.requires_admin
                        && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir")
                    {
                        self.selected_cleaner_paths.insert(item.path.clone());
                    }
                }
            }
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
                    let res = undo_session(&data_dir, &session_id);
                    let snap = load_snapshot(&data_dir, server_url.as_deref());
                    (res, snap)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                app.snapshot = outcome.1;
                match outcome.0 {
                    Ok(summary) => app.set_notice(
                        false,
                        format!(
                            "Undo complete: {} restored, {} failed.",
                            summary.restored_count, summary.failed_count
                        ),
                    ),
                    Err(e) => app.set_notice(true, e),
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
                    let res = undo_single_item(&data_dir, &item_id);
                    let snap = load_snapshot(&data_dir, server_url.as_deref());
                    (res, snap)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.busy_label = None;
                app.snapshot = outcome.1;
                match outcome.0 {
                    Ok(summary) => app.set_notice(
                        false,
                        format!(
                            "Item restore: {} restored, {} failed.",
                            summary.restored_count, summary.failed_count
                        ),
                    ),
                    Err(e) => app.set_notice(true, e),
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
                el.child(views::render_dry_run_modal(preview, palette, cx))
            })
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let config = LaunchConfig::from_args(&args);

    Application::new().run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("ctrl-1", NavOverview, None),
            KeyBinding::new("ctrl-2", NavStorage, None),
            KeyBinding::new("ctrl-3", NavDuplicates, None),
            KeyBinding::new("ctrl-4", NavCleaners, None),
            KeyBinding::new("ctrl-5", NavHistory, None),
            KeyBinding::new("ctrl-6", NavSettings, None),
            KeyBinding::new("ctrl-h", ToggleHighContrast, None),
            KeyBinding::new("ctrl-r", ReloadData, None),
            KeyBinding::new("escape", DismissModal, None),
            KeyBinding::new("ctrl-q", QuitApp, None),
        ]);

        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
        let cfg = config.clone();
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("ATLAS — System Intelligence".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| AtlasDesktopApp::new(cfg, cx));
                let handle = view.read(cx).focus_handle.clone();
                window.focus(&handle);
                view
            },
        );
        cx.activate(true);
    });
}
