use super::primitives::{bento_card, card_header, pill_badge, secondary_button, BadgeTone};
use crate::app::AtlasDesktopApp;
use crate::i18n::t;
use crate::theme::ThemePalette;
use gpui::{div, prelude::*, px, Context, Div};

/// Apps, Startup Manager & Uninstaller Leftovers page stub — full implementation owned by Wave 2 Builder 3.
pub(super) fn render_apps_startup(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    bento_card(p)
        .child(card_header(
            t(lang, "apps.title"),
            Some("Installed applications, startup impact & safe uninstall leftovers"),
            Some(pill_badge(
                format!("{} apps", app.snapshot.applications.total_installed_apps),
                BadgeTone::Blue,
                p,
            )),
            p,
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(
                    secondary_button("apps-refresh-startup", t(lang, "apps.startupManager"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_startup_overview(cx);
                        })),
                )
                .child(
                    secondary_button("apps-scan-orphans", t(lang, "apps.scanOrphansBtn"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_scan_orphaned_keys(cx);
                        })),
                ),
        )
}
