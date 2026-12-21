use super::primitives::{
    bento_card, card_header, danger_button, ltr_isolate, mono_path_text, mono_text, pill_badge,
    primary_button, render_freshness_bar, rtl_row, secondary_button, static_kpi_tile,
    subtle_button, switch_toggle, text_input, BadgeTone, ToastVariant,
};
use crate::app::{AtlasDesktopApp, PendingStartupToggle};
use crate::i18n::{t, t_fmt, Lang};
use crate::theme::{format_bytes, format_gb, ThemePalette};
use atlas_scanner::startup::{LeftoverRegistryKey, StartupEntry};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};

fn fmt_ms_seconds(ms: Option<u64>) -> String {
    match ms {
        Some(v) => format!("{:.1}s", (v as f64) / 1000.0),
        None => "—".to_string(),
    }
}

fn impact_badge(entry: &StartupEntry, lang: Lang, p: ThemePalette) -> Div {
    let ms_suffix = entry
        .impact_ms
        .map(|ms| format!(" ({ms} ms)"))
        .unwrap_or_default();
    match entry.impact.to_ascii_lowercase().as_str() {
        "high" => pill_badge(
            format!("{}{ms_suffix}", t(lang, "apps.impactHigh")),
            BadgeTone::Coral,
            p,
        ),
        "medium" => pill_badge(
            format!("{}{ms_suffix}", t(lang, "apps.impactMedium")),
            BadgeTone::Amber,
            p,
        ),
        "low" => pill_badge(
            format!("{}{ms_suffix}", t(lang, "apps.impactLow")),
            BadgeTone::Blue,
            p,
        ),
        _ => pill_badge(t(lang, "apps.impactNotMeasured"), BadgeTone::Neutral, p),
    }
}

fn render_startup_manager_card(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let boot_section = if let Some(ov) = &app.startup_overview {
        let bd = &ov.boot_duration;
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(px(14.0))
            .bg(p.bg_surface_alt)
            .border_1()
            .border_color(p.border)
            .child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(t(lang, "apps.bootDuration")),
                    )
                    .child(if bd.available {
                        pill_badge(fmt_ms_seconds(bd.boot_time_ms), BadgeTone::Blue, p)
                    } else {
                        pill_badge(t(lang, "apps.bootUnavailable"), BadgeTone::Neutral, p)
                    }),
            )
            .child(if bd.available {
                rtl_row(is_rtl)
                    .flex_wrap()
                    .gap(px(14.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_secondary)
                    .child(t_fmt(
                        lang,
                        "apps.bootTotal",
                        &[("time", fmt_ms_seconds(bd.boot_time_ms))],
                    ))
                    .child(t_fmt(
                        lang,
                        "apps.bootMainPath",
                        &[("time", fmt_ms_seconds(bd.main_path_boot_time_ms))],
                    ))
                    .child(t_fmt(
                        lang,
                        "apps.bootPostBoot",
                        &[("time", fmt_ms_seconds(bd.post_boot_time_ms))],
                    ))
            } else {
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(
                        bd.note
                            .clone()
                            .unwrap_or_else(|| t(lang, "apps.bootUnavailable").to_string()),
                    )
            })
    } else {
        div()
            .p(px(12.0))
            .rounded(px(14.0))
            .bg(p.bg_surface_alt)
            .border_1()
            .border_color(p.border)
            .text_size(p.text_xs_px())
            .text_color(p.text_muted)
            .child(t(lang, "apps.bootLoading"))
    };

    let undo_banner = app.last_startup_toggle.as_ref().map(|tog| {
        let item_id = tog.item_id.clone();
        let state_word = if tog.enabled { "enabled" } else { "disabled" };
        rtl_row(is_rtl)
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .p(px(10.0))
            .rounded(px(12.0))
            .bg(p.success_soft)
            .border_1()
            .border_color(p.success_border)
            .child(
                div()
                    .text_size(p.text_xs_px())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.success)
                    .child(format!("Startup '{}' {state_word}.", tog.name)),
            )
            .child(
                subtle_button(
                    "startup-undo-btn",
                    t(lang, "apps.undoStartup"),
                    BadgeTone::Green,
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.trigger_startup_undo(item_id.clone(), cx);
                })),
            )
    });

    let mut entries_list = div().flex().flex_col().gap(px(8.0));
    if let Some(ov) = &app.startup_overview {
        if ov.entries.is_empty() {
            entries_list = entries_list.child(
                div()
                    .py(px(10.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(t(lang, "apps.startupEmpty")),
            );
        } else {
            for (idx, entry) in ov.entries.iter().enumerate() {
                let scope_clone = entry.scope.clone();
                let name_clone = entry.name.clone();
                let command_clone = entry.command.clone();
                let requires_admin = entry.requires_admin;
                let next_enable = !entry.enabled;
                let protected = entry.protected;

                entries_list = entries_list.child(
                    rtl_row(is_rtl)
                        .items_start()
                        .justify_between()
                        .gap(px(10.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(if entry.enabled {
                            p.bg_surface
                        } else {
                            p.bg_surface_alt
                        })
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(4.0))
                                .child(
                                    rtl_row(is_rtl)
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(p.text_xs_px())
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(p.text_primary)
                                                .child(entry.name.clone()),
                                        )
                                        .child(pill_badge(entry.scope.clone(), BadgeTone::Blue, p))
                                        .when(entry.requires_admin, |el| {
                                            el.child(pill_badge(
                                                t(lang, "common.adminRequired"),
                                                BadgeTone::Amber,
                                                p,
                                            ))
                                        })
                                        .when(entry.protected, |el| {
                                            el.child(pill_badge(
                                                t(lang, "common.protected"),
                                                BadgeTone::Coral,
                                                p,
                                            ))
                                        })
                                        .child(impact_badge(entry, lang, p)),
                                )
                                .child(
                                    mono_path_text(&entry.command, p)
                                        .text_color(p.text_muted),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_end()
                                .flex_shrink_0()
                                .gap(px(4.0))
                                .child(
                                    switch_toggle(format!("startup-sw-{idx}"), entry.enabled, p)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if protected {
                                                this.push_toast(
                                                    ToastVariant::Warning,
                                                    "This startup entry is protected by ATLAS safety policy and cannot be toggled.",
                                                    cx,
                                                );
                                                cx.notify();
                                            } else {
                                                this.open_startup_confirm(
                                                    PendingStartupToggle {
                                                        scope: scope_clone.clone(),
                                                        name: name_clone.clone(),
                                                        command: command_clone.clone(),
                                                        next_enable,
                                                        requires_admin,
                                                    },
                                                    cx,
                                                );
                                            }
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_muted)
                                        .child(if entry.enabled {
                                            t(lang, "apps.startupEnabled")
                                        } else {
                                            t(lang, "apps.startupDisabled")
                                        }),
                                ),
                        ),
                );
            }
        }
    }

    bento_card(p)
        .flex_1()
        .min_w(px(340.0))
        .child(card_header(
            t(lang, "apps.startupManager"),
            Some("Toggle HKCU, HKLM, Startup Folder & Scheduled Task entries with 1-click Undo."),
            Some(div().child(
                secondary_button("startup-refresh-btn", t(lang, "topbar.reload"), p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.refresh_startup_overview(cx);
                    }),
                ),
            )),
            p,
        ))
        .child(boot_section)
        .when_some(undo_banner, |el, b| el.child(b))
        .child(entries_list)
}

fn render_reg_key_list(
    app: &AtlasDesktopApp,
    keys: &[LeftoverRegistryKey],
    id_prefix: &str,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let confirming_id = app.input_value("apps.confirm_reg_key").to_string();

    if keys.is_empty() {
        return div()
            .p(px(10.0))
            .rounded(px(12.0))
            .bg(p.bg_surface_alt)
            .border_1()
            .border_color(p.border_subtle)
            .text_size(p.text_xs_px())
            .text_color(p.text_muted)
            .child("No leftover or orphaned uninstall registry keys found.");
    }

    let mut list = div().flex().flex_col().gap(px(8.0));
    for (idx, rk) in keys.iter().enumerate() {
        let key_id = format!("{}:{}", rk.hive, rk.subkey);
        let is_confirming = confirming_id == key_id;
        let hive_backup = rk.hive.clone();
        let subkey_backup = rk.subkey.clone();
        let hive_remove = rk.hive.clone();
        let subkey_remove = rk.subkey.clone();
        let key_id_toggle = key_id.clone();

        let mut item_card = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(p.bg_surface_alt)
            .border_1()
            .border_color(p.border)
            .child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child(rk.display_name.clone()),
                            )
                            .child(pill_badge(rk.hive.clone(), BadgeTone::Blue, p)),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                secondary_button(
                                    format!("{id_prefix}-bak-{idx}"),
                                    t(lang, "apps.exportRegBackup"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.trigger_export_reg_backup(
                                            hive_backup.clone(),
                                            subkey_backup.clone(),
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(
                                subtle_button(
                                    format!("{id_prefix}-rm-{idx}"),
                                    t(lang, "apps.removeKeySafe"),
                                    BadgeTone::Coral,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if this.input_value("apps.confirm_reg_key") == key_id_toggle
                                        {
                                            this.clear_input("apps.confirm_reg_key", cx);
                                        } else {
                                            this.set_input_value(
                                                "apps.confirm_reg_key",
                                                key_id_toggle.clone(),
                                                cx,
                                            );
                                        }
                                    },
                                )),
                            ),
                    ),
            )
            .child(
                mono_text(p)
                    .text_color(p.text_muted)
                    .child(rk.full_path.clone()),
            )
            .child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.warning_text)
                    .child(rk.reason.clone()),
            );

        if is_confirming {
            item_card = item_card.child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(p.danger_soft)
                    .border_1()
                    .border_color(p.danger_border)
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.danger_text)
                            .child("Confirm removing this registry key? A verified .reg backup is automatically written first."),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                danger_button(
                                    format!("{id_prefix}-confirm-rm-{idx}"),
                                    t(lang, "common.confirm"),
                                    p,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.clear_input("apps.confirm_reg_key", cx);
                                    this.trigger_remove_reg_key(
                                        hive_remove.clone(),
                                        subkey_remove.clone(),
                                        cx,
                                    );
                                })),
                            )
                            .child(
                                secondary_button(
                                    format!("{id_prefix}-cancel-rm-{idx}"),
                                    t(lang, "common.cancel"),
                                    p,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_input("apps.confirm_reg_key", cx);
                                })),
                            ),
                    ),
            );
        }

        list = list.child(item_card);
    }
    list
}

fn render_uninstall_leftovers_panel(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Option<Div> {
    if app.uninstall_modal_app.is_none()
        && app.leftover_scan.is_none()
        && app.orphaned_reg_keys.is_empty()
    {
        return None;
    }

    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let title = if let Some(sel_app) = &app.uninstall_modal_app {
        format!("Uninstall & Leftovers — {}", sel_app.name)
    } else if let Some(scan) = &app.leftover_scan {
        format!("Leftover Scan — {}", scan.app_name)
    } else {
        "Orphaned Uninstall Registry Keys".to_string()
    };

    let mut panel = bento_card(p).child(card_header(
        &title,
        Some("Native interactive uninstaller (silent flags stripped), dry-run Recycle Bin leftover cleanup, and verified .reg backup before any key removal."),
        Some(
            div().child(
                secondary_button("apps-panel-close", t(lang, "common.close"), p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.uninstall_modal_app = None;
                        this.leftover_scan = None;
                        this.selected_leftover_paths.clear();
                        this.orphaned_reg_keys.clear();
                        this.clear_input("apps.confirm_reg_key", cx);
                        cx.notify();
                    }),
                ),
            ),
        ),
        p,
    ));

    // Explicit Uninstall Confirmation Gate
    if let Some(sel_app) = &app.uninstall_modal_app {
        if sel_app.has_uninstall_string
            && !sel_app.registry_hive.is_empty()
            && !sel_app.registry_subkey.is_empty()
        {
            let hive = sel_app.registry_hive.clone();
            let subkey = sel_app.registry_subkey.clone();
            let app_name = sel_app.name.clone();
            let publisher = Some(sel_app.publisher.clone());

            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(14.0))
                    .rounded(px(14.0))
                    .bg(p.warning_soft)
                    .border_1()
                    .border_color(p.warning_border)
                    .child(
                        div()
                            .text_size(p.text_body_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.warning_text)
                            .child(format!(
                                "Confirm launching native Windows uninstaller for \"{}\"",
                                sel_app.name
                            )),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.warning_text)
                            .child("ATLAS visibly runs this application's Windows uninstaller with silent flags stripped. Review the registry source before continuing:"),
                    )
                    .child(mono_text(p).text_color(p.text_primary).child(format!(
                        "{}\\...\\Uninstall\\{}",
                        sel_app.registry_hive, sel_app.registry_subkey
                    )))
                    .child(
                        rtl_row(is_rtl)
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                danger_button(
                                    "apps-confirm-uninstall",
                                    "Confirm & Launch Uninstaller",
                                    p,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.trigger_launch_uninstall(
                                        hive.clone(),
                                        subkey.clone(),
                                        cx,
                                    );
                                })),
                            )
                            .child(
                                primary_button(
                                    "apps-scan-leftovers-now",
                                    "Scan Leftover Files & Registry",
                                    p,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.trigger_scan_leftovers(
                                        app_name.clone(),
                                        publisher.clone(),
                                        cx,
                                    );
                                })),
                            ),
                    ),
            );
        }
    }

    // Last exported .reg backup notice
    if let Some(bak) = &app.last_reg_backup {
        let bak_path_copy = bak.backup_path.clone();
        panel = panel.child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(p.success_soft)
                .border_1()
                .border_color(p.success_border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.success)
                                .child(format!(
                                    "Verified .reg backup exported ({} values)",
                                    bak.value_count
                                )),
                        )
                        .child(
                            mono_text(p)
                                .text_color(p.text_secondary)
                                .child(bak.backup_path.clone()),
                        ),
                )
                .child(
                    secondary_button("apps-copy-bak-path", t(lang, "common.copyPath"), p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.copy_text(bak_path_copy.clone(), cx);
                        }),
                    ),
                ),
        );
    }

    // Leftover files section
    if let Some(scan) = &app.leftover_scan {
        let sel_count = app.selected_leftover_paths.len();
        let mut files_box = div().flex().flex_col().gap(px(8.0)).child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(p.text_body_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(format!(
                            "Leftover Files & Folders ({}) · {} deletable",
                            scan.files.len(),
                            format_bytes(scan.total_deletable_bytes)
                        )),
                )
                .when(sel_count > 0, |el| {
                    el.child(
                        danger_button(
                            "apps-leftover-preview",
                            t_fmt(
                                lang,
                                "common.previewRecycle",
                                &[("count", sel_count.to_string())],
                            ),
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let paths: Vec<String> =
                                this.selected_leftover_paths.iter().cloned().collect();
                            this.open_dry_run_preview(paths, "App Leftovers", cx);
                        })),
                    )
                }),
        );

        if scan.files.is_empty() {
            files_box = files_box.child(
                div()
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child("No leftover files or folders detected for this application."),
            );
        } else {
            for (f_idx, f) in scan.files.iter().enumerate() {
                let checked = f.deletable && app.selected_leftover_paths.contains(&f.path);
                let path_toggle = f.path.clone();
                let deletable = f.deletable;
                let mut row = div()
                    .id(SharedString::from(format!("leftover-file-{f_idx}")))
                    .flex()
                    .when(is_rtl, |d| d.flex_row_reverse())
                    .when(!is_rtl, |d| d.flex_row())
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(if checked {
                        p.accent_soft
                    } else if !f.deletable {
                        p.danger_soft
                    } else {
                        p.bg_surface_alt
                    })
                    .border_1()
                    .border_color(if checked {
                        p.border_strong
                    } else if !f.deletable {
                        p.danger_border
                    } else {
                        p.border
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.0))
                            .child(
                                rtl_row(is_rtl)
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(pill_badge(
                                        if !f.deletable {
                                            "[blocked]"
                                        } else if checked {
                                            "[x] Recycle"
                                        } else {
                                            "[ ] Keep"
                                        },
                                        if checked {
                                            BadgeTone::Coral
                                        } else {
                                            BadgeTone::Neutral
                                        },
                                        p,
                                    ))
                                    .child(pill_badge(f.root_label.clone(), BadgeTone::Neutral, p))
                                    .child(pill_badge(f.risk.to_uppercase(), BadgeTone::Amber, p))
                                    .child(
                                        mono_text(p)
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(p.text_primary)
                                            .child(format_bytes(f.size_bytes)),
                                    ),
                            )
                            .child(
                                mono_text(p)
                                    .text_color(p.text_primary)
                                    .child(f.path.clone()),
                            )
                            .when_some(f.block_reason.clone(), |el, reason| {
                                el.child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.danger_text)
                                        .child(reason),
                                )
                            }),
                    );
                if deletable {
                    row = row
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.selected_leftover_paths.remove(&path_toggle) {
                                this.selected_leftover_paths.insert(path_toggle.clone());
                            }
                            cx.notify();
                        }));
                }
                files_box = files_box.child(row);
            }
        }

        panel = panel.child(files_box).child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .text_size(p.text_body_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(format!(
                            "App Leftover Registry Keys ({})",
                            scan.registry_keys.len()
                        )),
                )
                .child(render_reg_key_list(
                    app,
                    &scan.registry_keys,
                    "app-reg",
                    p,
                    cx,
                )),
        );
    }

    // Global Orphaned Registry Keys section
    if !app.orphaned_reg_keys.is_empty() {
        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .text_size(p.text_body_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(format!(
                            "Orphaned Uninstall Registry Keys ({})",
                            app.orphaned_reg_keys.len()
                        )),
                )
                .child(render_reg_key_list(
                    app,
                    &app.orphaned_reg_keys,
                    "orphan-reg",
                    p,
                    cx,
                )),
        );
    }

    Some(panel)
}

fn render_uninstall_sentinel_card(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let (enabled, tracked, events) = match &app.sentinel_status {
        Some(st) => (st.enabled, st.tracked_apps_count, st.events.as_slice()),
        None => (false, 0usize, &[][..]),
    };

    let mut body = div().flex().flex_col().gap(px(8.0)).child(
        rtl_row(is_rtl)
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(pill_badge(
                if enabled {
                    t(lang, "p5.sentinelActive")
                } else {
                    t(lang, "p5.sentinelPaused")
                },
                if enabled {
                    BadgeTone::Blue
                } else {
                    BadgeTone::Neutral
                },
                p,
            ))
            .child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_secondary)
                    .child(format!("Tracking {tracked} installed app(s)")),
            ),
    );

    if events.is_empty() {
        body = body.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "p5.sentinelEmpty")),
        );
    } else {
        for ev in events.iter().take(20) {
            body = body.child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(10.0))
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
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child(ev.app_name.clone()),
                            )
                            .child(
                                mono_text(p)
                                    .text_color(p.text_muted)
                                    .child(ltr_isolate(&ev.detected_at)),
                            ),
                    )
                    .child(pill_badge(
                        ltr_isolate(format!(
                            "{} · {}",
                            ev.leftover_count,
                            format_bytes(ev.leftover_bytes)
                        )),
                        BadgeTone::Amber,
                        p,
                    )),
            );
        }
    }

    bento_card(p)
        .child(card_header(
            t(lang, "p5.sentinelTitle"),
            Some(t(lang, "p5.sentinelSub")),
            Some(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        secondary_button("sent-check", t(lang, "p5.sentinelCheckBtn"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.trigger_sentinel_check_now(cx);
                            }),
                        ),
                    )
                    .child(if enabled {
                        secondary_button("sent-toggle", t(lang, "p5.disableBtn"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.trigger_sentinel_toggle(false, cx);
                            }),
                        )
                    } else {
                        primary_button("sent-toggle", t(lang, "p5.enableBtn"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.trigger_sentinel_toggle(true, cx);
                            }),
                        )
                    }),
            ),
            p,
        ))
        .child(body)
}

fn render_package_audit_card(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let has_audit = app.package_audit.is_some();

    let mut body = div().flex().flex_col().gap(px(8.0));
    match &app.package_audit {
        None => {
            body = body.child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(t(lang, "p5.packagesHint")),
            );
        }
        Some((report, _)) => {
            let mut counts: std::collections::BTreeMap<&str, usize> =
                std::collections::BTreeMap::new();
            for pkg in &report.packages {
                *counts.entry(pkg.manager.as_str()).or_insert(0) += 1;
            }
            body = body.child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(pill_badge(
                        ltr_isolate(format!("{} packages", report.total_packages)),
                        BadgeTone::Blue,
                        p,
                    ))
                    .children(report.managers_found.iter().map(|m| {
                        let cnt = counts.get(m.as_str()).copied().unwrap_or(0);
                        pill_badge(ltr_isolate(format!("{m}: {cnt}")), BadgeTone::Neutral, p)
                    })),
            );
            if !report.packages.is_empty() {
                for pkg in report.packages.iter().take(40) {
                    body = body.child(
                        rtl_row(is_rtl)
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(p.bg_surface_alt)
                            .border_1()
                            .border_color(p.border_subtle)
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .flex_1()
                                    .child(pill_badge(pkg.manager.clone(), BadgeTone::Neutral, p))
                                    .child(
                                        div()
                                            .text_size(p.text_xs_px())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text_primary)
                                            .child(ltr_isolate(&pkg.name)),
                                    ),
                            )
                            .child(
                                mono_text(p)
                                    .text_color(p.text_secondary)
                                    .child(ltr_isolate(pkg.version.as_deref().unwrap_or("—"))),
                            ),
                    );
                }
            }
        }
    }

    bento_card(p)
        .child(card_header(
            t(lang, "p5.packagesTitle"),
            Some(t(lang, "p5.packagesSub")),
            Some(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .when(has_audit, |el| {
                        el.child(
                            primary_button("pkg-export", t(lang, "p5.wingetExportBtn"), p)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_export_winget_bundle(cx);
                                })),
                        )
                    })
                    .child(
                        secondary_button("pkg-scan", t(lang, "p5.scanBtn"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.trigger_package_audit(cx);
                            }),
                        ),
                    ),
            ),
            p,
        ))
        .child(body)
}

fn render_adb_corpse_card(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let serial_draft = app.input_value("apps.adb_serial").to_string();

    let mut body = div().flex().flex_col().gap(px(10.0)).child(
        rtl_row(is_rtl)
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w(px(200.0)).child(text_input(
                app,
                "apps.adb_serial",
                t(lang, "p5.adbSerialPlaceholder"),
                p,
                cx,
            )))
            .child({
                let ser = serial_draft.clone();
                secondary_button("adb-corpse-scan", t(lang, "p5.scanBtn"), p).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.trigger_adb_corpse_scan(ser.clone(), cx);
                    },
                ))
            }),
    );

    if let Some(rep) = &app.adb_corpse_report {
        if rep.corpses.is_empty() {
            body = body.child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(format!(
                        "No orphan app folders detected ({} installed packages checked).",
                        rep.installed_packages_count
                    )),
            );
        } else {
            for c in rep.corpses.iter().take(40) {
                body = body.child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border_subtle)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    rtl_row(is_rtl)
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(p.text_xs_px())
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(p.text_primary)
                                                .child(c.app_label.clone()),
                                        )
                                        .child(
                                            mono_text(p)
                                                .text_color(p.text_muted)
                                                .child(ltr_isolate(&c.package_id)),
                                        )
                                        .when(c.cleanable, |el| {
                                            el.child(pill_badge(
                                                t(lang, "p5.adbCleanable"),
                                                BadgeTone::Amber,
                                                p,
                                            ))
                                        }),
                                )
                                .child(mono_path_text(&c.path, p).text_color(p.text_muted))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_secondary)
                                        .child(c.reason.clone()),
                                ),
                        )
                        .child(
                            mono_text(p)
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(ltr_isolate(format_bytes(c.size_bytes))),
                        ),
                );
            }
        }
    }

    bento_card(p)
        .child(card_header(
            t(lang, "p5.adbTitle"),
            Some(t(lang, "p5.adbSub")),
            None,
            p,
        ))
        .child(body)
}

pub(super) fn render_apps_startup(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let apps_data = &app.snapshot.applications;
    let query = app.input_value("apps.query").trim().to_lowercase();

    let filtered_apps: Vec<_> = apps_data
        .applications
        .iter()
        .filter(|a| {
            query.is_empty()
                || a.name.to_lowercase().contains(&query)
                || a.publisher.to_lowercase().contains(&query)
        })
        .collect();

    let live_startup_count = app
        .startup_overview
        .as_ref()
        .map(|ov| ov.entries.len())
        .unwrap_or(apps_data.startup_entries_count);

    // 4 KPI Cards
    let kpi_row = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(static_kpi_tile(
            t(lang, "apps.kpiInstalled"),
            apps_data.total_installed_apps.to_string(),
            "Windows Uninstall Registry".to_string(),
            p.accent_text,
            p,
        ))
        .child(static_kpi_tile(
            t(lang, "apps.kpiStartup"),
            live_startup_count.to_string(),
            "Run keys, folders & tasks".to_string(),
            p.violet,
            p,
        ))
        .child(static_kpi_tile(
            t(lang, "apps.kpiOverlapping"),
            apps_data.overlapping_categories_count.to_string(),
            "Duplicate utility roles".to_string(),
            p.warning_text,
            p,
        ))
        .child(static_kpi_tile(
            t(lang, "apps.kpiUpdates"),
            apps_data.updates_available_count.to_string(),
            "Pending software updates".to_string(),
            p.text_primary,
            p,
        ));

    // Overlapping Software Card
    let overlapping_card = if !apps_data.overlapping_software.is_empty() {
        let mut grid = rtl_row(is_rtl).flex_wrap().gap(px(10.0));
        for ov in &apps_data.overlapping_software {
            let mut badges = rtl_row(is_rtl).flex_wrap().gap(px(6.0));
            for name in &ov.apps {
                badges = badges.child(pill_badge(name.clone(), BadgeTone::Neutral, p));
            }
            grid = grid.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(220.0))
                    .gap(px(6.0))
                    .p(px(12.0))
                    .rounded(px(14.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child(format!("{} ({})", ov.category, ov.count)),
                    )
                    .child(badges),
            );
        }
        Some(
            bento_card(p)
                .child(card_header(
                    t(lang, "apps.overlappingTitle"),
                    Some("Categories where multiple installed apps serve overlapping roles."),
                    None,
                    p,
                ))
                .child(grid),
        )
    } else {
        None
    };

    // Installed Applications Card
    let mut app_rows = div().flex().flex_col().gap(px(6.0));
    if filtered_apps.is_empty() {
        app_rows = app_rows.child(
            div()
                .py(px(14.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "common.noData")),
        );
    } else {
        app_rows = app_rows.child(
            rtl_row(is_rtl)
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(10.0))
                .bg(p.bg_surface_alt)
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(div().flex_1().child("Application"))
                .child(div().w(px(90.0)).child("Size"))
                .child(div().w(px(160.0)).child(t(lang, "common.actions"))),
        );

        for (idx, item) in filtered_apps.iter().take(80).enumerate() {
            let size_label = match item.estimated_size_mb {
                Some(mb) if mb >= 1024.0 => format_gb(mb / 1024.0),
                Some(mb) if mb > 0.0 => format!("{mb:.1} MB"),
                _ => "—".to_string(),
            };
            let can_uninstall = item.has_uninstall_string
                && !item.registry_hive.is_empty()
                && !item.registry_subkey.is_empty();
            let app_for_uninst = (*item).clone();
            let app_for_left = (*item).clone();

            app_rows = app_rows.child(
                rtl_row(is_rtl)
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border_subtle)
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
                                    .text_color(p.text_primary)
                                    .child(item.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_muted)
                                    .child(format!("{} · v{}", item.publisher, item.version)),
                            ),
                    )
                    .child(
                        mono_text(p)
                            .w(px(90.0))
                            .text_color(p.text_secondary)
                            .child(size_label),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .w(px(160.0))
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .when(can_uninstall, |el| {
                                el.child(
                                    subtle_button(
                                        format!("app-uninst-{idx}"),
                                        t(lang, "apps.uninstallBtn"),
                                        BadgeTone::Coral,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.uninstall_modal_app = Some(app_for_uninst.clone());
                                            this.leftover_scan = None;
                                            this.selected_leftover_paths.clear();
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .child(
                                secondary_button(
                                    format!("app-left-{idx}"),
                                    t(lang, "apps.leftoversBtn"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let name = app_for_left.name.clone();
                                        let pub_str = Some(app_for_left.publisher.clone());
                                        this.uninstall_modal_app = Some(app_for_left.clone());
                                        this.trigger_scan_leftovers(name, pub_str, cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
    }

    let installed_apps_card = bento_card(p)
        .flex_1()
        .min_w(px(420.0))
        .child(card_header(
            t(lang, "apps.installedTable"),
            Some(&format!(
                "Showing {} of {} matching applications",
                filtered_apps.len().min(80),
                filtered_apps.len()
            )),
            Some(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        secondary_button("apps-scan-orphans", t(lang, "apps.scanOrphansBtn"), p)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trigger_scan_orphaned_keys(cx);
                            })),
                    )
                    .child(div().w(px(210.0)).child(text_input(
                        app,
                        "apps.query",
                        "Filter apps or publishers...",
                        p,
                        cx,
                    ))),
            ),
            p,
        ))
        .child(app_rows);

    let main_grid = rtl_row(is_rtl)
        .flex_wrap()
        .items_start()
        .gap(px(16.0))
        .child(installed_apps_card)
        .child(render_startup_manager_card(app, p, cx));

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_freshness_bar(app, p))
        .child(kpi_row)
        .when_some(render_uninstall_leftovers_panel(app, p, cx), |el, panel| {
            el.child(panel)
        })
        .when_some(overlapping_card, |el, ov| el.child(ov))
        .child(main_grid)
        .child(render_uninstall_sentinel_card(app, p, cx))
        .child(render_package_audit_card(app, p, cx))
        .child(render_adb_corpse_card(app, p, cx))
}
