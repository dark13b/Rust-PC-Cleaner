mod chrome;
mod cleaners;
mod duplicates;
mod history;
mod overview;
mod primitives;
mod settings;
mod storage;
mod treemap;

pub use chrome::{
    render_dry_run_modal, render_selection_action_bar, render_sidebar, render_status_banners,
    render_topbar,
};

use crate::app::AtlasDesktopApp;
use crate::nav::NavTab;
use crate::theme::ThemePalette;
use gpui::{Context, Div};

pub fn render_active_view(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    match app.active_tab {
        NavTab::Overview => overview::render_overview(app, p, cx),
        NavTab::Storage => storage::render_storage(app, p, cx),
        NavTab::Duplicates => duplicates::render_duplicates(app, p, cx),
        NavTab::Cleaners => cleaners::render_cleaners(app, p, cx),
        NavTab::History => history::render_history(app, p, cx),
        NavTab::Settings => settings::render_settings(app, p, cx),
    }
}
