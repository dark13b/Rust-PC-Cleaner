use super::overview::{render_category_bars, render_partial_scan_notice};
use super::primitives::{
    bento_card, card_header, core_p5, estimate_age_days, mono_path_text, mono_text, pill_badge,
    render_freshness_bar, render_precision_filter_bar, rtl_row, secondary_button,
    short_folder_name, subtle_button, tab_pill, truncate_str, BadgeTone,
};
use super::treemap::{render_flame_graph, render_squarified_treemap, TreemapEntry};
use super::what_grew::render_what_grew_panel;
use crate::app::AtlasDesktopApp;
use crate::backend::StorageTreeNode;
use crate::i18n::{t, t_fmt};
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};
use std::collections::HashMap;

fn normalize_win_path(raw: &str) -> String {
    let s = raw.trim().replace('/', "\\");
    let trimmed = s.trim_end_matches('\\');
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        format!("{}\\", trimmed.to_ascii_uppercase())
    } else {
        trimmed.to_string()
    }
}

fn find_hierarchy_trail<'a>(
    nodes: &'a [StorageTreeNode],
    target_norm_lower: &str,
) -> Vec<&'a StorageTreeNode> {
    for node in nodes {
        let node_norm = normalize_win_path(&node.path).to_ascii_lowercase();
        if node_norm.is_empty() {
            continue;
        }
        if node_norm == target_norm_lower {
            return vec![node];
        }
        let prefix = if node_norm.ends_with('\\') {
            node_norm.clone()
        } else {
            format!("{node_norm}\\")
        };
        if target_norm_lower.starts_with(&prefix) {
            let mut sub = if !node.children.is_empty() {
                find_hierarchy_trail(&node.children, target_norm_lower)
            } else {
                Vec::new()
            };
            let mut trail = Vec::with_capacity(1 + sub.len());
            trail.push(node);
            trail.append(&mut sub);
            return trail;
        }
    }
    Vec::new()
}

/// Builds breadcrumb segments `(label, full_path)` from the matched hierarchy trail plus any
/// deeper live-drilled path segments beyond depth 4.
fn build_breadcrumbs(
    trail: &[&StorageTreeNode],
    drill_path: Option<&str>,
) -> Vec<(String, String)> {
    let mut crumbs: Vec<(String, String)> = trail
        .iter()
        .map(|n| (n.name.clone(), normalize_win_path(&n.path)))
        .collect();

    if let Some(raw_drill) = drill_path {
        let drill_norm = normalize_win_path(raw_drill);
        let drill_lower = drill_norm.to_ascii_lowercase();
        let last_lower = crumbs
            .last()
            .map(|(_, p)| p.to_ascii_lowercase())
            .unwrap_or_default();

        if drill_lower != last_lower && !drill_norm.is_empty() {
            if !last_lower.is_empty() {
                let prefix = if last_lower.ends_with('\\') {
                    last_lower.clone()
                } else {
                    format!("{last_lower}\\")
                };
                if drill_lower.starts_with(&prefix) {
                    let tail = &drill_norm[prefix.len()..];
                    let mut acc = crumbs.last().map(|(_, p)| p.clone()).unwrap_or_default();
                    for seg in tail.split('\\').filter(|s| !s.is_empty()) {
                        if !acc.ends_with('\\') {
                            acc.push('\\');
                        }
                        acc.push_str(seg);
                        crumbs.push((seg.to_string(), acc.clone()));
                    }
                    return crumbs;
                }
            }
            // No matching root in hierarchy; construct segments directly from path
            let parts: Vec<&str> = drill_norm.split('\\').filter(|s| !s.is_empty()).collect();
            let mut acc = String::new();
            for (idx, part) in parts.iter().enumerate() {
                if idx == 0 && part.ends_with(':') {
                    acc = format!("{}\\", part.to_ascii_uppercase());
                } else {
                    if !acc.is_empty() && !acc.ends_with('\\') {
                        acc.push('\\');
                    }
                    acc.push_str(part);
                }
                crumbs.push(((*part).to_string(), acc.clone()));
            }
        }
    }
    crumbs
}

/// Resolves current treemap & drill-down entries for `storage_drill_path`:
/// 1. In-memory `snapshot.hierarchy` children when available.
/// 2. Live children listing (`app.storage_live_children`) for deep folders beyond depth 4.
/// 3. Fallback to `snapshot.largest_dirs` filtered to the current drive/path.
pub(crate) fn resolve_current_entries(
    app: &AtlasDesktopApp,
) -> (Vec<&StorageTreeNode>, Vec<TreemapEntry>) {
    let hierarchy = &app.snapshot.hierarchy;

    let Some(raw_drill) = app.storage_drill_path.as_deref() else {
        if !hierarchy.is_empty() {
            let entries = hierarchy
                .iter()
                .map(|n| TreemapEntry {
                    name: n.name.clone(),
                    path: normalize_win_path(&n.path),
                    bytes: n.bytes,
                    gb: n.gb,
                    files: n.files,
                    is_dir: true,
                    has_children: !n.children.is_empty(),
                })
                .collect();
            return (Vec::new(), entries);
        }
        let entries = app
            .snapshot
            .largest_dirs
            .iter()
            .take(20)
            .map(|d| TreemapEntry {
                name: short_folder_name(&d.path),
                path: d.path.clone(),
                bytes: d.bytes,
                gb: d.gb,
                files: d.files,
                is_dir: true,
                has_children: true,
            })
            .collect();
        return (Vec::new(), entries);
    };

    let drill_norm = normalize_win_path(raw_drill);
    let drill_lower = drill_norm.to_ascii_lowercase();
    let trail = find_hierarchy_trail(hierarchy, &drill_lower);

    // 1. Exact hierarchy match with pre-indexed children
    if let Some(deepest) = trail.last() {
        let deepest_lower = normalize_win_path(&deepest.path).to_ascii_lowercase();
        if deepest_lower == drill_lower && !deepest.children.is_empty() {
            let entries = deepest
                .children
                .iter()
                .map(|c| TreemapEntry {
                    name: c.name.clone(),
                    path: normalize_win_path(&c.path),
                    bytes: c.bytes,
                    gb: c.gb,
                    files: c.files,
                    is_dir: true,
                    has_children: !c.children.is_empty(),
                })
                .collect();
            return (trail, entries);
        }
    }

    // 2. Live children fallback for deep folders beyond depth-4 tree
    if let Some(live) = &app.storage_live_children {
        let live_lower = normalize_win_path(&live.path).to_ascii_lowercase();
        if live_lower == drill_lower && !live.children.is_empty() {
            let entries = live
                .children
                .iter()
                .map(|c| TreemapEntry {
                    name: c.name.clone(),
                    path: c.path.clone(),
                    bytes: c.size_bytes,
                    gb: (c.size_bytes as f64) / 1_073_741_824.0,
                    files: if c.is_dir { 0 } else { 1 },
                    is_dir: c.is_dir,
                    has_children: c.is_dir,
                })
                .collect();
            return (trail, entries);
        }
    }

    // 3. Fallback to deepest ancestor's children if available, else prefix-filtered largest_dirs
    if let Some(deepest) = trail.last() {
        let deepest_lower = normalize_win_path(&deepest.path).to_ascii_lowercase();
        if deepest_lower == drill_lower {
            let prefix = if drill_lower.ends_with('\\') {
                drill_lower.clone()
            } else {
                format!("{drill_lower}\\")
            };
            let matched: Vec<TreemapEntry> = app
                .snapshot
                .largest_dirs
                .iter()
                .filter(|d| {
                    normalize_win_path(&d.path)
                        .to_ascii_lowercase()
                        .starts_with(&prefix)
                })
                .take(20)
                .map(|d| TreemapEntry {
                    name: short_folder_name(&d.path),
                    path: d.path.clone(),
                    bytes: d.bytes,
                    gb: d.gb,
                    files: d.files,
                    is_dir: true,
                    has_children: true,
                })
                .collect();
            return (trail, matched);
        }
    }

    let prefix = if drill_lower.ends_with('\\') {
        drill_lower.clone()
    } else {
        format!("{drill_lower}\\")
    };
    let matched: Vec<TreemapEntry> = app
        .snapshot
        .largest_dirs
        .iter()
        .filter(|d| {
            normalize_win_path(&d.path)
                .to_ascii_lowercase()
                .starts_with(&prefix)
        })
        .take(20)
        .map(|d| TreemapEntry {
            name: short_folder_name(&d.path),
            path: d.path.clone(),
            bytes: d.bytes,
            gb: d.gb,
            files: d.files,
            is_dir: true,
            has_children: true,
        })
        .collect();
    (trail, matched)
}

/// Disk Map & Interactive Drill-Down Treemap matching `dashboard/src/pages/DiskMapPage.tsx`.
pub(super) fn render_storage(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let (trail, current_entries) = resolve_current_entries(app);
    let breadcrumbs = build_breadcrumbs(&trail, app.storage_drill_path.as_deref());
    let total_level_bytes: u64 = current_entries.iter().map(|e| e.bytes).sum::<u64>().max(1);

    // Top row: Freshness bar + Export buttons
    let top_row = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w(px(280.0))
                .child(render_freshness_bar(app, p)),
        )
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(6.0))
                .child(
                    secondary_button("st-exp-csv", t(lang, "common.exportCsv"), p)
                        .on_click(cx.listener(|this, _, _, cx| this.trigger_export_files_csv(cx))),
                )
                .child(
                    secondary_button("st-exp-json", t(lang, "common.exportJson"), p)
                        .on_click(cx.listener(|this, _, _, cx| this.trigger_export_json(cx))),
                )
                .child(
                    subtle_button(
                        "st-exp-html",
                        t(lang, "common.exportHtml"),
                        BadgeTone::Blue,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.trigger_export_html(cx))),
                ),
        );

    // Explorer Focus Banner (when launched with --focus-path or deep-linked)
    let focus_banner = app.config.focus_path.clone().map(|fp| {
        let norm_fp = normalize_win_path(&fp);
        let inspect_fp = norm_fp.clone();
        let drill_fp = norm_fp.clone();
        rtl_row(is_rtl)
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(14.0))
            .bg(p.accent_soft)
            .border_1()
            .border_color(p.border_strong)
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .child(pill_badge("Explorer Focus", BadgeTone::Blue, p))
                    .child(mono_text(p).text_color(p.text_primary).child(norm_fp)),
            )
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        subtle_button("st-focus-drill", "Focus Folder", BadgeTone::Blue, p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.focus_storage_path(drill_fp.clone(), cx);
                            })),
                    )
                    .child(
                        secondary_button("st-focus-inspect", t(lang, "common.inspectLive"), p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_inspector(inspect_fp.clone(), cx);
                            })),
                    ),
            )
    });

    // Drive Selector Pill Bar (`C:\`, `D:\`, ..., `All Local Drives`)
    let mut drive_pills = rtl_row(is_rtl).flex_wrap().items_center().gap(px(6.0));
    if !app.snapshot.hierarchy.is_empty() {
        for (idx, drv) in app.snapshot.hierarchy.iter().enumerate() {
            let drv_norm = normalize_win_path(&drv.path);
            let is_selected = app
                .storage_drill_path
                .as_deref()
                .map(|p_str| {
                    normalize_win_path(p_str)
                        .to_ascii_lowercase()
                        .starts_with(&drv_norm.to_ascii_lowercase())
                })
                .unwrap_or(false);
            let click_drv = drv_norm.clone();
            drive_pills = drive_pills.child(
                tab_pill(
                    format!("st-drv-{idx}"),
                    format!("{}  {}", drv.name, format_gb(drv.gb)),
                    is_selected,
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focused_drive(Some(click_drv.clone()), cx);
                })),
            );
        }
    } else {
        for (idx, drv) in app.snapshot.drives.iter().enumerate() {
            let drv_norm = normalize_win_path(&drv.root);
            let is_selected = app
                .focused_drive
                .as_deref()
                .map(|f| normalize_win_path(f).eq_ignore_ascii_case(&drv_norm))
                .unwrap_or(false);
            let click_drv = drv_norm.clone();
            drive_pills = drive_pills.child(
                tab_pill(
                    format!("st-drv-fb-{idx}"),
                    format!("{}  {}", drv.root, format_gb(drv.used_gb)),
                    is_selected,
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_focused_drive(Some(click_drv.clone()), cx);
                })),
            );
        }
    }
    drive_pills = drive_pills.child(
        tab_pill(
            "st-drv-all",
            t(lang, "app.allDrives"),
            app.storage_drill_path.is_none(),
            p,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_focused_drive(None, cx);
        })),
    );

    // Breadcrumb Trail (`Computer > C:\ > Users > ...`)
    let mut breadcrumb_row = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .id("st-bc-computer")
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.accent_text)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_focused_drive(None, cx);
                }))
                .child(t(lang, "storage.computer")),
        );

    let sep = if is_rtl { "‹" } else { "›" };
    for (idx, (label, path)) in breadcrumbs.iter().enumerate() {
        let is_last = idx + 1 == breadcrumbs.len();
        let target_path = path.clone();
        breadcrumb_row = breadcrumb_row
            .child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(sep),
            )
            .child(
                div()
                    .id(SharedString::from(format!("st-bc-{idx}")))
                    .text_size(p.text_xs_px())
                    .font_weight(if is_last {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if is_last {
                        p.text_primary
                    } else {
                        p.text_secondary
                    })
                    .cursor_pointer()
                    .hover(move |s| s.text_color(p.accent_text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.focus_storage_path(target_path.clone(), cx);
                    }))
                    .child(label.clone()),
            );
    }

    // Treemap header actions: Treemap | Flame Graph | Table + Zoom controls + Open in Explorer + Up One Level
    let zoom_pct = super::treemap::clamp_treemap_zoom(app.treemap_zoom_pct);
    let current_explorer_path = app.storage_drill_path.clone();
    let viz_mode = if app.storage_view_table {
        2u8
    } else {
        core_p5().storage_viz_mode.min(1)
    };
    let viz_toggle = rtl_row(is_rtl)
        .items_center()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .child(
            tab_pill(
                "st-tm-view-treemap",
                t(lang, "common.chartView"),
                viz_mode == 0,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                core_p5().storage_viz_mode = 0;
                this.storage_view_table = false;
                this.treemap_hovered_idx = None;
                cx.notify();
            })),
        )
        .child(
            tab_pill("st-tm-view-flame", t(lang, "p5.vizFlame"), viz_mode == 1, p).on_click(
                cx.listener(|this, _, _, cx| {
                    core_p5().storage_viz_mode = 1;
                    this.storage_view_table = false;
                    this.treemap_hovered_idx = None;
                    cx.notify();
                }),
            ),
        )
        .child(
            tab_pill(
                "st-tm-view-table",
                t(lang, "common.tableView"),
                viz_mode == 2,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                core_p5().storage_viz_mode = 2;
                this.storage_view_table = true;
                cx.notify();
            })),
        );

    let treemap_actions = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(viz_toggle)
        .when(viz_mode != 2, |el| {
            el.child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        secondary_button("st-zoom-out", "−", p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.zoom_treemap(false, cx);
                            },
                        )),
                    )
                    .child(
                        secondary_button("st-zoom-reset", format!("{zoom_pct}%"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.reset_treemap_zoom(cx);
                            }),
                        ),
                    )
                    .child(secondary_button("st-zoom-in", "+", p).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.zoom_treemap(true, cx);
                        },
                    )))
                    .when(viz_mode == 0, |inner| {
                        inner.child(
                            subtle_button(
                                "st-drill-sel",
                                t(lang, "storage.drillIn"),
                                BadgeTone::Blue,
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.activate_selected_treemap_tile(cx);
                            })),
                        )
                    }),
            )
        })
        .when_some(current_explorer_path, |el, dir_path| {
            el.child(
                secondary_button("st-open-explorer", t(lang, "common.openExplorer"), p).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.open_path_in_explorer(&dir_path, cx);
                    }),
                ),
            )
        })
        .child(if app.storage_drill_path.is_some() {
            div().child(
                secondary_button("st-up-level", t(lang, "storage.upOneLevel"), p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.drill_storage_up(cx);
                    }),
                ),
            )
        } else {
            div().child(pill_badge(t(lang, "app.allDrives"), BadgeTone::Blue, p))
        });

    // Main visualization: Squarified Treemap, Disk Flame Graph, OR Accessible Table
    let treemap_or_table = if viz_mode == 0 {
        render_squarified_treemap(app, &current_entries, p, cx)
    } else if viz_mode == 1 {
        let mut children_map: HashMap<String, Vec<TreemapEntry>> = HashMap::new();
        let node_list: &[StorageTreeNode] = if let Some(last) = trail.last() {
            &last.children
        } else {
            &app.snapshot.hierarchy
        };
        for node in node_list {
            if !node.children.is_empty() {
                let key = normalize_win_path(&node.path).to_ascii_lowercase();
                let ch_entries = node
                    .children
                    .iter()
                    .map(|c| TreemapEntry {
                        name: c.name.clone(),
                        path: normalize_win_path(&c.path),
                        bytes: c.bytes,
                        gb: c.gb,
                        files: c.files,
                        is_dir: true,
                        has_children: !c.children.is_empty(),
                    })
                    .collect();
                children_map.insert(key, ch_entries);
            }
        }
        let root_label = app
            .storage_drill_path
            .as_deref()
            .unwrap_or_else(|| t(lang, "app.allDrives"));
        render_flame_graph(app, &current_entries, &children_map, root_label, p, cx)
    } else if current_entries.is_empty() {
        div()
            .py(px(20.0))
            .text_size(p.text_xs_px())
            .text_color(p.text_muted)
            .child(t(lang, "common.noData"))
    } else {
        let mut table = div().flex().flex_col().gap(px(6.0));
        for (idx, entry) in current_entries.iter().take(40).enumerate() {
            let pct = (entry.bytes as f64 / total_level_bytes as f64) * 100.0;
            let is_sel = app.selected_storage_paths.contains(&entry.path);
            let click_path = entry.path.clone();
            let click_is_dir = entry.is_dir;
            let inspect_path = entry.path.clone();
            let sel_path = entry.path.clone();
            let rec_path = entry.path.clone();

            table = table.child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(10.0))
                    .bg(if is_sel {
                        p.accent_soft
                    } else {
                        p.bg_surface_alt
                    })
                    .border_1()
                    .border_color(if is_sel {
                        p.border_strong
                    } else {
                        p.border_subtle
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("st-tbl-open-{idx}")))
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(220.0))
                            .overflow_hidden()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if click_is_dir {
                                    this.focus_storage_path(click_path.clone(), cx);
                                } else {
                                    this.open_inspector(click_path.clone(), cx);
                                }
                            }))
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(p.text_sm_px())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if entry.is_dir {
                                                p.accent_text
                                            } else {
                                                p.text_primary
                                            })
                                            .child(truncate_str(&entry.name, 46)),
                                    )
                                    .child(pill_badge(format!("{pct:.1}%"), BadgeTone::Neutral, p)),
                            )
                            .child(
                                mono_path_text(truncate_str(&entry.path, 92), p)
                                    .text_color(p.text_muted)
                                    .overflow_hidden(),
                            ),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                mono_text(p)
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child(format_bytes(entry.bytes)),
                            )
                            .when(entry.files > 0, |el| {
                                el.child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child(t_fmt(
                                            lang,
                                            "common.filesCount",
                                            &[("count", entry.files.to_string())],
                                        )),
                                )
                            })
                            .child(
                                subtle_button(
                                    SharedString::from(format!("st-tbl-insp-{idx}")),
                                    t(lang, "common.inspectLive"),
                                    BadgeTone::Blue,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_inspector(inspect_path.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                subtle_button(
                                    SharedString::from(format!("st-tbl-sel-{idx}")),
                                    if is_sel { "[x]" } else { "[ ]" },
                                    if is_sel {
                                        BadgeTone::Amber
                                    } else {
                                        BadgeTone::Neutral
                                    },
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.toggle_storage_path(&sel_path, cx);
                                    },
                                )),
                            )
                            .child(
                                subtle_button(
                                    SharedString::from(format!("st-tbl-rec-{idx}")),
                                    t(lang, "common.moveToRecycleBin"),
                                    BadgeTone::Coral,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_dry_run_preview(
                                            vec![rec_path.clone()],
                                            "Disk Map",
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    ),
            );
        }
        table
    };

    // Drill-down Folder / Entry Cards Grid (2-column flex wrap)
    let mut drill_cards = rtl_row(is_rtl).flex_wrap().gap(px(10.0));
    for (idx, entry) in current_entries.iter().take(24).enumerate() {
        let is_fav = app.is_favorite(&entry.path);
        let click_path = entry.path.clone();
        let click_is_dir = entry.is_dir;
        let inspect_path = entry.path.clone();
        let copy_path = entry.path.clone();
        let fav_path = entry.path.clone();

        drill_cards = drill_cards.child(
            rtl_row(is_rtl)
                .flex_1()
                .min_w(px(340.0))
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(12.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .child(
                    div()
                        .id(SharedString::from(format!("st-drill-card-{idx}")))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .gap(px(2.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if click_is_dir {
                                this.focus_storage_path(click_path.clone(), cx);
                            } else {
                                this.open_inspector(click_path.clone(), cx);
                            }
                        }))
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(truncate_str(&entry.name, 34)),
                                )
                                .when(entry.is_dir, |el| {
                                    el.child(
                                        div()
                                            .text_size(p.text_xs_px())
                                            .text_color(p.accent_text)
                                            .child(sep),
                                    )
                                }),
                        )
                        .child(
                            mono_path_text(truncate_str(&entry.path, 62), p)
                                .text_color(p.text_muted)
                                .overflow_hidden(),
                        ),
                )
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_end()
                                .child(
                                    mono_text(p)
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(if entry.gb >= 0.01 {
                                            format_gb(entry.gb)
                                        } else {
                                            format_bytes(entry.bytes)
                                        }),
                                )
                                .when(entry.files > 0, |el| {
                                    el.child(
                                        div()
                                            .text_size(p.font_px(10.0))
                                            .text_color(p.text_muted)
                                            .child(t_fmt(
                                                lang,
                                                "common.filesCount",
                                                &[("count", entry.files.to_string())],
                                            )),
                                    )
                                }),
                        )
                        .child(
                            subtle_button(
                                SharedString::from(format!("st-card-insp-{idx}")),
                                t(lang, "common.inspectLive"),
                                BadgeTone::Blue,
                                p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_inspector(inspect_path.clone(), cx);
                                },
                            )),
                        )
                        .child(
                            subtle_button(
                                SharedString::from(format!("st-card-copy-{idx}")),
                                t(lang, "common.copyPath"),
                                BadgeTone::Neutral,
                                p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.copy_text(copy_path.clone(), cx);
                                },
                            )),
                        )
                        .child(
                            subtle_button(
                                SharedString::from(format!("st-card-fav-{idx}")),
                                if is_fav { "★" } else { "☆" },
                                if is_fav {
                                    BadgeTone::Amber
                                } else {
                                    BadgeTone::Neutral
                                },
                                p,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.toggle_favorite(fav_path.clone(), cx);
                                },
                            )),
                        ),
                ),
        );
    }

    let treemap_card = bento_card(p)
        .child(card_header(
            t(lang, "storage.title"),
            Some(t(lang, "storage.subtitle")),
            Some(treemap_actions),
            p,
        ))
        .child(drive_pills)
        .child(breadcrumb_row)
        .child(treemap_or_table)
        .when(
            !app.storage_view_table && !current_entries.is_empty(),
            |el| el.child(drill_cards),
        );

    // Precision Filter Bar + Filtered Largest Files
    let precision = app.read_precision_filter("storage");
    let focused_prefix = app
        .focused_drive
        .as_deref()
        .map(|d| normalize_win_path(d).to_ascii_lowercase());

    let filtered_files: Vec<_> = app
        .snapshot
        .largest_files
        .iter()
        .filter(|f| {
            if let Some(ref drv) = focused_prefix {
                if !normalize_win_path(&f.path)
                    .to_ascii_lowercase()
                    .starts_with(drv)
                {
                    return false;
                }
            }
            if !precision.is_empty()
                && !precision.matches(&f.name, &f.path, f.bytes, estimate_age_days(&f.mtime))
            {
                return false;
            }
            true
        })
        .collect();

    let matching_paths: Vec<String> = filtered_files
        .iter()
        .take(50)
        .map(|f| f.path.clone())
        .collect();

    let mut file_rows = div().flex().flex_col().gap(px(8.0));
    if filtered_files.is_empty() {
        file_rows = file_rows.child(
            div()
                .py(px(12.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "common.noData")),
        );
    } else {
        for (idx, f) in filtered_files.iter().take(18).enumerate() {
            let is_sel = app.selected_storage_paths.contains(&f.path);
            let path_sel = f.path.clone();
            let path_insp = f.path.clone();
            let path_rec = f.path.clone();
            file_rows = file_rows.child(
                rtl_row(is_rtl)
                    .flex_wrap()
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
                        rtl_row(is_rtl)
                            .items_center()
                            .flex_1()
                            .min_w(px(240.0))
                            .gap(px(8.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .id(SharedString::from(format!("st-file-sel-{idx}")))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_storage_path(&path_sel, cx);
                                    }))
                                    .child(pill_badge(
                                        if is_sel { "[x]" } else { "[ ]" },
                                        if is_sel {
                                            BadgeTone::Amber
                                        } else {
                                            BadgeTone::Neutral
                                        },
                                        p,
                                    )),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("st-file-insp-{idx}")))
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap(px(2.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_inspector(path_insp.clone(), cx);
                                    }))
                                    .child(
                                        rtl_row(is_rtl)
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .text_size(p.text_xs_px())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(truncate_str(&f.name, 46)),
                                            )
                                            .child(pill_badge(
                                                f.category.clone(),
                                                BadgeTone::Neutral,
                                                p,
                                            ))
                                            .child(
                                                mono_text(p)
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.accent_text)
                                                    .child(format_bytes(f.bytes)),
                                            ),
                                    )
                                    .child(
                                        mono_text(p)
                                            .text_color(p.text_muted)
                                            .overflow_hidden()
                                            .child(truncate_str(&f.path, 90)),
                                    ),
                            ),
                    )
                    .child(
                        subtle_button(
                            SharedString::from(format!("st-file-rec-{idx}")),
                            t(lang, "common.moveToRecycleBin"),
                            BadgeTone::Coral,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_dry_run_preview(vec![path_rec.clone()], "Largest File", cx);
                        })),
                    ),
            );
        }
    }

    let precision_and_files_card = bento_card(p)
        .child(card_header(
            t(lang, "storage.largestFiles"),
            Some("Precision-filtered heavy files · Select items for dry-run Recycle Bin preview"),
            Some(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(8.0))
                    .child(pill_badge(
                        format!("{} matching", filtered_files.len()),
                        BadgeTone::Blue,
                        p,
                    ))
                    .when(!matching_paths.is_empty(), |el| {
                        let to_select = matching_paths.clone();
                        el.child(
                            secondary_button("st-sel-matching", "Select Matching", p).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    for path in &to_select {
                                        this.selected_storage_paths.insert(path.clone());
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                    }),
            ),
            p,
        ))
        .child(render_precision_filter_bar(app, "storage", p, cx))
        .child(file_rows);

    // Special Storage Buckets card (`snapshot.special_buckets`)
    let mut bucket_rows = div().flex().flex_col().gap(px(8.0));
    if app.snapshot.special_buckets.is_empty() {
        bucket_rows = bucket_rows.child(
            div()
                .py(px(12.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "common.noData")),
        );
    } else {
        for bucket in &app.snapshot.special_buckets {
            let tone = if bucket.gb >= 20.0 {
                BadgeTone::Coral
            } else if bucket.gb >= 5.0 {
                BadgeTone::Amber
            } else {
                BadgeTone::Blue
            };
            bucket_rows = bucket_rows.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(bucket.bucket.clone()),
                            )
                            .child(
                                div()
                                    .text_size(p.font_px(10.0))
                                    .text_color(p.text_muted)
                                    .child(t_fmt(
                                        lang,
                                        "common.filesCount",
                                        &[("count", bucket.count.to_string())],
                                    )),
                            ),
                    )
                    .child(pill_badge(format_gb(bucket.gb), tone, p)),
            );
        }
    }

    let category_and_buckets = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(18.0))
        .child(
            bento_card(p)
                .flex_1()
                .min_w(px(380.0))
                .child(card_header(
                    "Storage by Category",
                    Some("File category breakdown across scanned volumes"),
                    Some(pill_badge(
                        format!("{} categories", app.snapshot.categories.len()),
                        BadgeTone::Violet,
                        p,
                    )),
                    p,
                ))
                .child(render_category_bars(app, p)),
        )
        .child(
            bento_card(p)
                .flex_1()
                .min_w(px(340.0))
                .child(card_header(
                    t(lang, "storage.specialBuckets"),
                    Some("High-impact special storage categories (caches, VM disks, installers)"),
                    Some(pill_badge(
                        t_fmt(
                            lang,
                            "common.items",
                            &[("count", app.snapshot.special_buckets.len().to_string())],
                        ),
                        BadgeTone::Blue,
                        p,
                    )),
                    p,
                ))
                .child(bucket_rows),
        );

    // Top Space-Consuming Folders (`snapshot.largest_dirs`)
    let visible_dirs: Vec<_> = app
        .snapshot
        .largest_dirs
        .iter()
        .filter(|d| {
            if let Some(ref drv) = focused_prefix {
                normalize_win_path(&d.path)
                    .to_ascii_lowercase()
                    .starts_with(drv)
            } else {
                true
            }
        })
        .take(12)
        .collect();
    let max_dir_bytes = visible_dirs.first().map(|d| d.bytes.max(1)).unwrap_or(1);

    let mut folder_rows = div().flex().flex_col().gap(px(8.0));
    if visible_dirs.is_empty() {
        folder_rows = folder_rows.child(
            div()
                .py(px(12.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "common.noData")),
        );
    } else {
        for (idx, folder) in visible_dirs.iter().enumerate() {
            let ratio = ((folder.bytes as f64 / max_dir_bytes as f64).clamp(0.03, 1.0)) as f32;
            let bar_color = p.treemap_bars[idx % p.treemap_bars.len()];
            let is_sel = app.selected_storage_paths.contains(&folder.path);
            let path_sel = folder.path.clone();
            let path_drill = folder.path.clone();
            let path_insp = folder.path.clone();
            let path_rec = folder.path.clone();

            folder_rows = folder_rows.child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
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
                        rtl_row(is_rtl)
                            .items_center()
                            .flex_1()
                            .min_w(px(260.0))
                            .gap(px(10.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .id(SharedString::from(format!("st-dir-sel-{idx}")))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_storage_path(&path_sel, cx);
                                    }))
                                    .child(pill_badge(
                                        if is_sel { "[x]" } else { "[ ]" },
                                        if is_sel {
                                            BadgeTone::Amber
                                        } else {
                                            BadgeTone::Neutral
                                        },
                                        p,
                                    )),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("st-dir-drill-{idx}")))
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.focus_storage_path(path_drill.clone(), cx);
                                    }))
                                    .child(
                                        rtl_row(is_rtl)
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                mono_text(p)
                                                    .text_color(p.text_muted)
                                                    .child(format!("#{}", idx + 1)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(p.text_xs_px())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(short_folder_name(&folder.path)),
                                            )
                                            .child(
                                                mono_text(p)
                                                    .text_color(p.text_muted)
                                                    .overflow_hidden()
                                                    .child(truncate_str(&folder.path, 72)),
                                            ),
                                    )
                                    .child(
                                        rtl_row(is_rtl)
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .w(px(200.0))
                                                    .h(px(7.0))
                                                    .rounded(px(999.0))
                                                    .bg(p.track_bg)
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .w(gpui::relative(ratio))
                                                            .h_full()
                                                            .rounded(px(999.0))
                                                            .bg(bar_color),
                                                    ),
                                            )
                                            .child(
                                                mono_text(p)
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.text_primary)
                                                    .child(format_bytes(folder.bytes)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(p.text_xs_px())
                                                    .text_color(p.text_muted)
                                                    .child(t_fmt(
                                                        lang,
                                                        "common.filesCount",
                                                        &[("count", folder.files.to_string())],
                                                    )),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                subtle_button(
                                    SharedString::from(format!("st-dir-insp-{idx}")),
                                    t(lang, "common.inspectLive"),
                                    BadgeTone::Blue,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_inspector(path_insp.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                subtle_button(
                                    SharedString::from(format!("st-dir-rec-{idx}")),
                                    t(lang, "common.moveToRecycleBin"),
                                    BadgeTone::Coral,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_dry_run_preview(
                                            vec![path_rec.clone()],
                                            "Top Folder",
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    ),
            );
        }
    }

    let largest_dirs_card = bento_card(p)
        .child(card_header(
            t(lang, "storage.largestFolders"),
            Some("Sorted by total recursive size · Click a folder to focus in the treemap"),
            Some(pill_badge(
                format!("Top {}", visible_dirs.len()),
                BadgeTone::Neutral,
                p,
            )),
            p,
        ))
        .child(folder_rows);

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(top_row)
        .when_some(render_partial_scan_notice(app, p), |el, n| el.child(n))
        .when_some(focus_banner, |el, b| el.child(b))
        .child(treemap_card)
        .child(precision_and_files_card)
        .child(category_and_buckets)
        .child(largest_dirs_card)
        .child(render_what_grew_panel(app, p, cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_win_path_handles_drive_roots_and_slashes() {
        assert_eq!(normalize_win_path("c:"), r"C:\");
        assert_eq!(normalize_win_path("c:/"), r"C:\");
        assert_eq!(normalize_win_path(r"D:\Games\"), r"D:\Games");
        assert_eq!(normalize_win_path("C:/Users/Alice/"), r"C:\Users\Alice");
    }

    #[test]
    fn find_hierarchy_trail_and_breadcrumbs_cover_deep_paths() {
        let tree = vec![StorageTreeNode {
            name: r"C:\".into(),
            path: r"C:\".into(),
            bytes: 1000,
            gb: 1.0,
            files: 10,
            children: vec![StorageTreeNode {
                name: "Users".into(),
                path: r"C:\Users".into(),
                bytes: 800,
                gb: 0.8,
                files: 8,
                children: Vec::new(),
            }],
        }];

        let trail = find_hierarchy_trail(&tree, r"c:\users\alice\downloads");
        assert_eq!(trail.len(), 2);
        assert_eq!(trail[0].name, r"C:\");
        assert_eq!(trail[1].name, "Users");

        let crumbs = build_breadcrumbs(&trail, Some(r"C:\Users\Alice\Downloads"));
        assert_eq!(
            crumbs,
            vec![
                (r"C:\".into(), r"C:\".into()),
                ("Users".into(), r"C:\Users".into()),
                ("Alice".into(), r"C:\Users\Alice".into()),
                ("Downloads".into(), r"C:\Users\Alice\Downloads".into()),
            ]
        );
    }
}
