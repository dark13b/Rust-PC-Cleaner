use super::primitives::{
    bento_card, card_header, mono_text, pill_badge, primary_button, rtl_row, secondary_button,
    subtle_button, tab_bar_container, tab_pill, truncate_str, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt};
use crate::theme::{format_gb, ThemePalette};
use atlas_scanner::snapshots::DiffBaseline;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};

fn format_signed_delta_bytes(bytes: i64) -> String {
    let sign = if bytes >= 0 { "+" } else { "-" };
    let abs = bytes.unsigned_abs() as f64;
    const GB: f64 = 1_073_741_824.0;
    const MB: f64 = 1_048_576.0;
    const KB: f64 = 1024.0;
    if abs >= GB {
        format!("{sign}{:.2} GB", abs / GB)
    } else if abs >= MB {
        format!("{sign}{:.1} MB", abs / MB)
    } else if abs >= KB {
        format!("{sign}{:.0} KB", abs / KB)
    } else {
        format!("{sign}{} B", bytes.unsigned_abs())
    }
}

fn format_positive_delta_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    const GB: f64 = 1_073_741_824.0;
    const MB: f64 = 1_048_576.0;
    const KB: f64 = 1024.0;
    if b >= GB {
        format!("+{:.2} GB", b / GB)
    } else if b >= MB {
        format!("+{:.1} MB", b / MB)
    } else if b >= KB {
        format!("+{:.0} KB", b / KB)
    } else {
        format!("+{bytes} B")
    }
}

/// What Grew snapshot diff panel matching `dashboard/src/components/WhatGrewPanel.tsx`.
pub(super) fn render_what_grew_panel(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let active_baseline = app.what_grew_baseline;
    let is_scanning = app.busy_label.is_some();

    let controls = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            tab_bar_container(is_rtl, p)
                .child(
                    tab_pill(
                        "wg-last-scan",
                        t(lang, "whatGrew.lastScan"),
                        active_baseline == DiffBaseline::LastScan,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_what_grew(DiffBaseline::LastScan, cx);
                    })),
                )
                .child(
                    tab_pill(
                        "wg-last-week",
                        t(lang, "whatGrew.lastWeek"),
                        active_baseline == DiffBaseline::LastWeek,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_what_grew(DiffBaseline::LastWeek, cx);
                    })),
                ),
        )
        .child(
            secondary_button("wg-refresh", t(lang, "topbar.reload"), p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.refresh_what_grew(active_baseline, cx);
                },
            )),
        );

    let body = match &app.what_grew_diff {
        Some(diff) if diff.available => {
            let delta_tone = if diff.total_delta_bytes > 0 {
                BadgeTone::Coral
            } else {
                BadgeTone::Green
            };
            let net_delta_label = format!(
                "{}: {}",
                t(lang, "whatGrew.netDelta"),
                format_signed_delta_bytes(diff.total_delta_bytes)
            );
            let baseline_ts = diff
                .baseline_timestamp
                .as_deref()
                .unwrap_or("Previous snapshot");

            let summary_strip = rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(12.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border_subtle)
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_secondary)
                                .child(format!("Baseline: {baseline_ts}")),
                        )
                        .child(pill_badge(
                            t_fmt(
                                lang,
                                "common.items",
                                &[("count", diff.snapshot_count.to_string())],
                            ),
                            BadgeTone::Neutral,
                            p,
                        )),
                )
                .child(pill_badge(net_delta_label, delta_tone, p));

            let mut section = div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(summary_strip)
                .when_some(
                    diff.note.clone().filter(|n| !n.trim().is_empty()),
                    |el, note| {
                        el.child(
                            div()
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(10.0))
                                .bg(p.warning_soft)
                                .border_1()
                                .border_color(p.warning_border)
                                .text_size(p.text_xs_px())
                                .text_color(p.warning_text)
                                .child(note),
                        )
                    },
                );

            if diff.entries.is_empty() {
                section = section.child(
                    div()
                        .py(px(16.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(p.text_sm_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child("No significant folder growth detected"),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(
                                    "Your tracked folders stayed stable or shrank since the selected baseline.",
                                ),
                        ),
                );
            } else {
                let mut rows = div().flex().flex_col().gap(px(8.0));
                let shown_wg = diff.entries.len().min(15);
                rows = rows.child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(t_fmt(
                            lang,
                            "common.showingOf",
                            &[
                                ("shown", shown_wg.to_string()),
                                ("total", diff.entries.len().to_string()),
                            ],
                        )),
                );
                for (idx, row) in diff.entries.iter().take(15).enumerate() {
                    let inspect_path = row.path.clone();
                    let clean_path = row.path.clone();
                    let delta_str = format_positive_delta_bytes(row.delta_bytes);
                    let pct_str = row.percent_change.map(|pct| format!("+{pct:.1}%"));

                    rows = rows.child(
                        rtl_row(is_rtl)
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .p(px(12.0))
                            .rounded(px(12.0))
                            .bg(p.bg_surface_alt)
                            .border_1()
                            .border_color(p.border)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(px(220.0))
                                    .overflow_hidden()
                                    .gap(px(3.0))
                                    .child(
                                        rtl_row(is_rtl)
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(p.text_sm_px())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(truncate_str(&row.name, 42)),
                                            )
                                            .when(row.is_new, |el| {
                                                el.child(pill_badge(
                                                    t(lang, "whatGrew.newBadge"),
                                                    BadgeTone::Amber,
                                                    p,
                                                ))
                                            }),
                                    )
                                    .child(
                                        mono_text(p)
                                            .text_color(p.text_muted)
                                            .overflow_hidden()
                                            .child(truncate_str(&row.path, 96)),
                                    ),
                            )
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(14.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .items_end()
                                            .child(
                                                mono_text(p)
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.danger_text)
                                                    .child(delta_str),
                                            )
                                            .when_some(pct_str, |el, pct| {
                                                el.child(
                                                    div()
                                                        .text_size(p.font_px(10.0))
                                                        .text_color(p.text_muted)
                                                        .child(pct),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .items_end()
                                            .child(
                                                mono_text(p)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(format_gb(row.current_gb)),
                                            )
                                            .when(!row.is_new, |el| {
                                                el.child(
                                                    div()
                                                        .text_size(p.font_px(10.0))
                                                        .text_color(p.text_muted)
                                                        .child(format!(
                                                            "was {}",
                                                            format_gb(row.previous_gb)
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(
                                        rtl_row(is_rtl)
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                subtle_button(
                                                    SharedString::from(format!("wg-inspect-{idx}")),
                                                    t(lang, "common.inspectLive"),
                                                    BadgeTone::Blue,
                                                    p,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_inspector(inspect_path.clone(), cx);
                                                })),
                                            )
                                            .child(
                                                subtle_button(
                                                    SharedString::from(format!("wg-clean-{idx}")),
                                                    t(lang, "common.moveToRecycleBin"),
                                                    BadgeTone::Coral,
                                                    p,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_dry_run_preview(
                                                        vec![clean_path.clone()],
                                                        "What Grew",
                                                        cx,
                                                    );
                                                })),
                                            ),
                                    ),
                            ),
                    );
                }
                section = section.child(rows);
            }
            section
        }
        other => {
            let count = other.as_ref().map(|d| d.snapshot_count).unwrap_or(0);
            let empty_box = rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(14.0))
                .p(px(16.0))
                .rounded(px(14.0))
                .bg(p.bg_surface_alt)
                .border_color(p.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(240.0))
                        .gap(px(5.0))
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(p.text_sm_px())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(t(lang, "whatGrew.title")),
                                )
                                .child(pill_badge(
                                    format!("{count} snapshot(s)"),
                                    BadgeTone::Neutral,
                                    p,
                                )),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(t(lang, "whatGrew.unavailable")),
                        ),
                )
                .child(
                    primary_button(
                        "wg-run-scan",
                        if is_scanning {
                            t(lang, "topbar.scanning")
                        } else {
                            t(lang, "topbar.refreshAudit")
                        },
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.trigger_storage_scan(cx);
                    })),
                );

            if p.high_contrast {
                empty_box.border_2()
            } else {
                empty_box.border_1()
            }
        }
    };

    bento_card(p)
        .child(card_header(
            t(lang, "whatGrew.title"),
            Some(t(lang, "whatGrew.subtitle")),
            Some(controls),
            p,
        ))
        .child(body)
}
