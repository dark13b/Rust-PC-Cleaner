use super::primitives::{bento_card, card_header, pill_badge, BadgeTone};
use crate::app::AtlasDesktopApp;
use crate::i18n::t;
use crate::theme::{format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div};

/// Cleanup Planner page stub — full implementation owned by Wave 2 Builder 3.
pub(super) fn render_planner(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    _cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    bento_card(p)
        .child(card_header(
            t(lang, "planner.title"),
            Some(t(lang, "planner.subtitle")),
            Some(pill_badge(
                format_gb(app.snapshot.cleanup_plan.total_recoverable_gb),
                BadgeTone::Violet,
                p,
            )),
            p,
        ))
        .child(
            div()
                .py(px(10.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(format!(
                    "Loaded {} planned cleanup actions.",
                    app.snapshot.cleanup_plan.actions.len()
                )),
        )
}
