use super::primitives::{
    bento_card, card_header, danger_button, pill_badge, secondary_button, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::backend::CLEANER_INITIAL_LIMIT;
use crate::theme::ThemePalette;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};
pub(super) fn render_cleaners(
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
                let is_expanded = app.cleaners_expanded_cats.contains(&cat.cleaner);
                let visible_limit = if is_expanded {
                    cat.items.len()
                } else {
                    CLEANER_INITIAL_LIMIT
                };
                let mut rows = div().flex().flex_col().gap(px(6.0));
                for (i_idx, item) in cat.items.iter().take(visible_limit).enumerate() {
                    let can_recycle = item.blocked_reason.is_none()
                        && !item.info_only
                        && !item.requires_admin
                        && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir");
                    let is_sel = can_recycle && app.selected_cleaner_paths.contains(&item.path);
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
                                            if item.blocked_reason.is_some() {
                                                "[blocked]"
                                            } else if !can_recycle {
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
                                    item.path,
                                    item.size_mb,
                                    item.blocked_reason.as_deref().unwrap_or(&item.reason)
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

                if cat.items.len() > CLEANER_INITIAL_LIMIT {
                    let cleaner_name = cat.cleaner.clone();
                    let hidden_count = cat.items.len().saturating_sub(CLEANER_INITIAL_LIMIT);
                    rows = rows.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .pt(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_muted)
                                    .child(if is_expanded {
                                        format!(
                                            "Showing all {} items in {}",
                                            cat.items.len(),
                                            cat.cleaner
                                        )
                                    } else {
                                        format!(
                                            "Showing {} of {} items ({} hidden — not preselected)",
                                            CLEANER_INITIAL_LIMIT,
                                            cat.items.len(),
                                            hidden_count
                                        )
                                    }),
                            )
                            .child(
                                secondary_button(
                                    format!("cln-expand-{}", c_idx),
                                    if is_expanded {
                                        "Show fewer".to_string()
                                    } else {
                                        format!("Show all {} items", cat.items.len())
                                    },
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.toggle_cleaner_category_expanded(&cleaner_name, cx);
                                    },
                                )),
                            ),
                    );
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
