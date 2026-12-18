use super::primitives::{
    bento_card, card_header, disabled_button, mono_text, pill_badge, primary_button, rtl_row,
    secondary_button, subtle_button, tab_bar_container, tab_pill, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt};
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};

fn render_undo_journal_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let h = &app.snapshot.history;

    let header = bento_card(p)
        .child(card_header(
            t(lang, "history.tabUndo"),
            Some(&format!(
                "Journal records {} cleanup session(s). Last restorable batch: {} item(s) ({}).",
                h.total_sessions,
                h.last_restorable_item_count,
                format_bytes(h.last_restorable_bytes)
            )),
            Some(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .child(pill_badge(
                        format!("{} session(s)", h.total_sessions),
                        BadgeTone::Blue,
                        p,
                    ))
                    .when(h.last_restorable_item_count > 0, |el| {
                        el.child(pill_badge(
                            format!("{} restorable", h.last_restorable_item_count),
                            BadgeTone::Amber,
                            p,
                        ))
                    })
                    .child(
                        secondary_button("hist-reload", t(lang, "topbar.reload"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.reload_snapshot(cx);
                            }),
                        ),
                    ),
            ),
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(8.0))
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.border_strong)
                .child(pill_badge(
                    t(lang, "history.conflictNotice"),
                    BadgeTone::Blue,
                    p,
                ))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.accent_text)
                        .child(t(lang, "history.conflictExplain")),
                ),
        );

    // Post-restore conflict-rename summary banner
    let restore_banner = app.last_restore_summary.as_ref().map(|summary| {
        let renamed: Vec<_> = summary
            .results
            .iter()
            .filter(|r| r.ok && r.renamed_on_conflict)
            .collect();
        let failed_items: Vec<_> = summary.results.iter().filter(|r| !r.ok).collect();
        let (bg, border, fg) = if summary.failed_count > 0 {
            (p.warning_soft, p.warning_border, p.warning_text)
        } else {
            (p.success_soft, p.success_border, p.success)
        };

        let mut banner = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(14.0))
            .rounded(px(16.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(p.text_body_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(fg)
                            .child(t_fmt(
                                lang,
                                "modal.restoreSummary",
                                &[
                                    ("restored", summary.restored_count.to_string()),
                                    ("renamed", renamed.len().to_string()),
                                    ("failed", summary.failed_count.to_string()),
                                ],
                            )),
                    )
                    .child(
                        secondary_button("hist-banner-dismiss", t(lang, "common.dismiss"), p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.last_restore_summary = None;
                                cx.notify();
                            })),
                    ),
            );

        if !renamed.is_empty() || !failed_items.is_empty() {
            let mut details = div().flex().flex_col().gap(px(4.0));
            for r in renamed {
                details = details.child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_badge("Renamed on conflict", BadgeTone::Amber, p))
                        .child(
                            mono_text(p).text_color(p.text_primary).child(
                                r.restored_path
                                    .clone()
                                    .unwrap_or_else(|| r.original_path.clone()),
                            ),
                        ),
                );
            }
            for f in failed_items {
                details = details.child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(pill_badge("Failed", BadgeTone::Coral, p))
                        .child(mono_text(p).text_color(p.danger_text).child(format!(
                            "{} — {}",
                            f.original_path,
                            f.error.as_deref().unwrap_or("Restore failed")
                        ))),
                );
            }
            banner = banner.child(details);
        }

        banner
    });

    let mut sessions_col = div().flex().flex_col().gap(px(14.0));
    if h.sessions.is_empty() {
        sessions_col = sessions_col.child(
            bento_card(p).child(
                div()
                    .py(px(14.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child("No cleanup sessions recorded in journal.jsonl yet."),
            ),
        );
    } else {
        for (s_idx, session) in h.sessions.iter().enumerate() {
            // Latest session (s_idx == 0) is expanded by default unless collapsed
            let is_open = if s_idx == 0 {
                !app.history_collapsed_sessions.contains(&session.session_id)
            } else {
                app.history_expanded_sessions.contains(&session.session_id)
            };

            let sid_toggle = session.session_id.clone();
            let sid_restore = session.session_id.clone();

            let mut card = bento_card(p).child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("hist-sess-hdr-{s_idx}")))
                            .flex()
                            .when(is_rtl, |d| d.flex_row_reverse())
                            .when(!is_rtl, |d| d.flex_row())
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if s_idx == 0 {
                                    if !this.history_collapsed_sessions.remove(&sid_toggle) {
                                        this.history_collapsed_sessions.insert(sid_toggle.clone());
                                    }
                                } else if !this.history_expanded_sessions.remove(&sid_toggle) {
                                    this.history_expanded_sessions.insert(sid_toggle.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(8.0))
                                    .bg(p.bg_surface_alt)
                                    .border_1()
                                    .border_color(p.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_secondary)
                                    .child(if is_open {
                                        "▾"
                                    } else if is_rtl {
                                        "◂"
                                    } else {
                                        "▸"
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .gap(px(4.0))
                                    .child(
                                        rtl_row(is_rtl)
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                mono_text(p)
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.text_primary)
                                                    .child(session.session_id.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(p.text_xs_px())
                                                    .text_color(p.text_muted)
                                                    .child(session.ended_at.clone()),
                                            )
                                            .when_some(session.plan_id.clone(), |el, pid| {
                                                el.child(pill_badge(
                                                    format!("Plan: {pid}"),
                                                    BadgeTone::Neutral,
                                                    p,
                                                ))
                                            }),
                                    )
                                    .child(
                                        rtl_row(is_rtl)
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(pill_badge(
                                                t_fmt(
                                                    lang,
                                                    "common.items",
                                                    &[("count", session.total_items.to_string())],
                                                ),
                                                BadgeTone::Blue,
                                                p,
                                            ))
                                            .child(
                                                mono_text(p)
                                                    .text_color(p.text_secondary)
                                                    .child(format_bytes(session.total_bytes)),
                                            )
                                            .when(session.restorable_count > 0, |el| {
                                                el.child(pill_badge(
                                                    format!(
                                                        "{} restorable",
                                                        session.restorable_count
                                                    ),
                                                    BadgeTone::Amber,
                                                    p,
                                                ))
                                            })
                                            .when(session.restored_count > 0, |el| {
                                                el.child(pill_badge(
                                                    format!("{} restored", session.restored_count),
                                                    BadgeTone::Green,
                                                    p,
                                                ))
                                            })
                                            .when(session.failed_count > 0, |el| {
                                                el.child(pill_badge(
                                                    format!("{} failed", session.failed_count),
                                                    BadgeTone::Coral,
                                                    p,
                                                ))
                                            }),
                                    ),
                            ),
                    )
                    .child(if session.restorable_count > 0 {
                        primary_button(
                            format!("undo-sess-{s_idx}"),
                            t(lang, "history.restoreSession"),
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_restore_session_modal(sid_restore.clone(), cx);
                        }))
                        .into_any_element()
                    } else {
                        disabled_button("Nothing Restorable", p).into_any_element()
                    }),
            );

            if is_open {
                let mut table = div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .pt(px(10.0))
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .child(
                        rtl_row(is_rtl)
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(10.0))
                            .bg(p.bg_surface_alt)
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_muted)
                            .child(div().flex_1().child("Path"))
                            .child(div().w(px(110.0)).child("Action"))
                            .child(div().w(px(85.0)).child(t(lang, "common.size")))
                            .child(div().w(px(95.0)).child(t(lang, "common.status")))
                            .child(div().w(px(115.0)).child(t(lang, "common.actions"))),
                    );

                for (i_idx, item) in session.items.iter().enumerate() {
                    let iid = item.item_id.clone();
                    let (status_label, status_tone) = if item.already_restored {
                        ("Restored", BadgeTone::Green)
                    } else if item.result == "ok" {
                        ("OK", BadgeTone::Blue)
                    } else if item.result == "blocked" {
                        ("Blocked", BadgeTone::Amber)
                    } else {
                        ("Error", BadgeTone::Coral)
                    };

                    table = table.child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(8.0))
                            .p(px(10.0))
                            .rounded(px(12.0))
                            .bg(p.bg_surface_alt)
                            .border_1()
                            .border_color(p.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        mono_text(p)
                                            .text_color(p.text_primary)
                                            .child(item.original_path.clone()),
                                    )
                                    .when_some(item.restored_to.clone(), |el, dest| {
                                        el.child(
                                            mono_text(p)
                                                .text_color(p.success)
                                                .child(format!("Restored to: {dest}")),
                                        )
                                    })
                                    .when_some(item.error.clone(), |el, err| {
                                        el.child(
                                            div()
                                                .text_size(p.text_xs_px())
                                                .text_color(p.danger_text)
                                                .child(err),
                                        )
                                    }),
                            )
                            .child(
                                mono_text(p)
                                    .w(px(110.0))
                                    .text_color(p.text_secondary)
                                    .child(item.action_kind.clone()),
                            )
                            .child(
                                mono_text(p)
                                    .w(px(85.0))
                                    .text_color(p.text_secondary)
                                    .child(format_bytes(item.size)),
                            )
                            .child(div().w(px(95.0)).child(pill_badge(
                                status_label,
                                status_tone,
                                p,
                            )))
                            .child(div().w(px(115.0)).child(
                                if item.restorable && !item.already_restored {
                                    subtle_button(
                                        format!("undo-item-{s_idx}-{i_idx}"),
                                        t(lang, "history.restoreItem"),
                                        BadgeTone::Blue,
                                        p,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_restore_item_modal(iid.clone(), cx);
                                    }))
                                    .into_any_element()
                                } else {
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child(if item.already_restored {
                                            "Already restored"
                                        } else {
                                            "Not restorable"
                                        })
                                        .into_any_element()
                                },
                            )),
                    );
                }

                card = card.child(table);
            }

            sessions_col = sessions_col.child(card);
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header)
        .when_some(restore_banner, |el, b| el.child(b))
        .child(sessions_col)
}

fn render_audit_snapshots_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let hist = &app.snapshot.audit_history;
    let is_busy = app.busy_label.is_some();

    let categories = [
        ("all", t(lang, "history.rescanAll")),
        ("system", "System"),
        ("storage", t(lang, "history.rescanStorage")),
        ("git", "Git"),
        ("software", t(lang, "history.rescanSoftware")),
    ];

    let mut cat_buttons = rtl_row(is_rtl).flex_wrap().items_center().gap(px(8.0));
    for (cat_id, label) in categories {
        let cat_str = cat_id.to_string();
        cat_buttons = cat_buttons.child(
            secondary_button(format!("hist-rescan-{cat_id}"), label, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    if this.busy_label.is_none() {
                        this.trigger_category_rescan(&cat_str, cx);
                    }
                },
            )),
        );
    }

    let rescan_card = bento_card(p)
        .child(card_header(
            "Targeted Category Rescan",
            Some(
                "Refresh individual ATLAS audit modules without waiting for a full-machine sweep.",
            ),
            if is_busy {
                Some(pill_badge(t(lang, "topbar.scanning"), BadgeTone::Amber, p))
            } else {
                None
            },
            p,
        ))
        .child(cat_buttons);

    let mut table_rows = div().flex().flex_col().gap(px(6.0));
    if hist.is_empty() {
        table_rows = table_rows.child(
            div()
                .py(px(14.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No historical audit snapshots recorded in audit_history.json yet."),
        );
    } else {
        table_rows = table_rows.child(
            rtl_row(is_rtl)
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(10.0))
                .bg(p.bg_surface_alt)
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(div().w(px(170.0)).child("Snapshot ID"))
                .child(div().w(px(160.0)).child("Timestamp"))
                .child(div().w(px(95.0)).child("Health"))
                .child(div().flex_1().child("Used Storage (Delta)"))
                .child(div().w(px(100.0)).child("Free"))
                .child(div().w(px(105.0)).child("Recoverable"))
                .child(div().w(px(95.0)).child("Files")),
        );

        for (idx, snap) in hist.iter().enumerate() {
            let delta_used = hist
                .get(idx + 1)
                .map(|prev| snap.total_used_gb - prev.total_used_gb);

            table_rows = table_rows.child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(
                        mono_text(p)
                            .w(px(170.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(snap.snapshot_id.clone()),
                    )
                    .child(
                        mono_text(p)
                            .w(px(160.0))
                            .text_color(p.text_secondary)
                            .child(snap.timestamp.clone()),
                    )
                    .child(div().w(px(95.0)).child(pill_badge(
                        format!("{:.0} / 100", snap.overall_score),
                        BadgeTone::Blue,
                        p,
                    )))
                    .child(
                        rtl_row(is_rtl)
                            .flex_1()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                mono_text(p)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(format_gb(snap.total_used_gb)),
                            )
                            .when_some(delta_used.filter(|d| d.abs() >= 0.01), |el, d| {
                                let sign = if d > 0.0 { "+" } else { "" };
                                el.child(pill_badge(
                                    format!("{sign}{d:.2} GB"),
                                    if d > 0.0 {
                                        BadgeTone::Coral
                                    } else {
                                        BadgeTone::Green
                                    },
                                    p,
                                ))
                            }),
                    )
                    .child(
                        mono_text(p)
                            .w(px(100.0))
                            .text_color(p.text_secondary)
                            .child(format_gb(snap.total_free_gb)),
                    )
                    .child(
                        mono_text(p)
                            .w(px(105.0))
                            .text_color(p.accent_text)
                            .child(format_gb(snap.estimated_recoverable_gb)),
                    )
                    .child(
                        mono_text(p)
                            .w(px(95.0))
                            .text_color(p.text_secondary)
                            .child(snap.files_inspected.to_string()),
                    ),
            );
        }
    }

    let snapshots_card = bento_card(p)
        .child(card_header(
            t(lang, "history.tabSnapshots"),
            Some("Historical system & storage audit snapshots with Used GB deltas between runs."),
            Some(pill_badge(
                format!("{} snapshot(s)", hist.len()),
                BadgeTone::Violet,
                p,
            )),
            p,
        ))
        .child(table_rows);

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(rescan_card)
        .child(snapshots_card)
}

pub(super) fn render_history(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let mut sub_tabs = tab_bar_container(is_rtl, p)
        .child(
            tab_pill(
                "hist-tab-undo",
                format!(
                    "{} ({})",
                    t(lang, "history.tabUndo"),
                    app.snapshot.history.total_sessions
                ),
                app.history_sub_tab == 0,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.history_sub_tab = 0;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "hist-tab-snaps",
                format!(
                    "{} ({})",
                    t(lang, "history.tabSnapshots"),
                    app.snapshot.audit_history.len()
                ),
                app.history_sub_tab == 1,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.history_sub_tab = 1;
                cx.notify();
            })),
        );

    if !app.advanced_mode {
        sub_tabs = sub_tabs.child(
            tab_pill(
                "hist-tab-settings",
                t(lang, "nav.settings"),
                app.history_sub_tab == 2,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.history_sub_tab = 2;
                cx.notify();
            })),
        );
    }

    let body = if !app.advanced_mode && app.history_sub_tab == 2 {
        super::settings::render_settings(app, p, cx)
    } else if app.history_sub_tab == 1 {
        render_audit_snapshots_tab(app, p, cx)
    } else {
        render_undo_journal_tab(app, p, cx)
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(sub_tabs)
        .child(body)
}
