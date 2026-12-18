use super::primitives::truncate_str;
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt};
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, relative, rgb, rgba, Context, Div, FontWeight, SharedString};

/// Backwards-compatible 2D Squarified Treemap rectangle matching `dashboard/src/components/Charts.tsx`.
#[derive(Clone, Debug, PartialEq)]
pub struct TreemapRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub name: String,
    pub path: String,
    pub gb: f64,
    pub color_idx: usize,
}

/// Rich input entry for interactive multi-level drill-down treemap rendering.
#[derive(Clone, Debug, PartialEq)]
pub struct TreemapEntry {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub gb: f64,
    pub files: u64,
    pub is_dir: bool,
    pub has_children: bool,
}

/// Positioned squarified tile with `<1%` tail aggregation metadata for tooltips & drill-down.
#[derive(Clone, Debug, PartialEq)]
pub struct TreemapTile {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub gb: f64,
    pub pct: f64,
    pub files: u64,
    pub is_dir: bool,
    pub has_children: bool,
    pub is_other: bool,
    pub color_idx: usize,
}

fn worst_aspect(areas: &[f64], short_side: f64) -> f64 {
    let sum: f64 = areas.iter().sum();
    if sum <= 0.0 || short_side <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = short_side * short_side;
    let mut max_a = 0.0_f64;
    let mut min_a = f64::INFINITY;
    for &a in areas {
        if a > max_a {
            max_a = a;
        }
        if a < min_a {
            min_a = a;
        }
    }
    ((s2 * max_a) / (sum * sum)).max((sum * sum) / (s2 * min_a))
}

/// Aggregates sub-1% tail items (when 2+ exist) into a single `Other (N)` bucket
/// matching `SquarifiedTreemap` in `dashboard/src/components/Charts.tsx`, then runs
/// Bruls-Huizing-van Wijk squarified strip layout.
pub fn aggregate_and_layout_treemap(
    entries: &[TreemapEntry],
    width: f32,
    height: f32,
    other_label_fn: impl Fn(usize) -> String,
) -> Vec<TreemapTile> {
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }

    let valid: Vec<&TreemapEntry> = entries
        .iter()
        .filter(|e| e.bytes > 0 || e.gb > 0.0)
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }

    let eff_bytes = |e: &TreemapEntry| -> u64 {
        if e.bytes > 0 {
            e.bytes
        } else {
            ((e.gb.max(0.0)) * 1_073_741_824.0).round().max(1.0) as u64
        }
    };

    let total_bytes: u64 = valid.iter().map(|e| eff_bytes(e)).sum();
    if total_bytes == 0 {
        return Vec::new();
    }

    struct AggregatedItem {
        color_idx: usize,
        name: String,
        path: String,
        bytes: u64,
        gb: f64,
        files: u64,
        is_dir: bool,
        has_children: bool,
        is_other: bool,
    }

    let mut main_items: Vec<AggregatedItem> = Vec::new();
    let mut tail_items: Vec<(usize, &TreemapEntry, u64)> = Vec::new();

    for (idx, item) in valid.iter().enumerate() {
        let b = eff_bytes(item);
        let share = (b as f64) / (total_bytes as f64);
        if share < 0.01 {
            tail_items.push((idx, item, b));
        } else {
            let gb = if item.gb > 0.0 {
                item.gb
            } else {
                (b as f64) / 1_073_741_824.0
            };
            main_items.push(AggregatedItem {
                color_idx: idx,
                name: item.name.clone(),
                path: item.path.clone(),
                bytes: b,
                gb,
                files: item.files,
                is_dir: item.is_dir,
                has_children: item.has_children,
                is_other: false,
            });
        }
    }

    if tail_items.len() >= 2 {
        let tail_bytes: u64 = tail_items.iter().map(|(_, _, b)| *b).sum();
        let tail_gb: f64 = (tail_bytes as f64) / 1_073_741_824.0;
        let tail_files: u64 = tail_items.iter().map(|(_, it, _)| it.files).sum();
        main_items.push(AggregatedItem {
            color_idx: main_items.len(),
            name: other_label_fn(tail_items.len()),
            path: String::new(),
            bytes: tail_bytes,
            gb: tail_gb,
            files: tail_files,
            is_dir: false,
            has_children: false,
            is_other: true,
        });
    } else {
        for (idx, item, b) in tail_items {
            let gb = if item.gb > 0.0 {
                item.gb
            } else {
                (b as f64) / 1_073_741_824.0
            };
            main_items.push(AggregatedItem {
                color_idx: idx,
                name: item.name.clone(),
                path: item.path.clone(),
                bytes: b,
                gb,
                files: item.files,
                is_dir: item.is_dir,
                has_children: item.has_children,
                is_other: false,
            });
        }
    }

    // Sort descending by size for optimal squarified aspect ratios
    main_items.sort_by_key(|a| std::cmp::Reverse(a.bytes));

    let total_f = total_bytes as f64;
    let area_scale = (width as f64 * height as f64) / total_f;
    let scaled: Vec<(usize, f64)> = main_items
        .iter()
        .enumerate()
        .map(|(i, item)| (i, (item.bytes as f64) * area_scale))
        .collect();

    let mut out = Vec::with_capacity(scaled.len());
    let mut rx = 0.0_f64;
    let mut ry = 0.0_f64;
    let mut rw = width as f64;
    let mut rh = height as f64;
    let mut i = 0;

    while i < scaled.len() {
        let horizontal = rw >= rh;
        let short_side = (if horizontal { rh } else { rw }).max(1.0);
        let mut row = vec![scaled[i]];
        let mut row_areas = vec![scaled[i].1];
        i += 1;

        while i < scaled.len() {
            let mut next_areas = row_areas.clone();
            next_areas.push(scaled[i].1);
            if worst_aspect(&next_areas, short_side) <= worst_aspect(&row_areas, short_side) {
                row.push(scaled[i]);
                row_areas.push(scaled[i].1);
                i += 1;
            } else {
                break;
            }
        }

        let row_area: f64 = row_areas.iter().sum();
        if horizontal {
            let strip_w = (row_area / short_side).min(rw).max(0.0);
            let mut cy = ry;
            for &(item_idx, area) in &row {
                let h = (area / strip_w.max(1e-6)).min((ry + rh) - cy).max(0.0);
                let item = &main_items[item_idx];
                out.push(TreemapTile {
                    x: rx as f32,
                    y: cy as f32,
                    w: strip_w as f32,
                    h: h as f32,
                    name: item.name.clone(),
                    path: item.path.clone(),
                    bytes: item.bytes,
                    gb: item.gb,
                    pct: ((item.bytes as f64) / total_f) * 100.0,
                    files: item.files,
                    is_dir: item.is_dir,
                    has_children: item.has_children,
                    is_other: item.is_other,
                    color_idx: item.color_idx,
                });
                cy += h;
            }
            rx += strip_w;
            rw = (rw - strip_w).max(0.0);
        } else {
            let strip_h = (row_area / short_side).min(rh).max(0.0);
            let mut cx = rx;
            for &(item_idx, area) in &row {
                let w = (area / strip_h.max(1e-6)).min((rx + rw) - cx).max(0.0);
                let item = &main_items[item_idx];
                out.push(TreemapTile {
                    x: cx as f32,
                    y: ry as f32,
                    w: w as f32,
                    h: strip_h as f32,
                    name: item.name.clone(),
                    path: item.path.clone(),
                    bytes: item.bytes,
                    gb: item.gb,
                    pct: ((item.bytes as f64) / total_f) * 100.0,
                    files: item.files,
                    is_dir: item.is_dir,
                    has_children: item.has_children,
                    is_other: item.is_other,
                    color_idx: item.color_idx,
                });
                cx += w;
            }
            ry += strip_h;
            rh = (rh - strip_h).max(0.0);
        }
    }

    out
}

/// Bruls-Huizing-van Wijk Squarified Treemap layout (1-to-1 with `layoutTreemap` in `Charts.tsx`).
#[allow(dead_code)]
pub fn layout_squarified_treemap(
    items: &[(String, String, u64, f64)],
    width: f32,
    height: f32,
) -> Vec<TreemapRect> {
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let mut positive: Vec<(usize, &str, &str, u64, f64)> = items
        .iter()
        .enumerate()
        .filter(|(_, (_, _, bytes, _))| *bytes > 0)
        .map(|(idx, (name, path, bytes, gb))| (idx, name.as_str(), path.as_str(), *bytes, *gb))
        .collect();
    positive.sort_by_key(|a| std::cmp::Reverse(a.3));

    let total: f64 = positive.iter().map(|d| d.3 as f64).sum();
    if positive.is_empty() || total <= 0.0 {
        return Vec::new();
    }

    let area_scale = (width as f64 * height as f64) / total;
    let scaled: Vec<(usize, &str, &str, f64, f64)> = positive
        .into_iter()
        .map(|(idx, name, path, bytes, gb)| (idx, name, path, bytes as f64 * area_scale, gb))
        .collect();

    let mut out = Vec::with_capacity(scaled.len());
    let mut rx = 0.0_f64;
    let mut ry = 0.0_f64;
    let mut rw = width as f64;
    let mut rh = height as f64;
    let mut i = 0;

    while i < scaled.len() {
        let horizontal = rw >= rh;
        let short_side = (if horizontal { rh } else { rw }).max(1.0);
        let mut row = vec![scaled[i]];
        let mut row_areas = vec![scaled[i].3];
        i += 1;

        while i < scaled.len() {
            let mut next_areas = row_areas.clone();
            next_areas.push(scaled[i].3);
            if worst_aspect(&next_areas, short_side) <= worst_aspect(&row_areas, short_side) {
                row.push(scaled[i]);
                row_areas.push(scaled[i].3);
                i += 1;
            } else {
                break;
            }
        }

        let row_area: f64 = row_areas.iter().sum();
        if horizontal {
            let strip_w = (row_area / short_side).min(rw).max(0.0);
            let mut cy = ry;
            for r in &row {
                let h = (r.3 / strip_w.max(1e-6)).min((ry + rh) - cy).max(0.0);
                out.push(TreemapRect {
                    x: rx as f32,
                    y: cy as f32,
                    w: strip_w as f32,
                    h: h as f32,
                    name: r.1.to_string(),
                    path: r.2.to_string(),
                    gb: r.4,
                    color_idx: r.0,
                });
                cy += h;
            }
            rx += strip_w;
            rw = (rw - strip_w).max(0.0);
        } else {
            let strip_h = (row_area / short_side).min(rh).max(0.0);
            let mut cx = rx;
            for r in &row {
                let w = (r.3 / strip_h.max(1e-6)).min((rx + rw) - cx).max(0.0);
                out.push(TreemapRect {
                    x: cx as f32,
                    y: ry as f32,
                    w: w as f32,
                    h: strip_h as f32,
                    name: r.1.to_string(),
                    path: r.2.to_string(),
                    gb: r.4,
                    color_idx: r.0,
                });
                cx += w;
            }
            ry += strip_h;
            rh = (rh - strip_h).max(0.0);
        }
    }

    out
}

/// Renders a responsive full-width squarified treemap with active `ThemePalette` colors,
/// `<1%` tail aggregation (`Other (N)` in `#64748B`), hover tooltip overlay, and
/// click-to-drill-down (folders) or live inspector (files).
pub(super) fn render_squarified_treemap(
    app: &AtlasDesktopApp,
    entries: &[TreemapEntry],
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let layout_w = 1000.0_f32;
    let layout_h = 300.0_f32;

    let tiles = aggregate_and_layout_treemap(entries, layout_w, layout_h, |count| {
        t_fmt(lang, "storage.otherBucket", &[("count", count.to_string())])
    });

    let mut canvas = div()
        .relative()
        .w_full()
        .h(px(300.0))
        .rounded(px(14.0))
        .bg(p.bg_surface_alt)
        .overflow_hidden();

    if tiles.is_empty() {
        return canvas
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(t(lang, "common.noData")),
            );
    }

    for (idx, tile) in tiles.iter().enumerate() {
        if tile.w < 18.0 || tile.h < 16.0 {
            continue;
        }
        let is_hovered = app.treemap_hovered_idx == Some(idx);
        let fill = if tile.is_other {
            p.treemap_other
        } else {
            p.treemap_bars[tile.color_idx % p.treemap_bars.len()]
        };
        let clickable = !tile.is_other && !tile.path.is_empty();
        let show_title = tile.w >= 46.0 && tile.h >= 24.0;
        let show_size = tile.w >= 56.0 && tile.h >= 42.0;
        let max_chars = ((tile.w - 14.0) / 7.2).max(4.0) as usize;
        let click_path = tile.path.clone();
        let click_is_dir = tile.is_dir;

        let border_col = if is_hovered {
            if p.high_contrast {
                p.accent
            } else {
                rgb(0xffffff)
            }
        } else {
            p.bg_surface
        };

        let mut tile_el = div()
            .id(SharedString::from(format!("tm-tile-{idx}")))
            .absolute()
            .left(relative(tile.x / layout_w))
            .top(relative(tile.y / layout_h))
            .w(relative(tile.w / layout_w))
            .h(relative(tile.h / layout_h))
            .rounded(px(7.0))
            .bg(fill)
            .border_2()
            .border_color(border_col)
            .p(px(7.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    if this.treemap_hovered_idx != Some(idx) {
                        this.treemap_hovered_idx = Some(idx);
                        cx.notify();
                    }
                } else if this.treemap_hovered_idx == Some(idx) {
                    this.treemap_hovered_idx = None;
                    cx.notify();
                }
            }));

        if clickable {
            tile_el = tile_el
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if click_is_dir {
                        this.focus_storage_path(click_path.clone(), cx);
                    } else {
                        this.open_inspector(click_path.clone(), cx);
                    }
                }));
        }

        if show_title {
            tile_el = tile_el.child(
                div()
                    .text_size(p.text_xs_px())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xffffff))
                    .child(truncate_str(&tile.name, max_chars)),
            );
        }

        if show_size {
            let size_label = if tile.gb >= 0.01 {
                format_gb(tile.gb)
            } else {
                format_bytes(tile.bytes)
            };
            let suffix = if tile.has_children || tile.is_dir {
                " ▸"
            } else {
                ""
            };
            tile_el = tile_el.child(
                div()
                    .text_size(p.font_px(10.0))
                    .text_color(rgb(0xf8fafc))
                    .child(format!("{size_label}{suffix}")),
            );
        }

        canvas = canvas.child(tile_el);
    }

    // Active / hover tooltip overlay matching Charts.tsx
    if let Some(hovered_idx) = app.treemap_hovered_idx {
        if let Some(tile) = tiles.get(hovered_idx) {
            let size_str = if tile.gb >= 0.01 {
                format_gb(tile.gb)
            } else {
                format_bytes(tile.bytes)
            };
            let tooltip_bg = if p.high_contrast {
                p.bg_surface
            } else {
                rgba(0x0f172af2)
            };
            let tooltip_fg = rgb(0xffffff);
            let tooltip_border = if p.high_contrast {
                p.accent
            } else {
                rgb(0x334155)
            };

            let mut tip = div()
                .absolute()
                .top(px(10.0))
                .right(px(10.0))
                .max_w(px(280.0))
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(12.0))
                .bg(tooltip_bg)
                .border_1()
                .border_color(tooltip_border)
                .shadow(p.modal_shadows())
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(tooltip_fg)
                        .child(truncate_str(&tile.name, 34)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .font_family("Cascadia Code")
                        .text_size(p.text_xs_px())
                        .text_color(rgb(0xe2e8f0))
                        .child(format!("{size_str} · {:.1}%", tile.pct)),
                );

            if tile.files > 0 {
                tip = tip.child(
                    div()
                        .text_size(p.font_px(10.0))
                        .text_color(rgb(0xcbd5e1))
                        .child(t_fmt(
                            lang,
                            "common.filesCount",
                            &[("count", tile.files.to_string())],
                        )),
                );
            }
            if !tile.is_other && tile.is_dir {
                tip = tip.child(
                    div()
                        .text_size(p.font_px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if p.high_contrast {
                            p.accent
                        } else {
                            rgb(0x93c5fd)
                        })
                        .child(t(lang, "storage.clickToDrill")),
                );
            } else if !tile.is_other && !tile.path.is_empty() {
                tip = tip.child(
                    div()
                        .text_size(p.font_px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if p.high_contrast {
                            p.accent
                        } else {
                            rgb(0xc4b5fd)
                        })
                        .child(t(lang, "common.inspectLive")),
                );
            }

            canvas = canvas.child(tip);
        }
    }

    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarified_treemap_preserves_area_and_bounds() {
        let items = vec![
            ("Users".into(), r"C:\Users".into(), 600, 60.0),
            ("Windows".into(), r"C:\Windows".into(), 250, 25.0),
            ("Games".into(), r"C:\Games".into(), 100, 10.0),
            ("Tools".into(), r"C:\Tools".into(), 50, 5.0),
        ];
        let rects = layout_squarified_treemap(&items, 800.0, 300.0);
        assert_eq!(rects.len(), 4);

        let total_area: f32 = rects.iter().map(|r| r.w * r.h).sum();
        let expected_area = 800.0 * 300.0;
        assert!(
            (total_area - expected_area).abs() < 1.0,
            "expected area ~{}, got {}",
            expected_area,
            total_area
        );

        for r in &rects {
            assert!(r.x >= -0.01 && r.y >= -0.01);
            assert!(r.x + r.w <= 800.5 && r.y + r.h <= 300.5);
            assert!(r.w > 0.0 && r.h > 0.0);
        }
    }

    #[test]
    fn squarified_treemap_handles_empty_or_zero_inputs() {
        assert!(layout_squarified_treemap(&[], 800.0, 300.0).is_empty());
        let zeros = vec![("Empty".into(), r"C:\Empty".into(), 0, 0.0)];
        assert!(layout_squarified_treemap(&zeros, 800.0, 300.0).is_empty());
    }

    #[test]
    fn tail_aggregation_merges_sub_one_percent_items_into_other() {
        let entries = vec![
            TreemapEntry {
                name: "Users".into(),
                path: r"C:\Users".into(),
                bytes: 99_000,
                gb: 99.0,
                files: 1000,
                is_dir: true,
                has_children: true,
            },
            TreemapEntry {
                name: "TinyA".into(),
                path: r"C:\TinyA".into(),
                bytes: 400,
                gb: 0.4,
                files: 12,
                is_dir: true,
                has_children: false,
            },
            TreemapEntry {
                name: "TinyB".into(),
                path: r"C:\TinyB".into(),
                bytes: 300,
                gb: 0.3,
                files: 8,
                is_dir: true,
                has_children: false,
            },
            TreemapEntry {
                name: "TinyC".into(),
                path: r"C:\TinyC".into(),
                bytes: 300,
                gb: 0.3,
                files: 5,
                is_dir: true,
                has_children: false,
            },
        ];

        let tiles =
            aggregate_and_layout_treemap(&entries, 1000.0, 300.0, |n| format!("Other ({n})"));
        assert_eq!(tiles.len(), 2);
        let other = tiles
            .iter()
            .find(|t| t.is_other)
            .expect("expected Other tile");
        assert_eq!(other.name, "Other (3)");
        assert_eq!(other.bytes, 1000);
        assert_eq!(other.files, 25);
        assert!((other.pct - 1.0).abs() < 0.05);
    }

    #[test]
    fn single_small_item_is_not_aggregated_into_other() {
        let entries = vec![
            TreemapEntry {
                name: "Big".into(),
                path: r"C:\Big".into(),
                bytes: 99_500,
                gb: 99.5,
                files: 500,
                is_dir: true,
                has_children: true,
            },
            TreemapEntry {
                name: "SmallSolo".into(),
                path: r"C:\SmallSolo".into(),
                bytes: 500,
                gb: 0.5,
                files: 2,
                is_dir: true,
                has_children: false,
            },
        ];

        let tiles =
            aggregate_and_layout_treemap(&entries, 1000.0, 300.0, |n| format!("Other ({n})"));
        assert_eq!(tiles.len(), 2);
        assert!(tiles.iter().all(|t| !t.is_other));
        assert!(tiles.iter().any(|t| t.name == "SmallSolo"));
    }
}
