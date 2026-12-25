use super::primitives::{
    danger_button, disabled_button, finite_clamp_f32, finite_clamp_f64, focus_ring, ltr_isolate,
    pill_badge, pressed_neutral_bg, primary_button, rtl_row, score_color, secondary_button,
    subtle_button, tab_pill, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt, Lang};
use crate::nav::{clear_chrome_focus, current_chrome_focus, ChromeFocusTarget, NavTab};
use crate::theme::{concentric_radius, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};

pub fn render_sidebar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let visible = NavTab::visible_tabs(app.advanced_mode);
    let chrome_focus = current_chrome_focus();
    let pressed_bg = pressed_neutral_bg(p);

    let mut nav_list = div()
        .id("sidebar-nav-scroll")
        .flex()
        .flex_col()
        .flex_1()
        .overflow_y_scroll()
        .gap(px(4.0))
        .px(px(12.0))
        .py(px(12.0));
    let mut last_group: Option<&str> = None;

    for &tab in visible {
        if app.advanced_mode {
            let group = tab.section_group_for(lang);
            if last_group != Some(group) {
                if last_group.is_some() {
                    nav_list = nav_list.child(div().h(px(6.0)));
                }
                nav_list = nav_list.child(
                    div()
                        .px(px(10.0))
                        .py(px(4.0))
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_muted)
                        .child(group),
                );
                last_group = Some(group);
            }
        }

        let active = app.active_tab == tab;
        let bg = if active { p.accent_soft } else { p.bg_sidebar };
        let fg = if active {
            p.accent_text
        } else {
            p.text_secondary
        };
        let border = if active {
            p.border_strong
        } else {
            p.bg_sidebar
        };
        let icon_color = if active { p.accent } else { p.text_muted };
        let shortcut = tab.shortcut();
        let is_kbd_focused = chrome_focus == Some(ChromeFocusTarget::NavTab(tab));

        let nav_item = div()
            .id(SharedString::from(format!("nav-{tab:?}")))
            .flex()
            .when(is_rtl, |d| d.flex_row_reverse())
            .when(!is_rtl, |d| d.flex_row())
            .items_center()
            .justify_between()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(concentric_radius(16.0, 4.0))
            .bg(bg)
            .border_1()
            .border_color(if active && p.high_contrast {
                p.accent
            } else {
                border
            })
            .when(active, |el| el.shadow(p.active_pill_shadows()))
            .text_color(fg)
            .cursor_pointer()
            .hover(move |s| {
                if active {
                    s.border_color(p.accent)
                } else {
                    s.bg(p.bg_hover).text_color(p.text_primary)
                }
            })
            .active(move |s| s.bg(pressed_bg).border_color(p.border_strong))
            .on_click(cx.listener(move |this, _, _, cx| {
                clear_chrome_focus();
                this.set_tab(tab, cx);
            }))
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .gap(px(9.0))
                    .child(div().w(px(3.0)).h(px(18.0)).rounded(px(999.0)).bg(if active {
                        p.accent
                    } else {
                        p.bg_sidebar
                    }))
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(icon_color)
                            .child(tab.icon_glyph()),
                    )
                    .child(
                        div()
                            .text_size(p.text_sm_px())
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .child(tab.label_for(lang, app.advanced_mode)),
                    ),
            )
            .when(!shortcut.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(shortcut),
                )
            });

        nav_list = nav_list.child(focus_ring(nav_item, is_kbd_focused, p));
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
        .mx(px(12.0))
        .mb(px(8.0))
        .p(px(3.0))
        .rounded(px(13.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .child(
            rtl_row(is_rtl)
                .gap(px(3.0))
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
        .mx(px(12.0))
        .mb(px(10.0))
        .p(px(12.0))
        .rounded(px(16.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .flex()
        .flex_col()
        .gap(px(7.0))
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
                                .w(px(8.0))
                                .h(px(8.0))
                                .rounded(px(999.0))
                                .bg(score_color(score, p)),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(t(lang, "app.companionTitle")),
                        ),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.accent_text)
                        .child(ltr_isolate(format!("{score:.0}/100"))),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(6.0))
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

    let sidebar = div()
        .flex()
        .flex_col()
        .justify_between()
        .w(px(256.0))
        .h_full()
        .bg(p.bg_sidebar)
        .border_color(p.border)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(10.0))
                        .px(px(20.0))
                        .py(px(16.0))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(36.0))
                                .rounded(px(12.0))
                                .bg(p.brand_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(p.text_card_title_px())
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_color(p.brand_fg)
                                .child("✦"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(p.text_card_title_px())
                                        .font_weight(FontWeight::EXTRA_BOLD)
                                        .text_color(p.text_primary)
                                        .child(t(lang, "app.brandTitle")),
                                )
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child(t(lang, "app.brandSub")),
                                ),
                        ),
                )
                .child(nav_list),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(mode_toggle)
                .child(companion_card)
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .justify_between()
                        .px(px(16.0))
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(p.border_subtle)
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(6.0))
                                .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(conn_dot))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child(t(lang, "app.localOnly")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.accent_text)
                                .child(conn_label),
                        ),
                ),
        );

    if is_rtl {
        if p.high_contrast {
            sidebar.border_l_2()
        } else {
            sidebar.border_l_1()
        }
    } else if p.high_contrast {
        sidebar.border_r_2()
    } else {
        sidebar.border_r_1()
    }
}

pub fn render_topbar(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let is_busy = app.busy_label.is_some();
    let is_cancellable_scan = app.active_scan_cancellable;
    let chrome_focus = current_chrome_focus();
    let drive_chevron = if is_rtl { "‹" } else { "›" };

    let drive_label = match &app.focused_drive {
        Some(drv) => t_fmt(lang, "app.driveFocus", &[("drive", drv.clone())]),
        None => t(lang, "app.allDrives").to_string(),
    };
    let dark_label = if p.is_dark && !p.high_contrast {
        format!("☀ {}", t(lang, "topbar.light"))
    } else {
        format!("☾ {}", t(lang, "topbar.dark"))
    };
    let hc_label = if app.high_contrast {
        t(lang, "topbar.highContrastOn")
    } else {
        t(lang, "topbar.highContrast")
    };
    let priv_label = if app.snapshot.summary.admin_elevated {
        t(lang, "topbar.privilegeAdmin")
    } else {
        t(lang, "topbar.privilegeStandard")
    };
    let priv_tone = if app.snapshot.summary.admin_elevated {
        BadgeTone::Green
    } else {
        BadgeTone::Neutral
    };

    let bar = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(20.0))
        .py(px(10.0))
        .bg(p.bg_topbar)
        .border_color(p.border)
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(p.text_heading_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(app.active_tab.label_for(lang, app.advanced_mode)),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(app.snapshot.summary.machine_name.clone()),
                        ),
                )
                .child(focus_ring(
                    div()
                        .id("topbar-drive-focus-pill")
                        .flex()
                        .when(is_rtl, |d| d.flex_row_reverse())
                        .when(!is_rtl, |d| d.flex_row())
                        .items_center()
                        .gap(px(5.0))
                        .flex_shrink_0()
                        .min_h(px(24.0))
                        .px(px(10.0))
                        .py(px(3.0))
                        .rounded(px(999.0))
                        .bg(p.accent_soft)
                        .border_1()
                        .border_color(p.border_strong)
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.accent_text)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(p.accent).opacity(0.92))
                        .active(move |s| s.border_color(p.accent).opacity(0.78))
                        .on_click(cx.listener(|this, _, _, cx| {
                            clear_chrome_focus();
                            this.set_tab(NavTab::Storage, cx);
                        }))
                        .child(drive_label)
                        .child(
                            div()
                                .text_size(p.text_sm_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(drive_chevron),
                        ),
                    chrome_focus == Some(ChromeFocusTarget::TopbarDriveFocus),
                    p,
                ))
                .child(pill_badge(priv_label, priv_tone, p)),
        )
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(
                    focus_ring(
                        secondary_button("btn-palette", t(lang, "topbar.palette"), p),
                        chrome_focus == Some(ChromeFocusTarget::TopbarPalette),
                        p,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        clear_chrome_focus();
                        this.open_command_palette(window, cx);
                    })),
                )
                .child(
                    super::primitives::render_hover_tooltip_anchor(
                        "topbar-dark-toggle",
                        if p.is_dark && !p.high_contrast {
                            t(lang, "topbar.light")
                        } else {
                            t(lang, "topbar.dark")
                        },
                        focus_ring(
                            secondary_button("btn-dark-toggle", dark_label, p),
                            chrome_focus == Some(ChromeFocusTarget::TopbarDarkToggle),
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            super::primitives::core_p5().tooltip_warmup.dismiss_all();
                            clear_chrome_focus();
                            this.toggle_dark_mode(cx);
                        })),
                        p,
                        cx,
                    ),
                )
                .child(
                    super::primitives::render_hover_tooltip_anchor(
                        "topbar-hc-toggle",
                        t(lang, "settings.highContrastLabel"),
                        focus_ring(
                            secondary_button("btn-hc", hc_label, p),
                            chrome_focus == Some(ChromeFocusTarget::TopbarHighContrast),
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            super::primitives::core_p5().tooltip_warmup.dismiss_all();
                            clear_chrome_focus();
                            this.toggle_high_contrast(cx);
                        })),
                        p,
                        cx,
                    ),
                )
                .child(
                    super::primitives::render_hover_tooltip_anchor(
                        "topbar-lang-menu",
                        t(lang, "topbar.language"),
                        focus_ring(
                            secondary_button(
                                "btn-lang-menu",
                                format!("🌐 {}", lang.code().to_uppercase()),
                                p,
                            ),
                            chrome_focus == Some(ChromeFocusTarget::TopbarLangMenu),
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            super::primitives::core_p5().tooltip_warmup.dismiss_all();
                            clear_chrome_focus();
                            this.lang_menu_open = !this.lang_menu_open;
                            cx.notify();
                        })),
                        p,
                        cx,
                    ),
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
                .child(if is_busy {
                    disabled_button(t(lang, "topbar.scanning"), p).into_any_element()
                } else {
                    focus_ring(
                        primary_button("btn-scan", t(lang, "topbar.refreshAudit"), p),
                        chrome_focus == Some(ChromeFocusTarget::TopbarScan),
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        clear_chrome_focus();
                        this.trigger_storage_scan(cx);
                    }))
                    .into_any_element()
                }),
        );

    if p.high_contrast {
        bar.border_b_2()
    } else {
        bar.border_b_1()
    }
}

/// Floating 8-language selector popover anchored below the topbar language button,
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
    let pressed_bg = pressed_neutral_bg(p);
    let mut menu = div()
        .id("lang-popover-card")
        .on_click(|_, _, cx| {
            cx.stop_propagation();
        })
        .flex()
        .flex_col()
        .gap(px(4.0))
        .w(px(230.0))
        .max_w(px(260.0))
        .p(px(6.0))
        .rounded(px(16.0))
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
                .min_h(px(28.0))
                .px(px(10.0))
                .py(px(7.0))
                .rounded(concentric_radius(16.0, 6.0))
                .bg(if active { p.accent_soft } else { p.bg_surface })
                .text_size(p.text_xs_px())
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active {
                    p.accent_text
                } else {
                    p.text_primary
                })
                .cursor_pointer()
                .hover(move |s| s.bg(p.bg_hover))
                .active(move |s| s.bg(pressed_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lang_menu_open = false;
                    this.set_lang(l, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(l.display_label())
                        .when(l.is_rtl(), |el| {
                            el.child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_muted)
                                    .child("· RTL"),
                            )
                        }),
                )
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
    let anchor = div().absolute().top(px(56.0)).child(styled);
    let positioned = if is_rtl {
        anchor.left(px(16.0))
    } else {
        anchor.right(px(16.0))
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
                .mx(px(24.0))
                .mt(px(10.0))
                .px(px(14.0))
                .py(px(9.0))
                .rounded(px(12.0))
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
        .px(px(24.0))
        .py(px(12.0))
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
