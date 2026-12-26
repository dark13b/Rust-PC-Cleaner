use super::primitives::{
    bento_card, card_header, danger_button, mono_text, pill_badge, primary_button, rtl_row,
    secondary_button, subtle_button, switch_toggle, tab_bar_container, tab_pill,
    text_input_with_error, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, Lang};
use crate::theme::{format_bytes, ChartPaletteId, ThemeMode, ThemePalette};
use atlas_scanner::ai_advisor::LlmProvider;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};

pub(super) fn render_settings(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let st = &app.snapshot.settings;
    let ai = &app.snapshot.ai_config;
    let ai_enabled = ai.enabled;
    let ai_provider = ai.provider;

    // 1. Interface Mode (Simple | Advanced)
    let mode_card = bento_card(p).child(card_header(
        t(lang, "settings.interfaceMode"),
        Some(t(lang, "settings.interfaceModeSub")),
        Some(
            tab_bar_container(is_rtl, p)
                .child(
                    tab_pill(
                        "set-mode-simple",
                        t(lang, "app.modeSimple"),
                        !app.advanced_mode,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_advanced_mode(false, cx);
                    })),
                )
                .child(
                    tab_pill(
                        "set-mode-adv",
                        t(lang, "app.modeAdvanced"),
                        app.advanced_mode,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_advanced_mode(true, cx);
                    })),
                ),
        ),
        p,
    ));

    // 2. Exclusions Editor (with explicit confirmation when clearing last rule)
    let excl_draft = app.input_value("settings.exclusion").to_string();
    let excl_error = app.input_error("settings.exclusion");
    let mut excl_list = div().flex().flex_col().gap(px(6.0));
    if st.exclusions.is_empty() {
        excl_list = excl_list.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "settings.exclusionsEmpty")),
        );
    } else {
        for (idx, rule) in st.exclusions.iter().enumerate() {
            excl_list = excl_list.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(mono_text(p).text_color(p.text_primary).child(rule.clone()))
                    .child(
                        subtle_button(
                            format!("set-rm-excl-{idx}"),
                            t(lang, "settings.remove"),
                            BadgeTone::Coral,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_exclusion_rule(idx, cx);
                        })),
                    ),
            );
        }
    }

    let exclusions_card = bento_card(p)
        .child(card_header(
            t(lang, "settings.exclusions"),
            Some(t(lang, "settings.exclusionsSub")),
            Some(pill_badge(
                format!("{} rule(s)", st.exclusions.len()),
                if st.exclusions.is_empty() {
                    BadgeTone::Neutral
                } else {
                    BadgeTone::Violet
                },
                p,
            )),
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_start()
                .gap(px(8.0))
                .child(div().flex_1().min_w(px(240.0)).child(text_input_with_error(
                    app,
                    "settings.exclusion",
                    t(lang, "settings.exclusionPlaceholder"),
                    excl_error,
                    p,
                    cx,
                )))
                .child({
                    let rule_val = excl_draft.clone();
                    primary_button("set-add-excl", t(lang, "settings.addExclusion"), p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if this.add_exclusion_rule(rule_val.clone(), cx) {
                                this.clear_input("settings.exclusion", cx);
                            }
                        }),
                    )
                }),
        )
        .when(
            app.confirm_clear_last_exclusion && st.exclusions.len() == 1,
            |el| {
                let final_rule = st.exclusions.first().cloned().unwrap_or_default();
                el.child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.warning_soft)
                        .border_1()
                        .border_color(p.warning_border)
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.warning_text)
                                .child(format!(
                                    "Confirm removing your final exclusion rule \"{final_rule}\"?"
                                )),
                        )
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    danger_button(
                                        "set-confirm-rm-last",
                                        t(lang, "common.confirm"),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.remove_exclusion_rule(0, cx);
                                        },
                                    )),
                                )
                                .child(
                                    secondary_button(
                                        "set-cancel-rm-last",
                                        t(lang, "common.cancel"),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.confirm_clear_last_exclusion = false;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                )
            },
        )
        .child(excl_list);

    // 3A. Appearance & Accessibility Card
    let mut theme_row = rtl_row(is_rtl).flex_wrap().items_center().gap(px(8.0));
    for mode in ThemeMode::ALL {
        let active = app.theme_mode == mode && !app.high_contrast;
        theme_row = theme_row.child(
            tab_pill(
                format!("set-theme-{}", mode.as_str()),
                mode.label(),
                active,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.high_contrast {
                    this.toggle_high_contrast(cx);
                }
                this.set_theme_mode(mode, cx);
            })),
        );
    }

    let mut palette_grid = rtl_row(is_rtl).flex_wrap().gap(px(8.0));
    for pal in ChartPaletteId::ALL {
        let active = app.chart_palette == pal;
        let colors = pal.colors();
        let mut dots = rtl_row(is_rtl).items_center().gap(px(3.0));
        for col in colors.iter().take(4) {
            dots = dots.child(
                div()
                    .w(px(10.0))
                    .h(px(10.0))
                    .rounded(px(999.0))
                    .bg(*col)
                    .border_1()
                    .border_color(p.border),
            );
        }
        palette_grid = palette_grid.child(
            div()
                .id(SharedString::from(format!("set-pal-{}", pal.as_str())))
                .flex()
                .when(is_rtl, |d| d.flex_row_reverse())
                .when(!is_rtl, |d| d.flex_row())
                .flex_1()
                .min_w(px(175.0))
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(12.0))
                .bg(if active {
                    p.accent_soft
                } else {
                    p.bg_surface_alt
                })
                .border_1()
                .border_color(if active { p.border_strong } else { p.border })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_chart_palette(pal, cx);
                }))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active {
                            p.accent_text
                        } else {
                            p.text_primary
                        })
                        .child(pal.label()),
                )
                .child(dots),
        );
    }

    let mut font_presets = rtl_row(is_rtl).flex_wrap().items_center().gap(px(6.0));
    for pct in [90u16, 100, 115, 125, 140, 150] {
        let active = st.font_scale == pct;
        font_presets = font_presets.child(
            tab_pill(format!("set-font-{pct}"), format!("{pct}%"), active, p).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.set_font_scale(pct, cx);
                }),
            ),
        );
    }

    let a11y_card = bento_card(p)
        .flex_1()
        .min_w(px(360.0))
        .child(card_header(
            t(lang, "settings.appearance"),
            Some(t(lang, "settings.appearanceSub")),
            Some(pill_badge(
                t(lang, "settings.hcPaletteBadge"),
                BadgeTone::Blue,
                p,
            )),
            p,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(t(lang, "settings.themeMode")),
                )
                .child(theme_row),
        )
        .child(
            rtl_row(is_rtl)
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
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(t(lang, "settings.highContrastLabel")),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(t(lang, "settings.hcDesc")),
                        ),
                )
                .child(
                    switch_toggle("set-hc-toggle", app.high_contrast, p).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_high_contrast(cx);
                        },
                    )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(t(lang, "settings.chartPalette")),
                )
                .child(palette_grid),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(p.border_subtle)
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(format!(
                                    "{}: {}%",
                                    t(lang, "settings.fontScale"),
                                    st.font_scale
                                )),
                        )
                        .child(
                            rtl_row(is_rtl)
                                .gap(px(6.0))
                                .child(secondary_button("set-font-dec", "-5%", p).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.adjust_font_scale(-5, cx);
                                    }),
                                ))
                                .child(secondary_button("set-font-inc", "+5%", p).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.adjust_font_scale(5, cx);
                                    }),
                                )),
                        ),
                )
                .child(font_presets),
        )
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(t(lang, "settings.reducedMotion")),
                )
                .child(
                    switch_toggle("set-rm-toggle", st.reduced_motion, p).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.toggle_reduced_motion(cx);
                        },
                    )),
                ),
        );

    // 3B. Minimum Project Artifact Age Card
    let mut proj_age_chips = rtl_row(is_rtl).flex_wrap().items_center().gap(px(6.0));
    for days in [7u64, 14, 30, 60, 90] {
        let active = st.min_project_age_days == days;
        proj_age_chips = proj_age_chips.child(
            tab_pill(format!("set-page-{days}"), format!("{days}d"), active, p).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.set_min_project_age(days, cx);
                }),
            ),
        );
    }
    let cur_proj_age = st.min_project_age_days;

    let project_age_card = bento_card(p)
        .flex_1()
        .min_w(px(280.0))
        .child(card_header(
            t(lang, "settings.minProjectAge"),
            Some(t(lang, "settings.minProjectAgeSub")),
            Some(pill_badge(
                format!("{cur_proj_age} days"),
                BadgeTone::Blue,
                p,
            )),
            p,
        ))
        .child(proj_age_chips)
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(8.0))
                .child(
                    secondary_button("set-page-dec", "-7 days", p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.set_min_project_age(cur_proj_age.saturating_sub(7).max(1), cx);
                        },
                    )),
                )
                .child(
                    secondary_button("set-page-inc", "+7 days", p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.set_min_project_age(cur_proj_age.saturating_add(7), cx);
                        },
                    )),
                ),
        );

    // 4. Windows OS Integrations Card
    let ctx_reg = app.context_menu_status.registered;
    let locks_ctx_reg = app.locks_menu_status.registered;
    let mut thresh_chips = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("Threshold (GB):"),
        );
    for gb in [5u32, 10, 25, 50, 100] {
        let active = st.tray_alert_threshold_gb == gb;
        thresh_chips = thresh_chips.child(
            tab_pill(format!("set-tray-gb-{gb}"), format!("{gb} GB"), active, p).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.set_tray_alert_threshold(gb, cx);
                }),
            ),
        );
    }

    let mut interval_chips = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("Interval (hours):"),
        );
    for hrs in [1u32, 6, 12, 24, 72] {
        let active = st.tray_alert_interval_hours == hrs;
        interval_chips = interval_chips.child(
            tab_pill(format!("set-tray-hr-{hrs}"), format!("{hrs}h"), active, p).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.set_tray_alert_interval(hrs, cx);
                }),
            ),
        );
    }

    let integrations_card = bento_card(p)
        .child(card_header(
            t(lang, "settings.integrations"),
            Some("Optional, zero-admin Windows HKCU Explorer integration and 100% read-only background growth alerts."),
            None,
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .p(px(12.0))
                .rounded(px(14.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(t(lang, "settings.contextMenu")),
                                )
                                .child(pill_badge(
                                    if ctx_reg { "Registered" } else { "Not registered" },
                                    if ctx_reg {
                                        BadgeTone::Blue
                                    } else {
                                        BadgeTone::Neutral
                                    },
                                    p,
                                )),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child("Adds 'Analyze Folder with ATLAS' to Windows Explorer folder context menu (HKCU only)."),
                        ),
                )
                .child(if ctx_reg {
                    secondary_button("set-ctx-disable", t(lang, "settings.disableContextMenu"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_context_menu(false, cx);
                        }))
                } else {
                    primary_button("set-ctx-enable", t(lang, "settings.enableContextMenu"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_context_menu(true, cx);
                        }))
                }),
        )
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .p(px(12.0))
                .rounded(px(14.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            rtl_row(is_rtl)
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(t(lang, "p5.lockMenuLabel")),
                                )
                                .child(pill_badge(
                                    if locks_ctx_reg {
                                        "Registered"
                                    } else {
                                        "Not registered"
                                    },
                                    if locks_ctx_reg {
                                        BadgeTone::Blue
                                    } else {
                                        BadgeTone::Neutral
                                    },
                                    p,
                                )),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(t(lang, "p5.lockMenuHint")),
                        ),
                )
                .child(if locks_ctx_reg {
                    secondary_button("set-locks-ctx-off", t(lang, "p5.disableBtn"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.toggle_locks_context_menu(false, cx);
                        }),
                    )
                } else {
                    primary_button("set-locks-ctx-on", t(lang, "p5.enableBtn"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.toggle_locks_context_menu(true, cx);
                        }),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .p(px(12.0))
                .rounded(px(14.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .child(
                    rtl_row(is_rtl)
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
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(p.text_primary)
                                        .child(t(lang, "settings.trayAlerts")),
                                )
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child("Read-only Windows toast notification when folder growth exceeds threshold. Zero auto-deletions."),
                                ),
                        )
                        .child(
                            switch_toggle("set-tray-toggle", st.tray_alerts_enabled, p).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_tray_alerts(cx);
                                }),
                            ),
                        ),
                )
                .child(thresh_chips)
                .child(interval_chips)
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            subtle_button(
                                "set-run-growth",
                                t(lang, "settings.runGrowthCheck"),
                                BadgeTone::Blue,
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_growth_check(cx);
                            })),
                        )
                        .when_some(app.last_growth_report.as_ref(), |el, rep| {
                            el.child(pill_badge(
                                if rep.triggered {
                                    format!("Alert: +{:.2} GB", rep.total_delta_gb)
                                } else {
                                    format!("OK: {:+.2} GB", rep.total_delta_gb)
                                },
                                if rep.triggered {
                                    BadgeTone::Amber
                                } else {
                                    BadgeTone::Green
                                },
                                p,
                            ))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_secondary)
                                    .child(rep.message.clone()),
                            )
                        }),
                ),
        );

    // 5. Ignored Duplicate Groups Card
    let mut ignored_list = div().flex().flex_col().gap(px(6.0));
    if st.ignored_duplicate_groups.is_empty() {
        ignored_list = ignored_list.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No duplicate groups are currently ignored."),
        );
    } else {
        for (idx, hash) in st.ignored_duplicate_groups.iter().enumerate() {
            let h_clone = hash.clone();
            ignored_list = ignored_list.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(mono_text(p).text_color(p.text_primary).child(hash.clone()))
                    .child(
                        subtle_button(
                            format!("set-unign-{idx}"),
                            t(lang, "settings.unignore"),
                            BadgeTone::Blue,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.unignore_duplicate_group(&h_clone, cx);
                        })),
                    ),
            );
        }
    }

    let ignored_dups_card = bento_card(p)
        .child(card_header(
            t(lang, "settings.ignoredDuplicates"),
            Some("Restore permanently ignored BLAKE3 duplicate groups back into Duplicate Finder."),
            Some(pill_badge(
                format!("{} ignored", st.ignored_duplicate_groups.len()),
                BadgeTone::Neutral,
                p,
            )),
            p,
        ))
        .child(ignored_list);

    // 6A. 8-Language Selector Card
    let mut lang_grid = rtl_row(is_rtl).flex_wrap().gap(px(8.0));
    for l in Lang::ALL {
        let active = app.lang == l;
        lang_grid = lang_grid.child(
            div()
                .id(SharedString::from(format!("set-lang-{}", l.code())))
                .flex()
                .when(is_rtl, |d| d.flex_row_reverse())
                .when(!is_rtl, |d| d.flex_row())
                .items_center()
                .gap(px(6.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(12.0))
                .bg(if active {
                    p.accent_soft
                } else {
                    p.bg_surface_alt
                })
                .border_1()
                .border_color(if active { p.border_strong } else { p.border })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_lang(l, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(p.text_xs_px())
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active {
                            p.accent_text
                        } else {
                            p.text_primary
                        })
                        .child(l.display_label())
                        .child(format!("({})", l.code().to_uppercase())),
                )
                .when(l.is_rtl(), |el| {
                    el.child(pill_badge("RTL", BadgeTone::Violet, p))
                }),
        );
    }

    let lang_card = bento_card(p)
        .flex_1()
        .min_w(px(320.0))
        .child(card_header(
            t(lang, "settings.language"),
            Some("Instant switching across all 8 locales with full Arabic RTL layout mirroring."),
            Some(pill_badge(app.lang.display_label(), BadgeTone::Blue, p)),
            p,
        ))
        .child(lang_grid);

    // 6B. Exports Card
    let exports_card = bento_card(p)
        .flex_1()
        .min_w(px(300.0))
        .child(card_header(
            t(lang, "settings.exports"),
            Some("Generate offline reports into your local ATLAS data directory (CSV formula-sanitized)."),
            None,
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    primary_button("set-exp-json", t(lang, "common.exportJson"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.trigger_export_json(cx);
                        }),
                    ),
                )
                .child(
                    secondary_button("set-exp-plan-csv", "Export Cleanup Plan CSV", p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.trigger_export_plan_csv(cx);
                        }),
                    ),
                )
                .child(
                    secondary_button("set-exp-files-csv", "Export Files CSV", p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.trigger_export_files_csv(cx);
                        }),
                    ),
                )
                .child(
                    subtle_button("set-exp-html", t(lang, "common.exportHtml"), BadgeTone::Blue, p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_export_html(cx);
                        })),
                ),
        );

    // 6C. Declarative Profile (`atlas-profile.toml`) Export / Import Card
    let profile_path_draft = app.input_value("settings.profile_path").to_string();
    let profile_path_error = app.input_error("settings.profile_path");
    let profile_card =
        bento_card(p)
            .child(card_header(
                t(lang, "p5.profileTitle"),
                Some(t(lang, "p5.profileSub")),
                Some(pill_badge("atlas-profile.toml", BadgeTone::Blue, p)),
                p,
            ))
            .child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        primary_button("set-prof-export", t(lang, "p5.profileExportBtn"), p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_export_profile_toml(cx);
                            })),
                    )
                    .child(div().flex_1().min_w(px(220.0)).child(text_input_with_error(
                        app,
                        "settings.profile_path",
                        "Path to atlas-profile.toml (blank = data dir)...",
                        profile_path_error,
                        p,
                        cx,
                    )))
                    .child({
                        let path_val = profile_path_draft.clone();
                        secondary_button("set-prof-import", t(lang, "p5.profileImportBtn"), p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.trigger_import_profile_toml(path_val.clone(), cx);
                            }))
                    }),
            );

    // 7. Pinned Favorites Card
    let favs = &app.snapshot.ui_prefs.favorites;
    let mut favs_list = div().flex().flex_col().gap(px(6.0));
    if favs.is_empty() {
        favs_list = favs_list.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No pinned favorite folders or files yet. Pin any item from Disk Map, Files, or Duplicates."),
        );
    } else {
        for (idx, fav_path) in favs.iter().enumerate() {
            let p_insp = fav_path.clone();
            let p_open = fav_path.clone();
            let p_copy = fav_path.clone();
            let p_unpin = fav_path.clone();
            favs_list = favs_list.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        mono_text(p)
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(p.text_primary)
                            .child(fav_path.clone()),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                subtle_button(
                                    format!("set-fav-insp-{idx}"),
                                    t(lang, "common.inspectLive"),
                                    BadgeTone::Violet,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_inspector(p_insp.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                secondary_button(
                                    format!("set-fav-open-{idx}"),
                                    t(lang, "common.openExplorer"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_path_in_explorer(&p_open, cx);
                                    },
                                )),
                            )
                            .child(
                                secondary_button(
                                    format!("set-fav-copy-{idx}"),
                                    t(lang, "common.copyPath"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.copy_text(p_copy.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                secondary_button(
                                    format!("set-fav-unpin-{idx}"),
                                    t(lang, "common.unpinFavorite"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.toggle_favorite(p_unpin.clone(), cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
    }

    let favorites_card = bento_card(p)
        .child(card_header(
            t(lang, "settings.favorites"),
            Some("Quick access to bookmarked directories and files stored in ui_prefs.json."),
            Some(pill_badge(
                format!("{} pinned", favs.len()),
                BadgeTone::Neutral,
                p,
            )),
            p,
        ))
        .child(favs_list);

    // 8. Safety Policy & Local Data Dir Summary Card
    let data_dir_str = app.config.data_dir.display().to_string();
    let settings_file_str = app
        .config
        .data_dir
        .join("settings.json")
        .display()
        .to_string();
    let data_dir_open = data_dir_str.clone();
    let safety_card = bento_card(p)
        .child(card_header(
            t(lang, "settings.safetyPolicy"),
            Some("100% local execution · Recycle Bin only · Full undo journal · Zero telemetry."),
            Some(div().child(
                secondary_button("set-open-datadir", t(lang, "common.openExplorer"), p).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.open_path_in_explorer(&data_dir_open, cx);
                    }),
                ),
            )),
            p,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .child(
                    mono_text(p)
                        .text_color(p.text_primary)
                        .child(format!("Data Directory: {data_dir_str}")),
                )
                .child(
                    mono_text(p)
                        .text_color(p.text_secondary)
                        .child(format!("Settings File: {settings_file_str}")),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(format!(
                            "Danger Mode: {} · Exclusions: {} · Min Project Age: {}d",
                            if st.danger_mode_enabled {
                                "Enabled"
                            } else {
                                "Locked OFF (Recycle Bin Only)"
                            },
                            st.exclusions.len(),
                            st.min_project_age_days
                        )),
                ),
        );

    // 9. Existing BYO-LLM AI Advisor Card (Metadata-Only, DPAPI-encrypted)
    let providers = [
        (LlmProvider::Ollama, "Ollama (Local)"),
        (LlmProvider::OpenaiCompatible, "OpenAI-Compatible"),
        (LlmProvider::Gemini, "Google Gemini"),
        (LlmProvider::Claude, "Anthropic Claude"),
    ];
    let mut provider_row = rtl_row(is_rtl).flex_wrap().gap(px(8.0));
    for (idx, (prov, label)) in providers.iter().enumerate() {
        let active = ai.provider == *prov;
        let prov_val = *prov;
        provider_row = provider_row.child(
            tab_pill(format!("ai-prov-{idx}"), *label, active, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.update_ai_advisor(ai_enabled, prov_val, cx);
                },
            )),
        );
    }

    let mut preview_box = div().flex().flex_col().gap(px(4.0));
    if let Some(prev) = &app.ai_metadata_preview {
        preview_box = preview_box
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(p.bg_surface_alt)
            .border_1()
            .border_color(p.border)
            .child(
                div()
                    .text_size(p.text_xs_px())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.success)
                    .child(format!(
                        "Metadata-only payload preview ({} items, zero file contents):",
                        prev.items.len()
                    )),
            )
            .children(prev.items.iter().take(6).map(|it| {
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_secondary)
                    .child(format!(
                        "• {} ({}, {} days old)",
                        it.name,
                        format_bytes(it.size_bytes),
                        it.age_days.unwrap_or(0)
                    ))
            }));
    }

    let ai_card = bento_card(p)
        .child(card_header(
            t(lang, "settings.aiAdvisor"),
            Some("Strictly opt-in and disabled by default. API keys are encrypted with Windows DPAPI and never written to settings.json."),
            Some(pill_badge(
                if ai.enabled { "Enabled" } else { "Opt-In Off" },
                if ai.enabled {
                    BadgeTone::Violet
                } else {
                    BadgeTone::Neutral
                },
                p,
            )),
            p,
        ))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border)
                .child(
                    mono_text(p)
                        .text_color(p.text_secondary)
                        .child(format!("Endpoint: {} · Model: {}", ai.endpoint, ai.model)),
                )
                .child(
                    secondary_button(
                        "toggle-ai",
                        if ai.enabled {
                            "Disable AI Advisor"
                        } else {
                            "Enable AI Advisor"
                        },
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_ai_advisor(!ai_enabled, ai_provider, cx);
                    })),
                ),
        )
        .child(provider_row)
        .child(
            primary_button(
                "build-ai-preview",
                "Preview Exact Metadata Payload (Local Only)",
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| this.build_ai_preview(cx))),
        )
        .child(preview_box);

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(mode_card)
        .child(exclusions_card)
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_start()
                .gap(px(16.0))
                .child(a11y_card)
                .child(project_age_card),
        )
        .child(integrations_card)
        .child(ignored_dups_card)
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_start()
                .gap(px(16.0))
                .child(lang_card)
                .child(exports_card),
        )
        .child(profile_card)
        .child(favorites_card)
        .child(safety_card)
        .child(ai_card)
}
