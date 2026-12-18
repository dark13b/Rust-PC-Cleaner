use super::primitives::{
    bento_card, card_header, pill_badge, primary_button, secondary_button, subtle_button, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::theme::{format_bytes, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight};
pub(super) fn render_history(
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
            let sid_toggle = session.session_id.clone();
            let is_expanded = app.history_expanded_sessions.contains(&session.session_id);
            let item_limit = if is_expanded { session.items.len() } else { 10 };
            let mut items_box = div().flex().flex_col().gap(px(6.0));
            for (i_idx, item) in session.items.iter().take(item_limit).enumerate() {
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

            if session.items.len() > 10 {
                items_box = items_box.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .pt(px(4.0))
                        .child(div().text_xs().text_color(p.text_muted).child(if is_expanded {
                            format!("Showing all {} items in session", session.items.len())
                        } else {
                            format!(
                                "Showing 10 of {} items (expand to inspect or restore remaining items)",
                                session.items.len()
                            )
                        }))
                        .child(
                            secondary_button(
                                format!("hist-expand-{}", s_idx),
                                if is_expanded {
                                    "Show fewer".to_string()
                                } else {
                                    format!("Show all {} items", session.items.len())
                                },
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_history_session_expanded(&sid_toggle, cx);
                            })),
                        ),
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
