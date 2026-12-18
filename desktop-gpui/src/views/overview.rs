use super::primitives::{
    bento_card, card_header, chart_table_toggle, drive_usage_card, kpi_tile, metric_row, mono_text,
    pill_badge, primary_button, render_freshness_bar, roadmap_tile, rtl_row, score_color,
    score_ring_widget, secondary_button, short_folder_name, subtle_button, text_input,
    truncate_str, BadgeTone,
};
use super::what_grew::render_what_grew_panel;
use crate::app::AtlasDesktopApp;
use crate::backend::{executable_safe_cleaners_bytes, is_executable_cleaner_item};
use crate::i18n::{t, t_fmt};
use crate::nav::NavTab;
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, relative, rgb, rgba, Context, Div,
    FontWeight, SharedString,
};
use std::collections::BTreeMap;

/// Shared horizontal bar visualization of `snapshot.categories` (used by Overview and Disk Map).
pub(super) fn render_category_bars(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let mut rows = div().flex().flex_col().gap(px(10.0));
    if app.snapshot.categories.is_empty() {
        return rows.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "common.noData")),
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

    for (idx, c) in app.snapshot.categories.iter().take(8).enumerate() {
        let color = p.treemap_bars[idx % p.treemap_bars.len()];
        let ratio = ((c.bytes as f64 / max_bytes as f64).clamp(0.03, 1.0)) as f32;
        rows = rows.child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(12.0))
                .child(
                    rtl_row(is_rtl)
                        .w(px(130.0))
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(color))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child(truncate_str(&c.category, 16)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(100.0))
                        .h(px(10.0))
                        .rounded(px(999.0))
                        .bg(p.track_bg)
                        .overflow_hidden()
                        .child(
                            div()
                                .w(relative(ratio))
                                .h_full()
                                .rounded(px(999.0))
                                .bg(color),
                        ),
                )
                .child(
                    mono_text(p)
                        .w(px(145.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(format!(
                            "{} ({})",
                            format_gb(c.gb),
                            t_fmt(lang, "common.filesCount", &[("count", c.count.to_string())])
                        )),
                ),
        );
    }
    rows
}

/// Warm amber `UndoLastCleanupBar` displayed whenever `history.last_restorable_item_count > 0`.
fn render_undo_last_cleanup_bar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<Div> {
    let hist = &app.snapshot.history;
    if hist.last_restorable_item_count == 0 {
        return None;
    }
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let session_id = hist.last_restorable_session_id.clone();

    let bar = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(16.0))
        .py(px(12.0))
        .rounded(px(16.0))
        .bg(p.warning_soft)
        .border_color(p.warning_border)
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(10.0))
                .flex_1()
                .min_w(px(220.0))
                .child(pill_badge("↺", BadgeTone::Amber, p))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(p.text_sm_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.warning_text)
                                .child(t(lang, "quickClean.undoBannerTitle")),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_secondary)
                                .child(t_fmt(
                                    lang,
                                    "quickClean.undoBannerSub",
                                    &[
                                        ("count", hist.last_restorable_item_count.to_string()),
                                        ("size", format_bytes(hist.last_restorable_bytes)),
                                    ],
                                )),
                        ),
                ),
        )
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(8.0))
                .child(
                    secondary_button("undo-bar-history", t(lang, "quickClean.viewHistory"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_tab(NavTab::History, cx);
                        })),
                )
                .when_some(session_id, |el, sid| {
                    el.child(
                        subtle_button(
                            "undo-bar-restore-last",
                            t(lang, "quickClean.undoLast"),
                            BadgeTone::Amber,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_restore_session_modal(sid.clone(), cx);
                        })),
                    )
                }),
        );

    Some(if p.high_contrast {
        bar.border_2()
    } else {
        bar.border_1()
    })
}

fn risk_tier_tone(tier: &str) -> BadgeTone {
    let lower = tier.to_ascii_lowercase();
    if lower.contains("high") || lower.contains("critical") || lower.contains("advanced") {
        BadgeTone::Coral
    } else if lower.contains("moderate") || lower.contains("medium") {
        BadgeTone::Amber
    } else {
        BadgeTone::Blue
    }
}

/// Simple Mode (`QuickCleanPage`) matching `dashboard/src/pages/QuickCleanPage.tsx`.
fn render_quick_clean_simple(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let s = &app.snapshot.summary;
    let is_first_run = s.files_inspected == 0;
    let is_scanning = app.busy_label.is_some();

    let active_report = app
        .cleaners_report
        .as_ref()
        .or(app.snapshot.cleaners_cached.as_ref());

    let safe_reclaim_gb = if let Some(rep) = active_report {
        (executable_safe_cleaners_bytes(rep) as f64) / 1_073_741_824.0
    } else {
        0.0
    };
    let has_safe_junk = !is_first_run && safe_reclaim_gb > 0.001;

    let hero_fg = if p.high_contrast {
        p.text_primary
    } else {
        rgb(0xffffff)
    };
    let hero_sub_fg = if p.high_contrast {
        p.text_secondary
    } else {
        rgb(0xe0e7ff)
    };
    let hero_pill_bg = if p.high_contrast {
        p.bg_surface_alt
    } else {
        rgba(0xffffff26)
    };

    let arrow = if is_rtl { "←" } else { "→" };

    let needs_cleaner_scan = !is_first_run && active_report.is_none();
    let cta_label = if is_scanning {
        t(lang, "topbar.scanning").to_string()
    } else if has_safe_junk {
        t_fmt(
            lang,
            "quickClean.ctaCleanNow",
            &[("size", format_gb(safe_reclaim_gb))],
        )
    } else if needs_cleaner_scan {
        t(lang, "cleaners.scanNow").to_string()
    } else {
        t(lang, "quickClean.ctaScanPc").to_string()
    };

    let hero_cta = div()
        .id("qc-hero-primary-cta")
        .px(px(24.0))
        .py(px(14.0))
        .rounded(px(16.0))
        .bg(if p.high_contrast {
            p.accent
        } else {
            rgb(0xffffff)
        })
        .text_color(if p.high_contrast {
            p.accent_fg
        } else {
            rgb(0x1d4ed8)
        })
        .border_1()
        .border_color(if p.high_contrast {
            p.border
        } else {
            rgb(0xbfdbfe)
        })
        .text_size(p.text_card_title_px())
        .font_weight(FontWeight::EXTRA_BOLD)
        .cursor_pointer()
        .hover(move |st| {
            if p.high_contrast {
                st
            } else {
                st.bg(rgb(0xeff6ff))
            }
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            if this.busy_label.is_some() {
                return;
            }
            if has_safe_junk {
                this.open_cleaners_plan_preview(None, cx);
            } else if needs_cleaner_scan {
                this.trigger_cleaners_scan(cx);
            } else {
                this.trigger_storage_scan(cx);
            }
        }))
        .child(cta_label);

    let mut hero = div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(26.0))
        .rounded(px(24.0))
        .shadow(p.card_shadows());

    hero = if p.high_contrast {
        hero.bg(p.bg_surface).border_2().border_color(p.border)
    } else {
        hero.bg(linear_gradient(
            135.0,
            linear_color_stop(p.hero_start, 0.0),
            linear_color_stop(p.hero_end, 1.0),
        ))
        .border_1()
        .border_color(rgba(0xbfdbfecc))
    };

    hero = hero.child(
        rtl_row(is_rtl)
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(20.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(320.0))
                    .gap(px(10.0))
                    .child(
                        rtl_row(is_rtl).child(
                            div()
                                .px(px(12.0))
                                .py(px(4.0))
                                .rounded(px(999.0))
                                .bg(hero_pill_bg)
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hero_fg)
                                .child(format!("✦ {}", t(lang, "quickClean.heroBadge"))),
                        ),
                    )
                    .when(has_safe_junk, |el| {
                        el.child(
                            div()
                                .text_size(p.text_hero_px())
                                .font_weight(FontWeight::BLACK)
                                .text_color(hero_fg)
                                .child(format_gb(safe_reclaim_gb)),
                        )
                    })
                    .child(
                        div()
                            .text_size(p.text_heading_px())
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .text_color(hero_fg)
                            .child(if has_safe_junk {
                                t(lang, "quickClean.heroTitle")
                            } else {
                                t(lang, "quickClean.heroEmptyTitle")
                            }),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px(px(11.0))
                                    .py(px(5.0))
                                    .rounded(px(999.0))
                                    .bg(hero_pill_bg)
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hero_fg)
                                    .child(t(lang, "quickClean.step1")),
                            )
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(hero_sub_fg)
                                    .child(arrow),
                            )
                            .child(
                                div()
                                    .px(px(11.0))
                                    .py(px(5.0))
                                    .rounded(px(999.0))
                                    .bg(hero_pill_bg)
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hero_fg)
                                    .child(t(lang, "quickClean.step2")),
                            )
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(hero_sub_fg)
                                    .child(arrow),
                            )
                            .child(
                                div()
                                    .px(px(11.0))
                                    .py(px(5.0))
                                    .rounded(px(999.0))
                                    .bg(hero_pill_bg)
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(hero_fg)
                                    .child(t(lang, "quickClean.step3")),
                            ),
                    )
                    .child(
                        div()
                            .text_size(p.text_sm_px())
                            .text_color(hero_sub_fg)
                            .child(format!("✓ {}", t(lang, "quickClean.heroReassurance"))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(10.0))
                    .child(hero_cta)
                    .when(is_scanning, |el| {
                        let log_line = app
                            .scan_live_log
                            .clone()
                            .or_else(|| app.busy_label.clone())
                            .unwrap_or_else(|| "Scanning local drives...".into());
                        el.child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    mono_text(p)
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(px(10.0))
                                        .bg(hero_pill_bg)
                                        .text_color(hero_fg)
                                        .child(truncate_str(log_line.as_ref(), 42)),
                                )
                                .when(app.active_scan_cancellable, |el| {
                                    el.child(
                                        div()
                                            .id("qc-hero-cancel-scan")
                                            .px(px(12.0))
                                            .py(px(6.0))
                                            .rounded(px(10.0))
                                            .bg(hero_pill_bg)
                                            .border_1()
                                            .border_color(hero_fg)
                                            .text_size(p.text_xs_px())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(hero_fg)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_active_scan(cx);
                                            }))
                                            .child(t(lang, "topbar.cancelScan")),
                                    )
                                }),
                        )
                    }),
            ),
    );

    // Embedded Safe Cleaners Quick Summary panel
    let mut cleaners_body = div().flex().flex_col().gap(px(8.0));
    if let Some(report) = active_report {
        let mut any_safe = false;
        for (idx, cat) in report.reports.iter().enumerate() {
            let safe_items: Vec<_> = cat
                .items
                .iter()
                .filter(|it| {
                    is_executable_cleaner_item(it) && it.risk == "safe" && !it.requires_admin
                })
                .collect();
            if safe_items.is_empty() {
                continue;
            }
            any_safe = true;
            let bytes: u64 = safe_items.iter().map(|it| it.size_bytes).sum();
            let cat_id = cat.cleaner.clone();
            let cat_label = cat.cleaner.replace('_', " ");

            cleaners_body = cleaners_body.child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(p.text_sm_px())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text_primary)
                                            .child(cat_label),
                                    )
                                    .child(pill_badge(t(lang, "common.safe"), BadgeTone::Green, p)),
                            )
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_muted)
                                    .child(t_fmt(
                                        lang,
                                        "common.items",
                                        &[("count", safe_items.len().to_string())],
                                    )),
                            ),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                mono_text(p)
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.accent_text)
                                    .child(format_bytes(bytes)),
                            )
                            .child(
                                subtle_button(
                                    SharedString::from(format!("qc-cat-prev-{idx}")),
                                    t(lang, "quickClean.step2"),
                                    BadgeTone::Blue,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_cleaners_plan_preview(Some(cat_id.clone()), cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
        if !any_safe {
            cleaners_body = cleaners_body.child(
                div()
                    .py(px(10.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child("No safe executable cleaner items pending right now."),
            );
        }
    } else {
        cleaners_body = cleaners_body.child(
            div()
                .py(px(10.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("Click 'Scan Cleaners' to inspect browser caches, Windows temp files, and safe reproducible build caches."),
        );
    }

    let safe_cleaners_card = bento_card(p)
        .child(card_header(
            t(lang, "cleaners.tabSafe"),
            Some("Reproducible caches and temporary junk — previewed before Recycle Bin"),
            Some(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        secondary_button("qc-scan-cleaners", t(lang, "cleaners.scanNow"), p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_cleaners_scan(cx);
                            })),
                    )
                    .when(has_safe_junk, |el| {
                        el.child(
                            primary_button("qc-preview-all-safe", t(lang, "quickClean.step2"), p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_cleaners_plan_preview(None, cx);
                                })),
                        )
                    })
                    .child(
                        subtle_button(
                            "qc-open-cleaners",
                            t(lang, "nav.cleaners"),
                            BadgeTone::Violet,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.advanced_mode {
                                this.set_advanced_mode(true, cx);
                            }
                            this.set_tab(NavTab::Cleaners, cx);
                        })),
                    ),
            ),
            p,
        ))
        .child(cleaners_body);

    // Clickable Drive Usage cards focusing Disk Map on that drive
    let mut drives_grid = rtl_row(is_rtl).flex_wrap().gap(px(12.0));
    for (idx, d) in app.snapshot.drives.iter().enumerate() {
        let root_for_click = d.root.clone();
        let is_focused = app
            .focused_drive
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(&d.root));
        drives_grid = drives_grid.child(
            drive_usage_card(format!("qc-drv-{idx}"), d, is_focused, lang, p).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.focus_storage_path(root_for_click.clone(), cx);
                }),
            ),
        );
    }

    let drives_card = (!app.snapshot.drives.is_empty()).then(|| {
        bento_card(p)
            .child(card_header(
                "Local Drives & Capacity",
                Some("Click any drive card to jump straight into its interactive Disk Map"),
                Some(
                    div().child(
                        subtle_button(
                            "qc-open-diskmap",
                            t(lang, "nav.storage"),
                            BadgeTone::Blue,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_tab(NavTab::Storage, cx);
                        })),
                    ),
                ),
                p,
            ))
            .child(drives_grid)
    });

    // Collapsible NTFS LZX Compression shortcut card
    let compress_chevron = if app.overview_compress_expanded {
        "▾"
    } else if is_rtl {
        "◂"
    } else {
        "▸"
    };
    let mut compress_card = div()
        .flex()
        .flex_col()
        .rounded(px(20.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.card_shadows())
        .overflow_hidden()
        .child(
            div()
                .id("qc-compress-toggle")
                .px(px(20.0))
                .py(px(14.0))
                .cursor_pointer()
                .hover(move |st| st.bg(p.bg_hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.overview_compress_expanded = !this.overview_compress_expanded;
                    cx.notify();
                }))
                .child(
                    rtl_row(is_rtl)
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
                                        .text_size(p.text_card_title_px())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(t(lang, "compress.title")),
                                )
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child(t(lang, "compress.subtitle")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(p.text_body_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_secondary)
                                .child(compress_chevron),
                        ),
                ),
        );

    if app.overview_compress_expanded {
        let preview_folder = app.input_value("compress.folder").to_string();

        let mut expanded = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(18.0))
            .border_t_1()
            .border_color(p.border_subtle)
            .child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w(px(260.0)).child(text_input(
                        app,
                        "compress.folder",
                        t(lang, "compress.folderPlaceholder"),
                        p,
                        cx,
                    )))
                    .child(
                        primary_button("qc-lzx-preview", t(lang, "compress.previewBtn"), p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.trigger_compress_preview(preview_folder.clone(), cx);
                            })),
                    )
                    .child(
                        secondary_button("qc-lzx-open-full", t(lang, "cleaners.tabCompress"), p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cleaners_sub_tab = 1;
                                if !this.advanced_mode {
                                    this.set_advanced_mode(true, cx);
                                }
                                this.set_tab(NavTab::Cleaners, cx);
                            })),
                    ),
            );

        if let Some(prev) = &app.compress_preview {
            let canon_exec = prev.canonical_path.clone();
            let canon_undo = prev.canonical_path.clone();
            expanded = expanded.child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border_strong)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(format!(
                                        "{} file(s) · Est. savings: {:.1} MB",
                                        prev.file_count, prev.estimated_saved_mb
                                    )),
                            )
                            .child(
                                mono_text(p)
                                    .text_color(p.text_muted)
                                    .child(prev.canonical_path.clone()),
                            ),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                subtle_button(
                                    "qc-lzx-exec",
                                    t(lang, "compress.executeBtn"),
                                    BadgeTone::Blue,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.trigger_compress_execute(canon_exec.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                secondary_button("qc-lzx-undo", t(lang, "compress.undoBtn"), p)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_compress_undo(canon_undo.clone(), cx);
                                    })),
                            ),
                    ),
            );
        }
        compress_card = compress_card.child(expanded);
    }

    let compress_card = if p.high_contrast {
        compress_card.border_2()
    } else {
        compress_card.border_1()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(render_freshness_bar(app, p))
        .when_some(render_undo_last_cleanup_bar(app, p, cx), |el, bar| {
            el.child(bar)
        })
        .child(hero)
        .child(safe_cleaners_card)
        .when_some(drives_card, |el, c| el.child(c))
        .child(compress_card)
        .child(render_what_grew_panel(app, p, cx))
}

/// Advanced Mode (`CommandCenterPage`) matching `dashboard/src/pages/CommandCenterPage.tsx`.
fn render_command_center_advanced(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let s = &app.snapshot.summary;
    let is_first_run = s.files_inspected == 0;
    let is_scanning = app.busy_label.is_some();

    // First-Run Welcome CTA Banner (Advanced Mode)
    let first_run_banner = is_first_run.then(|| {
        let banner = rtl_row(is_rtl)
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .p(px(20.0))
            .rounded(px(20.0))
            .shadow(p.card_shadows())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(260.0))
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(p.text_heading_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(if p.high_contrast {
                                p.text_primary
                            } else {
                                rgb(0xffffff)
                            })
                            .child("Welcome to ATLAS Command Center"),
                    )
                    .child(
                        div()
                            .text_size(p.text_sm_px())
                            .text_color(if p.high_contrast {
                                p.text_secondary
                            } else {
                                rgb(0xe0e7ff)
                            })
                            .child(t(lang, "quickClean.heroReassurance")),
                    ),
            )
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        primary_button(
                            "cc-first-scan",
                            if is_scanning {
                                t(lang, "topbar.scanning")
                            } else {
                                t(lang, "quickClean.ctaScanPc")
                            },
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_storage_scan(cx);
                        })),
                    )
                    .when(is_scanning, |el| {
                        el.child(
                            secondary_button("cc-cancel-scan", t(lang, "topbar.cancelScan"), p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_active_scan(cx);
                                })),
                        )
                    }),
            );

        if p.high_contrast {
            banner.bg(p.bg_surface).border_2().border_color(p.border)
        } else {
            banner
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(p.hero_start, 0.0),
                    linear_color_stop(p.hero_end, 1.0),
                ))
                .border_1()
                .border_color(rgba(0xbfdbfecc))
        }
    });

    // 1. 6-tile KPI Bento Strip
    let kpi_strip = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(
            kpi_tile(
                "kpi-recoverable",
                t(lang, "overview.kpiRecoverable"),
                format_gb(s.estimated_recoverable_gb),
                format!("Safe tier: {}", format_gb(s.low_risk_recoverable_gb)),
                p.accent_text,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Planner, cx))),
        )
        .child(
            kpi_tile(
                "kpi-duplicates",
                t(lang, "overview.kpiDuplicates"),
                s.verified_duplicate_files.to_string(),
                format!("{} BLAKE3 groups", s.verified_duplicate_groups),
                p.violet,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Duplicates, cx))),
        )
        .child(
            kpi_tile(
                "kpi-files",
                t(lang, "overview.kpiFiles"),
                s.files_inspected.to_string(),
                format!("{} drive(s) scanned", s.drives_scanned),
                p.treemap_bars[4],
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Files, cx))),
        )
        .child(
            kpi_tile(
                "kpi-capacity",
                t(lang, "overview.kpiCapacity"),
                format_gb(s.total_used_gb),
                format!(
                    "{} / {}",
                    t_fmt(lang, "common.free", &[("size", format_gb(s.total_free_gb))]),
                    format_gb(s.total_capacity_gb)
                ),
                p.warning,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Storage, cx))),
        )
        .child(
            kpi_tile(
                "kpi-critical",
                t(lang, "overview.kpiCritical"),
                s.critical_issues_total.to_string(),
                format!("{} protected assets", s.protected_pro_files),
                p.danger_text,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Planner, cx))),
        )
        .child(
            kpi_tile(
                "kpi-apps",
                t(lang, "overview.kpiApps"),
                s.installed_apps_count.to_string(),
                format!("{} undo sessions", app.snapshot.history.total_sessions),
                p.success,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::AppsStartup, cx))),
        );

    // 2. Drives + Critical Issues + Classification Mix row
    let mut drives_list = div().flex().flex_col().gap(px(10.0));
    if app.snapshot.drives.is_empty() {
        drives_list = drives_list.child(
            div()
                .py(px(14.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "common.noData")),
        );
    } else {
        for (idx, d) in app.snapshot.drives.iter().enumerate() {
            let root = d.root.clone();
            drives_list = drives_list.child(
                drive_usage_card(format!("cc-drv-{idx}"), d, false, lang, p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.focus_storage_path(root.clone(), cx);
                    },
                )),
            );
        }
    }

    let drives_card = bento_card(p)
        .flex_1()
        .min_w(px(300.0))
        .child(card_header(
            "Drives & Capacity",
            Some("Live local volume utilization and headroom"),
            Some(
                div().child(
                    subtle_button(
                        "cc-open-storage",
                        t(lang, "nav.storage"),
                        BadgeTone::Blue,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Storage, cx))),
                ),
            ),
            p,
        ))
        .child(drives_list);

    // Critical Issues Card
    let criticals: Vec<_> = app
        .snapshot
        .classification_items
        .iter()
        .filter(|it| {
            it.classification.eq_ignore_ascii_case("Critical Issue")
                || it.severity.eq_ignore_ascii_case("Critical")
        })
        .collect();

    let mut issues_list = div().flex().flex_col().gap(px(8.0));
    if criticals.is_empty() {
        issues_list = issues_list.child(
            div()
                .py(px(14.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No critical issues detected in the latest audit."),
        );
    } else {
        for item in criticals.iter().take(6) {
            issues_list = issues_list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.danger_soft)
                    .border_1()
                    .border_color(p.danger_border)
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(truncate_str(&item.title, 44)),
                            )
                            .child(pill_badge(item.severity.clone(), BadgeTone::Coral, p)),
                    )
                    .child(
                        div()
                            .text_size(p.font_px(11.0))
                            .text_color(p.text_secondary)
                            .child(truncate_str(&item.recommendation, 110)),
                    ),
            );
        }
    }

    let critical_card = bento_card(p)
        .flex_1()
        .min_w(px(300.0))
        .child(card_header(
            t(lang, "overview.criticalIssues"),
            Some("High-priority findings requiring attention"),
            Some(pill_badge(
                t_fmt(
                    lang,
                    "common.items",
                    &[("count", criticals.len().to_string())],
                ),
                BadgeTone::Coral,
                p,
            )),
            p,
        ))
        .child(issues_list);

    // Classification Mix Card (Bar visualization + Chart | Table toggle)
    let mut class_counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in &app.snapshot.classification_items {
        *class_counts.entry(item.classification.clone()).or_insert(0) += 1;
    }
    let class_mix: Vec<(String, usize)> = if !class_counts.is_empty() {
        let mut pairs: Vec<(String, usize)> = class_counts.into_iter().collect();
        pairs.sort_by_key(|a| std::cmp::Reverse(a.1));
        pairs
    } else {
        app.snapshot
            .categories
            .iter()
            .take(6)
            .map(|c| (c.category.clone(), c.count as usize))
            .collect()
    };

    let mix_total: usize = class_mix.iter().map(|(_, v)| *v).sum::<usize>().max(1);
    let class_mix_body = if class_mix.is_empty() {
        div()
            .py(px(14.0))
            .text_size(p.text_xs_px())
            .text_color(p.text_muted)
            .child(t(lang, "common.noData"))
    } else if !app.overview_class_table {
        // Stacked proportional bar + detailed bars with palette colors
        let mut stacked = div()
            .flex()
            .flex_row()
            .w_full()
            .h(px(16.0))
            .rounded(px(999.0))
            .overflow_hidden()
            .bg(p.track_bg);
        for (idx, (_, count)) in class_mix.iter().enumerate() {
            let frac = (*count as f32 / mix_total as f32).clamp(0.02, 1.0);
            let col = p.treemap_bars[idx % p.treemap_bars.len()];
            stacked = stacked.child(div().w(relative(frac)).h_full().bg(col));
        }

        let mut legend = div().flex().flex_col().gap(px(8.0));
        for (idx, (name, count)) in class_mix.iter().take(7).enumerate() {
            let pct = (*count as f64 / mix_total as f64) * 100.0;
            let col = p.treemap_bars[idx % p.treemap_bars.len()];
            legend = legend.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(col))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_secondary)
                                    .child(truncate_str(name, 24)),
                            ),
                    )
                    .child(
                        mono_text(p)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child(format!("{count} ({pct:.0}%)")),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(stacked)
            .child(legend)
    } else {
        let mut table = div().flex().flex_col().gap(px(6.0));
        for (idx, (name, count)) in class_mix.iter().enumerate() {
            let pct = (*count as f64 / mix_total as f64) * 100.0;
            let col = p.treemap_bars[idx % p.treemap_bars.len()];
            table = table.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(col))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .child(name.clone()),
                            ),
                    )
                    .child(
                        mono_text(p)
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(format!("{count} ({pct:.1}%)")),
                    ),
            );
        }
        table
    };

    let class_mix_card = bento_card(p)
        .flex_1()
        .min_w(px(280.0))
        .child(card_header(
            t(lang, "overview.classificationMix"),
            Some("Distribution across audit classifications"),
            Some(chart_table_toggle(
                "cc-class-mix",
                app.overview_class_table,
                lang,
                p,
                |this, is_table, cx| {
                    this.overview_class_table = is_table;
                    cx.notify();
                },
                cx,
            )),
            p,
        ))
        .child(class_mix_body);

    let middle_trio = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(18.0))
        .child(drives_card)
        .child(critical_card)
        .child(class_mix_card);

    // 3. Dynamic 4-step Guided Roadmap
    let dup_bytes: u64 = app
        .snapshot
        .duplicate_groups
        .iter()
        .map(|g| g.recoverable_bytes)
        .sum();
    let dup_gb = (dup_bytes as f64) / 1_073_741_824.0;
    let safe_gb = app
        .snapshot
        .cleanup_plan
        .safe_gb
        .max(s.low_risk_recoverable_gb);
    let top_folder = app.snapshot.largest_dirs.first();
    let forgotten_count = app.snapshot.forgotten.large_forgotten_files.len();

    let step1_title = if s.verified_duplicate_groups > 0 {
        format!("Review {} Duplicate Groups", s.verified_duplicate_groups)
    } else {
        "Check Exact Duplicates".to_string()
    };
    let step1_impact = if dup_gb > 0.01 {
        format_gb(dup_gb)
    } else {
        format!("{} groups", s.verified_duplicate_groups)
    };

    let step2_title = if safe_gb > 0.01 {
        format!("Clean {} Safe Caches", format_gb(safe_gb))
    } else {
        "Scan Safe Cleaners".to_string()
    };

    let (step3_title, step3_desc, step3_impact) = if let Some(top) = top_folder {
        (
            format!("Inspect {}", short_folder_name(&top.path)),
            truncate_str(&top.path, 54),
            format_gb(top.gb),
        )
    } else {
        (
            "Explore Disk Map".to_string(),
            "Drill into folders with the squarified treemap".to_string(),
            "Visual Map".to_string(),
        )
    };

    let step4_title = if forgotten_count > 0 {
        format!("Review {forgotten_count} Forgotten Files")
    } else {
        "History & 1-Click Undo".to_string()
    };
    let step4_impact = if forgotten_count > 0 {
        format!("{forgotten_count} dormant")
    } else {
        format!("{} sessions", app.snapshot.history.total_sessions)
    };

    let roadmap_card = bento_card(p)
        .child(card_header(
            t(lang, "overview.guidedRoadmap"),
            Some("Safe, reversible steps — dry-run preview before every Recycle Bin action"),
            Some(pill_badge("4 Steps", BadgeTone::Blue, p)),
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .gap(px(12.0))
                .child(
                    roadmap_tile(
                        "rm-dups",
                        "STEP 01",
                        &step1_title,
                        "BLAKE3 verified groups with strict keep-at-least-1 guard",
                        step1_impact,
                        BadgeTone::Blue,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Duplicates, cx))),
                )
                .child(
                    roadmap_tile(
                        "rm-cleaners",
                        "STEP 02",
                        &step2_title,
                        "Reproducible caches, temp files, and dev build outputs",
                        format!("Safe {}", format_gb(safe_gb)),
                        BadgeTone::Violet,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_tab(NavTab::Cleaners, cx);
                    })),
                )
                .child(
                    roadmap_tile(
                        "rm-storage",
                        "STEP 03",
                        &step3_title,
                        &step3_desc,
                        step3_impact,
                        BadgeTone::Amber,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Storage, cx))),
                )
                .child(
                    roadmap_tile(
                        "rm-forgotten",
                        "STEP 04",
                        &step4_title,
                        "Identify inactive large files or restore past cleanups",
                        step4_impact,
                        BadgeTone::Coral,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if forgotten_count > 0 {
                            this.set_tab(NavTab::Forgotten, cx);
                        } else {
                            this.set_tab(NavTab::History, cx);
                        }
                    })),
                ),
        );

    // 4. Top Recovery Recommendations
    let mut rec_grid = rtl_row(is_rtl).flex_wrap().gap(px(12.0));
    if app.snapshot.cleanup_plan.actions.is_empty() {
        rec_grid = rec_grid.child(
            div()
                .py(px(12.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "common.noData")),
        );
    } else {
        for action in app.snapshot.cleanup_plan.actions.iter().take(6) {
            rec_grid = rec_grid.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(280.0))
                    .gap(px(6.0))
                    .p(px(14.0))
                    .rounded(px(14.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(pill_badge(
                                action.risk_tier.clone(),
                                risk_tier_tone(&action.risk_tier),
                                p,
                            ))
                            .child(
                                mono_text(p)
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.accent_text)
                                    .child(format_gb(action.recoverable_gb)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(truncate_str(&action.title, 64)),
                    )
                    .child(
                        div()
                            .text_size(p.font_px(11.0))
                            .text_color(p.text_muted)
                            .child(truncate_str(&action.evidence, 110)),
                    ),
            );
        }
    }

    let recommendations_card = bento_card(p)
        .child(card_header(
            t(lang, "overview.topRecommendations"),
            Some("Ranked cleanup opportunities from your latest audit plan"),
            Some(
                div().child(
                    primary_button("cc-open-planner", t(lang, "planner.title"), p)
                        .on_click(cx.listener(|this, _, _, cx| this.set_tab(NavTab::Planner, cx))),
                ),
            ),
            p,
        ))
        .child(rec_grid);

    // 5. Collapsible Overall + Domain Health Scores panel
    let health_chevron = if app.overview_domains_expanded {
        "▾"
    } else if is_rtl {
        "◂"
    } else {
        "▸"
    };
    let priv_label = if s.admin_elevated {
        t(lang, "topbar.privilegeAdmin")
    } else {
        t(lang, "topbar.privilegeStandard")
    };

    let mut health_panel = div()
        .flex()
        .flex_col()
        .rounded(px(20.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.card_shadows())
        .overflow_hidden()
        .child(
            div()
                .id("cc-health-toggle")
                .px(px(20.0))
                .py(px(14.0))
                .cursor_pointer()
                .hover(move |st| st.bg(p.bg_hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.overview_domains_expanded = !this.overview_domains_expanded;
                    cx.notify();
                }))
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            rtl_row(is_rtl)
                                .flex_wrap()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .text_size(p.text_card_title_px())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(t(lang, "overview.domainBreakdown")),
                                )
                                .child(pill_badge(
                                    format!("{:.0} / 100", s.overall_score),
                                    BadgeTone::Blue,
                                    p,
                                ))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child(format!(
                                            "{} drive(s) · {}",
                                            s.drives_scanned, priv_label
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .text_size(p.text_body_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_secondary)
                                .child(health_chevron),
                        ),
                ),
        );

    if app.overview_domains_expanded {
        let domains = [
            ("Storage", s.storage_score, NavTab::Storage),
            ("Hardware", s.hardware_score, NavTab::Settings),
            ("OS & Software", s.os_score, NavTab::AppsStartup),
            ("Security", s.security_score, NavTab::Settings),
            ("Performance", s.performance_score, NavTab::AppsStartup),
            ("Dev Environment", s.dev_score, NavTab::Cleaners),
        ];

        let mut domain_grid = rtl_row(is_rtl).flex_wrap().flex_1().gap(px(10.0));
        for (idx, (label, score, target_tab)) in domains.iter().enumerate() {
            let tab = *target_tab;
            let col = score_color(*score, p);
            domain_grid = domain_grid.child(
                div()
                    .id(SharedString::from(format!("cc-dom-{idx}")))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(140.0))
                    .gap(px(4.0))
                    .p(px(12.0))
                    .rounded(px(14.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(move |st| st.border_color(p.border_strong))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_tab(tab, cx);
                    }))
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .child(*label),
                    )
                    .child(
                        mono_text(p)
                            .text_size(p.text_heading_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(col)
                            .child(format!("{:.0}/100", score.clamp(0.0, 100.0))),
                    ),
            );
        }

        health_panel = health_panel.child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .p(px(20.0))
                .border_t_1()
                .border_color(p.border_subtle)
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(20.0))
                        .child(score_ring_widget(
                            s.overall_score,
                            t(lang, "overview.healthIndex"),
                            p,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w(px(220.0))
                                .gap(px(8.0))
                                .child(metric_row(
                                    t(lang, "overview.kpiRecoverable"),
                                    format_gb(s.estimated_recoverable_gb),
                                    p.accent_text,
                                    p,
                                ))
                                .child(metric_row(
                                    t(lang, "overview.kpiCritical"),
                                    s.critical_issues_total.to_string(),
                                    p.danger_text,
                                    p,
                                ))
                                .child(metric_row(
                                    t(lang, "overview.kpiFiles"),
                                    s.files_inspected.to_string(),
                                    p.text_primary,
                                    p,
                                )),
                        )
                        .child(domain_grid),
                ),
        );
    }

    let health_panel = if p.high_contrast {
        health_panel.border_2()
    } else {
        health_panel.border_1()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(render_freshness_bar(app, p))
        .when_some(render_undo_last_cleanup_bar(app, p, cx), |el, bar| {
            el.child(bar)
        })
        .when_some(first_run_banner, |el, b| el.child(b))
        .child(kpi_strip)
        .child(middle_trio)
        .child(render_what_grew_panel(app, p, cx))
        .child(roadmap_card)
        .child(recommendations_card)
        .child(health_panel)
}

/// Dispatches Simple Mode (`QuickCleanPage`) vs Advanced Mode (`CommandCenterPage`).
pub(super) fn render_overview(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    if app.advanced_mode {
        render_command_center_advanced(app, p, cx)
    } else {
        render_quick_clean_simple(app, p, cx)
    }
}
