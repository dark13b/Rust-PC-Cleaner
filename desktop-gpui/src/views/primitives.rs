use crate::app::AtlasDesktopApp;
use crate::theme::ThemePalette;
use gpui::{div, prelude::*, px, rgb, Div, FontWeight, Rgba, SharedString};
#[derive(Clone, Copy)]
pub(super) enum BadgeTone {
    Blue,
    Violet,
    Coral,
    Amber,
    Neutral,
}

fn badge_colors(tone: BadgeTone, p: ThemePalette) -> (Rgba, Rgba, Rgba) {
    match tone {
        BadgeTone::Blue => (p.accent_soft, p.accent_text, p.border_strong),
        BadgeTone::Violet => (p.violet_soft, p.violet, p.violet_border),
        BadgeTone::Coral => (p.danger_soft, p.danger_text, p.danger_border),
        BadgeTone::Amber => (p.warning_soft, p.warning_text, p.warning_border),
        BadgeTone::Neutral => (p.bg_hover, p.text_secondary, p.border),
    }
}

pub(super) fn pill_badge(label: impl Into<SharedString>, tone: BadgeTone, p: ThemePalette) -> Div {
    let (bg, fg, border) = badge_colors(tone, p);
    div()
        .flex_shrink_0()
        .px(px(10.0))
        .py(px(3.0))
        .rounded(px(999.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(label.into())
}

/// `.bento-card` equivalent: white surface, subtle `#ECEAE4` border (2px `#FFFFFF` in HC), 20px radius.
pub(super) fn bento_card(p: ThemePalette) -> Div {
    let base = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(20.0))
        .rounded(px(20.0))
        .bg(p.bg_surface)
        .border_color(p.border);
    if p.high_contrast {
        base.border_2()
    } else {
        base.border_1()
    }
}

pub(super) fn card_header(
    title: &str,
    subtitle: Option<&str>,
    right: Option<Div>,
    p: ThemePalette,
) -> Div {
    let mut left = div().flex().flex_col().gap(px(2.0)).child(
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary)
            .child(title.to_string()),
    );
    if let Some(sub) = subtitle {
        left = left.child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child(sub.to_string()),
        );
    }

    let mut row = div()
        .flex()
        .flex_row()
        .items_start()
        .justify_between()
        .gap(px(12.0))
        .child(left);
    if let Some(action_el) = right {
        row = row.child(action_el);
    }
    row
}

pub(super) fn primary_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(8.0))
        .rounded(px(12.0))
        .bg(p.accent)
        .text_color(p.accent_fg)
        .border_1()
        .border_color(if p.high_contrast { p.border } else { p.accent })
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(label.into())
}

pub(super) fn secondary_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(12.0))
        .bg(p.bg_surface)
        .text_color(p.text_primary)
        .border_1()
        .border_color(p.border_input)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |s| s.bg(p.bg_hover))
        .child(label.into())
}

pub(super) fn danger_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let (bg, fg, border) = if p.high_contrast {
        (p.accent, p.accent_fg, p.border)
    } else {
        (p.danger, rgb(0xffffff), p.danger)
    };
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(8.0))
        .rounded(px(12.0))
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(border)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(label.into())
}

pub(super) fn subtle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    tone: BadgeTone,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let (bg, fg, border) = badge_colors(tone, p);
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(10.0))
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(border)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(label.into())
}

pub(super) fn score_color(score: f64, p: ThemePalette) -> Rgba {
    if p.high_contrast {
        if score >= 60.0 {
            p.accent_text
        } else if score >= 45.0 {
            p.warning
        } else {
            p.danger
        }
    } else if score >= 80.0 {
        rgb(0x3b82f6)
    } else if score >= 60.0 {
        rgb(0x7c3aed)
    } else if score >= 45.0 {
        rgb(0xf59e0b)
    } else {
        rgb(0xf43f5e)
    }
}

/// Visual ring indicator matching `ScoreRing` from `dashboard/src/components/UiPrimitives.tsx`.
pub(super) fn score_ring_widget(score: f64, label: &str, p: ThemePalette) -> Div {
    let clamped = score.clamp(0.0, 100.0);
    let ring_col = score_color(clamped, p);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(116.0))
                .h(px(116.0))
                .rounded(px(999.0))
                .bg(p.track_bg)
                .p(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size_full()
                        .rounded(px(999.0))
                        .bg(p.bg_surface)
                        .border_2()
                        .border_color(ring_col)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_2xl()
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(format!("{:.0}", clamped)),
                        )
                        .child(div().text_xs().text_color(p.text_muted).child("/100")),
                ),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .child(label.to_string()),
        )
}

pub(super) fn kpi_tile(
    id: impl Into<SharedString>,
    label: &str,
    value: String,
    sub: String,
    accent: Rgba,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let card = div()
        .id(id.into())
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(200.0))
        .gap(px(6.0))
        .p(px(16.0))
        .rounded(px(20.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .cursor_pointer()
        .hover(move |s| s.border_color(p.border_strong))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child(label.to_uppercase()),
                )
                .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(accent)),
        )
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(accent)
                .child(value),
        )
        .child(div().text_xs().text_color(p.text_muted).child(sub));

    if p.high_contrast {
        card.border_2()
    } else {
        card.border_1()
    }
}

pub(super) fn render_freshness_bar(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
    let s = &app.snapshot.summary;
    let machine_note = if s.machine_model.is_empty() {
        format!("{} · {}", s.machine_name, s.os_caption)
    } else {
        format!(
            "{} · {} · {}",
            s.machine_name, s.machine_model, s.os_caption
        )
    };

    let bar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(9.0))
        .rounded(px(12.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(p.accent))
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child(format!("Snapshot measured: {}", s.generated_at)),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_secondary)
                .child(machine_note),
        );

    if p.high_contrast {
        bar.border_2()
    } else {
        bar.border_1()
    }
}

pub(super) fn short_folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

pub(super) fn truncate_str(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        s.to_string()
    } else if max_chars > 1 {
        let mut out: String = chars[..max_chars - 1].iter().collect();
        out.push('…');
        out
    } else {
        chars.first().map(|c| c.to_string()).unwrap_or_default()
    }
}

pub(super) fn metric_row(label: &str, value: String, val_color: Rgba, p: ThemePalette) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .pb(px(6.0))
        .border_b_1()
        .border_color(p.border_subtle)
        .child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(val_color)
                .child(value),
        )
}

pub(super) fn roadmap_tile(
    id: impl Into<SharedString>,
    step: &str,
    title: &str,
    desc: &str,
    impact: impl Into<SharedString>,
    tone: BadgeTone,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(210.0))
        .gap(px(6.0))
        .p(px(14.0))
        .rounded(px(16.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .cursor_pointer()
        .hover(move |s| s.border_color(p.border_strong).bg(p.accent_soft))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(p.accent_text)
                        .child(step.to_string()),
                )
                .child(pill_badge(impact, tone, p)),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(p.text_primary)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child(desc.to_string()),
        )
}
