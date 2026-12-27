use super::primitives::{
    danger_button, disabled_button, hold_danger_button, mono_path_text, mono_text, pill_badge,
    primary_button, rtl_row, secondary_button, subtle_button, text_input, truncate_str, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt, Lang};
use crate::nav::NavTab;
use crate::theme::{concentric_radius, format_bytes, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};

/// Command action executed from the `Ctrl+K` Command Palette.
#[derive(Clone, Debug)]
pub enum PaletteAction {
    Navigate(NavTab),
    ToggleMode,
    RescanStorage,
    ToggleDark,
    ToggleHighContrast,
    SetLang(Lang),
    InspectPath(String),
    FocusStorageDir(String),
}

#[derive(Clone, Debug)]
pub struct PaletteCommand {
    pub id: String,
    pub group: String,
    pub label: String,
    pub hint: String,
    pub action: PaletteAction,
}

/// Computes the live filtered list of Command Palette entries for the current query.
pub fn filtered_palette_commands(app: &AtlasDesktopApp) -> Vec<PaletteCommand> {
    let lang = app.lang;
    let query = app.input_value("palette.query").trim().to_lowercase();
    let mut all: Vec<PaletteCommand> = Vec::with_capacity(24);

    for tab in NavTab::ALL {
        let lbl = tab.label_for(lang, true).to_string();
        all.push(PaletteCommand {
            id: format!("pal-nav-{tab:?}"),
            group: tab.section_group_for(lang).to_string(),
            label: lbl,
            hint: tab.shortcut().to_string(),
            action: PaletteAction::Navigate(tab),
        });
    }

    let mode_lbl = if app.advanced_mode {
        format!(
            "{} -> {}",
            t(lang, "app.modeAdvanced"),
            t(lang, "app.modeSimple")
        )
    } else {
        format!(
            "{} -> {}",
            t(lang, "app.modeSimple"),
            t(lang, "app.modeAdvanced")
        )
    };
    all.push(PaletteCommand {
        id: "pal-toggle-mode".to_string(),
        group: "Action".to_string(),
        label: mode_lbl,
        hint: "Mode".to_string(),
        action: PaletteAction::ToggleMode,
    });
    all.push(PaletteCommand {
        id: "pal-rescan".to_string(),
        group: "Action".to_string(),
        label: t(lang, "topbar.refreshAudit").to_string(),
        hint: "Ctrl+R".to_string(),
        action: PaletteAction::RescanStorage,
    });
    all.push(PaletteCommand {
        id: "pal-dark".to_string(),
        group: "Appearance".to_string(),
        label: format!("{} / {}", t(lang, "topbar.light"), t(lang, "topbar.dark")),
        hint: "Ctrl+D".to_string(),
        action: PaletteAction::ToggleDark,
    });
    all.push(PaletteCommand {
        id: "pal-hc".to_string(),
        group: "Appearance".to_string(),
        label: t(lang, "settings.highContrastLabel").to_string(),
        hint: "Ctrl+H".to_string(),
        action: PaletteAction::ToggleHighContrast,
    });

    for l in Lang::ALL {
        all.push(PaletteCommand {
            id: format!("pal-lang-{}", l.code()),
            group: t(lang, "topbar.language").to_string(),
            label: format!("{} ({})", l.label(), l.english_name()),
            hint: l.code().to_uppercase(),
            action: PaletteAction::SetLang(l),
        });
    }

    if query.is_empty() {
        return all;
    }
    let mut matched: Vec<PaletteCommand> = all
        .into_iter()
        .filter(|c| {
            c.label.to_lowercase().contains(&query)
                || c.group.to_lowercase().contains(&query)
                || c.hint.to_lowercase().contains(&query)
        })
        .collect();

    for row in &app.palette_file_results {
        let action = if row.is_dir {
            PaletteAction::FocusStorageDir(row.path.clone())
        } else {
            PaletteAction::InspectPath(row.path.clone())
        };
        let hint = if row.is_dir {
            "Folder".to_string()
        } else {
            format_bytes(row.size_bytes)
        };
        matched.push(PaletteCommand {
            id: format!("pal-file-{}", row.id),
            group: if row.is_dir { "DIR" } else { "FILE" }.to_string(),
            label: format!("{}  —  {}", row.name, truncate_str(&row.path, 52)),
            hint,
            action,
        });
    }
    matched
}

/// Upgraded Dry-Run Recycle Modal:
/// - Pre-execution: shows eligible items, blocked safety reasons, Recycle Bin policy, Confirm button.
/// - Post-execution: stays open displaying moved/failed counts, estimated vs measured MB,
///   and expandable per-item failure/locked-file logs.
pub fn render_dry_run_modal(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    if !modal_stays_open_during_execution(
        app.recycle_modal_open,
        app.pending_preview.is_some() || app.last_recycle_outcome.is_some(),
        app.recycle_executing,
    ) {
        return None;
    }
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let is_busy = app.busy_label.is_some();

    let modal_body = if let Some(outcome) = &app.last_recycle_outcome {
        let (title_key, badge_tone) = if outcome.succeeded_count == 0 {
            ("modal.execFailed", BadgeTone::Coral)
        } else if outcome.failed_count > 0 {
            ("modal.execPartial", BadgeTone::Amber)
        } else {
            ("modal.execComplete", BadgeTone::Green)
        };
        let logs_count = outcome.logs.len();
        let expanded = app.recycle_logs_expanded;

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(p.text_card_title_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(t(lang, title_key)),
                    )
                    .child(pill_badge(
                        format!(
                            "{} moved · {} failed",
                            outcome.succeeded_count, outcome.failed_count
                        ),
                        badge_tone,
                        p,
                    )),
            )
            .child(
                div()
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_primary)
                            .child(outcome.summary_message.clone()),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child(t_fmt(
                                lang,
                                "modal.estimatedVsMeasured",
                                &[
                                    ("est", format!("{:.1}", outcome.estimated_mb)),
                                    ("measured", format!("{:.1}", outcome.measured_freed_mb)),
                                ],
                            )),
                    ),
            )
            .when(logs_count > 0, |el| {
                let toggle_label = if expanded {
                    t_fmt(
                        lang,
                        "modal.hideItemLogs",
                        &[("count", logs_count.to_string())],
                    )
                } else {
                    t_fmt(
                        lang,
                        "modal.showItemLogs",
                        &[("count", logs_count.to_string())],
                    )
                };
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            secondary_button("toggle-recycle-logs", toggle_label, p).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.recycle_logs_expanded = !this.recycle_logs_expanded;
                                    cx.notify();
                                }),
                            ),
                        )
                        .when(expanded, |inner| {
                            inner.child(
                                div()
                                    .id("recycle-outcome-logs")
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .max_h(px(240.0))
                                    .overflow_y_scroll()
                                    .p(px(10.0))
                                    .rounded(px(12.0))
                                    .bg(p.bg_surface_alt)
                                    .border_1()
                                    .border_color(p.border)
                                    .children(outcome.logs.iter().take(app.modal_logs_limit.max(80)).map(|entry| {
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_start()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .pb(px(4.0))
                                            .border_b_1()
                                            .border_color(p.border_subtle)
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.0))
                                                    .child(
                                                        mono_text(p)
                                                            .text_color(p.text_primary)
                                                            .child(entry.target.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(p.text_xs_px())
                                                            .text_color(if entry.ok {
                                                                p.text_muted
                                                            } else {
                                                                p.danger_text
                                                            })
                                                            .child(entry.message.clone()),
                                                    ),
                                            )
                                            .child(pill_badge(
                                                if entry.ok { "OK" } else { "FAILED" },
                                                if entry.ok {
                                                    BadgeTone::Green
                                                } else {
                                                    BadgeTone::Coral
                                                },
                                                p,
                                            ))
                                    }))
                                    .when(outcome.logs.len() > app.modal_logs_limit.max(80), |el| {
                                        let remaining = outcome
                                            .logs
                                            .len()
                                            .saturating_sub(app.modal_logs_limit.max(80));
                                        el.child(
                                            secondary_button(
                                                "modal-logs-show-more",
                                                format!("Show more logs (+80, {remaining} remaining)"),
                                                p,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.modal_logs_limit =
                                                    this.modal_logs_limit.saturating_add(80);
                                                cx.notify();
                                            })),
                                        )
                                    }),
                            )
                        }),
                )
            })
            .child(
                rtl_row(is_rtl)
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        secondary_button(
                            "recycle-go-history",
                            t(lang, "quickClean.viewHistory"),
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_recycle_modal(cx);
                            this.set_tab(NavTab::History, cx);
                        })),
                    )
                    .child(
                        primary_button("recycle-done-close", t(lang, "common.close"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.close_recycle_modal(cx);
                            }),
                        ),
                    ),
            )
    } else if let Some(preview) = &app.pending_preview {
        let preview_cap = app.modal_preview_limit.max(60);
        let blocked_cap = app.modal_preview_limit.max(40);
        let is_executing = app.recycle_executing;
        let can_confirm = preview.allowed_count > 0 && !is_busy && !is_executing;
        let shown_allowed = preview.preview_paths.len().min(preview_cap);
        let shown_blocked = preview.blocked_reasons.len().min(blocked_cap);
        let remaining_allowed = preview.allowed_count.saturating_sub(shown_allowed);
        let remaining_blocked = preview.blocked_count.saturating_sub(shown_blocked);

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                rtl_row(is_rtl)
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
                            .text_size(p.text_card_title_px())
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
                                    .text_size(p.text_card_title_px())
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child(t_fmt(
                                        lang,
                                        "modal.dryRunTitle",
                                        &[("source", preview.source_label.clone())],
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_secondary)
                                    .child(t_fmt(
                                        lang,
                                        "modal.dryRunSummary",
                                        &[
                                            ("allowed", preview.allowed_count.to_string()),
                                            ("size", format_bytes(preview.total_bytes)),
                                            ("blocked", preview.blocked_count.to_string()),
                                        ],
                                    )),
                            ),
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
                    .children(preview.preview_paths.iter().take(preview_cap).map(|path| {
                        mono_text(p)
                            .text_color(p.text_primary)
                            .child(format!("• {path}"))
                    }))
                    .when(remaining_allowed > 0, |el| {
                        el.child(
                            rtl_row(is_rtl)
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_muted)
                                        .child(t_fmt(
                                            lang,
                                            "modal.moreEligible",
                                            &[("count", remaining_allowed.to_string())],
                                        )),
                                )
                                .child(
                                    secondary_button(
                                        "modal-preview-show-more",
                                        "Show more (+60)",
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.modal_preview_limit =
                                                this.modal_preview_limit.saturating_add(60);
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                    })
                    .children(
                        preview
                            .blocked_reasons
                            .iter()
                            .take(blocked_cap)
                            .map(|reason| {
                                let base = div()
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(concentric_radius(10.0, 4.0))
                                    .bg(p.danger_soft)
                                    .border_color(p.danger)
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.danger_text)
                                    .child(format!("⚠ BLOCKED: {reason}"));
                                if is_rtl {
                                    base.border_r_2()
                                } else {
                                    base.border_l_2()
                                }
                            }),
                    )
                    .when(remaining_blocked > 0, |el| {
                        el.child(
                            rtl_row(is_rtl)
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.danger_text)
                                        .child(t_fmt(
                                            lang,
                                            "modal.moreBlocked",
                                            &[("count", remaining_blocked.to_string())],
                                        )),
                                )
                                .when(remaining_allowed == 0, |row| {
                                    row.child(
                                        secondary_button(
                                            "modal-blocked-show-more",
                                            "Show more (+60)",
                                            p,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.modal_preview_limit =
                                                    this.modal_preview_limit.saturating_add(60);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                }),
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
                    .text_size(p.text_xs_px())
                    .text_color(p.accent_text)
                    .child(t(lang, "modal.dryRunPolicy")),
            )
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .pt(px(4.0))
                    .child(if is_executing {
                        pill_badge(t(lang, "modal.movingToRecycleBin"), BadgeTone::Amber, p)
                    } else if is_busy {
                        pill_badge(t(lang, "modal.working"), BadgeTone::Amber, p)
                    } else if preview.allowed_count == 0 {
                        pill_badge(t(lang, "modal.allBlockedBadge"), BadgeTone::Coral, p)
                    } else {
                        div()
                    })
                    .child(
                        rtl_row(is_rtl)
                            .gap(px(10.0))
                            .child(if is_executing {
                                disabled_button(t(lang, "common.cancel"), p).into_any_element()
                            } else {
                                secondary_button("modal-cancel", t(lang, "common.cancel"), p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_recycle_modal(cx);
                                    }))
                                    .into_any_element()
                            })
                            .child(if is_executing {
                                disabled_button(t(lang, "modal.movingToRecycleBin"), p)
                                    .into_any_element()
                            } else if can_confirm {
                                danger_button(
                                    "modal-confirm",
                                    t_fmt(
                                        lang,
                                        "modal.moveItems",
                                        &[("count", preview.allowed_count.to_string())],
                                    ),
                                    p,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_pending_recycle(cx);
                                }))
                                .into_any_element()
                            } else {
                                disabled_button(
                                    t_fmt(
                                        lang,
                                        "modal.moveItems",
                                        &[("count", preview.allowed_count.to_string())],
                                    ),
                                    p,
                                )
                                .into_any_element()
                            }),
                    ),
            )
    } else {
        return None;
    };

    let modal_card = div()
        .id("dry-run-modal-card")
        .on_click(|_, _, cx| {
            cx.stop_propagation();
        })
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(640.0))
        .mx(px(16.0))
        .max_h(px(640.0))
        .p(px(24.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.modal_shadows())
        .child(
            div()
                .id("dry-run-modal-body-scroll")
                .flex()
                .flex_col()
                .max_h(px(580.0))
                .overflow_y_scroll()
                .child(modal_body),
        );

    Some(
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
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.recycle_executing && this.busy_label.is_none() {
                    this.close_recycle_modal(cx);
                }
            }))
            .child(if p.high_contrast {
                modal_card.border_2()
            } else {
                modal_card.border_1()
            }),
    )
}

/// Restore Confirmation Modal:
/// Previews items queued for restore from Recycle Bin, explains conflict-rename protection,
/// confirms, and displays post-restore summary (restored / conflict-renamed / failed).
pub fn render_restore_confirm_modal(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    if !modal_stays_open_during_execution(
        app.restore_modal_open,
        app.pending_restore.is_some() || app.last_restore_summary.is_some(),
        app.restore_executing,
    ) {
        return None;
    }
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let is_busy = app.busy_label.is_some();

    let body = if let Some(summary) = &app.last_restore_summary {
        let renamed_items: Vec<_> = summary
            .results
            .iter()
            .filter(|r| r.renamed_on_conflict)
            .collect();
        let failed_items: Vec<_> = summary.results.iter().filter(|r| !r.ok).collect();

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(p.text_card_title_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(t(lang, "modal.restoreTitle")),
                    )
                    .child(pill_badge(
                        t_fmt(
                            lang,
                            "modal.restoreSummary",
                            &[
                                ("restored", summary.restored_count.to_string()),
                                ("renamed", renamed_items.len().to_string()),
                                ("failed", summary.failed_count.to_string()),
                            ],
                        ),
                        if summary.failed_count > 0 {
                            BadgeTone::Amber
                        } else {
                            BadgeTone::Green
                        },
                        p,
                    )),
            )
            .when(!renamed_items.is_empty(), |el| {
                el.child(
                    div()
                        .id("restore-renamed-items-scroll")
                        .max_h(px(170.0))
                        .overflow_y_scroll()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.warning_soft)
                        .border_1()
                        .border_color(p.warning_border)
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.warning_text)
                                .child(t(lang, "history.conflictNotice")),
                        )
                        .children(renamed_items.iter().map(|r| {
                            mono_text(p).text_color(p.text_primary).child(format!(
                                "• {} -> {}",
                                r.original_path,
                                r.restored_path.as_deref().unwrap_or("")
                            ))
                        })),
                )
            })
            .when(!failed_items.is_empty(), |el| {
                el.child(
                    div()
                        .id("restore-failed-items-scroll")
                        .max_h(px(170.0))
                        .overflow_y_scroll()
                        .p(px(12.0))
                        .rounded(concentric_radius(16.0, 4.0))
                        .bg(p.danger_soft)
                        .border_1()
                        .border_color(p.danger_border)
                        .when(is_rtl, |d| d.border_r_2())
                        .when(!is_rtl, |d| d.border_l_2())
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .children(failed_items.iter().map(|r| {
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.danger_text)
                                .child(format!(
                                    "⚠ {}: {}",
                                    r.original_path,
                                    r.error.as_deref().unwrap_or("Restore failed")
                                ))
                        })),
                )
            })
            .child(rtl_row(is_rtl).justify_end().child(
                primary_button("restore-done-close", t(lang, "common.close"), p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.close_restore_modal(cx);
                    }),
                ),
            ))
    } else if let Some(req) = &app.pending_restore {
        let count = req.item_paths.len().max(1);
        let is_executing = app.restore_executing;
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(p.text_card_title_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(t(lang, "modal.restoreTitle")),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_secondary)
                            .child(t_fmt(
                                lang,
                                "modal.restoreSub",
                                &[("count", count.to_string())],
                            )),
                    ),
            )
            .child(
                div()
                    .id("restore-preview-paths")
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .max_h(px(220.0))
                    .overflow_y_scroll()
                    .p(px(12.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .children(req.item_paths.iter().map(|path| {
                        mono_text(p)
                            .text_color(p.text_primary)
                            .child(format!("• {path}"))
                    })),
            )
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.accent_soft)
                    .border_1()
                    .border_color(p.border_strong)
                    .text_size(p.text_xs_px())
                    .text_color(p.accent_text)
                    .child(t(lang, "history.conflictExplain")),
            )
            .child(
                rtl_row(is_rtl)
                    .justify_between()
                    .items_center()
                    .child(if is_executing {
                        pill_badge(
                            t(lang, "modal.restoringFromRecycleBin"),
                            BadgeTone::Amber,
                            p,
                        )
                    } else {
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child(format_bytes(req.total_bytes))
                    })
                    .child(
                        rtl_row(is_rtl)
                            .gap(px(8.0))
                            .child(if is_executing {
                                disabled_button(t(lang, "common.cancel"), p).into_any_element()
                            } else {
                                secondary_button("restore-cancel", t(lang, "common.cancel"), p)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_restore_modal(cx);
                                    }))
                                    .into_any_element()
                            })
                            .child(if is_executing {
                                disabled_button(t(lang, "modal.restoringFromRecycleBin"), p)
                                    .into_any_element()
                            } else if !is_busy {
                                primary_button(
                                    "restore-confirm",
                                    t_fmt(
                                        lang,
                                        "modal.restoreConfirmBtn",
                                        &[("count", count.to_string())],
                                    ),
                                    p,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_pending_restore(cx);
                                }))
                                .into_any_element()
                            } else {
                                disabled_button(t(lang, "modal.working"), p).into_any_element()
                            }),
                    ),
            )
    } else {
        return None;
    };

    let card = div()
        .id("restore-modal-card")
        .on_click(|_, _, cx| {
            cx.stop_propagation();
        })
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(580.0))
        .mx(px(16.0))
        .max_h(px(620.0))
        .p(px(24.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.modal_shadows())
        .child(
            div()
                .id("restore-modal-body-scroll")
                .flex()
                .flex_col()
                .max_h(px(560.0))
                .overflow_y_scroll()
                .child(body),
        );

    Some(
        div()
            .id("restore-modal-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(p.modal_backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.restore_executing && this.busy_label.is_none() {
                    this.close_restore_modal(cx);
                }
            }))
            .child(if p.high_contrast {
                card.border_2()
            } else {
                card.border_1()
            }),
    )
}

/// Keyboard-driven `Ctrl+K` Command Palette Modal.
pub fn render_command_palette_modal(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    if !app.command_palette_open {
        return None;
    }
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let cmds = filtered_palette_commands(app);
    let selected_idx = app
        .command_palette_selected
        .min(cmds.len().saturating_sub(1));

    let mut list = div()
        .id("palette-command-list")
        .flex()
        .flex_col()
        .gap(px(4.0))
        .max_h(px(340.0))
        .overflow_y_scroll();

    if cmds.is_empty() {
        let empty_msg = if app.palette_searching {
            t(lang, "modal.paletteSearching")
        } else {
            t(lang, "modal.paletteNoMatches")
        };
        let has_query = !app.input_value("palette.query").trim().is_empty();
        list = list.child(
            div()
                .py(px(22.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_center()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(empty_msg),
                )
                .when(!app.palette_searching && has_query, |el| {
                    el.child(
                        secondary_button("palette-clear-empty", t(lang, "modal.clearQuery"), p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.clear_input("palette.query", cx);
                            })),
                    )
                }),
        );
    } else {
        if !app.palette_file_results.is_empty() {
            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(2.0))
                    .text_size(p.font_px(10.0))
                    .text_color(p.text_muted)
                    .child(t_fmt(
                        lang,
                        "modal.paletteFilesHeading",
                        &[("count", app.palette_file_results.len().to_string())],
                    )),
            );
        }
        for (idx, cmd) in cmds.into_iter().enumerate() {
            let is_sel = idx == selected_idx;
            let action = cmd.action.clone();
            list = list.child(
                div()
                    .id(SharedString::from(cmd.id))
                    .flex()
                    .when(is_rtl, |d| d.flex_row_reverse())
                    .when(!is_rtl, |d| d.flex_row())
                    .items_center()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(concentric_radius(16.0, 6.0))
                    .bg(if is_sel { p.accent_soft } else { p.bg_surface })
                    .border_1()
                    .border_color(if is_sel {
                        p.border_strong
                    } else {
                        p.bg_surface
                    })
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.bg_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.execute_palette_action(action.clone(), cx);
                    }))
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(8.0))
                            .child(pill_badge(cmd.group, BadgeTone::Neutral, p))
                            .child(
                                div()
                                    .text_size(p.text_body_px())
                                    .font_weight(if is_sel {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if is_sel {
                                        p.accent_text
                                    } else {
                                        p.text_primary
                                    })
                                    .child(crate::arabic::shape_for_gpui(&cmd.label, false)),
                            ),
                    )
                    .when(!cmd.hint.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(cmd.hint),
                        )
                    }),
            );
        }
    }

    let card = div()
        .id("command-palette-card")
        .on_click(|_, _, cx| {
            cx.stop_propagation();
        })
        .flex()
        .flex_col()
        .gap(px(12.0))
        .w_full()
        .max_w(px(580.0))
        .mx(px(16.0))
        .p(px(16.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border_strong)
        .shadow(p.modal_shadows())
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(p.text_card_title_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(t(lang, "modal.paletteTitle")),
                )
                .child(
                    secondary_button("palette-close", "Esc", p).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.close_command_palette(cx);
                        },
                    )),
                ),
        )
        .child(text_input(
            app,
            "palette.query",
            t(lang, "modal.palettePlaceholder"),
            p,
            cx,
        ))
        .child(list);

    Some(
        div()
            .id("command-palette-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(p.modal_backdrop)
            .flex()
            .items_start()
            .justify_center()
            .pt(px(88.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_command_palette(cx);
            }))
            .child(if p.high_contrast {
                card.border_2()
            } else {
                card.border_1()
            }),
    )
}

/// Right slide-over (left slide-over in Arabic RTL) Live Path Inspector Drawer.
pub fn render_inspector_drawer(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    let target_path = app.inspector_path.as_ref()?.clone();
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let content = if app.inspector_loading {
        div()
            .py(px(24.0))
            .text_size(p.text_xs_px())
            .text_color(p.text_muted)
            .child("Verifying live disk metadata...")
    } else if let Some(info) = &app.inspector_data {
        let copy_path = info.path.clone();
        let explorer_path = info.path.clone();
        let recycle_path = info.path.clone();
        let recheck_path = info.path.clone();
        let parent_opt = info.parent_path.clone();

        let mut children_list = div()
            .id("inspector-children-list")
            .flex()
            .flex_col()
            .gap(px(5.0))
            .max_h(px(300.0))
            .overflow_y_scroll();

        for (idx, child) in info.children.iter().enumerate() {
            let child_path = child.path.clone();
            children_list = children_list.child(
                div()
                    .id(SharedString::from(format!("insp-child-{idx}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(10.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(move |s| s.border_color(p.border_strong).bg(p.bg_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_inspector(child_path.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_primary)
                            .child(format!(
                                "{} {}",
                                if child.is_dir { "📁" } else { "📄" },
                                child.name
                            )),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child(if child.is_dir {
                                "Folder →".to_string()
                            } else {
                                format_bytes(child.size_bytes)
                            }),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .child(if info.exists {
                        pill_badge(t(lang, "modal.verifiedLive"), BadgeTone::Green, p)
                    } else {
                        pill_badge(t(lang, "modal.notFound"), BadgeTone::Coral, p)
                    })
                    .child(
                        secondary_button("insp-recheck", t(lang, "topbar.reload"), p).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.open_inspector(recheck_path.clone(), cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(mono_path_text(&info.path, p).text_color(p.text_primary)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(meta_tile(
                        t(lang, "common.type"),
                        if info.is_dir {
                            format!("Folder ({} items)", info.direct_item_count)
                        } else {
                            "File".to_string()
                        },
                        p,
                    ))
                    .child(meta_tile(
                        t(lang, "common.size"),
                        format_bytes(info.size_bytes),
                        p,
                    ))
                    .child(meta_tile(
                        t(lang, "common.modified"),
                        info.modified.clone().unwrap_or_else(|| "N/A".to_string()),
                        p,
                    ))
                    .child(meta_tile(
                        t(lang, "common.created"),
                        info.created.clone().unwrap_or_else(|| "N/A".to_string()),
                        p,
                    )),
            )
            .child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .gap(px(8.0))
                    .child({
                        let copied = app.copied_flash_key.as_deref() == Some("inspector-path");
                        let lbl = if copied {
                            format!("✓ {}", t(lang, "common.copyPath"))
                        } else {
                            t(lang, "common.copyPath").to_string()
                        };
                        if copied {
                            subtle_button("insp-copy", lbl, BadgeTone::Green, p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text_for("inspector-path", copy_path.clone(), cx);
                                }))
                                .into_any_element()
                        } else {
                            secondary_button("insp-copy", lbl, p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text_for("inspector-path", copy_path.clone(), cx);
                                }))
                                .into_any_element()
                        }
                    })
                    .when(info.exists, |el| {
                        el.child(
                            secondary_button("insp-explorer", t(lang, "common.openExplorer"), p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_path_in_explorer(&explorer_path, cx);
                                })),
                        )
                    })
                    .when_some(parent_opt, |el, par| {
                        el.child(
                            secondary_button("insp-parent", t(lang, "modal.parentFolder"), p)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_inspector(par.clone(), cx);
                                })),
                        )
                    })
                    .when(info.exists, |el| {
                        el.child(
                            subtle_button(
                                "insp-recycle",
                                t(lang, "common.moveToRecycleBin"),
                                BadgeTone::Coral,
                                p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_dry_run_preview(
                                        vec![recycle_path.clone()],
                                        "Live Inspector",
                                        cx,
                                    );
                                },
                            )),
                        )
                    }),
            )
            .when_some(info.error.clone(), |el, err| {
                el.child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.danger_text)
                        .child(err),
                )
            })
            .when(info.is_dir && !info.children.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(t_fmt(
                                    lang,
                                    "modal.liveChildren",
                                    &[("count", info.direct_item_count.to_string())],
                                )),
                        )
                        .child(children_list),
                )
            })
    } else {
        div()
            .text_size(p.text_xs_px())
            .text_color(p.text_muted)
            .child(target_path)
    };

    let drawer = div()
        .id("inspector-drawer-card")
        .on_click(|_, _, cx| {
            cx.stop_propagation();
        })
        .flex()
        .flex_col()
        .gap(px(14.0))
        .w_full()
        .max_w(px(460.0))
        .h_full()
        .p(px(22.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.modal_shadows())
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .pb(px(10.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .text_size(p.text_card_title_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(t(lang, "modal.inspectorTitle")),
                )
                .child(
                    secondary_button("insp-close", t(lang, "common.close"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.close_inspector(cx);
                        }),
                    ),
                ),
        )
        .child(
            div()
                .id("inspector-drawer-scroll")
                .flex_1()
                .overflow_y_scroll()
                .child(content),
        );

    let styled_drawer = if is_rtl {
        if p.high_contrast {
            drawer.border_r_2()
        } else {
            drawer.border_r_1()
        }
    } else if p.high_contrast {
        drawer.border_l_2()
    } else {
        drawer.border_l_1()
    };

    Some(
        div()
            .id("inspector-drawer-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(p.modal_backdrop)
            .flex()
            .flex_row()
            .when(is_rtl, |el| el.justify_start())
            .when(!is_rtl, |el| el.justify_end())
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_inspector(cx);
            }))
            .child(styled_drawer),
    )
}

fn meta_tile(label: &str, val: String, p: ThemePalette) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(160.0))
        .gap(px(2.0))
        .p(px(10.0))
        .rounded(px(12.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .child(val),
        )
}

/// Explicit dry-run confirmation gate before toggling a Windows Startup entry (#143).
pub fn render_startup_confirm_modal(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    let pending = app.pending_startup_toggle.as_ref()?.clone();
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let prompt_key = if pending.next_enable {
        "apps.startupConfirmEnable"
    } else {
        "apps.startupConfirmDisable"
    };
    let card = div()
        .id("startup-confirm-card")
        .on_click(|_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .w_full()
        .max_w(px(520.0))
        .mx(px(16.0))
        .p(px(22.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.modal_shadows())
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(p.text_card_title_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(t(lang, "apps.startupConfirmTitle")),
                )
                .child(pill_badge(pending.scope.clone(), BadgeTone::Blue, p)),
        )
        .child(
            div()
                .text_size(p.text_sm_px())
                .text_color(p.text_secondary)
                .child(t_fmt(
                    lang,
                    prompt_key,
                    &[
                        ("name", pending.name.clone()),
                        ("scope", pending.scope.clone()),
                    ],
                )),
        )
        .child(
            div()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .child(mono_path_text(&pending.command, p).text_color(p.text_primary)),
        )
        .when(pending.requires_admin, |el| {
            el.child(pill_badge(
                t(lang, "common.adminRequired"),
                BadgeTone::Amber,
                p,
            ))
        })
        .child(
            div()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.border_strong)
                .text_size(p.text_xs_px())
                .text_color(p.accent_text)
                .child(t(lang, "apps.startupConfirmUndo")),
        )
        .child(
            rtl_row(is_rtl)
                .justify_end()
                .gap(px(8.0))
                .child(
                    secondary_button("startup-confirm-cancel", t(lang, "common.cancel"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_startup_confirm(cx);
                        })),
                )
                .child(
                    primary_button("startup-confirm-ok", t(lang, "common.confirm"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.confirm_startup_toggle(cx);
                        }),
                    ),
                ),
        );

    Some(
        div()
            .id("startup-confirm-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(p.modal_backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_startup_confirm(cx);
            }))
            .child(if p.high_contrast {
                card.border_2()
            } else {
                card.border_1()
            }),
    )
}

/// Explicit dry-run confirmation gate before executing NTFS LZX `compact.exe` (#143).
pub fn render_compress_confirm_modal(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    if !app.compress_confirm_open {
        return None;
    }
    let pv = app.compress_preview.as_ref()?;
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let card = div()
        .id("compress-confirm-card")
        .on_click(|_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .w_full()
        .max_w(px(560.0))
        .mx(px(16.0))
        .p(px(22.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.modal_shadows())
        .child(
            div()
                .text_size(p.text_card_title_px())
                .font_weight(FontWeight::BOLD)
                .text_color(p.text_primary)
                .child(t(lang, "compress.confirmTitle")),
        )
        .child(
            div()
                .text_size(p.text_sm_px())
                .text_color(p.text_secondary)
                .child(t_fmt(
                    lang,
                    "compress.confirmSub",
                    &[
                        ("files", pv.file_count.to_string()),
                        ("mb", format!("{:.1}", pv.estimated_saved_mb)),
                    ],
                )),
        )
        .child(
            div()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(mono_path_text(&pv.canonical_path, p).text_color(p.text_primary))
                .child(mono_path_text(&pv.command_preview, p).text_color(p.text_muted)),
        )
        .child(
            div()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.border_strong)
                .text_size(p.text_xs_px())
                .text_color(p.accent_text)
                .child(t(lang, "compress.confirmUndo")),
        )
        .child(
            rtl_row(is_rtl)
                .justify_end()
                .gap(px(8.0))
                .child(
                    secondary_button("compress-confirm-cancel", t(lang, "common.cancel"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_compress_confirm(cx);
                        })),
                )
                .child(
                    primary_button("compress-confirm-ok", t(lang, "common.confirm"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.confirm_compress_execute(cx);
                        }),
                    ),
                ),
        );

    Some(
        div()
            .id("compress-confirm-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(p.modal_backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_compress_confirm(cx);
            }))
            .child(if p.high_contrast {
                card.border_2()
            } else {
                card.border_1()
            }),
    )
}

/// Pure modal execution guard tested by unit tests: modals remain open & non-dismissable while executing.
pub(crate) fn modal_stays_open_during_execution(
    modal_open: bool,
    has_pending: bool,
    executing: bool,
) -> bool {
    modal_open || has_pending || executing
}

/// Pure Quarantine purge gate state machine (requires explicit confirm before permanent purge).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuarantinePurgeGate {
    pub confirm_open: bool,
    pub executing: bool,
}

impl QuarantinePurgeGate {
    pub fn is_open(&self) -> bool {
        self.confirm_open || self.executing
    }

    pub fn request_purge(&mut self, expired_count: usize) -> bool {
        if expired_count == 0 {
            return false;
        }
        self.confirm_open = true;
        true
    }

    pub fn cancel(&mut self) -> bool {
        if self.executing {
            return false;
        }
        self.confirm_open = false;
        true
    }

    pub fn confirm(&mut self) -> bool {
        if !self.confirm_open || self.executing {
            return false;
        }
        self.executing = true;
        true
    }

    pub fn finish(&mut self) {
        self.executing = false;
        self.confirm_open = false;
    }
}

/// Explicit permanent-deletion confirmation gate before purging expired Quarantine Vault items.
pub fn render_quarantine_purge_confirm_modal(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    if !app.quarantine_purge_gate.is_open() {
        return None;
    }
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let is_executing = app.quarantine_purge_gate.executing;
    let (expired_count, expired_bytes) = app
        .quarantine_listing
        .as_ref()
        .map(|q| (q.expired.len(), q.total_expired_bytes))
        .unwrap_or((0, 0));

    let card = div()
        .id("quarantine-purge-card")
        .on_click(|_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .w_full()
        .max_w(px(520.0))
        .mx(px(16.0))
        .p(px(22.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.danger_border)
        .shadow(p.modal_shadows())
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(p.text_card_title_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(t(lang, "modal.quarantinePurgeTitle")),
                )
                .child(pill_badge(
                    t_fmt(
                        lang,
                        "p5.quarantineExpiredBadge",
                        &[("count", expired_count.to_string())],
                    ),
                    BadgeTone::Coral,
                    p,
                )),
        )
        .child(
            div()
                .p(px(12.0))
                .rounded(concentric_radius(16.0, 4.0))
                .bg(p.danger_soft)
                .border_1()
                .border_color(p.danger_border)
                .when(is_rtl, |d| d.border_r_2())
                .when(!is_rtl, |d| d.border_l_2())
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(p.text_sm_px())
                        .text_color(p.danger_text)
                        .child(t_fmt(
                            lang,
                            "modal.quarantinePurgeBody",
                            &[
                                ("count", expired_count.to_string()),
                                ("size", format_bytes(expired_bytes)),
                            ],
                        )),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child(t(lang, "modal.quarantinePurgeHoldHint")),
                ),
        )
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(if is_executing {
                    pill_badge(t(lang, "modal.quarantinePurging"), BadgeTone::Amber, p)
                } else if app.hold_purge.holding {
                    pill_badge(
                        format!("{}%", app.hold_purge.progress_pct()),
                        BadgeTone::Coral,
                        p,
                    )
                } else {
                    div()
                })
                .child(
                    rtl_row(is_rtl)
                        .gap(px(8.0))
                        .child(if is_executing {
                            disabled_button(t(lang, "common.cancel"), p).into_any_element()
                        } else {
                            secondary_button("q-purge-cancel", t(lang, "common.cancel"), p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_quarantine_purge_confirm(cx);
                                }))
                                .into_any_element()
                        })
                        .child(if is_executing {
                            disabled_button(t(lang, "modal.quarantinePurging"), p)
                                .into_any_element()
                        } else {
                            let hold_label = if app.hold_purge.holding {
                                format!(
                                    "{} ({}%)",
                                    t_fmt(
                                        lang,
                                        "modal.quarantinePurgeConfirm",
                                        &[("count", expired_count.to_string())],
                                    ),
                                    app.hold_purge.progress_pct()
                                )
                            } else {
                                t_fmt(
                                    lang,
                                    "modal.quarantinePurgeConfirm",
                                    &[("count", expired_count.to_string())],
                                )
                            };
                            hold_danger_button(
                                "q-purge-confirm-ok",
                                hold_label,
                                app.hold_purge,
                                p,
                                |this, cx| this.start_quarantine_purge_hold(cx),
                                |this, cx| this.cancel_quarantine_purge_hold(cx),
                                cx,
                            )
                            .into_any_element()
                        }),
                ),
        );

    Some(
        div()
            .id("quarantine-purge-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(p.modal_backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.quarantine_purge_gate.executing {
                    this.close_quarantine_purge_confirm(cx);
                }
            }))
            .child(if p.high_contrast {
                card.border_2()
            } else {
                card.border_1()
            }),
    )
}

/// Root overlay confirmation modal for launching a native Windows uninstaller (`uninstall_modal_app`).
pub fn render_uninstall_confirm_modal(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    let sel_app = app.uninstall_modal_app.as_ref()?.clone();
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let can_launch = sel_app.has_uninstall_string
        && !sel_app.registry_hive.is_empty()
        && !sel_app.registry_subkey.is_empty();
    let hive = sel_app.registry_hive.clone();
    let subkey = sel_app.registry_subkey.clone();
    let app_name = sel_app.name.clone();
    let publisher = Some(sel_app.publisher.clone());

    let card = div()
        .id("uninstall-confirm-card")
        .on_click(|_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .gap(px(14.0))
        .w_full()
        .max_w(px(560.0))
        .mx(px(16.0))
        .p(px(22.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.modal_shadows())
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(p.text_card_title_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(t_fmt(
                            lang,
                            "modal.uninstallTitle",
                            &[("name", sel_app.name.clone())],
                        )),
                )
                .child(
                    secondary_button("uninstall-modal-close", t(lang, "common.close"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.uninstall_modal_app = None;
                            cx.notify();
                        }),
                    ),
                ),
        )
        .child(
            div()
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(p.warning_soft)
                .border_1()
                .border_color(p.warning_border)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.warning_text)
                        .child(t(lang, "modal.uninstallBody")),
                )
                .when(can_launch, |el| {
                    el.child(mono_path_text(
                        format!(
                            "{}\\...\\Uninstall\\{}",
                            sel_app.registry_hive, sel_app.registry_subkey
                        ),
                        p,
                    ))
                }),
        )
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .justify_end()
                .gap(px(8.0))
                .child(
                    secondary_button("uninstall-modal-cancel", t(lang, "common.cancel"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.uninstall_modal_app = None;
                            cx.notify();
                        })),
                )
                .child(
                    primary_button(
                        "apps-scan-leftovers-now",
                        t(lang, "modal.uninstallScanLeftovers"),
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.uninstall_modal_app = None;
                        this.trigger_scan_leftovers(app_name.clone(), publisher.clone(), cx);
                    })),
                )
                .when(can_launch, |el| {
                    el.child(
                        danger_button(
                            "apps-confirm-uninstall",
                            t(lang, "modal.uninstallConfirm"),
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.uninstall_modal_app = None;
                            this.trigger_launch_uninstall(hive.clone(), subkey.clone(), cx);
                        })),
                    )
                }),
        );

    Some(
        div()
            .id("uninstall-confirm-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(p.modal_backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.uninstall_modal_app = None;
                cx.notify();
            }))
            .child(if p.high_contrast {
                card.border_2()
            } else {
                card.border_1()
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_stays_open_while_executing_even_before_outcome_arrives() {
        assert!(modal_stays_open_during_execution(true, true, true));
        assert!(modal_stays_open_during_execution(false, true, true));
        assert!(modal_stays_open_during_execution(false, false, true));
        assert!(!modal_stays_open_during_execution(false, false, false));
    }

    #[test]
    fn quarantine_purge_gate_blocks_direct_purge_and_cancel_while_executing() {
        let mut gate = QuarantinePurgeGate::default();
        // Cannot confirm before explicit request
        assert!(!gate.confirm());
        // Cannot open when 0 expired items
        assert!(!gate.request_purge(0));
        // Request opens confirmation gate without executing
        assert!(gate.request_purge(3));
        assert!(gate.confirm_open);
        assert!(!gate.executing);
        // Cancel before confirm closes gate
        assert!(gate.cancel());
        assert!(!gate.confirm_open);

        // Re-request then confirm enters executing state
        assert!(gate.request_purge(2));
        assert!(gate.confirm());
        assert!(gate.executing);
        // Cancel is blocked while executing
        assert!(!gate.cancel());
        // Double-confirm is blocked while executing
        assert!(!gate.confirm());
        // Finish resets cleanly
        gate.finish();
        assert!(!gate.confirm_open);
        assert!(!gate.executing);
    }
}
