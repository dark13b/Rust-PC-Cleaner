use super::primitives::{
    bento_card, card_header, danger_button, pill_badge, primary_button, secondary_button, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::theme::{format_bytes, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};
pub(super) fn render_duplicates(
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
