use super::primitives::{
    bento_card, card_header, chart_table_toggle, finite_clamp_f64, mono_text, pill_badge,
    primary_button, render_freshness_bar, rtl_row, secondary_button, subtle_button, truncate_str,
    BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt};
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};

fn classification_tone(classification: &str) -> BadgeTone {
    let lower = classification.to_ascii_lowercase();
    if lower.contains("protected") {
        BadgeTone::Violet
    } else if lower.contains("critical") || lower.contains("high") {
        BadgeTone::Coral
    } else if lower.contains("moderate") || lower.contains("archive") || lower.contains("review") {
        BadgeTone::Amber
    } else if lower.contains("safe") || lower.contains("low") {
        BadgeTone::Blue
    } else {
        BadgeTone::Neutral
    }
}

fn is_protected_forgotten(file: &crate::backend::ForgottenFileItem) -> bool {
    file.is_protected
        || file
            .classification
            .to_ascii_lowercase()
            .contains("protected")
}

/// Forgotten & Dormant Files view matching `dashboard/src/pages/ForgottenFilesPage.tsx`.
pub(super) fn render_forgotten(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let fg = &app.snapshot.forgotten;

    // 1. Age Distribution (Vertical Bar Chart | Table toggle)
    let age_body = if fg.age_buckets.is_empty() {
        rtl_row(is_rtl)
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .py(px(12.0))
            .child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(t(lang, "common.noData")),
            )
            .child(
                primary_button("fg-age-empty-scan", t(lang, "quickClean.ctaScanPc"), p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.trigger_storage_scan(cx);
                    }),
                ),
            )
    } else if !app.forgotten_view_table {
        let max_gb = fg
            .age_buckets
            .iter()
            .map(|b| if b.gb.is_finite() { b.gb } else { 0.0 })
            .fold(0.0_f64, f64::max)
            .max(0.01);
        let max_bar_h = 164.0_f32;

        let mut cols = rtl_row(is_rtl)
            .items_end()
            .justify_between()
            .gap(px(12.0))
            .px(px(12.0))
            .pt(px(16.0))
            .pb(px(8.0))
            .h(px(236.0))
            .rounded(px(14.0))
            .bg(p.bg_surface_alt)
            .border_1()
            .border_color(p.border_subtle);

        for (idx, bucket) in fg.age_buckets.iter().enumerate() {
            let ratio = finite_clamp_f64(bucket.gb / max_gb, 0.0, 1.0) as f32;
            let bar_h = (ratio * max_bar_h).max(if bucket.bytes > 0 { 10.0 } else { 4.0 });
            let bar_color = p.treemap_bars[idx % p.treemap_bars.len()];

            cols = cols.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(72.0))
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        mono_text(p)
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(format_gb(bucket.gb)),
                    )
                    .child(
                        div()
                            .w(px(46.0))
                            .h(px(bar_h))
                            .rounded_t(px(8.0))
                            .bg(bar_color),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_secondary)
                            .child(truncate_str(&bucket.label, 18)),
                    )
                    .child(
                        div()
                            .text_size(p.font_px(10.0))
                            .text_color(p.text_muted)
                            .child(t_fmt(
                                lang,
                                "common.filesCount",
                                &[("count", bucket.count.to_string())],
                            )),
                    ),
            );
        }
        cols
    } else {
        let total_bytes: u64 = fg.age_buckets.iter().map(|b| b.bytes).sum::<u64>().max(1);
        let mut table = div().flex().flex_col().gap(px(6.0)).child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .px(px(12.0))
                .py(px(6.0))
                .border_b_1()
                .border_color(p.border)
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(div().flex_1().child(t(lang, "forgotten.ageDistribution")))
                .child(div().w(px(120.0)).child(t(lang, "common.size")))
                .child(div().w(px(90.0)).child("Share"))
                .child(div().w(px(110.0)).child("Files")),
        );

        for (idx, bucket) in fg.age_buckets.iter().enumerate() {
            let pct = (bucket.bytes as f64 / total_bytes as f64) * 100.0;
            let dot_col = p.treemap_bars[idx % p.treemap_bars.len()];
            table = table.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(
                        rtl_row(is_rtl)
                            .flex_1()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(dot_col))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(bucket.label.clone()),
                            ),
                    )
                    .child(
                        mono_text(p)
                            .w(px(120.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(format_gb(bucket.gb)),
                    )
                    .child(
                        mono_text(p)
                            .w(px(90.0))
                            .text_color(p.text_secondary)
                            .child(format!("{pct:.1}%")),
                    )
                    .child(
                        mono_text(p)
                            .w(px(110.0))
                            .text_color(p.text_muted)
                            .child(t_fmt(
                                lang,
                                "common.filesCount",
                                &[("count", bucket.count.to_string())],
                            )),
                    ),
            );
        }
        table
    };

    let age_card = bento_card(p)
        .child(card_header(
            t(lang, "forgotten.ageDistribution"),
            Some(t(lang, "forgotten.subtitle")),
            Some(chart_table_toggle(
                "fg-age-view",
                app.forgotten_view_table,
                lang,
                p,
                |this, is_table, cx| {
                    this.forgotten_view_table = is_table;
                    cx.notify();
                },
                cx,
            )),
            p,
        ))
        .child(age_body);

    // 2. Inactive Large Files table with strict Protected-file guard (full eligible scope + pagination, A38)
    let fg_limit = app.forgotten_visible_limit.max(80);
    let eligible_paths: Vec<String> = fg
        .large_forgotten_files
        .iter()
        .filter(|f| !is_protected_forgotten(f))
        .map(|f| f.path.clone())
        .collect();
    let eligible_count = eligible_paths.len();
    let protected_count = fg
        .large_forgotten_files
        .iter()
        .filter(|f| is_protected_forgotten(f))
        .count();

    let table_header_actions = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(pill_badge(
            t_fmt(
                lang,
                "common.items",
                &[("count", fg.large_forgotten_files.len().to_string())],
            ),
            BadgeTone::Amber,
            p,
        ))
        .when(protected_count > 0, |el| {
            el.child(pill_badge(
                format!("{protected_count} {}", t(lang, "common.protected")),
                BadgeTone::Violet,
                p,
            ))
        })
        .when(eligible_count > 0, |el| {
            let to_select = eligible_paths.clone();
            el.child(
                secondary_button("fg-select-eligible", "Select Eligible", p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        for path in &to_select {
                            this.selected_forgotten_paths.insert(path.clone());
                        }
                        cx.notify();
                    },
                )),
            )
        })
        .when(fg.large_forgotten_files.len() > fg_limit, |el| {
            el.child(
                secondary_button("fg-show-more", "Show more (+80)", p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.forgotten_visible_limit =
                            this.forgotten_visible_limit.saturating_add(80);
                        cx.notify();
                    },
                )),
            )
        })
        .when(!app.selected_forgotten_paths.is_empty(), |el| {
            el.child(
                secondary_button("fg-clear-sel", t(lang, "common.clear"), p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.selected_forgotten_paths.clear();
                        cx.notify();
                    },
                )),
            )
        });

    let mut rows = div().flex().flex_col().gap(px(8.0));
    if fg.large_forgotten_files.is_empty() {
        rows = rows.child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .py(px(12.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(t(lang, "common.noData")),
                )
                .child(
                    primary_button("fg-rows-empty-scan", t(lang, "quickClean.ctaScanPc"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_storage_scan(cx);
                        })),
                ),
        );
    } else {
        let shown_fg = fg.large_forgotten_files.len().min(fg_limit);
        rows = rows.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t_fmt(
                    lang,
                    "common.showingOf",
                    &[
                        ("shown", shown_fg.to_string()),
                        ("total", fg.large_forgotten_files.len().to_string()),
                    ],
                )),
        );
        for (idx, file) in fg.large_forgotten_files.iter().take(fg_limit).enumerate() {
            let is_protected = is_protected_forgotten(file);
            let is_selected = !is_protected && app.selected_forgotten_paths.contains(&file.path);
            let is_fav = app.is_favorite(&file.path);

            let path_sel = file.path.clone();
            let path_inspect = file.path.clone();
            let path_recycle = file.path.clone();
            let path_copy = file.path.clone();
            let path_open = file.path.clone();
            let path_fav = file.path.clone();

            let size_label = if file.bytes > 0 {
                format_bytes(file.bytes)
            } else if file.mb >= 1024.0 {
                format_gb(file.mb / 1024.0)
            } else {
                format!("{:.1} MB", file.mb)
            };

            let row_el = rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .p(px(12.0))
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
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .flex_1()
                        .min_w(px(260.0))
                        .gap(px(10.0))
                        .overflow_hidden()
                        .child(if is_protected {
                            div().child(pill_badge(
                                t(lang, "common.protected"),
                                BadgeTone::Violet,
                                p,
                            ))
                        } else {
                            div().child(
                                div()
                                    .id(SharedString::from(format!("fg-chk-{idx}")))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.selected_forgotten_paths.remove(&path_sel) {
                                            this.selected_forgotten_paths.insert(path_sel.clone());
                                        }
                                        cx.notify();
                                    }))
                                    .child(pill_badge(
                                        if is_selected { "[x]" } else { "[ ]" },
                                        if is_selected {
                                            BadgeTone::Amber
                                        } else {
                                            BadgeTone::Neutral
                                        },
                                        p,
                                    )),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("fg-row-{idx}")))
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .gap(px(3.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_inspector(path_inspect.clone(), cx);
                                }))
                                .child(
                                    rtl_row(is_rtl)
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_size(p.text_sm_px())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.text_primary)
                                                .child(truncate_str(&file.name, 46)),
                                        )
                                        .child(pill_badge(
                                            t_fmt(
                                                lang,
                                                "common.ageDays",
                                                &[("days", file.age_days.to_string())],
                                            ),
                                            BadgeTone::Neutral,
                                            p,
                                        ))
                                        .child(pill_badge(
                                            file.classification.clone(),
                                            classification_tone(&file.classification),
                                            p,
                                        )),
                                )
                                .child(
                                    mono_text(p)
                                        .text_color(p.text_muted)
                                        .overflow_hidden()
                                        .child(truncate_str(&file.path, 96)),
                                ),
                        ),
                )
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            mono_text(p)
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.accent_text)
                                .px(px(6.0))
                                .child(size_label),
                        )
                        .when(!is_protected, |el| {
                            el.child(
                                subtle_button(
                                    SharedString::from(format!("fg-rec-{idx}")),
                                    t(lang, "common.moveToRecycleBin"),
                                    BadgeTone::Coral,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_dry_run_preview(
                                            vec![path_recycle.clone()],
                                            "Forgotten Files",
                                            cx,
                                        );
                                    },
                                )),
                            )
                        })
                        .child(
                            subtle_button(
                                SharedString::from(format!("fg-copy-{idx}")),
                                t(lang, "common.copyPath"),
                                BadgeTone::Neutral,
                                p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.copy_text(path_copy.clone(), cx);
                                },
                            )),
                        )
                        .child(
                            subtle_button(
                                SharedString::from(format!("fg-open-{idx}")),
                                t(lang, "common.openExplorer"),
                                BadgeTone::Neutral,
                                p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_path_in_explorer(&path_open, cx);
                                },
                            )),
                        )
                        .child(
                            subtle_button(
                                SharedString::from(format!("fg-fav-{idx}")),
                                if is_fav {
                                    t(lang, "common.unpinFavorite")
                                } else {
                                    t(lang, "common.pinFavorite")
                                },
                                if is_fav {
                                    BadgeTone::Amber
                                } else {
                                    BadgeTone::Neutral
                                },
                                p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.toggle_favorite(path_fav.clone(), cx);
                                },
                            )),
                        ),
                );

            rows = rows.child(row_el);
        }
    }

    let inactive_card = bento_card(p)
        .child(card_header(
            t(lang, "forgotten.inactiveLarge"),
            Some(t(lang, "forgotten.subtitle")),
            Some(table_header_actions),
            p,
        ))
        .child(rows);

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(render_freshness_bar(app, p))
        .child(age_card)
        .child(inactive_card)
}
