use super::primitives::{bento_card, card_header, pill_badge, BadgeTone};
use crate::app::AtlasDesktopApp;
use crate::i18n::t;
use crate::theme::ThemePalette;
use gpui::{div, prelude::*, px, Context, Div};

/// File Intelligence page stub — full implementation owned by Wave 2 Builder 2.
pub(super) fn render_files(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    _cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    bento_card(p)
        .child(card_header(
            t(lang, "files.title"),
            Some(t(lang, "files.subtitle")),
            Some(pill_badge(
                format!("{} files", app.snapshot.largest_files.len()),
                BadgeTone::Blue,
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
                    "Loaded {} clutter categories and {} largest active files.",
                    app.snapshot.unnecessary.categories.len(),
                    app.snapshot.largest_files.len()
                )),
        )
}
