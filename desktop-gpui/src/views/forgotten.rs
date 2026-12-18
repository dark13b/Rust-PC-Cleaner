use super::primitives::{bento_card, card_header, pill_badge, BadgeTone};
use crate::app::AtlasDesktopApp;
use crate::i18n::t;
use crate::theme::ThemePalette;
use gpui::{div, prelude::*, px, Context, Div};

/// Forgotten Files page stub — full implementation owned by Wave 2 Builder 2.
pub(super) fn render_forgotten(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    _cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    bento_card(p)
        .child(card_header(
            t(lang, "forgotten.title"),
            Some(t(lang, "forgotten.subtitle")),
            Some(pill_badge(
                format!(
                    "{} items",
                    app.snapshot.forgotten.large_forgotten_files.len()
                ),
                BadgeTone::Amber,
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
                    "Loaded {} age buckets and {} inactive large files.",
                    app.snapshot.forgotten.age_buckets.len(),
                    app.snapshot.forgotten.large_forgotten_files.len()
                )),
        )
}
