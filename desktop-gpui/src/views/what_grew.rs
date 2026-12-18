use super::primitives::{bento_card, card_header, pill_badge, secondary_button, BadgeTone};
use crate::app::AtlasDesktopApp;
use crate::i18n::t;
use crate::theme::ThemePalette;
use atlas_scanner::snapshots::DiffBaseline;
use gpui::{div, prelude::*, px, Context, Div};

/// What Grew snapshot diff panel (Wave 2 Builder 2 implements full snapshot diff UI).
#[allow(dead_code)]
pub(super) fn render_what_grew_panel(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let badge = app
        .what_grew_diff
        .as_ref()
        .map(|d| format!("{:+.2} GB", d.total_delta_gb))
        .unwrap_or_else(|| t(lang, "whatGrew.netDelta").to_string());

    bento_card(p)
        .child(card_header(
            t(lang, "whatGrew.title"),
            Some(t(lang, "whatGrew.subtitle")),
            Some(pill_badge(badge, BadgeTone::Blue, p)),
            p,
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(
                    secondary_button("wg-last-scan", t(lang, "whatGrew.lastScan"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.refresh_what_grew(DiffBaseline::LastScan, cx);
                        }),
                    ),
                )
                .child(
                    secondary_button("wg-last-week", t(lang, "whatGrew.lastWeek"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.refresh_what_grew(DiffBaseline::LastWeek, cx);
                        }),
                    ),
                ),
        )
}
