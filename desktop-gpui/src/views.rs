use crate::backend::RecyclePreview;
use crate::theme::{format_bytes, format_gb, ThemePalette};
use crate::{AtlasDesktopApp, NavTab};
use atlas_scanner::ai_advisor::LlmProvider;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, Rgba, SharedString};

fn section_card(p: ThemePalette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(16.0))
        .rounded(px(8.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border)
}

fn kpi_card(title: &str, value: String, subtitle: String, accent: Rgba, p: ThemePalette) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(180.0))
        .gap(px(4.0))
        .p(px(14.0))
        .rounded(px(8.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border)
        .child(
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .text_color(accent)
                .child(value),
        )
        .child(div().text_xs().text_color(p.text_secondary).child(subtitle))
}

fn action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    bg: Rgba,
    fg: Rgba,
    border: Rgba,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(border)
        .text_sm()
        .cursor_pointer()
        .child(label.into())
}

pub fn render_sidebar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let mut nav_list = div().flex().flex_col().gap(px(6.0));
    for tab in NavTab::ALL {
        let active = app.active_tab == tab;
        let bg = if active { p.accent_soft } else { p.bg_sidebar };
        let fg = if active { p.accent } else { p.text_secondary };
        let border = if active {
            p.border_strong
        } else {
            p.bg_sidebar
        };
        nav_list = nav_list.child(
            div()
                .id(SharedString::from(format!("nav-{:?}", tab)))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(6.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_color(fg)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_tab(tab, cx);
                }))
                .child(div().text_sm().child(tab.label()))
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child(tab.shortcut()),
                ),
        );
    }

    let conn_label = if app.snapshot.server_connected {
        format!(
            "API Connected ({})",
            app.config.server_url.as_deref().unwrap_or("127.0.0.1")
        )
    } else {
        "Local Rust Engine".to_string()
    };
    let conn_color = if app.snapshot.server_connected {
        p.success
    } else {
        p.accent
    };

    div()
        .flex()
        .flex_col()
        .justify_between()
        .w(px(236.0))
        .h_full()
        .p(px(16.0))
        .bg(p.bg_sidebar)
        .border_r_1()
        .border_color(p.border)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(18.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.accent)
                                .child("ATLAS"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_muted)
                                .child("Native GPUI Desktop"),
                        ),
                )
                .child(nav_list),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .pt(px(12.0))
                .border_t_1()
                .border_color(p.border)
                .child(div().text_xs().text_color(conn_color).child(conn_label))
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child("Dry-run + Recycle Bin first"),
                ),
        )
}

pub fn render_topbar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let contrast_label = if app.high_contrast {
        "High Contrast: ON (Ctrl+H)"
    } else {
        "High Contrast: OFF (Ctrl+H)"
    };

    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .px(px(20.0))
        .py(px(12.0))
        .bg(p.bg_surface)
        .border_b_1()
        .border_color(p.border)
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(app.active_tab.label()),
                )
                .child(div().text_xs().text_color(p.text_muted).child(format!(
                    "{} · Data: {}",
                    app.snapshot.summary.machine_name,
                    app.config.data_dir.display()
                ))),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(
                    action_button(
                        "btn-hc",
                        contrast_label,
                        p.bg_surface_alt,
                        p.text_primary,
                        p.border,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_high_contrast(cx))),
                )
                .child(
                    action_button(
                        "btn-reload",
                        "Reload (Ctrl+R)",
                        p.bg_surface_alt,
                        p.text_primary,
                        p.border,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.reload_snapshot(cx))),
                )
                .child(
                    action_button(
                        "btn-scan",
                        "Run Storage Scan",
                        p.accent_soft,
                        p.accent,
                        p.border_strong,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.trigger_storage_scan(cx))),
                ),
        )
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
                .px(px(20.0))
                .py(px(8.0))
                .bg(p.accent_soft)
                .border_b_1()
                .border_color(p.border_strong)
                .text_sm()
                .text_color(p.accent)
                .child(busy.clone()),
        );
    }

    if let Some(notice) = &app.notice {
        let color = if notice.is_error { p.danger } else { p.success };
        wrap = wrap.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(20.0))
                .py(px(8.0))
                .bg(p.bg_surface_alt)
                .border_b_1()
                .border_color(color)
                .child(
                    div()
                        .text_sm()
                        .text_color(color)
                        .child(notice.message.clone()),
                )
                .child(
                    div()
                        .id("dismiss-notice")
                        .text_xs()
                        .text_color(p.text_muted)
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

pub fn render_active_view(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    match app.active_tab {
        NavTab::Overview => render_overview(app, p, cx),
        NavTab::Storage => render_storage(app, p, cx),
        NavTab::Duplicates => render_duplicates(app, p, cx),
        NavTab::Cleaners => render_cleaners(app, p, cx),
        NavTab::History => render_history(app, p, cx),
        NavTab::Settings => render_settings(app, p, cx),
    }
}

fn render_overview(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let s = &app.snapshot.summary;
    let mut drives_list = div().flex().flex_col().gap(px(10.0));
    if app.snapshot.drives.is_empty() {
        drives_list = drives_list.child(div().text_sm().text_color(p.text_muted).child(
            "No drive telemetry loaded yet. Click 'Run Storage Scan' to index your drives.",
        ));
    } else {
        for d in &app.snapshot.drives {
            let fill_px = ((d.used_pct.clamp(0.0, 100.0) / 100.0) * 420.0) as f32;
            let bar_color = if d.used_pct >= 90.0 {
                p.danger
            } else if d.used_pct >= 75.0 {
                p.warning
            } else {
                p.accent
            };
            drives_list = drives_list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_sm()
                            .child(div().font_weight(FontWeight::BOLD).child(d.root.clone()))
                            .child(div().text_color(p.text_secondary).child(format!(
                                "{} used / {} total ({} free · {:.0}%)",
                                format_gb(d.used_gb),
                                format_gb(d.total_gb),
                                format_gb(d.free_gb),
                                d.used_pct
                            ))),
                    )
                    .child(
                        div()
                            .w(px(420.0))
                            .h(px(10.0))
                            .rounded(px(5.0))
                            .bg(p.bg_surface_alt)
                            .child(
                                div()
                                    .w(px(fill_px))
                                    .h(px(10.0))
                                    .rounded(px(5.0))
                                    .bg(bar_color),
                            ),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(12.0))
                .child(kpi_card(
                    "ATLAS Health Score",
                    format!("{:.0} / 100", s.overall_score),
                    s.os_caption.clone(),
                    p.accent,
                    p,
                ))
                .child(kpi_card(
                    "Storage Used",
                    format_gb(s.total_used_gb),
                    format!(
                        "{} free of {}",
                        format_gb(s.total_free_gb),
                        format_gb(s.total_capacity_gb)
                    ),
                    p.warning,
                    p,
                ))
                .child(kpi_card(
                    "Estimated Reclaimable",
                    format_gb(s.estimated_recoverable_gb),
                    format!("Safe tier: {}", format_gb(s.low_risk_recoverable_gb)),
                    p.success,
                    p,
                ))
                .child(kpi_card(
                    "Verified Duplicates",
                    format!("{} groups", s.verified_duplicate_groups),
                    format!("{} redundant files", s.verified_duplicate_files),
                    p.accent,
                    p,
                )),
        )
        .child(
            section_card(p)
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .child("Drives & Capacity"),
                )
                .child(drives_list),
        )
        .child(
            section_card(p)
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .child("Quick Actions"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(
                            action_button(
                                "ov-storage",
                                "Explore Storage & Treemap",
                                p.bg_surface_alt,
                                p.text_primary,
                                p.border,
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.set_tab(NavTab::Storage, cx)),
                            ),
                        )
                        .child(
                            action_button(
                                "ov-dups",
                                "Review Verified Duplicates",
                                p.bg_surface_alt,
                                p.text_primary,
                                p.border,
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.set_tab(NavTab::Duplicates, cx)),
                            ),
                        )
                        .child(
                            action_button(
                                "ov-cleaners",
                                "Scan Safe Cleaners",
                                p.accent_soft,
                                p.accent,
                                p.border_strong,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_tab(NavTab::Cleaners, cx);
                                this.trigger_cleaners_scan(cx);
                            })),
                        )
                        .child(
                            action_button(
                                "ov-history",
                                format!(
                                    "History / 1-Click Undo ({} sessions)",
                                    app.snapshot.history.total_sessions
                                ),
                                p.bg_surface_alt,
                                p.text_primary,
                                p.border,
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.set_tab(NavTab::History, cx)),
                            ),
                        ),
                )
                .child(div().text_xs().text_color(p.text_muted).child(format!(
                    "Last updated: {} · {} files inspected · {} critical findings",
                    s.generated_at, s.files_inspected, s.critical_issues_total
                ))),
        )
}

fn render_storage(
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

    let mut treemap_strip = div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(34.0))
        .rounded(px(6.0))
        .overflow_hidden()
        .gap(px(2.0));

    let total_top_bytes: u64 = app
        .snapshot
        .largest_dirs
        .iter()
        .take(6)
        .map(|d| d.bytes)
        .sum::<u64>()
        .max(1);

    for (idx, folder) in app.snapshot.largest_dirs.iter().take(6).enumerate() {
        let frac = (folder.bytes as f64 / total_top_bytes as f64).max(0.06);
        let width_px = (frac * 920.0) as f32;
        let color = p.treemap_bars[idx % p.treemap_bars.len()];
        treemap_strip = treemap_strip.child(
            div()
                .w(px(width_px))
                .h_full()
                .bg(color)
                .px(px(6.0))
                .flex()
                .items_center()
                .overflow_hidden()
                .text_xs()
                .text_color(p.bg_app)
                .font_weight(FontWeight::BOLD)
                .child(format!("{:.1}G", folder.gb)),
        );
    }

    let mut folder_rows = div().flex().flex_col().gap(px(8.0));
    if app.snapshot.largest_dirs.is_empty() {
        folder_rows = folder_rows.child(div().text_sm().text_color(p.text_muted).child(
            "No folder breakdown available yet. Run a storage scan to populate the treemap.",
        ));
    } else {
        for (idx, folder) in app.snapshot.largest_dirs.iter().take(15).enumerate() {
            let bar_w = ((folder.bytes as f64 / max_dir_bytes as f64) * 260.0).max(8.0) as f32;
            let bar_color = p.treemap_bars[idx % p.treemap_bars.len()];
            let path_for_btn = folder.path.clone();
            folder_rows = folder_rows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .p(px(8.0))
                    .rounded(px(6.0))
                    .bg(p.bg_surface_alt)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(p.text_primary)
                                    .child(folder.path.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(bar_w))
                                            .h(px(6.0))
                                            .rounded(px(3.0))
                                            .bg(bar_color),
                                    )
                                    .child(div().text_xs().text_color(p.text_muted).child(
                                        format!(
                                            "{} · {} files",
                                            format_bytes(folder.bytes),
                                            folder.files
                                        ),
                                    )),
                            ),
                    )
                    .child(
                        action_button(
                            format!("prev-dir-{}", idx),
                            "Dry-Run Recycle",
                            p.bg_surface,
                            p.warning,
                            p.border,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_dry_run_preview(vec![path_for_btn.clone()], "Top Folder", cx);
                        })),
                    ),
            );
        }
    }

    let mut file_rows = div().flex().flex_col().gap(px(6.0));
    for (idx, f) in app.snapshot.largest_files.iter().take(12).enumerate() {
        let path_for_btn = f.path.clone();
        file_rows = file_rows.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .p(px(8.0))
                .rounded(px(6.0))
                .bg(p.bg_surface_alt)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .child(
                            div()
                                .text_sm()
                                .text_color(p.text_primary)
                                .child(f.name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.text_muted)
                                .child(format!("{} · {:.1} MB · {}", f.category, f.mb, f.path)),
                        ),
                )
                .child(
                    action_button(
                        format!("prev-file-{}", idx),
                        "Dry-Run Recycle",
                        p.bg_surface,
                        p.warning,
                        p.border,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_dry_run_preview(vec![path_for_btn.clone()], "Largest File", cx);
                    })),
                ),
        );
    }

    let mut cat_pills = div().flex().flex_row().flex_wrap().gap(px(8.0));
    for c in &app.snapshot.categories {
        cat_pills = cat_pills.child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .text_xs()
                .child(format!(
                    "{}: {} ({} files)",
                    c.category,
                    format_gb(c.gb),
                    c.count
                )),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .when_some(app.config.focus_path.clone(), |el, fp| {
            el.child(
                section_card(p).child(
                    div()
                        .text_sm()
                        .text_color(p.accent)
                        .child(format!("Focused path from Explorer: {}", fp)),
                ),
            )
        })
        .child(
            section_card(p)
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .child("Proportional Treemap Strip (Top Folders)"),
                )
                .child(treemap_strip)
                .child(cat_pills),
        )
        .child(
            section_card(p)
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .child("Top Folders"),
                )
                .child(folder_rows),
        )
        .child(
            section_card(p)
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .child("Largest Files"),
                )
                .child(file_rows),
        )
}

fn render_duplicates(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let mut list = div().flex().flex_col().gap(px(12.0));

    if app.snapshot.duplicate_groups.is_empty() {
        list = list.child(
            section_card(p).child(
                div()
                    .text_sm()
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
                let checkbox_color = if is_selected {
                    p.warning
                } else {
                    p.text_secondary
                };

                file_rows = file_rows.child(
                    div()
                        .id(SharedString::from(format!("dup-{}-{}", g_idx, f_idx)))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(if is_selected {
                            p.accent_soft
                        } else {
                            p.bg_surface_alt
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
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(checkbox_color)
                                        .child(checkbox_label),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(p.text_primary)
                                        .child(f.path.clone()),
                                ),
                        )
                        .when(f.is_recommended_keep, |el| {
                            el.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(p.bg_surface)
                                    .text_xs()
                                    .text_color(p.success)
                                    .child("Recommended Keep"),
                            )
                        }),
                );
            }

            list = list.child(
                section_card(p)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_sm().font_weight(FontWeight::BOLD).child(format!(
                                        "{} ({} copies · {} each · {} reclaimable)",
                                        group
                                            .files
                                            .first()
                                            .map(|f| f.name.as_str())
                                            .unwrap_or("Duplicate"),
                                        group.copies,
                                        format_bytes(group.file_size_bytes),
                                        format_bytes(group.recoverable_bytes)
                                    )))
                                    .child(div().text_xs().text_color(p.text_muted).child(format!(
                                        "BLAKE3 {} · Category: {} · Selected: {}/{} (keep-at-least-1 enforced)",
                                        group.hash,
                                        group.category,
                                        selected_count,
                                        group.copies.saturating_sub(1)
                                    ))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(
                                        action_button(
                                            format!("dup-auto-{}", g_idx),
                                            "Select Redundant",
                                            p.bg_surface_alt,
                                            p.text_primary,
                                            p.border,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_redundant_duplicates(&hash_select_red, cx);
                                        })),
                                    )
                                    .child(
                                        action_button(
                                            format!("dup-prev-{}", g_idx),
                                            "Dry-Run Recycle",
                                            p.accent_soft,
                                            p.accent,
                                            p.border_strong,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_duplicate_dry_run(&hash_preview, cx);
                                        })),
                                    )
                                    .child(
                                        action_button(
                                            format!("dup-ign-{}", g_idx),
                                            "Ignore",
                                            p.bg_surface_alt,
                                            p.text_muted,
                                            p.border,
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

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            section_card(p).child(
                div()
                    .text_sm()
                    .text_color(p.text_secondary)
                    .child("Keep-at-least-one guard is strictly enforced in both UI selection and atlas_scanner::action::validate_duplicate_group_recycle."),
            ),
        )
        .child(list)
}

fn render_cleaners(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let selected_count = app.selected_cleaner_paths.len();
    let header = section_card(p).child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_base().font_weight(FontWeight::BOLD).child("Specialized Cleaners"))
                    .child(div().text_xs().text_color(p.text_muted).child(
                        "Only safe, non-admin recycle items are preselected. Every cleanup goes through dry-run preview.",
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        action_button("cln-scan", "Scan Cleaners", p.bg_surface_alt, p.text_primary, p.border)
                            .on_click(cx.listener(|this, _, _, cx| this.trigger_cleaners_scan(cx))),
                    )
                    .child(
                        action_button(
                            "cln-preview",
                            format!("Dry-Run Preview ({})", selected_count),
                            p.accent_soft,
                            p.accent,
                            p.border_strong,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let paths: Vec<String> =
                                this.selected_cleaner_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "Cleaners Selection", cx);
                        })),
                    ),
            ),
    );

    let mut body = div().flex().flex_col().gap(px(12.0));
    match &app.cleaners_report {
        None => {
            body = body.child(
                section_card(p).child(
                    div()
                        .text_sm()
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
                let mut rows = div().flex().flex_col().gap(px(6.0));
                for (i_idx, item) in cat.items.iter().take(15).enumerate() {
                    let can_recycle = !item.info_only
                        && !item.requires_admin
                        && matches!(item.action_kind.as_str(), "recycle_file" | "recycle_dir");
                    let is_sel = app.selected_cleaner_paths.contains(&item.path);
                    let path_clone = item.path.clone();
                    let risk_color = match item.risk.as_str() {
                        "safe" => p.success,
                        "moderate" => p.warning,
                        _ => p.danger,
                    };

                    let mut row = div()
                        .id(SharedString::from(format!("cln-{}-{}", c_idx, i_idx)))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(if is_sel {
                            p.accent_soft
                        } else {
                            p.bg_surface_alt
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .child(div().text_sm().text_color(p.text_primary).child(format!(
                                    "{} {}",
                                    if !can_recycle {
                                        "[info]"
                                    } else if is_sel {
                                        "[x]"
                                    } else {
                                        "[ ]"
                                    },
                                    item.label
                                )))
                                .child(div().text_xs().text_color(p.text_muted).child(format!(
                                    "{} · {:.1} MB · {}",
                                    item.path, item.size_mb, item.reason
                                ))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(risk_color)
                                .child(item.risk.to_uppercase()),
                        );

                    if can_recycle {
                        row = row
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_cleaner_path(&path_clone, cx);
                            }));
                    }
                    rows = rows.child(row);
                }

                body = body.child(
                    section_card(p)
                        .child(div().text_sm().font_weight(FontWeight::BOLD).child(format!(
                            "{} — {} items ({:.1} MB)",
                            cat.cleaner, cat.item_count, cat.total_cleanable_mb
                        )))
                        .child(rows),
                );
            }
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(header)
        .child(body)
}

fn render_history(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let h = &app.snapshot.history;
    let mut sessions_list = div().flex().flex_col().gap(px(12.0));

    if h.sessions.is_empty() {
        sessions_list = sessions_list.child(
            section_card(p).child(
                div()
                    .text_sm()
                    .text_color(p.text_muted)
                    .child("No cleanup sessions recorded in journal.jsonl yet."),
            ),
        );
    } else {
        for (s_idx, session) in h.sessions.iter().enumerate() {
            let sid = session.session_id.clone();
            let mut items_box = div().flex().flex_col().gap(px(6.0));
            for (i_idx, item) in session.items.iter().take(10).enumerate() {
                let iid = item.item_id.clone();
                items_box = items_box.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(p.bg_surface_alt)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .child(
                                    div()
                                        .text_xs()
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
                                action_button(
                                    format!("undo-item-{}-{}", s_idx, i_idx),
                                    "Undo Item",
                                    p.bg_surface,
                                    p.success,
                                    p.border,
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

            sessions_list = sessions_list.child(
                section_card(p)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_sm().font_weight(FontWeight::BOLD).child(
                                        format!(
                                            "Session {} ({})",
                                            session.session_id, session.started_at
                                        ),
                                    ))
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
                                    action_button(
                                        format!("undo-sess-{}", s_idx),
                                        "1-Click Undo Session",
                                        p.accent_soft,
                                        p.success,
                                        p.border_strong,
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
        .gap(px(14.0))
        .child(
            section_card(p).child(div().text_sm().text_color(p.text_secondary).child(format!(
                "Journal records {} sessions. Last restorable batch: {} items ({}).",
                h.total_sessions,
                h.last_restorable_item_count,
                format_bytes(h.last_restorable_bytes)
            ))),
        )
        .child(sessions_list)
}

fn render_settings(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let st = &app.snapshot.settings;
    let ai = &app.snapshot.ai_config;
    let ai_enabled = ai.enabled;
    let ai_provider = ai.provider;

    let providers = [
        (LlmProvider::Ollama, "Ollama (Local)"),
        (LlmProvider::OpenaiCompatible, "OpenAI-Compatible"),
        (LlmProvider::Gemini, "Google Gemini"),
        (LlmProvider::Claude, "Anthropic Claude"),
    ];

    let mut provider_row = div().flex().flex_row().flex_wrap().gap(px(8.0));
    for (idx, (prov, label)) in providers.iter().enumerate() {
        let active = ai.provider == *prov;
        let prov_val = *prov;
        provider_row = provider_row.child(
            action_button(
                format!("ai-prov-{}", idx),
                *label,
                if active {
                    p.accent_soft
                } else {
                    p.bg_surface_alt
                },
                if active { p.accent } else { p.text_secondary },
                if active { p.border_strong } else { p.border },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update_ai_advisor(ai_enabled, prov_val, cx);
            })),
        );
    }

    let mut preview_box = div().flex().flex_col().gap(px(4.0));
    if let Some(prev) = &app.ai_metadata_preview {
        preview_box = preview_box
            .child(div().text_xs().text_color(p.success).child(format!(
                "Metadata-only payload preview ({} items, zero file contents):",
                prev.items.len()
            )))
            .children(prev.items.iter().take(6).map(|it| {
                div().text_xs().text_color(p.text_muted).child(format!(
                    "• {} ({}, {} days old)",
                    it.name,
                    format_bytes(it.size_bytes),
                    it.age_days.unwrap_or(0)
                ))
            }));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            section_card(p)
                .child(div().text_base().font_weight(FontWeight::BOLD).child("Accessibility & Safety Preferences"))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(div().text_sm().child(format!("UI Font Scale: {}%", st.font_scale)))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(
                                    action_button("font-dec", "-10%", p.bg_surface_alt, p.text_primary, p.border)
                                        .on_click(cx.listener(|this, _, _, cx| this.adjust_font_scale(-10, cx))),
                                )
                                .child(
                                    action_button("font-inc", "+10%", p.bg_surface_alt, p.text_primary, p.border)
                                        .on_click(cx.listener(|this, _, _, cx| this.adjust_font_scale(10, cx))),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(div().text_sm().child(format!(
                            "Reduced Motion: {}",
                            if st.reduced_motion { "ON" } else { "OFF" }
                        )))
                        .child(
                            action_button("toggle-rm", "Toggle Reduced Motion", p.bg_surface_alt, p.text_primary, p.border)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_reduced_motion(cx))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(div().text_sm().child(format!(
                            "Read-Only Tray Growth Alerts: {} ({} GB threshold / {}h)",
                            if st.tray_alerts_enabled { "ON" } else { "OFF" },
                            st.tray_alert_threshold_gb,
                            st.tray_alert_interval_hours
                        )))
                        .child(
                            action_button("toggle-tray", "Toggle Tray Alerts", p.bg_surface_alt, p.text_primary, p.border)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_tray_alerts(cx))),
                        ),
                )
                .child(div().text_xs().text_color(p.text_muted).child(format!(
                    "Exclusions configured: {} · Min project age: {} days · Danger Mode: {}",
                    st.exclusions.len(),
                    st.min_project_age_days,
                    if st.danger_mode_enabled {
                        "Enabled"
                    } else {
                        "Locked OFF (Recycle Bin only)"
                    }
                ))),
        )
        .child(
            section_card(p)
                .child(div().text_base().font_weight(FontWeight::BOLD).child("Optional BYO-LLM AI Advisor (Read-Only)"))
                .child(div().text_xs().text_color(p.text_muted).child(
                    "Strictly opt-in and disabled by default. API keys are encrypted with Windows DPAPI and never written to settings.json.",
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(div().text_sm().child(format!(
                            "Status: {} · Endpoint: {} · Model: {}",
                            if ai.enabled { "Enabled" } else { "Disabled (Default)" },
                            ai.endpoint,
                            ai.model
                        )))
                        .child(
                            action_button(
                                "toggle-ai",
                                if ai.enabled { "Disable AI Advisor" } else { "Enable AI Advisor" },
                                p.bg_surface_alt,
                                p.text_primary,
                                p.border,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.update_ai_advisor(!ai_enabled, ai_provider, cx);
                            })),
                        ),
                )
                .child(provider_row)
                .child(
                    action_button(
                        "build-ai-preview",
                        "Preview Exact Metadata Payload (Local Only)",
                        p.accent_soft,
                        p.accent,
                        p.border_strong,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.build_ai_preview(cx))),
                )
                .child(preview_box),
        )
}

pub fn render_dry_run_modal(
    preview: RecyclePreview,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let can_confirm = preview.allowed_count > 0;
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .bg(gpui::rgba(0x000000aa))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .w(px(620.0))
                .p(px(20.0))
                .rounded(px(10.0))
                .bg(p.bg_surface)
                .border_2()
                .border_color(p.border_strong)
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.accent)
                        .child(format!("Dry-Run Safety Preview — {}", preview.source_label)),
                )
                .child(div().text_sm().text_color(p.text_secondary).child(format!(
                    "Eligible for Recycle Bin: {} item(s) ({}) · Blocked by safety rules: {}",
                    preview.allowed_count,
                    format_bytes(preview.total_bytes),
                    preview.blocked_count
                )))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .p(px(10.0))
                        .rounded(px(6.0))
                        .bg(p.bg_surface_alt)
                        .children(preview.preview_paths.iter().map(|path| {
                            div().text_xs().text_color(p.text_primary).child(format!("• {}", path))
                        }))
                        .children(preview.blocked_reasons.iter().map(|reason| {
                            div().text_xs().text_color(p.danger).child(format!("BLOCKED: {}", reason))
                        })),
                )
                .child(div().text_xs().text_color(p.text_muted).child(
                    "Files are moved to the Windows Recycle Bin (never permanently deleted) and logged in journal.jsonl for 1-click Undo.",
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(10.0))
                        .child(
                            action_button("modal-cancel", "Cancel (Esc)", p.bg_surface_alt, p.text_primary, p.border)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pending_preview = None;
                                    cx.notify();
                                })),
                        )
                        .when(can_confirm, |el| {
                            el.child(
                                action_button(
                                    "modal-confirm",
                                    "Confirm Move to Recycle Bin",
                                    p.accent_soft,
                                    p.success,
                                    p.border_strong,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.confirm_pending_recycle(cx);
                                })),
                            )
                        }),
                ),
        )
}
