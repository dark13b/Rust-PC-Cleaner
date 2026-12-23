use super::primitives::{ltr_isolate, tabular_num, truncate_str};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt};
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{
    div, prelude::*, px, relative, rgb, rgba, Context, Div, FontWeight, Rgba, SharedString,
};
use std::collections::HashMap;

/// Computes WCAG 2.1 relative luminance for an sRGB `Rgba` color (`0.0` black .. `1.0` white).
pub(crate) fn relative_luminance(c: Rgba) -> f32 {
    let linearize = |v: f32| -> f32 {
        let v = if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(c.r) + 0.7152 * linearize(c.g) + 0.0722 * linearize(c.b)
}

/// Picks crisp dark (`#0f172a` / `#1e293b`) labels on medium-to-bright tiles (amber, sky, rose,
/// yellow, lime — guaranteeing >= 4.6:1 contrast) and crisp white (`#ffffff` / `#f8fafc`) labels
/// on darker tiles.
pub(crate) fn treemap_label_colors(fill: Rgba) -> (Rgba, Rgba) {
    if relative_luminance(fill) > 0.22 {
        (rgb(0x0f172a), rgb(0x1e293b))
    } else {
        (rgb(0xffffff), rgb(0xf8fafc))
    }
}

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
        .filter(|e| e.bytes > 0 || (e.gb.is_finite() && e.gb > 0.0))
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }

    let eff_bytes = |e: &TreemapEntry| -> u64 {
        if e.bytes > 0 {
            e.bytes
        } else if e.gb.is_finite() && e.gb > 0.0 {
            let scaled = (e.gb * 1_073_741_824.0).round();
            if scaled.is_finite() && scaled >= 1.0 {
                scaled.min(u64::MAX as f64) as u64
            } else {
                1
            }
        } else {
            0
        }
    };

    let total_bytes: u64 = valid
        .iter()
        .map(|e| eff_bytes(e))
        .fold(0u64, u64::saturating_add);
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
        let tail_bytes: u64 = tail_items
            .iter()
            .map(|(_, _, b)| *b)
            .fold(0u64, u64::saturating_add);
        let tail_gb: f64 = (tail_bytes as f64) / 1_073_741_824.0;
        let tail_files: u64 = tail_items
            .iter()
            .map(|(_, it, _)| it.files)
            .fold(0u64, u64::saturating_add);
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreemapEnterAction {
    DrillDir(String),
    InspectFile(String),
    None,
}

pub fn clamp_treemap_zoom(zoom_pct: u16) -> u16 {
    match zoom_pct {
        z if z >= 145 => 160,
        z if z >= 115 => 130,
        _ => 100,
    }
}

pub fn step_treemap_zoom(current: u16, zoom_in: bool) -> u16 {
    match (clamp_treemap_zoom(current), zoom_in) {
        (100, true) => 130,
        (130, true) => 160,
        (160, true) => 160,
        (160, false) => 130,
        (130, false) => 100,
        (100, false) => 100,
        _ => 100,
    }
}

pub fn treemap_layout_height(zoom_pct: u16) -> f32 {
    let pct = clamp_treemap_zoom(zoom_pct) as f32;
    (300.0 * (pct / 100.0)).round()
}

pub fn step_treemap_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    let cur = (current.min(len - 1)) as isize;
    (cur + delta).rem_euclid(len as isize) as usize
}

pub fn resolve_treemap_enter_action(tile: &TreemapTile) -> TreemapEnterAction {
    if tile.is_other || tile.path.trim().is_empty() {
        TreemapEnterAction::None
    } else if tile.is_dir {
        TreemapEnterAction::DrillDir(tile.path.clone())
    } else {
        TreemapEnterAction::InspectFile(tile.path.clone())
    }
}

/// Renders a responsive full-width squarified treemap with active `ThemePalette` colors,
/// `<1%` tail aggregation (`Other (N)` in `#64748B`), hover/keyboard tooltip overlay, and
/// click/Enter-to-drill-down (folders) or live inspector (files).
pub(super) fn render_squarified_treemap(
    app: &AtlasDesktopApp,
    entries: &[TreemapEntry],
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let layout_w = 1000.0_f32;
    let layout_h = treemap_layout_height(app.treemap_zoom_pct);

    let tiles = aggregate_and_layout_treemap(entries, layout_w, layout_h, |count| {
        t_fmt(lang, "storage.otherBucket", &[("count", count.to_string())])
    });

    let mut canvas = div()
        .relative()
        .w_full()
        .h(px(layout_h))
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

    let kbd_selected = app.treemap_selected_idx.min(tiles.len().saturating_sub(1));

    for (idx, tile) in tiles.iter().enumerate() {
        if tile.w < 18.0 || tile.h < 16.0 {
            continue;
        }
        let is_hovered = app.treemap_hovered_idx == Some(idx);
        let is_kbd_focused = idx == kbd_selected;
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

        let border_col = if is_hovered || is_kbd_focused {
            if p.high_contrast {
                p.accent
            } else if is_kbd_focused && !is_hovered {
                if p.is_dark {
                    rgb(0x93c5fd)
                } else {
                    rgb(0x0f172a)
                }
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
            .when(is_kbd_focused && !is_hovered, |el| el.border_4())
            .when(!(is_kbd_focused && !is_hovered), |el| el.border_2())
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
                .active(|s| s.opacity(0.86))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if click_is_dir {
                        this.focus_storage_path(click_path.clone(), cx);
                    } else {
                        this.open_inspector(click_path.clone(), cx);
                    }
                }));
        }

        let (title_fg, sub_fg) = treemap_label_colors(fill);
        let is_rtl = lang.is_rtl();

        if show_title {
            tile_el = tile_el.child(
                div()
                    .text_size(p.text_xs_px())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(title_fg)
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
                if is_rtl {
                    " ◂"
                } else {
                    " ▸"
                }
            } else {
                ""
            };
            tile_el = tile_el.child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(sub_fg)
                    .child(format!("{size_label}{suffix}")),
            );
        }

        canvas = canvas.child(tile_el);
    }

    // Active / hover tooltip overlay matching Charts.tsx (shows hovered tile, else keyboard-selected)
    if let Some(hovered_idx) = app.treemap_hovered_idx.or(Some(kbd_selected)) {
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

            let is_rtl = lang.is_rtl();
            let mut tip = div()
                .absolute()
                .top(px(10.0))
                .when(is_rtl, |el| el.left(px(10.0)))
                .when(!is_rtl, |el| el.right(px(10.0)))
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
                        .text_size(p.text_xs_px())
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
                        .text_size(p.text_xs_px())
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
                        .text_size(p.text_xs_px())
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

/// Positioned rectangle in the bottom-up Disk Flame Graph visualization (Phase 5).
#[derive(Clone, Debug, PartialEq)]
pub struct FlameRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub depth: u8,
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub gb: f64,
    pub pct: f64,
    pub is_dir: bool,
    pub color_idx: usize,
}

/// Computes up to 3 stacked Flame Graph bands (root at bottom, top-level entries, direct children)
/// matching `FlameGraphChart` in `dashboard/src/components/Charts.tsx`.
pub fn layout_flame_graph(
    entries: &[TreemapEntry],
    children_by_path: &HashMap<String, Vec<TreemapEntry>>,
    width: f32,
    height: f32,
    root_label: &str,
) -> Vec<FlameRect> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let eff_bytes = |e: &TreemapEntry| -> u64 {
        if e.bytes > 0 {
            e.bytes
        } else if e.gb.is_finite() && e.gb > 0.0 {
            let scaled = (e.gb * 1_073_741_824.0).round();
            if scaled.is_finite() && scaled >= 1.0 {
                scaled.min(u64::MAX as f64) as u64
            } else {
                1
            }
        } else {
            0
        }
    };

    let valid: Vec<(usize, &TreemapEntry, u64)> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (i, e, eff_bytes(e)))
        .filter(|(_, _, b)| *b > 0)
        .collect();
    let total_bytes: u64 = valid
        .iter()
        .map(|(_, _, b)| *b)
        .fold(0u64, u64::saturating_add);
    if total_bytes == 0 {
        return Vec::new();
    }

    let has_children = valid.iter().any(|(_, e, _)| {
        let key = e.path.trim_end_matches(['\\', '/']).to_ascii_lowercase();
        children_by_path
            .get(&key)
            .is_some_and(|ch| ch.iter().any(|c| eff_bytes(c) > 0))
    });
    let rows: f32 = if has_children { 3.0 } else { 2.0 };
    let band_h = (height / rows).max(1.0);
    let total_f = total_bytes as f64;
    let total_gb = total_f / 1_073_741_824.0;

    let mut out = vec![FlameRect {
        x: 0.0,
        y: (height - band_h).max(0.0),
        w: width,
        h: (band_h - 2.0).max(1.0),
        depth: 0,
        name: root_label.to_string(),
        path: String::new(),
        bytes: total_bytes,
        gb: total_gb,
        pct: 100.0,
        is_dir: false,
        color_idx: usize::MAX,
    }];

    let mut x = 0.0_f64;
    for (idx, item, item_bytes) in valid {
        let w = (item_bytes as f64 / total_f) * (width as f64);
        if w < 1.0 {
            x += w;
            continue;
        }
        let item_gb = if item.gb.is_finite() && item.gb > 0.0 {
            item.gb
        } else {
            item_bytes as f64 / 1_073_741_824.0
        };
        out.push(FlameRect {
            x: x as f32,
            y: (height - band_h * 2.0).max(0.0),
            w: w as f32,
            h: (band_h - 2.0).max(1.0),
            depth: 1,
            name: item.name.clone(),
            path: item.path.clone(),
            bytes: item_bytes,
            gb: item_gb,
            pct: (item_bytes as f64 / total_f) * 100.0,
            is_dir: item.is_dir,
            color_idx: idx,
        });

        if has_children {
            let key = item.path.trim_end_matches(['\\', '/']).to_ascii_lowercase();
            if let Some(children) = children_by_path.get(&key) {
                let mut child_valid: Vec<(&TreemapEntry, u64)> = children
                    .iter()
                    .map(|c| (c, eff_bytes(c)))
                    .filter(|(_, b)| *b > 0)
                    .collect();
                child_valid.sort_by_key(|a| std::cmp::Reverse(a.1));
                child_valid.truncate(10);
                let child_sum: u64 = child_valid
                    .iter()
                    .map(|(_, b)| *b)
                    .fold(0u64, u64::saturating_add);
                if child_sum > 0 {
                    let mut cx = x;
                    for (ch, cb) in child_valid {
                        let cw = (cb as f64 / child_sum as f64) * w;
                        if cw >= 3.0 {
                            let ch_gb = if ch.gb.is_finite() && ch.gb > 0.0 {
                                ch.gb
                            } else {
                                cb as f64 / 1_073_741_824.0
                            };
                            out.push(FlameRect {
                                x: cx as f32,
                                y: (height - band_h * 3.0).max(0.0),
                                w: cw as f32,
                                h: (band_h - 2.0).max(1.0),
                                depth: 2,
                                name: ch.name.clone(),
                                path: ch.path.clone(),
                                bytes: cb,
                                gb: ch_gb,
                                pct: (cb as f64 / total_f) * 100.0,
                                is_dir: ch.is_dir,
                                color_idx: idx,
                            });
                        }
                        cx += cw;
                    }
                }
            }
        }
        x += w;
    }
    out
}

/// Renders an interactive Disk Flame Graph matching `FlameGraphChart` with RTL-aware tooltips
/// and high-contrast label foreground selection.
pub(super) fn render_flame_graph(
    app: &AtlasDesktopApp,
    entries: &[TreemapEntry],
    children_by_path: &HashMap<String, Vec<TreemapEntry>>,
    root_label: &str,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let layout_w = 1000.0_f32;
    let layout_h = treemap_layout_height(app.treemap_zoom_pct);
    let rects = layout_flame_graph(entries, children_by_path, layout_w, layout_h, root_label);

    let mut canvas = div()
        .relative()
        .w_full()
        .h(px(layout_h))
        .rounded(px(14.0))
        .bg(p.bg_surface_alt)
        .overflow_hidden();

    if rects.is_empty() {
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

    for (idx, rect) in rects.iter().enumerate() {
        if rect.w < 3.0 {
            continue;
        }
        let is_hovered = app.treemap_hovered_idx == Some(idx);
        let fill = if rect.depth == 0 {
            rgb(0x334155)
        } else {
            p.treemap_bars[rect.color_idx % p.treemap_bars.len()]
        };
        let (title_fg, sub_fg) = treemap_label_colors(fill);
        let clickable = rect.depth > 0 && !rect.path.is_empty();
        let click_path = rect.path.clone();
        let click_is_dir = rect.is_dir;
        let show_title = rect.w >= 48.0 && rect.h >= 24.0;
        let show_size = rect.w >= 72.0 && rect.h >= 46.0;
        let max_chars = ((rect.w - 12.0) / 7.2).max(4.0) as usize;

        let mut el = div()
            .id(SharedString::from(format!("fg-bar-{idx}")))
            .absolute()
            .left(relative((rect.x / layout_w).clamp(0.0, 1.0)))
            .top(relative((rect.y / layout_h).clamp(0.0, 1.0)))
            .w(relative(
                ((rect.w - 1.0).max(1.0) / layout_w).clamp(0.001, 1.0),
            ))
            .h(relative((rect.h / layout_h).clamp(0.01, 1.0)))
            .rounded(px(4.0))
            .bg(fill)
            .border_1()
            .border_color(if is_hovered {
                if p.high_contrast {
                    p.accent
                } else {
                    rgb(0xffffff)
                }
            } else {
                p.bg_surface
            })
            .p(px(6.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(1.0))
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
            el = el
                .cursor_pointer()
                .active(|s| s.opacity(0.86))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if click_is_dir {
                        this.focus_storage_path(click_path.clone(), cx);
                    } else {
                        this.open_inspector(click_path.clone(), cx);
                    }
                }));
        }

        if show_title {
            el = el.child(
                div()
                    .text_size(p.text_xs_px())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(title_fg)
                    .child(truncate_str(&rect.name, max_chars)),
            );
        }
        if show_size {
            let size_label = if rect.gb >= 0.01 {
                format_gb(rect.gb)
            } else {
                format_bytes(rect.bytes)
            };
            el = el.child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(sub_fg)
                    .child(ltr_isolate(format!("{size_label} · {:.1}%", rect.pct))),
            );
        }
        canvas = canvas.child(el);
    }

    if let Some(h_idx) = app.treemap_hovered_idx {
        if let Some(rect) = rects.get(h_idx) {
            let size_str = if rect.gb >= 0.01 {
                format_gb(rect.gb)
            } else {
                format_bytes(rect.bytes)
            };
            let tip = div()
                .absolute()
                .top(px(10.0))
                .when(is_rtl, |el| el.left(px(10.0)))
                .when(!is_rtl, |el| el.right(px(10.0)))
                .max_w(px(260.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(12.0))
                .bg(if p.high_contrast {
                    p.bg_surface
                } else {
                    rgba(0x0f172af2)
                })
                .border_1()
                .border_color(if p.high_contrast {
                    p.accent
                } else {
                    rgb(0x334155)
                })
                .shadow(p.modal_shadows())
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xffffff))
                        .child(truncate_str(&rect.name, 34)),
                )
                .child(
                    tabular_num(format!("{size_str} · {:.1}%", rect.pct), p)
                        .text_color(rgb(0xe2e8f0)),
                );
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

    #[test]
    fn bright_yellow_palette_tiles_use_dark_contrast_labels() {
        let (okabe_title, _) = treemap_label_colors(rgb(0xf0e442));
        let (viridis_title, _) = treemap_label_colors(rgb(0xfde725));
        let (cividis_title, _) = treemap_label_colors(rgb(0xfdea45));
        assert_eq!(okabe_title, rgb(0x0f172a));
        assert_eq!(viridis_title, rgb(0x0f172a));
        assert_eq!(cividis_title, rgb(0x0f172a));

        let (dark_blue_title, _) = treemap_label_colors(rgb(0x2563eb));
        let (dark_purple_title, _) = treemap_label_colors(rgb(0x440154));
        let (dark_navy_title, _) = treemap_label_colors(rgb(0x00224e));
        assert_eq!(dark_blue_title, rgb(0xffffff));
        assert_eq!(dark_purple_title, rgb(0xffffff));
        assert_eq!(dark_navy_title, rgb(0xffffff));

        // Amber & sky tiles now pick crisp dark ink (>= 4.6:1) instead of low-contrast white
        let (amber_title, _) = treemap_label_colors(rgb(0xf59e0b));
        let (sky_title, _) = treemap_label_colors(rgb(0x56b4e9));
        assert_eq!(amber_title, rgb(0x0f172a));
        assert_eq!(sky_title, rgb(0x0f172a));
        assert!(crate::theme::wcag_contrast_ratio(amber_title, rgb(0xf59e0b)) >= 4.5);
        assert!(crate::theme::wcag_contrast_ratio(sky_title, rgb(0x56b4e9)) >= 4.5);
    }

    #[test]
    fn treemap_handles_nan_gb_and_u64_saturation_safely() {
        let entries = vec![
            TreemapEntry {
                name: "NanItem".into(),
                path: r"C:\Nan".into(),
                bytes: 0,
                gb: f64::NAN,
                files: 0,
                is_dir: true,
                has_children: false,
            },
            TreemapEntry {
                name: "HugeA".into(),
                path: r"C:\HugeA".into(),
                bytes: u64::MAX - 10,
                gb: 100.0,
                files: u64::MAX - 1,
                is_dir: true,
                has_children: false,
            },
            TreemapEntry {
                name: "HugeB".into(),
                path: r"C:\HugeB".into(),
                bytes: 1_000,
                gb: 1.0,
                files: 10,
                is_dir: true,
                has_children: false,
            },
        ];
        let tiles =
            aggregate_and_layout_treemap(&entries, 1000.0, 300.0, |n| format!("Other ({n})"));
        assert!(!tiles.is_empty());
        assert!(tiles.iter().all(|t| t.w.is_finite() && t.h.is_finite()));
    }

    #[test]
    fn keyboard_navigation_zoom_and_enter_action_resolve_safely() {
        // Index wrapping
        assert_eq!(step_treemap_index(0, 4, -1), 3);
        assert_eq!(step_treemap_index(3, 4, 1), 0);
        assert_eq!(step_treemap_index(1, 4, 1), 2);
        assert_eq!(step_treemap_index(5, 0, 1), 0);

        // Zoom clamping & stepping
        assert_eq!(clamp_treemap_zoom(80), 100);
        assert_eq!(clamp_treemap_zoom(130), 130);
        assert_eq!(clamp_treemap_zoom(250), 160);
        assert_eq!(step_treemap_zoom(100, false), 100);
        assert_eq!(step_treemap_zoom(100, true), 130);
        assert_eq!(step_treemap_zoom(130, true), 160);
        assert_eq!(step_treemap_zoom(160, true), 160);
        assert_eq!(step_treemap_zoom(160, false), 130);
        assert_eq!(treemap_layout_height(100), 300.0);
        assert_eq!(treemap_layout_height(130), 390.0);
        assert_eq!(treemap_layout_height(160), 480.0);

        // Enter action resolution: dir -> DrillDir, file -> InspectFile, Other -> None
        let make_tile = |path: &str, is_dir: bool, is_other: bool| TreemapTile {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
            name: "n".into(),
            path: path.into(),
            bytes: 100,
            gb: 1.0,
            pct: 50.0,
            files: 1,
            is_dir,
            has_children: is_dir,
            is_other,
            color_idx: 0,
        };
        assert_eq!(
            resolve_treemap_enter_action(&make_tile(r"C:\Work", true, false)),
            TreemapEnterAction::DrillDir(r"C:\Work".into())
        );
        assert_eq!(
            resolve_treemap_enter_action(&make_tile(r"C:\Work\a.bin", false, false)),
            TreemapEnterAction::InspectFile(r"C:\Work\a.bin".into())
        );
        assert_eq!(
            resolve_treemap_enter_action(&make_tile("", false, true)),
            TreemapEnterAction::None
        );
    }

    #[test]
    fn flame_graph_stacks_root_entries_and_children_within_bounds() {
        let entries = vec![
            TreemapEntry {
                name: "Users".into(),
                path: r"C:\Users".into(),
                bytes: 700,
                gb: 0.7,
                files: 10,
                is_dir: true,
                has_children: true,
            },
            TreemapEntry {
                name: "Windows".into(),
                path: r"C:\Windows".into(),
                bytes: 300,
                gb: 0.3,
                files: 5,
                is_dir: true,
                has_children: false,
            },
        ];
        let mut children = HashMap::new();
        children.insert(
            r"c:\users".to_string(),
            vec![TreemapEntry {
                name: "Downloads".into(),
                path: r"C:\Users\Downloads".into(),
                bytes: 500,
                gb: 0.5,
                files: 4,
                is_dir: true,
                has_children: false,
            }],
        );
        let rects = layout_flame_graph(&entries, &children, 1000.0, 300.0, "C:\\");
        assert!(rects.iter().any(|r| r.depth == 0));
        assert!(rects.iter().any(|r| r.depth == 1 && r.name == "Users"));
        assert!(rects.iter().any(|r| r.depth == 2 && r.name == "Downloads"));
        for r in &rects {
            assert!(r.x >= -0.01 && r.y >= -0.01);
            assert!(r.x + r.w <= 1000.5 && r.y + r.h <= 300.5);
            assert!(r.w.is_finite() && r.h.is_finite());
        }
        assert!(layout_flame_graph(&[], &children, 1000.0, 300.0, "Root").is_empty());
        assert!(layout_flame_graph(&entries, &children, f32::NAN, 300.0, "Root").is_empty());
    }
}
