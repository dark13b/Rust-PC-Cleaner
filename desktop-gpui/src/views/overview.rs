use super::primitives::{
    bento_card, card_header, kpi_tile, metric_row, pill_badge, render_freshness_bar, roadmap_tile,
    score_ring_widget, subtle_button, truncate_str, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::nav::NavTab;
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight};
pub(super) fn render_category_bars(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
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

pub(super) fn render_overview(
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
            Some(pill_badge("Local · Dry-Run Guarded", BadgeTone::Blue, p)),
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
