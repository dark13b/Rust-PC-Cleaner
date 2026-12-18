use super::overview::render_category_bars;
use super::primitives::{
    bento_card, card_header, pill_badge, render_freshness_bar, short_folder_name, subtle_button,
    truncate_str, BadgeTone,
};
use super::treemap::layout_squarified_treemap;
use crate::app::AtlasDesktopApp;
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, rgb, Context, Div, FontWeight, SharedString};
pub(super) fn render_storage(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let max_dir_bytes = app
        .snapshot
        .largest_dirs
        .first()
        .map(|d| d.bytes.max(1))
        .unwrap_or(1);

    let treemap_w = 960.0_f32;
    let treemap_h = 288.0_f32;
    let treemap_input: Vec<(String, String, u64, f64)> = app
        .snapshot
        .largest_dirs
        .iter()
        .take(18)
        .map(|d| (short_folder_name(&d.path), d.path.clone(), d.bytes, d.gb))
        .collect();
    let rects = layout_squarified_treemap(&treemap_input, treemap_w, treemap_h);

    let mut treemap_canvas = div()
        .relative()
        .w(px(treemap_w))
        .h(px(treemap_h))
        .rounded(px(14.0))
        .bg(p.bg_surface_alt)
        .overflow_hidden();

    if rects.is_empty() {
        treemap_canvas = treemap_canvas
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_muted)
                    .child("No folder breakdown available yet. Click 'Refresh Audit' to populate the Squarified Treemap."),
            );
    } else {
        for (idx, r) in rects.iter().enumerate() {
            if r.w < 24.0 || r.h < 22.0 {
                continue;
            }
            let fill = p.treemap_bars[r.color_idx % p.treemap_bars.len()];
            let path_for_click = r.path.clone();
            let max_chars = ((r.w - 14.0) / 7.2).max(4.0) as usize;
            let show_size = r.h >= 44.0 && r.w >= 58.0;

            let mut tile = div()
                .id(SharedString::from(format!("tm-tile-{}", idx)))
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .rounded(px(8.0))
                .bg(fill)
                .border_2()
                .border_color(p.bg_surface)
                .p(px(7.0))
                .overflow_hidden()
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.inspect_storage_folder(Some(path_for_click.clone()), cx);
                }))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xffffff))
                        .child(truncate_str(&r.name, max_chars)),
                );

            if show_size {
                tile = tile.child(
                    div()
                        .text_xs()
                        .text_color(rgb(0xf8fafc))
                        .child(format_gb(r.gb)),
                );
            }
            treemap_canvas = treemap_canvas.child(tile);
        }
    }

    let mut folder_rows = div().flex().flex_col().gap(px(8.0));
    if app.snapshot.largest_dirs.is_empty() {
        folder_rows = folder_rows.child(div().text_xs().text_color(p.text_muted).child(
            "No folder breakdown available yet. Run a storage scan to populate top folders.",
        ));
    } else {
        for (idx, folder) in app.snapshot.largest_dirs.iter().take(15).enumerate() {
            let bar_w = ((folder.bytes as f64 / max_dir_bytes as f64) * 260.0).max(8.0) as f32;
            let bar_color = p.treemap_bars[idx % p.treemap_bars.len()];
            let is_sel = app.selected_storage_paths.contains(&folder.path);
            let path_for_sel = folder.path.clone();
            let path_for_btn = folder.path.clone();
            folder_rows = folder_rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .p(px(12.0))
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
                            .id(SharedString::from(format!("st-dir-sel-{}", idx)))
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_storage_path(&path_for_sel, cx);
                            }))
                            .child(pill_badge(
                                if is_sel { "[x]" } else { "[ ]" },
                                if is_sel {
                                    BadgeTone::Amber
                                } else {
                                    BadgeTone::Neutral
                                },
                                p,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(short_folder_name(&folder.path)),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .text_xs()
                                                    .text_color(p.text_muted)
                                                    .child(folder.path.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .w(px(220.0))
                                                    .h(px(7.0))
                                                    .rounded(px(999.0))
                                                    .bg(p.track_bg)
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .w(px(bar_w.min(220.0)))
                                                            .h_full()
                                                            .rounded(px(999.0))
                                                            .bg(bar_color),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(format_bytes(folder.bytes)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(p.text_muted)
                                                    .child(format!("{} files", folder.files)),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        subtle_button(format!("prev-dir-{}", idx), "Recycle", BadgeTone::Coral, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_dry_run_preview(
                                    vec![path_for_btn.clone()],
                                    "Top Folder",
                                    cx,
                                );
                            })),
                    ),
            );
        }
    }

    let mut file_rows = div().flex().flex_col().gap(px(8.0));
    if app.snapshot.largest_files.is_empty() {
        file_rows = file_rows.child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child("No largest files indexed yet."),
        );
    } else {
        for (idx, f) in app.snapshot.largest_files.iter().take(12).enumerate() {
            let is_sel = app.selected_storage_paths.contains(&f.path);
            let path_for_sel = f.path.clone();
            let path_for_btn = f.path.clone();
            file_rows = file_rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .p(px(12.0))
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
                            .id(SharedString::from(format!("st-file-sel-{}", idx)))
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_storage_path(&path_for_sel, cx);
                            }))
                            .child(pill_badge(
                                if is_sel { "[x]" } else { "[ ]" },
                                if is_sel {
                                    BadgeTone::Amber
                                } else {
                                    BadgeTone::Neutral
                                },
                                p,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(f.name.clone()),
                                            )
                                            .child(pill_badge(
                                                f.category.clone(),
                                                BadgeTone::Neutral,
                                                p,
                                            ))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.accent_text)
                                                    .child(format!("{:.1} MB", f.mb)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_xs()
                                            .text_color(p.text_muted)
                                            .child(f.path.clone()),
                                    ),
                            ),
                    )
                    .child(
                        subtle_button(format!("prev-file-{}", idx), "Recycle", BadgeTone::Coral, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_dry_run_preview(
                                    vec![path_for_btn.clone()],
                                    "Largest File",
                                    cx,
                                );
                            })),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(render_freshness_bar(app, p))
        .when_some(app.config.focus_path.clone(), |el, fp| {
            el.child(
                bento_card(p).child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(pill_badge("Explorer Focus", BadgeTone::Blue, p))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(fp),
                        ),
                ),
            )
        })
        .child(
            bento_card(p)
                .child(card_header(
                    "Interactive Storage Treemap",
                    Some("Proportional 2D squarified layout — click any tile to inspect folder details"),
                    Some(pill_badge("All Local Drives", BadgeTone::Blue, p)),
                    p,
                ))
                .child(treemap_canvas)
                .when_some(app.inspected_folder_path.clone(), |el, inspected_path| {
                    let inspected_info = app
                        .snapshot
                        .largest_dirs
                        .iter()
                        .find(|d| d.path == inspected_path);
                    let is_sel = app.selected_storage_paths.contains(&inspected_path);
                    let path_sel = inspected_path.clone();
                    let path_rec = inspected_path.clone();
                    let meta_line = match inspected_info {
                        Some(info) => format!(
                            "{} · {} files",
                            format_bytes(info.bytes),
                            info.files
                        ),
                        None => "Folder details".to_string(),
                    };
                    el.child(
                        div()
                            .flex()
                            .flex_row()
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
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(pill_badge("Inspected Folder", BadgeTone::Blue, p))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(meta_line),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(p.text_muted)
                                            .child(inspected_path),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        subtle_button(
                                            "tm-inspect-select",
                                            if is_sel { "Deselect" } else { "Select" },
                                            BadgeTone::Blue,
                                            p,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_storage_path(&path_sel, cx);
                                        })),
                                    )
                                    .child(
                                        subtle_button(
                                            "tm-inspect-recycle",
                                            "Preview Recycle",
                                            BadgeTone::Coral,
                                            p,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_dry_run_preview(
                                                vec![path_rec.clone()],
                                                "Inspected Folder",
                                                cx,
                                            );
                                        })),
                                    )
                                    .child(
                                        subtle_button(
                                            "tm-inspect-close",
                                            "Close",
                                            BadgeTone::Neutral,
                                            p,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.inspect_storage_folder(None, cx);
                                        })),
                                    ),
                            ),
                    )
                }),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Storage by Category",
                    Some("File category breakdown across scanned volumes"),
                    None,
                    p,
                ))
                .child(render_category_bars(app, p)),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Top Space-Consuming Folders",
                    Some("Sorted by total recursive size"),
                    Some(pill_badge(
                        format!("Top {}", app.snapshot.largest_dirs.len().min(15)),
                        BadgeTone::Neutral,
                        p,
                    )),
                    p,
                ))
                .child(folder_rows),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Largest Files",
                    Some("Individual heavy files detected on disk"),
                    Some(pill_badge(
                        format!("Top {}", app.snapshot.largest_files.len().min(12)),
                        BadgeTone::Neutral,
                        p,
                    )),
                    p,
                ))
                .child(file_rows),
        )
}
