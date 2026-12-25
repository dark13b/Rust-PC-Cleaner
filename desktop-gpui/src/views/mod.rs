mod apps_startup;
mod chrome;
mod cleaners;
mod dev_workspace;
mod duplicates;
mod files;
mod forgotten;
mod history;
pub mod modals;
mod overview;
mod planner;
pub mod primitives;
mod security_privacy;
mod settings;
mod storage;
mod system_health;
mod treemap;
mod what_grew;

pub use chrome::{
    render_language_popover, render_selection_action_bar, render_sidebar, render_status_banners,
    render_topbar,
};
pub use cleaners::OrganizerCachedScan;
pub use modals::{
    filtered_palette_commands, render_command_palette_modal, render_compress_confirm_modal,
    render_dry_run_modal, render_inspector_drawer, render_restore_confirm_modal,
    render_startup_confirm_modal, PaletteAction,
};
#[allow(unused_imports)]
pub use primitives::render_toast_overlay;
pub use primitives::{
    render_active_tooltip_overlay, render_toast_stack, HoldConfirmState, PrecisionFilterState,
    ToastNotification, ToastQueue, ToastVariant,
};
pub(crate) use storage::resolve_current_entries;
pub use treemap::{
    aggregate_and_layout_treemap, resolve_treemap_enter_action, step_treemap_index,
    step_treemap_zoom, treemap_layout_height, TreemapEnterAction,
};

use crate::app::AtlasDesktopApp;
use crate::nav::NavTab;
use crate::theme::ThemePalette;
use gpui::{div, prelude::*, px, Context, Div};

pub fn render_active_view(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let inner = match app.active_tab {
        NavTab::Overview => overview::render_overview(app, p, cx),
        NavTab::Cleaners => cleaners::render_cleaners(app, p, cx),
        NavTab::Storage => storage::render_storage(app, p, cx),
        NavTab::Files => files::render_files(app, p, cx),
        NavTab::Duplicates => duplicates::render_duplicates(app, p, cx),
        NavTab::Forgotten => forgotten::render_forgotten(app, p, cx),
        NavTab::DevWorkspace => dev_workspace::render_dev_workspace(app, p, cx),
        NavTab::AppsStartup => apps_startup::render_apps_startup(app, p, cx),
        NavTab::SystemHealth => system_health::render_system_health(app, p, cx),
        NavTab::SecurityPrivacy => security_privacy::render_security_privacy(app, p, cx),
        NavTab::Planner => planner::render_planner(app, p, cx),
        NavTab::History => history::render_history(app, p, cx),
        NavTab::Settings => settings::render_settings(app, p, cx),
    };

    div().w_full().max_w(px(1480.0)).mx_auto().child(inner)
}
