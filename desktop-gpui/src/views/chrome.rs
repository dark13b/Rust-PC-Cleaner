use super::primitives::{
    danger_button, pill_badge, primary_button, score_color, secondary_button, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::backend::RecyclePreview;
use crate::nav::NavTab;
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};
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
        "Local · Dry-Run Guarded"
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
        pill_badge("Local · Dry-Run Guarded", BadgeTone::Blue, p)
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
    is_busy: bool,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> gpui::Stateful<Div> {
    let can_confirm = preview.allowed_count > 0 && !is_busy;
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
                .child(if is_busy {
                    pill_badge("Operation in progress — wait to confirm", BadgeTone::Amber, p)
                } else if preview.allowed_count == 0 {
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
