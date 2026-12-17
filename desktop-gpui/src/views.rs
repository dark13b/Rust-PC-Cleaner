use crate::backend::RecyclePreview;
use crate::theme::{format_bytes, format_gb, ThemePalette};
use crate::{AtlasDesktopApp, NavTab};
use atlas_scanner::ai_advisor::LlmProvider;
use gpui::{div, prelude::*, px, rgb, Context, Div, FontWeight, Rgba, SharedString};

#[derive(Clone, Copy)]
enum BadgeTone {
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

fn pill_badge(label: impl Into<SharedString>, tone: BadgeTone, p: ThemePalette) -> Div {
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
fn bento_card(p: ThemePalette) -> Div {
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

fn card_header(title: &str, subtitle: Option<&str>, right: Option<Div>, p: ThemePalette) -> Div {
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

fn primary_button(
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

fn secondary_button(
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

fn danger_button(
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

fn subtle_button(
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

fn score_color(score: f64, p: ThemePalette) -> Rgba {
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
fn score_ring_widget(score: f64, label: &str, p: ThemePalette) -> Div {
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

fn kpi_tile(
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

fn render_freshness_bar(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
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

/// Real 2D Squarified Treemap rectangle matching `dashboard/src/components/Charts.tsx`.
#[derive(Clone, Debug, PartialEq)]
pub struct TreemapRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub name: String,
    pub path: String,
    pub gb: f64,
    pub color_idx: usize,
}

fn worst_aspect(areas: &[f64], short_side: f64) -> f64 {
    let sum: f64 = areas.iter().sum();
    if sum <= 0.0 || short_side <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = short_side * short_side;
    let mut max_a = 0.0_f64;
    let mut min_a = f64::INFINITY;
    for &a in areas {
        if a > max_a {
            max_a = a;
        }
        if a < min_a {
            min_a = a;
        }
    }
    ((s2 * max_a) / (sum * sum)).max((sum * sum) / (s2 * min_a))
}

/// Bruls-Huizing-van Wijk Squarified Treemap layout (1-to-1 with `layoutTreemap` in `Charts.tsx`).
pub fn layout_squarified_treemap(
    items: &[(String, String, u64, f64)],
    width: f32,
    height: f32,
) -> Vec<TreemapRect> {
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let mut positive: Vec<(usize, &str, &str, u64, f64)> = items
        .iter()
        .enumerate()
        .filter(|(_, (_, _, bytes, _))| *bytes > 0)
        .map(|(idx, (name, path, bytes, gb))| (idx, name.as_str(), path.as_str(), *bytes, *gb))
        .collect();
    positive.sort_by_key(|a| std::cmp::Reverse(a.3));

    let total: f64 = positive.iter().map(|d| d.3 as f64).sum();
    if positive.is_empty() || total <= 0.0 {
        return Vec::new();
    }

    let area_scale = (width as f64 * height as f64) / total;
    let scaled: Vec<(usize, &str, &str, f64, f64)> = positive
        .into_iter()
        .map(|(idx, name, path, bytes, gb)| (idx, name, path, bytes as f64 * area_scale, gb))
        .collect();

    let mut out = Vec::with_capacity(scaled.len());
    let mut rx = 0.0_f64;
    let mut ry = 0.0_f64;
    let mut rw = width as f64;
    let mut rh = height as f64;
    let mut i = 0;

    while i < scaled.len() {
        let horizontal = rw >= rh;
        let short_side = (if horizontal { rh } else { rw }).max(1.0);
        let mut row = vec![scaled[i]];
        let mut row_areas = vec![scaled[i].3];
        i += 1;

        while i < scaled.len() {
            let mut next_areas = row_areas.clone();
            next_areas.push(scaled[i].3);
            if worst_aspect(&next_areas, short_side) <= worst_aspect(&row_areas, short_side) {
                row.push(scaled[i]);
                row_areas.push(scaled[i].3);
                i += 1;
            } else {
                break;
            }
        }

        let row_area: f64 = row_areas.iter().sum();
        if horizontal {
            let strip_w = (row_area / short_side).min(rw).max(0.0);
            let mut cy = ry;
            for r in &row {
                let h = (r.3 / strip_w.max(1e-6)).min((ry + rh) - cy).max(0.0);
                out.push(TreemapRect {
                    x: rx as f32,
                    y: cy as f32,
                    w: strip_w as f32,
                    h: h as f32,
                    name: r.1.to_string(),
                    path: r.2.to_string(),
                    gb: r.4,
                    color_idx: r.0,
                });
                cy += h;
            }
            rx += strip_w;
            rw = (rw - strip_w).max(0.0);
        } else {
            let strip_h = (row_area / short_side).min(rh).max(0.0);
            let mut cx = rx;
            for r in &row {
                let w = (r.3 / strip_h.max(1e-6)).min((rx + rw) - cx).max(0.0);
                out.push(TreemapRect {
                    x: cx as f32,
                    y: ry as f32,
                    w: w as f32,
                    h: strip_h as f32,
                    name: r.1.to_string(),
                    path: r.2.to_string(),
                    gb: r.4,
                    color_idx: r.0,
                });
                cx += w;
            }
            ry += strip_h;
            rh = (rh - strip_h).max(0.0);
        }
    }

    out
}

fn short_folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

fn truncate_str(s: &str, max_chars: usize) -> String {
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

pub fn render_sidebar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let mut nav_list = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .px(px(12.0))
        .py(px(12.0));
    let mut last_group: Option<&str> = None;

    for tab in NavTab::ALL {
        let group = tab.section_group();
        if last_group != Some(group) {
            if last_group.is_some() {
                nav_list = nav_list.child(div().h(px(6.0)));
            }
            nav_list = nav_list.child(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_muted)
                    .child(group),
            );
            last_group = Some(group);
        }

        let active = app.active_tab == tab;
        let bg = if active { p.accent_soft } else { p.bg_sidebar };
        let fg = if active {
            p.accent_text
        } else {
            p.text_secondary
        };
        let border = if active {
            p.border_strong
        } else {
            p.bg_sidebar
        };
        let icon_color = if active { p.accent } else { p.text_muted };

        nav_list = nav_list.child(
            div()
                .id(SharedString::from(format!("nav-{:?}", tab)))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(12.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_color(fg)
                .cursor_pointer()
                .hover(move |s| {
                    if active {
                        s
                    } else {
                        s.bg(p.bg_hover).text_color(p.text_primary)
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_tab(tab, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(9.0))
                        .child(div().w(px(3.0)).h(px(16.0)).rounded(px(2.0)).bg(if active {
                            p.accent
                        } else {
                            p.bg_sidebar
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(icon_color)
                                .child(tab.icon_glyph()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .child(tab.label()),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child(tab.shortcut()),
                ),
        );
    }

    let c_used_pct = app
        .snapshot
        .drives
        .iter()
        .find(|d| d.root.to_uppercase().starts_with('C'))
        .or_else(|| app.snapshot.drives.first())
        .map(|d| d.used_pct)
        .unwrap_or(0.0);
    let score = app.snapshot.summary.overall_score;

    let companion_card = div()
        .mx(px(12.0))
        .mb(px(10.0))
        .p(px(12.0))
        .rounded(px(16.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(px(8.0))
                                .h(px(8.0))
                                .rounded(px(999.0))
                                .bg(score_color(score, p)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child("ATLAS Companion"),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.accent_text)
                        .child(format!("{:.0}/100", score)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .text_xs()
                .text_color(p.text_muted)
                .child(format!("Drive C: {:.0}%", c_used_pct))
                .child(format!(
                    "Safe: {}",
                    format_gb(app.snapshot.summary.low_risk_recoverable_gb)
                )),
        );

    let conn_label = if app.snapshot.server_connected {
        "API Live"
    } else {
        "Rust Read-Only"
    };
    let conn_dot = if app.snapshot.server_connected {
        p.success
    } else {
        p.accent
    };

    let sidebar = div()
        .flex()
        .flex_col()
        .justify_between()
        .w(px(256.0))
        .h_full()
        .bg(p.bg_sidebar)
        .border_color(p.border)
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .px(px(20.0))
                        .py(px(16.0))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(36.0))
                                .rounded(px(14.0))
                                .bg(p.brand_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_base()
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_color(p.brand_fg)
                                .child("✦"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::EXTRA_BOLD)
                                        .text_color(p.text_primary)
                                        .child("ATLAS"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(p.text_muted)
                                        .child("System Intelligence"),
                                ),
                        ),
                )
                .child(nav_list),
        )
        .child(
            div().flex().flex_col().child(companion_card).child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(16.0))
                    .py(px(12.0))
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(conn_dot))
                            .child(div().text_xs().text_color(p.text_muted).child("Local-only")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent_text)
                            .child(conn_label),
                    ),
            ),
        );

    if p.high_contrast {
        sidebar.border_r_2()
    } else {
        sidebar.border_r_1()
    }
}

pub fn render_topbar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let contrast_label = if app.high_contrast {
        "High Contrast: ON"
    } else {
        "Contrast (Ctrl+H)"
    };
    let status_pill = if app.snapshot.server_connected {
        pill_badge("API Connected", BadgeTone::Blue, p)
    } else {
        pill_badge("Read-Only Safe", BadgeTone::Blue, p)
    };

    let bar = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(24.0))
        .py(px(14.0))
        .bg(p.bg_topbar)
        .border_color(p.border)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(app.active_tab.label()),
                        )
                        .child(div().text_xs().text_color(p.text_muted).child(format!(
                            "{} · {}",
                            app.snapshot.summary.machine_name,
                            app.config.data_dir.display()
                        ))),
                )
                .child(status_pill),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    secondary_button("btn-hc", contrast_label, p)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_high_contrast(cx))),
                )
                .child(
                    secondary_button("btn-reload", "Reload (Ctrl+R)", p)
                        .on_click(cx.listener(|this, _, _, cx| this.reload_snapshot(cx))),
                )
                .child(
                    primary_button(
                        "btn-scan",
                        if app.busy_label.is_some() {
                            "Scanning..."
                        } else {
                            "Refresh Audit"
                        },
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.trigger_storage_scan(cx))),
                ),
        );

    if p.high_contrast {
        bar.border_b_2()
    } else {
        bar.border_b_1()
    }
}

pub fn render_status_banners(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let mut wrap = div().flex().flex_col();

    if let Some(busy) = &app.busy_label {
        wrap = wrap.child(
            div()
                .mx(px(24.0))
                .mt(px(12.0))
                .px(px(14.0))
                .py(px(9.0))
                .rounded(px(12.0))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.border_strong)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.accent_text)
                .child(busy.clone()),
        );
    }

    if let Some(notice) = &app.notice {
        let (bg, fg, border) = if notice.is_error {
            (p.danger_soft, p.danger_text, p.danger_border)
        } else {
            (p.success_soft, p.success, p.success_border)
        };
        wrap = wrap.child(
            div()
                .mx(px(24.0))
                .mt(px(10.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(14.0))
                .py(px(9.0))
                .rounded(px(12.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .child(notice.message.clone()),
                )
                .child(
                    div()
                        .id("dismiss-notice")
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(8.0))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        }))
                        .child("Dismiss"),
                ),
        );
    }

    wrap
}

pub fn render_active_view(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    match app.active_tab {
        NavTab::Overview => render_overview(app, p, cx),
        NavTab::Storage => render_storage(app, p, cx),
        NavTab::Duplicates => render_duplicates(app, p, cx),
        NavTab::Cleaners => render_cleaners(app, p, cx),
        NavTab::History => render_history(app, p, cx),
        NavTab::Settings => render_settings(app, p, cx),
    }
}

fn render_category_bars(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
    let mut rows = div().flex().flex_col().gap(px(10.0));
    if app.snapshot.categories.is_empty() {
        return rows.child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child("No category breakdown yet. Click 'Refresh Audit' to scan local drives."),
        );
    }

    let max_bytes = app
        .snapshot
        .categories
        .iter()
        .map(|c| c.bytes)
        .max()
        .unwrap_or(1)
        .max(1);

    for (idx, c) in app.snapshot.categories.iter().take(7).enumerate() {
        let color = p.treemap_bars[idx % p.treemap_bars.len()];
        let bar_w = ((c.bytes as f64 / max_bytes as f64) * 360.0).max(8.0) as f32;
        rows = rows.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .w(px(120.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(color))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child(truncate_str(&c.category, 14)),
                        ),
                )
                .child(
                    div()
                        .w(px(360.0))
                        .h(px(10.0))
                        .rounded(px(999.0))
                        .bg(p.track_bg)
                        .overflow_hidden()
                        .child(div().w(px(bar_w)).h_full().rounded(px(999.0)).bg(color)),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(format!("{} ({} files)", format_gb(c.gb), c.count)),
                ),
        );
    }
    rows
}

fn render_overview(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let s = &app.snapshot.summary;

    let mut drives_list = div().flex().flex_col().gap(px(12.0));
    if app.snapshot.drives.is_empty() {
        drives_list =
            drives_list.child(div().py(px(16.0)).text_xs().text_color(p.text_muted).child(
                "No drive telemetry loaded yet. Click 'Refresh Audit' to index your drives.",
            ));
    } else {
        for d in &app.snapshot.drives {
            let fill_px = ((d.used_pct.clamp(0.0, 100.0) / 100.0) * 440.0) as f32;
            let (bar_color, tone) = if d.used_pct >= 90.0 {
                (p.danger, BadgeTone::Coral)
            } else if d.used_pct >= 75.0 {
                (p.warning, BadgeTone::Amber)
            } else {
                (p.treemap_bars[0], BadgeTone::Blue)
            };
            drives_list = drives_list.child(
                div()
                    .p(px(12.0))
                    .rounded(px(14.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(p.text_primary)
                                            .child(d.root.clone()),
                                    )
                                    .child(pill_badge(format!("{:.0}% used", d.used_pct), tone, p)),
                            )
                            .child(div().text_xs().text_color(p.text_secondary).child(format!(
                                "{} / {} ({} free)",
                                format_gb(d.used_gb),
                                format_gb(d.total_gb),
                                format_gb(d.free_gb),
                            ))),
                    )
                    .child(
                        div()
                            .w(px(440.0))
                            .h(px(10.0))
                            .rounded(px(999.0))
                            .bg(p.track_bg)
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(px(fill_px))
                                    .h_full()
                                    .rounded(px(999.0))
                                    .bg(bar_color),
                            ),
                    ),
            );
        }
    }

    let hero_health_card = bento_card(p)
        .flex_1()
        .min_w(px(400.0))
        .child(card_header(
            "Overall System Health",
            Some("Weighted score across storage, safety, and duplicates"),
            Some(pill_badge("Read-Only Audit", BadgeTone::Blue, p)),
            p,
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(24.0))
                .child(score_ring_widget(s.overall_score, "Health Index", p))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(8.0))
                        .child(metric_row(
                            "Recoverable Storage",
                            format_gb(s.estimated_recoverable_gb),
                            p.accent_text,
                            p,
                        ))
                        .child(metric_row(
                            "Critical Issues",
                            format!("{}", s.critical_issues_total),
                            p.danger_text,
                            p,
                        ))
                        .child(metric_row(
                            "Files Inspected",
                            format!("{}", s.files_inspected),
                            p.text_primary,
                            p,
                        ))
                        .child(metric_row(
                            "Drives Scanned",
                            format!("{} local drive(s)", s.drives_scanned),
                            p.text_primary,
                            p,
                        )),
                ),
        );

    let hero_drives_card = bento_card(p)
        .flex_1()
        .min_w(px(440.0))
        .child(card_header(
            "Drives & Capacity",
            Some("Live local volume utilization and headroom"),
            Some(
                div().child(
                    subtle_button("ov-open-storage", "Explore Treemap →", BadgeTone::Blue, p)
                        .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Storage, cx))),
                ),
            ),
            p,
        ))
        .child(drives_list);

    let kpi_strip = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(14.0))
        .child(
            kpi_tile(
                "kpi-recoverable",
                "Reclaimable Space",
                format_gb(s.estimated_recoverable_gb),
                format!("Safe tier: {}", format_gb(s.low_risk_recoverable_gb)),
                p.accent_text,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Cleaners, cx))),
        )
        .child(
            kpi_tile(
                "kpi-duplicates",
                "Verified Duplicates",
                format!("{}", s.verified_duplicate_files),
                format!("{} BLAKE3 groups", s.verified_duplicate_groups),
                p.violet,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Duplicates, cx))),
        )
        .child(
            kpi_tile(
                "kpi-used",
                "Storage Used",
                format_gb(s.total_used_gb),
                format!(
                    "{} free of {}",
                    format_gb(s.total_free_gb),
                    format_gb(s.total_capacity_gb)
                ),
                p.warning,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Storage, cx))),
        )
        .child(
            kpi_tile(
                "kpi-history",
                "Undo Journal",
                format!("{} sessions", app.snapshot.history.total_sessions),
                format!(
                    "Last batch: {} ({})",
                    app.snapshot.history.last_restorable_item_count,
                    format_bytes(app.snapshot.history.last_restorable_bytes)
                ),
                p.danger_text,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::History, cx))),
        );

    let roadmap_card = bento_card(p)
        .child(card_header(
            "Guided Action Roadmap",
            Some("Safe, reversible steps — dry-run preview before every Recycle Bin action"),
            Some(pill_badge("4 Steps", BadgeTone::Blue, p)),
            p,
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(12.0))
                .child(
                    roadmap_tile(
                        "rm-storage",
                        "STEP 01",
                        "Explore Storage Treemap",
                        "Inspect proportional folder usage and top space consumers",
                        "Visual Map",
                        BadgeTone::Blue,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Storage, cx))),
                )
                .child(
                    roadmap_tile(
                        "rm-dups",
                        "STEP 02",
                        "Review Exact Duplicates",
                        "BLAKE3 verified groups with strict keep-at-least-1 guard",
                        format!("{} groups", s.verified_duplicate_groups),
                        BadgeTone::Violet,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Duplicates, cx))),
                )
                .child(
                    roadmap_tile(
                        "rm-cleaners",
                        "STEP 03",
                        "Scan Safe Cleaners",
                        "Inspect reproducible caches, temp files, and dev build outputs",
                        format!("Safe {}", format_gb(s.low_risk_recoverable_gb)),
                        BadgeTone::Amber,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_tab(NavTab::Cleaners, cx);
                        this.trigger_cleaners_scan(cx);
                    })),
                )
                .child(
                    roadmap_tile(
                        "rm-undo",
                        "STEP 04",
                        "History & 1-Click Undo",
                        "Every recycle action is journaled for instant restoration",
                        format!("{} sessions", app.snapshot.history.total_sessions),
                        BadgeTone::Coral,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::History, cx))),
                ),
        );

    let category_card = bento_card(p)
        .child(card_header(
            "Storage by Category",
            Some("File type distribution across indexed local drives"),
            Some(pill_badge(
                format!("{} categories", app.snapshot.categories.len()),
                BadgeTone::Violet,
                p,
            )),
            p,
        ))
        .child(render_category_bars(app, p));

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(render_freshness_bar(app, p))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(18.0))
                .child(hero_health_card)
                .child(hero_drives_card),
        )
        .child(kpi_strip)
        .child(roadmap_card)
        .child(category_card)
}

fn metric_row(label: &str, value: String, val_color: Rgba, p: ThemePalette) -> Div {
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

fn roadmap_tile(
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

fn render_storage(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let max_dir_bytes = app
        .snapshot
        .largest_dirs
        .first()
        .map(|d| d.bytes.max(1))
        .unwrap_or(1);

    let treemap_w = 960.0_f32;
    let treemap_h = 288.0_f32;
    let treemap_input: Vec<(String, String, u64, f64)> = app
        .snapshot
        .largest_dirs
        .iter()
        .take(18)
        .map(|d| (short_folder_name(&d.path), d.path.clone(), d.bytes, d.gb))
        .collect();
    let rects = layout_squarified_treemap(&treemap_input, treemap_w, treemap_h);

    let mut treemap_canvas = div()
        .relative()
        .w(px(treemap_w))
        .h(px(treemap_h))
        .rounded(px(14.0))
        .bg(p.bg_surface_alt)
        .overflow_hidden();

    if rects.is_empty() {
        treemap_canvas = treemap_canvas
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_muted)
                    .child("No folder breakdown available yet. Click 'Refresh Audit' to populate the Squarified Treemap."),
            );
    } else {
        for (idx, r) in rects.iter().enumerate() {
            if r.w < 24.0 || r.h < 22.0 {
                continue;
            }
            let fill = p.treemap_bars[r.color_idx % p.treemap_bars.len()];
            let path_for_click = r.path.clone();
            let max_chars = ((r.w - 14.0) / 7.2).max(4.0) as usize;
            let show_size = r.h >= 44.0 && r.w >= 58.0;

            let mut tile = div()
                .id(SharedString::from(format!("tm-tile-{}", idx)))
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .rounded(px(8.0))
                .bg(fill)
                .border_2()
                .border_color(p.bg_surface)
                .p(px(7.0))
                .overflow_hidden()
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_dry_run_preview(vec![path_for_click.clone()], "Treemap Folder", cx);
                }))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xffffff))
                        .child(truncate_str(&r.name, max_chars)),
                );

            if show_size {
                tile = tile.child(
                    div()
                        .text_xs()
                        .text_color(rgb(0xf8fafc))
                        .child(format_gb(r.gb)),
                );
            }
            treemap_canvas = treemap_canvas.child(tile);
        }
    }

    let mut folder_rows = div().flex().flex_col().gap(px(8.0));
    if app.snapshot.largest_dirs.is_empty() {
        folder_rows = folder_rows.child(div().text_xs().text_color(p.text_muted).child(
            "No folder breakdown available yet. Run a storage scan to populate top folders.",
        ));
    } else {
        for (idx, folder) in app.snapshot.largest_dirs.iter().take(15).enumerate() {
            let bar_w = ((folder.bytes as f64 / max_dir_bytes as f64) * 260.0).max(8.0) as f32;
            let bar_color = p.treemap_bars[idx % p.treemap_bars.len()];
            let is_sel = app.selected_storage_paths.contains(&folder.path);
            let path_for_sel = folder.path.clone();
            let path_for_btn = folder.path.clone();
            folder_rows = folder_rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(if is_sel {
                        p.accent_soft
                    } else {
                        p.bg_surface_alt
                    })
                    .border_1()
                    .border_color(if is_sel { p.border_strong } else { p.border })
                    .child(
                        div()
                            .id(SharedString::from(format!("st-dir-sel-{}", idx)))
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_storage_path(&path_for_sel, cx);
                            }))
                            .child(pill_badge(
                                if is_sel { "[x]" } else { "[ ]" },
                                if is_sel {
                                    BadgeTone::Amber
                                } else {
                                    BadgeTone::Neutral
                                },
                                p,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(short_folder_name(&folder.path)),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .text_xs()
                                                    .text_color(p.text_muted)
                                                    .child(folder.path.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .w(px(220.0))
                                                    .h(px(7.0))
                                                    .rounded(px(999.0))
                                                    .bg(p.track_bg)
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .w(px(bar_w.min(220.0)))
                                                            .h_full()
                                                            .rounded(px(999.0))
                                                            .bg(bar_color),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(format_bytes(folder.bytes)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(p.text_muted)
                                                    .child(format!("{} files", folder.files)),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        subtle_button(format!("prev-dir-{}", idx), "Recycle", BadgeTone::Coral, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_dry_run_preview(
                                    vec![path_for_btn.clone()],
                                    "Top Folder",
                                    cx,
                                );
                            })),
                    ),
            );
        }
    }

    let mut file_rows = div().flex().flex_col().gap(px(8.0));
    if app.snapshot.largest_files.is_empty() {
        file_rows = file_rows.child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child("No largest files indexed yet."),
        );
    } else {
        for (idx, f) in app.snapshot.largest_files.iter().take(12).enumerate() {
            let is_sel = app.selected_storage_paths.contains(&f.path);
            let path_for_sel = f.path.clone();
            let path_for_btn = f.path.clone();
            file_rows = file_rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(if is_sel {
                        p.accent_soft
                    } else {
                        p.bg_surface_alt
                    })
                    .border_1()
                    .border_color(if is_sel { p.border_strong } else { p.border })
                    .child(
                        div()
                            .id(SharedString::from(format!("st-file-sel-{}", idx)))
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_storage_path(&path_for_sel, cx);
                            }))
                            .child(pill_badge(
                                if is_sel { "[x]" } else { "[ ]" },
                                if is_sel {
                                    BadgeTone::Amber
                                } else {
                                    BadgeTone::Neutral
                                },
                                p,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(f.name.clone()),
                                            )
                                            .child(pill_badge(
                                                f.category.clone(),
                                                BadgeTone::Neutral,
                                                p,
                                            ))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.accent_text)
                                                    .child(format!("{:.1} MB", f.mb)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_xs()
                                            .text_color(p.text_muted)
                                            .child(f.path.clone()),
                                    ),
                            ),
                    )
                    .child(
                        subtle_button(format!("prev-file-{}", idx), "Recycle", BadgeTone::Coral, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_dry_run_preview(
                                    vec![path_for_btn.clone()],
                                    "Largest File",
                                    cx,
                                );
                            })),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(render_freshness_bar(app, p))
        .when_some(app.config.focus_path.clone(), |el, fp| {
            el.child(
                bento_card(p).child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(pill_badge("Explorer Focus", BadgeTone::Blue, p))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(fp),
                        ),
                ),
            )
        })
        .child(
            bento_card(p)
                .child(card_header(
                    "Interactive Storage Treemap",
                    Some("Proportional 2D squarified layout — click any tile for Dry-Run Recycle preview"),
                    Some(pill_badge("All Local Drives", BadgeTone::Blue, p)),
                    p,
                ))
                .child(treemap_canvas),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Storage by Category",
                    Some("File category breakdown across scanned volumes"),
                    None,
                    p,
                ))
                .child(render_category_bars(app, p)),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Top Space-Consuming Folders",
                    Some("Sorted by total recursive size"),
                    Some(pill_badge(
                        format!("Top {}", app.snapshot.largest_dirs.len().min(15)),
                        BadgeTone::Neutral,
                        p,
                    )),
                    p,
                ))
                .child(folder_rows),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Largest Files",
                    Some("Individual heavy files detected on disk"),
                    Some(pill_badge(
                        format!("Top {}", app.snapshot.largest_files.len().min(12)),
                        BadgeTone::Neutral,
                        p,
                    )),
                    p,
                ))
                .child(file_rows),
        )
}

fn render_duplicates(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let mut list = div().flex().flex_col().gap(px(14.0));

    if app.snapshot.duplicate_groups.is_empty() {
        list = list.child(
            bento_card(p).child(
                div()
                    .text_xs()
                    .text_color(p.text_muted)
                    .child("No verified BLAKE3 duplicate groups found (or all groups ignored)."),
            ),
        );
    } else {
        for (g_idx, group) in app.snapshot.duplicate_groups.iter().enumerate() {
            let selected_set = app.selected_dup_paths.get(&group.hash);
            let selected_count = selected_set.map(|s| s.len()).unwrap_or(0);
            let hash_select_red = group.hash.clone();
            let hash_preview = group.hash.clone();
            let hash_ignore = group.hash.clone();

            let mut file_rows = div().flex().flex_col().gap(px(6.0));
            for (f_idx, f) in group.files.iter().enumerate() {
                let is_selected = selected_set.map(|s| s.contains(&f.path)).unwrap_or(false);
                let hash_toggle = group.hash.clone();
                let path_toggle = f.path.clone();
                let total_copies = group.copies;

                let checkbox_label = if is_selected {
                    "[x] Recycle"
                } else {
                    "[ ] Keep"
                };

                file_rows = file_rows.child(
                    div()
                        .id(SharedString::from(format!("dup-{}-{}", g_idx, f_idx)))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(if is_selected {
                            p.accent_soft
                        } else {
                            p.bg_surface_alt
                        })
                        .border_1()
                        .border_color(if is_selected {
                            p.border_strong
                        } else {
                            p.border
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_duplicate_path(
                                &hash_toggle,
                                total_copies,
                                &path_toggle,
                                cx,
                            );
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .gap(px(10.0))
                                .child(pill_badge(
                                    checkbox_label,
                                    if is_selected {
                                        BadgeTone::Amber
                                    } else {
                                        BadgeTone::Neutral
                                    },
                                    p,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_xs()
                                        .text_color(p.text_primary)
                                        .child(f.path.clone()),
                                ),
                        )
                        .when(f.is_recommended_keep, |el| {
                            el.child(pill_badge("Recommended Keep", BadgeTone::Blue, p))
                        }),
                );
            }

            list = list.child(
                bento_card(p)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.text_primary)
                                                    .child(
                                                        group
                                                            .files
                                                            .first()
                                                            .map(|f| f.name.as_str())
                                                            .unwrap_or("Duplicate")
                                                            .to_string(),
                                                    ),
                                            )
                                            .child(pill_badge(
                                                format!(
                                                    "{} copies · {} reclaimable",
                                                    group.copies,
                                                    format_bytes(group.recoverable_bytes)
                                                ),
                                                BadgeTone::Violet,
                                                p,
                                            )),
                                    )
                                    .child(div().text_xs().text_color(p.text_muted).child(
                                        format!(
                                            "BLAKE3 {} · {} each · {} · Selected: {}/{} (keep-at-least-1 enforced)",
                                            group.hash,
                                            format_bytes(group.file_size_bytes),
                                            group.category,
                                            selected_count,
                                            group.copies.saturating_sub(1)
                                        ),
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(
                                        secondary_button(
                                            format!("dup-auto-{}", g_idx),
                                            "Select Redundant",
                                            p,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_redundant_duplicates(&hash_select_red, cx);
                                        })),
                                    )
                                    .child(if selected_count > 0 {
                                        danger_button(
                                            format!("dup-prev-{}", g_idx),
                                            format!("Preview Recycle ({})", selected_count),
                                            p,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_duplicate_dry_run(&hash_preview, cx);
                                        }))
                                    } else {
                                        primary_button(
                                            format!("dup-prev-{}", g_idx),
                                            "Preview Recycle",
                                            p,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_duplicate_dry_run(&hash_preview, cx);
                                        }))
                                    })
                                    .child(
                                        secondary_button(
                                            format!("dup-ign-{}", g_idx),
                                            "Ignore",
                                            p,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.ignore_duplicate_group(&hash_ignore, cx);
                                        })),
                                    ),
                            ),
                    )
                    .child(file_rows),
            );
        }
    }

    let (total_dup_selected, total_dup_groups) = app.total_selected_duplicates();
    let dup_header_actions = if app.snapshot.duplicate_groups.is_empty() {
        Some(pill_badge("Safety Guard Active", BadgeTone::Blue, p))
    } else {
        let mut actions = div().flex().flex_row().items_center().gap(px(8.0)).child(
            secondary_button("dup-select-all-red", "Select All Redundant", p).on_click(
                cx.listener(|this, _, _, cx| {
                    this.select_all_redundant_duplicates(cx);
                }),
            ),
        );
        if total_dup_selected > 0 {
            actions = actions.child(
                danger_button(
                    "dup-preview-all-top",
                    format!(
                        "Preview Recycle ({} in {}g)",
                        total_dup_selected, total_dup_groups
                    ),
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_all_duplicates_dry_run(cx);
                })),
            );
        }
        Some(actions)
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            bento_card(p).child(card_header(
                "Verified Exact Duplicates (BLAKE3)",
                Some("Keep-at-least-one guard is strictly enforced in both UI selection and atlas_scanner::action::validate_duplicate_group_recycle."),
                dup_header_actions,
                p,
            )),
        )
        .child(list)
}

fn render_cleaners(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let selected_count = app.selected_cleaner_paths.len();
    let header = bento_card(p).child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("Specialized Cleaners"),
                    )
                    .child(div().text_xs().text_color(p.text_muted).child(
                        "Only safe, non-admin recycle items are preselected. Every cleanup goes through dry-run preview.",
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        secondary_button("cln-scan", "Scan Cleaners", p)
                            .on_click(cx.listener(|this, _, _, cx| this.trigger_cleaners_scan(cx))),
                    )
                    .when(app.cleaners_report.is_some(), |el| {
                        el.child(
                            secondary_button("cln-select-safe", "Select Safe", p).on_click(
                                cx.listener(|this, _, _, cx| this.select_all_safe_cleaners(cx)),
                            ),
                        )
                    })
                    .child(if selected_count > 0 {
                        danger_button(
                            "cln-preview",
                            format!("Preview Recycle ({})", selected_count),
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let paths: Vec<String> =
                                this.selected_cleaner_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "Cleaners Selection", cx);
                        }))
                    } else {
                        secondary_button("cln-preview", "Preview Recycle (0)", p).on_click(
                            cx.listener(|this, _, _, cx| {
                                let paths: Vec<String> =
                                    this.selected_cleaner_paths.iter().cloned().collect();
                                this.open_dry_run_preview(paths, "Cleaners Selection", cx);
                            }),
                        )
                    }),
            ),
    );

    let mut body = div().flex().flex_col().gap(px(14.0));
    match &app.cleaners_report {
        None => {
            body = body.child(
                bento_card(p).child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child("Click 'Scan Cleaners' to inspect caches, dev build artifacts, Steam, Windows temp, and more."),
                ),
            );
        }
        Some(report) => {
            for (c_idx, cat) in report.reports.iter().enumerate() {
                if cat.items.is_empty() && cat.info_items.is_empty() {
                    continue;
                }
                let mut rows = div().flex().flex_col().gap(px(6.0));
                for (i_idx, item) in cat.items.iter().take(15).enumerate() {
                    let can_recycle = !item.info_only
                        && !item.requires_admin
                        && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir");
                    let is_sel = app.selected_cleaner_paths.contains(&item.path);
                    let path_clone = item.path.clone();
                    let risk_tone = match item.risk.as_str() {
                        "safe" => BadgeTone::Blue,
                        "moderate" => BadgeTone::Amber,
                        _ => BadgeTone::Coral,
                    };

                    let mut row = div()
                        .id(SharedString::from(format!("cln-{}-{}", c_idx, i_idx)))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(if is_sel {
                            p.accent_soft
                        } else {
                            p.bg_surface_alt
                        })
                        .border_1()
                        .border_color(if is_sel { p.border_strong } else { p.border })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(format!(
                                            "{} {}",
                                            if !can_recycle {
                                                "[info]"
                                            } else if is_sel {
                                                "[x]"
                                            } else {
                                                "[ ]"
                                            },
                                            item.label
                                        )),
                                )
                                .child(div().text_xs().text_color(p.text_muted).child(format!(
                                    "{} · {:.1} MB · {}",
                                    item.path, item.size_mb, item.reason
                                ))),
                        )
                        .child(pill_badge(item.risk.to_uppercase(), risk_tone, p));

                    if can_recycle {
                        row = row
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_cleaner_path(&path_clone, cx);
                            }));
                    }
                    rows = rows.child(row);
                }

                body = body.child(
                    bento_card(p)
                        .child(card_header(
                            &cat.cleaner,
                            Some(&format!(
                                "{} items · {:.1} MB reclaimable",
                                cat.item_count, cat.total_cleanable_mb
                            )),
                            Some(pill_badge(
                                format!("{:.1} MB", cat.total_cleanable_mb),
                                BadgeTone::Blue,
                                p,
                            )),
                            p,
                        ))
                        .child(rows),
                );
            }
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(header)
        .child(body)
}

fn render_history(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let h = &app.snapshot.history;
    let mut sessions_list = div().flex().flex_col().gap(px(14.0));

    if h.sessions.is_empty() {
        sessions_list = sessions_list.child(
            bento_card(p).child(
                div()
                    .text_xs()
                    .text_color(p.text_muted)
                    .child("No cleanup sessions recorded in journal.jsonl yet."),
            ),
        );
    } else {
        for (s_idx, session) in h.sessions.iter().enumerate() {
            let sid = session.session_id.clone();
            let mut items_box = div().flex().flex_col().gap(px(6.0));
            for (i_idx, item) in session.items.iter().take(10).enumerate() {
                let iid = item.item_id.clone();
                items_box = items_box.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .child(item.original_path.clone()),
                                )
                                .child(div().text_xs().text_color(p.text_muted).child(format!(
                                    "{} · {} · {}",
                                    item.action_kind,
                                    format_bytes(item.size),
                                    if item.already_restored {
                                        "Restored"
                                    } else {
                                        &item.result
                                    }
                                ))),
                        )
                        .when(item.restorable && !item.already_restored, |el| {
                            el.child(
                                subtle_button(
                                    format!("undo-item-{}-{}", s_idx, i_idx),
                                    "Undo Item",
                                    BadgeTone::Blue,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.trigger_undo_item(iid.clone(), cx);
                                    },
                                )),
                            )
                        }),
                );
            }

            sessions_list = sessions_list.child(
                bento_card(p)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(p.text_primary)
                                            .child(format!(
                                                "Session {} ({})",
                                                session.session_id, session.started_at
                                            )),
                                    )
                                    .child(div().text_xs().text_color(p.text_muted).child(
                                        format!(
                                            "{} items · {} · {} restorable · {} restored",
                                            session.total_items,
                                            format_bytes(session.total_bytes),
                                            session.restorable_count,
                                            session.restored_count
                                        ),
                                    )),
                            )
                            .when(session.restorable_count > 0, |el| {
                                el.child(
                                    primary_button(
                                        format!("undo-sess-{}", s_idx),
                                        "1-Click Undo Session",
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.trigger_undo_session(sid.clone(), cx);
                                        },
                                    )),
                                )
                            }),
                    )
                    .child(items_box),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(bento_card(p).child(card_header(
            "Cleanup Journal & 1-Click Undo",
            Some(&format!(
                "Journal records {} sessions. Last restorable batch: {} items ({}).",
                h.total_sessions,
                h.last_restorable_item_count,
                format_bytes(h.last_restorable_bytes)
            )),
            Some(pill_badge("Recycle Bin Journal", BadgeTone::Blue, p)),
            p,
        )))
        .child(sessions_list)
}

fn render_settings(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let st = &app.snapshot.settings;
    let ai = &app.snapshot.ai_config;
    let ai_enabled = ai.enabled;
    let ai_provider = ai.provider;

    let providers = [
        (LlmProvider::Ollama, "Ollama (Local)"),
        (LlmProvider::OpenaiCompatible, "OpenAI-Compatible"),
        (LlmProvider::Gemini, "Google Gemini"),
        (LlmProvider::Claude, "Anthropic Claude"),
    ];

    let mut provider_row = div().flex().flex_row().flex_wrap().gap(px(8.0));
    for (idx, (prov, label)) in providers.iter().enumerate() {
        let active = ai.provider == *prov;
        let prov_val = *prov;
        let btn = if active {
            primary_button(format!("ai-prov-{}", idx), *label, p)
        } else {
            secondary_button(format!("ai-prov-{}", idx), *label, p)
        };
        provider_row = provider_row.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.update_ai_advisor(ai_enabled, prov_val, cx);
        })));
    }

    let mut preview_box = div().flex().flex_col().gap(px(4.0));
    if let Some(prev) = &app.ai_metadata_preview {
        preview_box = preview_box
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(p.bg_surface_alt)
            .border_1()
            .border_color(p.border)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.success)
                    .child(format!(
                        "Metadata-only payload preview ({} items, zero file contents):",
                        prev.items.len()
                    )),
            )
            .children(prev.items.iter().take(6).map(|it| {
                div().text_xs().text_color(p.text_secondary).child(format!(
                    "• {} ({}, {} days old)",
                    it.name,
                    format_bytes(it.size_bytes),
                    it.age_days.unwrap_or(0)
                ))
            }));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(
            bento_card(p)
                .child(card_header(
                    "Accessibility & Safety Preferences",
                    Some("Persisted locally in settings.json alongside the ATLAS web dashboard"),
                    Some(pill_badge("WCAG AAA Ready", BadgeTone::Blue, p)),
                    p,
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(format!("UI Font Scale: {}%", st.font_scale)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(
                                    secondary_button("font-dec", "-10%", p).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.adjust_font_scale(-10, cx)
                                        }),
                                    ),
                                )
                                .child(
                                    secondary_button("font-inc", "+10%", p).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.adjust_font_scale(10, cx)
                                        }),
                                    ),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(format!(
                                    "Reduced Motion: {}",
                                    if st.reduced_motion { "ON" } else { "OFF" }
                                )),
                        )
                        .child(
                            secondary_button("toggle-rm", "Toggle Reduced Motion", p).on_click(
                                cx.listener(|this, _, _, cx| this.toggle_reduced_motion(cx)),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(format!(
                                    "Read-Only Tray Growth Alerts: {} ({} GB / {}h)",
                                    if st.tray_alerts_enabled { "ON" } else { "OFF" },
                                    st.tray_alert_threshold_gb,
                                    st.tray_alert_interval_hours
                                )),
                        )
                        .child(
                            secondary_button("toggle-tray", "Toggle Tray Alerts", p).on_click(
                                cx.listener(|this, _, _, cx| this.toggle_tray_alerts(cx)),
                            ),
                        ),
                )
                .child(div().text_xs().text_color(p.text_muted).child(format!(
                    "Exclusions configured: {} · Min project age: {} days · Danger Mode: {}",
                    st.exclusions.len(),
                    st.min_project_age_days,
                    if st.danger_mode_enabled {
                        "Enabled"
                    } else {
                        "Locked OFF (Recycle Bin only)"
                    }
                ))),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Optional BYO-LLM AI Advisor (Read-Only)",
                    Some("Strictly opt-in and disabled by default. API keys are encrypted with Windows DPAPI and never written to settings.json."),
                    Some(pill_badge(
                        if ai.enabled { "Enabled" } else { "Opt-In Off" },
                        if ai.enabled {
                            BadgeTone::Violet
                        } else {
                            BadgeTone::Neutral
                        },
                        p,
                    )),
                    p,
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .child(format!("Endpoint: {} · Model: {}", ai.endpoint, ai.model)),
                        )
                        .child(
                            secondary_button(
                                "toggle-ai",
                                if ai.enabled {
                                    "Disable AI Advisor"
                                } else {
                                    "Enable AI Advisor"
                                },
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.update_ai_advisor(!ai_enabled, ai_provider, cx);
                            })),
                        ),
                )
                .child(provider_row)
                .child(
                    primary_button(
                        "build-ai-preview",
                        "Preview Exact Metadata Payload (Local Only)",
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.build_ai_preview(cx))),
                )
                .child(preview_box),
        )
}

/// Always-visible sticky bottom action bar rendered outside the scroll container
/// whenever 1+ items are selected on Storage Explorer, Duplicates, or Cleaners.
pub fn render_selection_action_bar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<Div> {
    let (count, summary_line, tab) = match app.active_tab {
        NavTab::Storage => {
            let n = app.selected_storage_paths.len();
            if n == 0 {
                return None;
            }
            (
                n,
                format!(
                    "{} storage item(s) selected · Dry-run preview before Recycle Bin",
                    n
                ),
                NavTab::Storage,
            )
        }
        NavTab::Duplicates => {
            let (n, groups) = app.total_selected_duplicates();
            if n == 0 {
                return None;
            }
            (
                n,
                format!(
                    "{} duplicate copy/copies selected across {} group(s) · Keep-at-least-1 enforced",
                    n, groups
                ),
                NavTab::Duplicates,
            )
        }
        NavTab::Cleaners => {
            let n = app.selected_cleaner_paths.len();
            if n == 0 {
                return None;
            }
            (
                n,
                format!(
                    "{} cleaner item(s) selected · Dry-run preview before Recycle Bin",
                    n
                ),
                NavTab::Cleaners,
            )
        }
        _ => return None,
    };

    let bar = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(24.0))
        .py(px(12.0))
        .bg(p.bg_surface)
        .border_color(p.border_strong)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(pill_badge(
                    format!("{} selected", count),
                    BadgeTone::Coral,
                    p,
                ))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(summary_line),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    secondary_button("sticky-clear-selection", "Clear", p).on_click(cx.listener(
                        move |this, _, _, cx| match tab {
                            NavTab::Storage => this.clear_storage_selection(cx),
                            NavTab::Duplicates => this.clear_duplicate_selections(cx),
                            NavTab::Cleaners => this.clear_cleaner_selection(cx),
                            _ => {}
                        },
                    )),
                )
                .child(
                    danger_button(
                        "sticky-preview-recycle",
                        format!("Preview Recycle ({})", count),
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| match tab {
                        NavTab::Storage => {
                            let paths: Vec<String> =
                                this.selected_storage_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "Storage Selection", cx);
                        }
                        NavTab::Duplicates => {
                            this.open_all_duplicates_dry_run(cx);
                        }
                        NavTab::Cleaners => {
                            let paths: Vec<String> =
                                this.selected_cleaner_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "Cleaners Selection", cx);
                        }
                        _ => {}
                    })),
                ),
        );

    Some(if p.high_contrast {
        bar.border_t_2()
    } else {
        bar.border_t_1()
    })
}

pub fn render_dry_run_modal(
    preview: RecyclePreview,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> gpui::Stateful<Div> {
    let can_confirm = preview.allowed_count > 0;
    let remaining_allowed = preview
        .allowed_count
        .saturating_sub(preview.preview_paths.len());
    let remaining_blocked = preview
        .blocked_count
        .saturating_sub(preview.blocked_reasons.len());

    let modal_card = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .w(px(620.0))
        .max_h(px(680.0))
        .p(px(24.0))
        .rounded(px(20.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .child(
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(38.0))
                        .h(px(38.0))
                        .rounded(px(12.0))
                        .bg(p.danger_soft)
                        .border_1()
                        .border_color(p.danger_border)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.danger_text)
                        .child("!"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_base()
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(format!("Dry-Run Safety Preview — {}", preview.source_label)),
                        )
                        .child(div().text_xs().text_color(p.text_secondary).child(format!(
                            "Eligible for Recycle Bin: {} item(s) ({}) · Blocked by safety rules: {}",
                            preview.allowed_count,
                            format_bytes(preview.total_bytes),
                            preview.blocked_count
                        ))),
                ),
        )
        .child(
            div()
                .id("dry-run-preview-list")
                .flex()
                .flex_col()
                .gap(px(5.0))
                .max_h(px(280.0))
                .overflow_y_scroll()
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .children(preview.preview_paths.iter().map(|path| {
                    div()
                        .text_xs()
                        .text_color(p.text_primary)
                        .child(format!("• {}", path))
                }))
                .when(remaining_allowed > 0, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .child(format!(
                                "… and {} more eligible item(s)",
                                remaining_allowed
                            )),
                    )
                })
                .children(preview.blocked_reasons.iter().map(|reason| {
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.danger_text)
                        .child(format!("BLOCKED: {}", reason))
                }))
                .when(remaining_blocked > 0, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.danger_text)
                            .child(format!(
                                "… and {} more blocked item(s)",
                                remaining_blocked
                            )),
                    )
                }),
        )
        .child(
            div()
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.border_strong)
                .text_xs()
                .text_color(p.accent_text)
                .child("Files are moved to the Windows Recycle Bin (never permanently deleted) and logged in journal.jsonl for 1-click Undo."),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .pt(px(4.0))
                .child(if !can_confirm {
                    pill_badge(
                        "All selected items blocked by safety rules",
                        BadgeTone::Coral,
                        p,
                    )
                } else {
                    div()
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(10.0))
                        .child(
                            secondary_button("modal-cancel", "Cancel (Esc)", p).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.pending_preview = None;
                                    cx.notify();
                                }),
                            ),
                        )
                        .when(can_confirm, |el| {
                            el.child(
                                danger_button(
                                    "modal-confirm",
                                    format!(
                                        "Move {} Item(s) to Recycle Bin",
                                        preview.allowed_count
                                    ),
                                    p,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_pending_recycle(cx);
                                })),
                            )
                        }),
                ),
        );

    div()
        .id("dry-run-modal-backdrop")
        .occlude()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .bg(p.modal_backdrop)
        .flex()
        .items_center()
        .justify_center()
        .child(if p.high_contrast {
            modal_card.border_2()
        } else {
            modal_card.border_1()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarified_treemap_preserves_area_and_bounds() {
        let items = vec![
            ("Users".into(), r"C:\Users".into(), 600, 60.0),
            ("Windows".into(), r"C:\Windows".into(), 250, 25.0),
            ("Games".into(), r"C:\Games".into(), 100, 10.0),
            ("Tools".into(), r"C:\Tools".into(), 50, 5.0),
        ];
        let rects = layout_squarified_treemap(&items, 800.0, 300.0);
        assert_eq!(rects.len(), 4);

        let total_area: f32 = rects.iter().map(|r| r.w * r.h).sum();
        let expected_area = 800.0 * 300.0;
        assert!(
            (total_area - expected_area).abs() < 1.0,
            "expected area ~{}, got {}",
            expected_area,
            total_area
        );

        for r in &rects {
            assert!(r.x >= -0.01 && r.y >= -0.01);
            assert!(r.x + r.w <= 800.5 && r.y + r.h <= 300.5);
            assert!(r.w > 0.0 && r.h > 0.0);
        }
    }

    #[test]
    fn squarified_treemap_handles_empty_or_zero_inputs() {
        assert!(layout_squarified_treemap(&[], 800.0, 300.0).is_empty());
        let zeros = vec![("Empty".into(), r"C:\Empty".into(), 0, 0.0)];
        assert!(layout_squarified_treemap(&zeros, 800.0, 300.0).is_empty());
    }
}
