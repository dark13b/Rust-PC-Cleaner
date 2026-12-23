use super::primitives::{
    danger_button, finite_clamp_f32, finite_clamp_f64, ltr_isolate, pill_badge, primary_button,
    rtl_row, score_color, secondary_button, subtle_button, tab_pill, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt, Lang};
use crate::nav::NavTab;
use crate::theme::{
    format_gb, selection_pill, ThemePalette, ADDRESS_BAR_H, RADIUS, RADIUS_SM, SIDEBAR_W,
    STATUS_BAR_H, TITLEBAR_H,
};
use gpui::{
    div, prelude::*, px, rgb, Context, Div, FontWeight, SharedString, Window, WindowControlArea,
};

/// RustyFiles-inspired frameless Windows 11 Fluent titlebar:
/// sidebar toggle, interactive multi-tab strip with `+`, draggable caption spacer,
/// and native-hit-tested Windows 11 caption controls (`—`, `□`, `×`).
pub fn render_titlebar(
    app: &AtlasDesktopApp,
    window: &Window,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let can_close_tabs = app.open_tabs.len() > 1;
    let is_maximized = window.is_maximized();

    let sidebar_btn = div()
        .id("titlebar-toggle-sidebar")
        .flex()
        .items_center()
        .justify_center()
        .w(px(30.0))
        .h(px(28.0))
        .rounded(RADIUS_SM)
        .text_size(p.text_sm_px())
        .text_color(if app.sidebar_collapsed {
            p.text_muted
        } else {
            p.text_primary
        })
        .cursor_pointer()
        .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
        .child("◧");

    let mut tabs_row = rtl_row(is_rtl)
        .items_center()
        .gap(px(4.0))
        .min_w_0()
        .overflow_hidden();

    for &tab in &app.open_tabs {
        let active = app.active_tab == tab;
        let label = tab.label_for(lang, app.advanced_mode);
        let tab_bg = if active {
            p.bg_tab_active
        } else {
            p.bg_topbar
        };
        let tab_border = if active {
            if p.high_contrast {
                p.border_strong
            } else {
                p.border
            }
        } else {
            p.bg_topbar
        };

        let mut tab_el = div()
            .id(SharedString::from(format!("ws-tab-{tab:?}")))
            .flex()
            .when(is_rtl, |d| d.flex_row_reverse())
            .when(!is_rtl, |d| d.flex_row())
            .flex_shrink()
            .min_w(px(72.0))
            .max_w(px(164.0))
            .items_center()
            .gap(px(7.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded(RADIUS)
            .bg(tab_bg)
            .border_1()
            .border_color(tab_border)
            .text_size(p.text_xs_px())
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if active {
                p.text_primary
            } else {
                p.text_secondary
            })
            .cursor_pointer()
            .hover(move |s| {
                if active {
                    s
                } else {
                    s.bg(p.bg_hover).text_color(p.text_primary)
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_tab(tab, cx);
            }))
            .child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(if active { p.accent } else { p.text_muted })
                    .child(tab.icon_glyph()),
            )
            .child(
                div()
                    .max_w(px(140.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(label),
            );

        if can_close_tabs {
            tab_el = tab_el.child(
                div()
                    .id(SharedString::from(format!("ws-tab-close-{tab:?}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(4.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_workspace_tab(tab, cx);
                    }))
                    .child("×"),
            );
        }

        tabs_row = tabs_row.child(tab_el);
    }

    let add_tab_btn = div()
        .id("titlebar-new-tab")
        .flex()
        .items_center()
        .justify_center()
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(999.0))
        .bg(p.bg_address)
        .border_1()
        .border_color(p.border)
        .text_size(p.text_sm_px())
        .text_color(p.text_secondary)
        .cursor_pointer()
        .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
        .on_click(cx.listener(|this, _, _, cx| this.open_new_tab(cx)))
        .child("+");

    let drag_spacer = div()
        .flex_1()
        .h_full()
        .min_w(px(32.0))
        .window_control_area(WindowControlArea::Drag);

    let close_hover_bg = rgb(0xc42b1c);
    let close_hover_fg = rgb(0xffffff);

    let window_controls = div()
        .flex()
        .flex_row()
        .items_center()
        .h_full()
        .child(
            div()
                .id("win-ctrl-min")
                .window_control_area(WindowControlArea::Min)
                .flex()
                .items_center()
                .justify_center()
                .w(px(44.0))
                .h_full()
                .text_size(p.text_xs_px())
                .text_color(p.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
                .on_click(|_, window, _| window.minimize_window())
                .child("—"),
        )
        .child(
            div()
                .id("win-ctrl-max")
                .window_control_area(WindowControlArea::Max)
                .flex()
                .items_center()
                .justify_center()
                .w(px(44.0))
                .h_full()
                .text_size(p.text_xs_px())
                .text_color(p.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
                .on_click(|_, window, _| window.zoom_window())
                .child(if is_maximized { "❐" } else { "□" }),
        )
        .child(
            div()
                .id("win-ctrl-close")
                .window_control_area(WindowControlArea::Close)
                .flex()
                .items_center()
                .justify_center()
                .w(px(44.0))
                .h_full()
                .text_size(p.text_sm_px())
                .text_color(p.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(close_hover_bg).text_color(close_hover_fg))
                .on_click(|_, window, cx| {
                    window.remove_window();
                    cx.quit();
                })
                .child("×"),
        );

    rtl_row(is_rtl)
        .w_full()
        .h(TITLEBAR_H)
        .when(!is_rtl, |d| d.pl(px(10.0)))
        .when(is_rtl, |d| d.pr(px(10.0)))
        .items_center()
        .gap(px(6.0))
        .bg(p.bg_topbar)
        .child(sidebar_btn)
        .child(tabs_row)
        .child(add_tab_btn)
        .child(drag_spacer)
        .child(window_controls)
}

/// RustyFiles-inspired slim translucent Fluent sidebar:
/// clean grouped navigation with left-edge 3px accent `selection_pill`,
/// compact Simple/Advanced toggle & drive meter, and Settings pinned at the bottom.
pub fn render_sidebar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let visible = NavTab::visible_tabs(app.advanced_mode);

    let mut nav_list = div()
        .id("sidebar-nav-scroll")
        .flex()
        .flex_col()
        .flex_1()
        .overflow_y_scroll()
        .gap(px(2.0))
        .px(px(10.0))
        .py(px(6.0));
    let mut last_group: Option<&str> = None;

    for &tab in visible {
        // In Advanced Mode, Settings is pinned at the bottom of the sidebar like RustyFiles.
        if app.advanced_mode && tab == NavTab::Settings {
            continue;
        }
        if app.advanced_mode {
            let group = tab.section_group_for(lang);
            if last_group != Some(group) {
                if last_group.is_some() {
                    nav_list = nav_list.child(div().h(px(6.0)));
                }
                nav_list = nav_list.child(
                    div()
                        .px(px(10.0))
                        .py(px(3.0))
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child(group),
                );
                last_group = Some(group);
            }
        }

        nav_list = nav_list.child(render_sidebar_nav_row(app, tab, p, cx));
    }

    let c_drive = app
        .snapshot
        .drives
        .iter()
        .find(|d| d.root.to_uppercase().starts_with('C'))
        .or_else(|| app.snapshot.drives.first());
    let c_used_pct = c_drive
        .map(|d| finite_clamp_f64(d.used_pct, 0.0, 100.0))
        .unwrap_or(0.0);
    let c_root = c_drive
        .map(|d| d.root.clone())
        .unwrap_or_else(|| "C:\\".to_string());
    let score = app.snapshot.summary.overall_score;

    let mode_toggle = div()
        .mx(px(10.0))
        .mb(px(6.0))
        .p(px(2.0))
        .rounded(RADIUS)
        .bg(p.bg_address)
        .border_1()
        .border_color(p.border)
        .child(
            rtl_row(is_rtl)
                .gap(px(2.0))
                .child(
                    tab_pill(
                        "mode-simple",
                        t(lang, "app.modeSimple"),
                        !app.advanced_mode,
                        p,
                    )
                    .flex_1()
                    .text_center()
                    .on_click(cx.listener(|this, _, _, cx| this.set_advanced_mode(false, cx))),
                )
                .child(
                    tab_pill(
                        "mode-advanced",
                        t(lang, "app.modeAdvanced"),
                        app.advanced_mode,
                        p,
                    )
                    .flex_1()
                    .text_center()
                    .on_click(cx.listener(|this, _, _, cx| this.set_advanced_mode(true, cx))),
                ),
        );

    let bar_col = if c_used_pct >= 90.0 {
        p.danger
    } else if c_used_pct >= 75.0 {
        p.warning
    } else {
        p.accent
    };

    let companion_card = div()
        .mx(px(10.0))
        .mb(px(8.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(RADIUS)
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded(px(999.0))
                                .bg(score_color(score, p)),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child(t(lang, "app.companionTitle")),
                        ),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent_text)
                        .child(ltr_isolate(format!("{score:.0}/100"))),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(4.0))
                .rounded(px(999.0))
                .bg(p.track_bg)
                .overflow_hidden()
                .child(
                    div()
                        .w(gpui::relative(finite_clamp_f32(
                            c_used_pct as f32 / 100.0,
                            0.02,
                            1.0,
                        )))
                        .h_full()
                        .rounded(px(999.0))
                        .bg(bar_col),
                ),
        )
        .child(
            rtl_row(is_rtl)
                .justify_between()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(ltr_isolate(format!("{c_root} {c_used_pct:.0}%")))
                .child(ltr_isolate(format!(
                    "{}: {}",
                    t(lang, "common.safe"),
                    format_gb(app.snapshot.summary.low_risk_recoverable_gb)
                ))),
        );

    let settings_footer = div()
        .px(px(10.0))
        .py(px(8.0))
        .border_t_1()
        .border_color(p.border_subtle)
        .child(render_sidebar_nav_row(app, NavTab::Settings, p, cx));

    div()
        .flex()
        .flex_col()
        .justify_between()
        .w(SIDEBAR_W)
        .h_full()
        .bg(p.bg_sidebar)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(nav_list),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(mode_toggle)
                .child(companion_card)
                .child(settings_footer),
        )
}

fn render_sidebar_nav_row(
    app: &AtlasDesktopApp,
    tab: NavTab,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> gpui::Stateful<Div> {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let active = if !app.advanced_mode && tab == NavTab::Settings {
        app.active_tab == NavTab::History && app.history_sub_tab == 2
    } else if !app.advanced_mode && tab == NavTab::History {
        app.active_tab == NavTab::History && app.history_sub_tab != 2
    } else {
        app.active_tab == tab
    };
    let bg = if active {
        p.bg_selection
    } else {
        p.bg_sidebar
    };
    let fg = if active {
        p.text_primary
    } else {
        p.text_secondary
    };
    let border = if active {
        if p.high_contrast {
            p.border_strong
        } else {
            p.border
        }
    } else {
        p.bg_sidebar
    };
    let icon_color = if active { p.accent } else { p.text_muted };
    let label = if !app.advanced_mode && tab == NavTab::Settings {
        t(lang, "nav.settings")
    } else {
        tab.label_for(lang, app.advanced_mode)
    };

    div()
        .id(SharedString::from(format!("nav-{tab:?}")))
        .relative()
        .flex()
        .when(is_rtl, |d| d.flex_row_reverse())
        .when(!is_rtl, |d| d.flex_row())
        .items_center()
        .justify_between()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(RADIUS)
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| {
            if active {
                s
            } else {
                s.bg(p.bg_hover).text_color(p.text_primary)
            }
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.set_tab(tab, cx);
        }))
        .when(active, |el| el.child(selection_pill(p)))
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(9.0))
                .min_w_0()
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(icon_color)
                        .child(tab.icon_glyph()),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(p.text_sm_px())
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .child(label),
                ),
        )
}

/// RustyFiles-inspired Navigation & Breadcrumb / Address bar:
/// `←` `→` `↑` `↻` navigation buttons, full-width breadcrumb pill (`ATLAS › Section › Drive › Folder`)
/// with inline `⌘ Ctrl+K` command/search button, and compact utility controls on the right.
pub fn render_topbar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let is_busy = app.busy_label.is_some();
    let is_cancellable_scan = app.active_scan_cancellable;
    let can_back = app.can_go_back();
    let can_fwd = app.can_go_forward();
    let can_up = app.active_tab == NavTab::Storage && app.storage_drill_path.is_some();

    let drive_label = match &app.focused_drive {
        Some(drv) => drv.clone(),
        None => t(lang, "app.allDrives").to_string(),
    };
    let dark_icon = if p.is_dark && !p.high_contrast {
        "☀"
    } else {
        "☾"
    };
    let hc_label = if app.high_contrast {
        t(lang, "topbar.highContrastOn")
    } else {
        "◐"
    };

    let nav_btn = |id: &'static str, glyph: &'static str, enabled: bool| {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(RADIUS_SM)
            .text_size(p.text_sm_px())
            .text_color(if enabled {
                p.text_primary
            } else {
                p.text_muted
            })
            .when(enabled, |d| {
                d.cursor_pointer().hover(move |s| s.bg(p.bg_hover))
            })
            .child(glyph)
    };

    let nav_cluster = rtl_row(is_rtl)
        .items_center()
        .gap(px(2.0))
        .child(
            nav_btn("nav-btn-back", "←", can_back)
                .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
        )
        .child(
            nav_btn("nav-btn-fwd", "→", can_fwd)
                .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
        )
        .child(nav_btn("nav-btn-up", "↑", can_up).on_click(cx.listener(|this, _, _, cx| {
            if this.active_tab == NavTab::Storage {
                this.drill_storage_up(cx);
            }
        })))
        .child(
            nav_btn("nav-btn-refresh", "↻", true)
                .on_click(cx.listener(|this, _, _, cx| this.reload_snapshot(cx))),
        );

    let drill_segment = app.storage_drill_path.clone();
    let breadcrumb_pill = div()
        .id("address-breadcrumb-bar")
        .flex()
        .when(is_rtl, |d| d.flex_row_reverse())
        .when(!is_rtl, |d| d.flex_row())
        .flex_1()
        .min_w(px(220.0))
        .h(px(32.0))
        .px(px(10.0))
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .rounded(RADIUS)
        .bg(p.bg_address)
        .border_1()
        .border_color(if p.high_contrast {
            p.border
        } else {
            p.border_input
        })
        .hover(move |s| s.border_color(p.border_hover))
        .cursor_pointer()
        .on_click(cx.listener(|this, _, window, cx| {
            this.open_command_palette(window, cx);
        }))
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .overflow_hidden()
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.accent)
                        .child("✦"),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(t(lang, "app.brandTitle")),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child("›"),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .whitespace_nowrap()
                        .child(app.active_tab.label_for(lang, app.advanced_mode)),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child("›"),
                )
                .child(
                    div()
                        .id("topbar-drive-focus-pill")
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .text_size(p.text_xs_px())
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_tab(NavTab::Storage, cx);
                        }))
                        .child(drive_label),
                )
                .when_some(drill_segment, |row, path| {
                    row.child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child("›"),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_primary)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(ltr_isolate(path)),
                    )
                }),
        )
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(p.bg_hover)
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child("Ctrl+K"),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_secondary)
                        .child("⌕"),
                ),
        );

    let icon_ctrl = |id: &'static str, text: String| {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(RADIUS_SM)
            .text_size(p.text_xs_px())
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
            .child(text)
    };

    let right_cluster = rtl_row(is_rtl)
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0()
        .child(
            icon_ctrl("btn-dark-toggle", dark_icon.to_string())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_dark_mode(cx))),
        )
        .child(
            icon_ctrl("btn-hc", hc_label.to_string())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_high_contrast(cx))),
        )
        .child(
            icon_ctrl(
                "btn-lang-menu",
                format!("🌐 {}", lang.code().to_uppercase()),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.lang_menu_open = !this.lang_menu_open;
                cx.notify();
            })),
        )
        .when(is_cancellable_scan, |el| {
            el.child(
                subtle_button(
                    "btn-cancel-scan",
                    t(lang, "topbar.cancelScan"),
                    BadgeTone::Coral,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| this.cancel_active_scan(cx))),
            )
        })
        .child(
            primary_button(
                "btn-scan",
                if is_busy {
                    t(lang, "topbar.scanning")
                } else {
                    t(lang, "topbar.refreshAudit")
                },
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.trigger_storage_scan(cx))),
        );

    rtl_row(is_rtl)
        .w_full()
        .h(ADDRESS_BAR_H)
        .px(px(10.0))
        .pb(px(4.0))
        .items_center()
        .gap(px(8.0))
        .bg(p.bg_topbar)
        .child(nav_cluster)
        .child(breadcrumb_pill)
        .child(right_cluster)
}

/// Compact RustyFiles-style 28px bottom status bar inside the content pane.
pub fn render_status_bar(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let conn_label = if app.snapshot.server_connected {
        t(lang, "app.apiLive")
    } else {
        t(lang, "app.dryRunGuarded")
    };
    let conn_dot = if app.snapshot.server_connected {
        p.success
    } else {
        p.accent
    };
    let priv_label = if app.snapshot.summary.admin_elevated {
        t(lang, "topbar.privilegeAdmin")
    } else {
        t(lang, "topbar.privilegeStandard")
    };

    let left_summary = match app.active_tab {
        NavTab::Duplicates => format!(
            "{} groups · {} recoverable",
            app.snapshot.duplicate_groups.len(),
            format_gb(app.snapshot.summary.low_risk_recoverable_gb)
        ),
        NavTab::Files => format!(
            "{} files indexed · {} drives",
            app.snapshot.largest_files.len(),
            app.snapshot.drives.len()
        ),
        NavTab::Forgotten => format!(
            "{} forgotten items · {} drives",
            app.snapshot.forgotten.large_forgotten_files.len(),
            app.snapshot.drives.len()
        ),
        _ => format!(
            "{} drives · {}: {}",
            app.snapshot.drives.len(),
            t(lang, "common.safe"),
            format_gb(app.snapshot.summary.low_risk_recoverable_gb)
        ),
    };

    rtl_row(is_rtl)
        .w_full()
        .h(STATUS_BAR_H)
        .px(px(16.0))
        .items_center()
        .justify_between()
        .bg(p.bg_status_bar)
        .border_t_1()
        .border_color(p.border_subtle)
        .text_size(p.text_xs_px())
        .text_color(p.text_muted)
        .child(div().child(ltr_isolate(left_summary)))
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(12.0))
                .child(div().child(app.snapshot.summary.machine_name.clone()))
                .child(div().child(priv_label))
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(5.0))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded(px(999.0)).bg(conn_dot))
                        .child(div().child(t(lang, "app.localOnly")))
                        .child(div().text_color(p.accent_text).child(conn_label)),
                ),
        )
}

/// Floating 8-language selector popover anchored below the address bar language button,
/// wrapped in a click-outside transparent backdrop so clicking anywhere dismisses it.
pub fn render_language_popover(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<gpui::Stateful<Div>> {
    if !app.lang_menu_open {
        return None;
    }
    let is_rtl = app.lang.is_rtl();
    let mut menu = div()
        .id("lang-popover-card")
        .on_click(|_, _, cx| {
            cx.stop_propagation();
        })
        .flex()
        .flex_col()
        .gap(px(2.0))
        .w(px(210.0))
        .p(px(6.0))
        .rounded(RADIUS)
        .bg(p.bg_surface)
        .border_color(p.border_strong)
        .shadow(p.modal_shadows());

    for l in Lang::ALL {
        let active = app.lang == l;
        menu = menu.child(
            div()
                .id(SharedString::from(format!("lang-opt-{}", l.code())))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(RADIUS_SM)
                .bg(if active { p.bg_selection } else { p.bg_surface })
                .text_size(p.text_xs_px())
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    p.accent_text
                } else {
                    p.text_primary
                })
                .cursor_pointer()
                .hover(move |s| s.bg(p.bg_hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lang_menu_open = false;
                    this.set_lang(l, cx);
                }))
                .child(format!(
                    "{}{}",
                    l.label(),
                    if l.is_rtl() { " · RTL" } else { "" }
                ))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(l.code().to_uppercase()),
                ),
        );
    }

    let styled = if p.high_contrast {
        menu.border_2()
    } else {
        menu.border_1()
    };
    let anchor = div().absolute().top(px(86.0)).child(styled);
    let positioned = if is_rtl {
        anchor.left(px(140.0))
    } else {
        anchor.right(px(140.0))
    };
    Some(
        div()
            .id("lang-popover-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_click(cx.listener(|this, _, _, cx| {
                this.lang_menu_open = false;
                cx.notify();
            }))
            .child(positioned),
    )
}

/// Live scan progress bar rendered inline beneath the topbar only while an operation is running.
/// Standard notifications render as floating `ToastOverlay` in `app.rs`.
pub fn render_status_banners(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let mut wrap = div().flex().flex_col();
    let lang = app.lang;

    if let Some(busy) = &app.busy_label {
        let log_tail = app.scan_live_log.clone();
        wrap = wrap.child(
            rtl_row(lang.is_rtl())
                .mx(px(20.0))
                .mt(px(10.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(RADIUS)
                .bg(p.accent_soft)
                .border_1()
                .border_color(p.border_strong)
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.accent_text)
                                .child(busy.clone()),
                        )
                        .when_some(log_tail, |el, line| {
                            el.child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_muted)
                                    .child(line),
                            )
                        }),
                )
                .when(app.active_scan_cancellable, |el| {
                    el.child(
                        subtle_button(
                            "banner-cancel-scan",
                            t(lang, "topbar.cancelScan"),
                            BadgeTone::Coral,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_active_scan(cx))),
                    )
                }),
        );
    }

    wrap
}

/// Always-visible sticky bottom action bar rendered outside the scroll container
/// whenever 1+ items are selected on Storage, Duplicates, Cleaners, Files, or Forgotten.
pub fn render_selection_action_bar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<Div> {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let (count, summary_line, tab) = match app.active_tab {
        NavTab::Storage => {
            let n = app.selected_storage_paths.len();
            if n == 0 {
                return None;
            }
            (
                n,
                t_fmt(
                    lang,
                    "selection.storageSummary",
                    &[("count", n.to_string())],
                ),
                NavTab::Storage,
            )
        }
        NavTab::Duplicates => {
            let (exact_n, exact_groups) = app.total_selected_duplicates();
            let perc_n: usize = app
                .selected_perceptual_paths
                .values()
                .map(std::collections::HashSet::len)
                .sum();
            let perc_groups = app
                .selected_perceptual_paths
                .values()
                .filter(|s| !s.is_empty())
                .count();
            let n = exact_n + perc_n;
            let groups = exact_groups + perc_groups;
            if n == 0 {
                return None;
            }
            (
                n,
                t_fmt(
                    lang,
                    "selection.duplicatesSummary",
                    &[("count", n.to_string()), ("groups", groups.to_string())],
                ),
                NavTab::Duplicates,
            )
        }
        NavTab::Cleaners => {
            let n = app.selected_cleaner_paths.len();
            if n == 0 {
                return None;
            }
            (
                n,
                t_fmt(
                    lang,
                    "selection.cleanersSummary",
                    &[("count", n.to_string())],
                ),
                NavTab::Cleaners,
            )
        }
        NavTab::Files => {
            let n = app.selected_file_paths.len();
            if n == 0 {
                return None;
            }
            (
                n,
                t_fmt(lang, "selection.filesSummary", &[("count", n.to_string())]),
                NavTab::Files,
            )
        }
        NavTab::Forgotten => {
            let n = app.selected_forgotten_paths.len();
            if n == 0 {
                return None;
            }
            (
                n,
                t_fmt(
                    lang,
                    "selection.forgottenSummary",
                    &[("count", n.to_string())],
                ),
                NavTab::Forgotten,
            )
        }
        NavTab::AppsStartup => {
            let n = app.selected_leftover_paths.len();
            if n == 0 {
                return None;
            }
            (
                n,
                t_fmt(lang, "common.items", &[("count", n.to_string())]),
                NavTab::AppsStartup,
            )
        }
        _ => return None,
    };

    let bar = rtl_row(is_rtl)
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(20.0))
        .py(px(10.0))
        .bg(p.bg_surface)
        .border_color(p.border_strong)
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(pill_badge(
                    t_fmt(lang, "common.selected", &[("count", count.to_string())]),
                    BadgeTone::Coral,
                    p,
                ))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(summary_line),
                ),
        )
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(8.0))
                .child(
                    secondary_button("sticky-clear-selection", t(lang, "common.clear"), p)
                        .on_click(cx.listener(move |this, _, _, cx| match tab {
                            NavTab::Storage => this.clear_storage_selection(cx),
                            NavTab::Duplicates => this.clear_duplicate_selections(cx),
                            NavTab::Cleaners => this.clear_cleaner_selection(cx),
                            NavTab::Files => {
                                this.selected_file_paths.clear();
                                cx.notify();
                            }
                            NavTab::Forgotten => {
                                this.selected_forgotten_paths.clear();
                                cx.notify();
                            }
                            NavTab::AppsStartup => {
                                this.selected_leftover_paths.clear();
                                cx.notify();
                            }
                            _ => {}
                        })),
                )
                .child(
                    danger_button(
                        "sticky-preview-recycle",
                        t_fmt(
                            lang,
                            "common.previewRecycle",
                            &[("count", count.to_string())],
                        ),
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| match tab {
                        NavTab::Storage => {
                            let paths: Vec<String> =
                                this.selected_storage_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "Storage Selection", cx);
                        }
                        NavTab::Duplicates => {
                            this.open_all_duplicates_dry_run(cx);
                        }
                        NavTab::Cleaners => {
                            let paths: Vec<String> =
                                this.selected_cleaner_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "Cleaners Selection", cx);
                        }
                        NavTab::Files => {
                            let paths: Vec<String> =
                                this.selected_file_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "File Intelligence", cx);
                        }
                        NavTab::Forgotten => {
                            let paths: Vec<String> =
                                this.selected_forgotten_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "Forgotten Files", cx);
                        }
                        NavTab::AppsStartup => {
                            let paths: Vec<String> =
                                this.selected_leftover_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "App Leftovers", cx);
                        }
                        _ => {}
                    })),
                ),
        );

    Some(if p.high_contrast {
        bar.border_t_2()
    } else {
        bar.border_t_1()
    })
}
