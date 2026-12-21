use super::primitives::{
    bento_card, card_header, ltr_isolate, mono_text, pill_badge, primary_button,
    render_freshness_bar, rtl_row, secondary_button, static_kpi_tile, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::t;
use crate::theme::ThemePalette;
use gpui::{div, prelude::*, px, Context, Div, FontWeight};
use serde_json::Value;

fn severity_tone(sev: &str) -> BadgeTone {
    match sev.to_ascii_lowercase().as_str() {
        "critical" | "high" | "error" => BadgeTone::Coral,
        "medium" | "warning" | "warn" | "moderate" => BadgeTone::Amber,
        "low" | "info" | "ok" | "clean" => BadgeTone::Blue,
        _ => BadgeTone::Neutral,
    }
}

fn render_security_posture_kpis(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
    let is_rtl = app.lang.is_rtl();
    let sec = &app.security_json;
    let sum = sec.get("summary").unwrap_or(&Value::Null);

    let realtime_on = sum
        .get("realtime_protection")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let fw_enabled = sum
        .get("firewall_profiles_enabled")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let fw_total = sum
        .get("firewall_profiles_total")
        .and_then(Value::as_u64)
        .unwrap_or(3);
    let tpm_ready = sum
        .get("tpm_ready")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let listening_ports = sum
        .get("listening_ports_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let exposed_ports = sum
        .get("exposed_dev_ports_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(static_kpi_tile(
            "Windows Defender",
            if realtime_on {
                "Enabled"
            } else {
                "Check Needed"
            }
            .to_string(),
            "Real-time protection".to_string(),
            if realtime_on {
                p.accent_text
            } else {
                p.warning_text
            },
            p,
        ))
        .child(static_kpi_tile(
            "Firewall Profiles",
            ltr_isolate(format!("{fw_enabled} / {fw_total}")),
            "Active profiles".to_string(),
            p.text_primary,
            p,
        ))
        .child(static_kpi_tile(
            "TPM 2.0",
            if tpm_ready { "Ready" } else { "Unverified" }.to_string(),
            "Hardware security module".to_string(),
            if tpm_ready { p.violet } else { p.text_muted },
            p,
        ))
        .child(static_kpi_tile(
            "Listening Ports",
            ltr_isolate(listening_ports.to_string()),
            "Active TCP/UDP listeners".to_string(),
            p.text_primary,
            p,
        ))
        .child(static_kpi_tile(
            "Exposed Dev Ports",
            ltr_isolate(exposed_ports.to_string()),
            "Non-loopback dev bindings".to_string(),
            if exposed_ports > 0 {
                p.danger_text
            } else {
                p.success
            },
            p,
        ))
}

fn render_security_findings_card(app: &AtlasDesktopApp, p: ThemePalette) -> Option<Div> {
    let issues = app.security_json.get("issues")?.as_array()?;
    if issues.is_empty() {
        return None;
    }
    let is_rtl = app.lang.is_rtl();
    let mut list = div().flex().flex_col().gap(px(8.0));
    for iss in issues {
        let title = iss
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Security Finding");
        let sev = iss
            .get("severity")
            .and_then(Value::as_str)
            .unwrap_or("info");
        let evidence = iss.get("evidence").and_then(Value::as_str).unwrap_or("");
        let rec = iss
            .get("recommendation")
            .and_then(Value::as_str)
            .unwrap_or("");

        list = list.child(
            div()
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
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(title.to_string()),
                        )
                        .child(pill_badge(sev.to_uppercase(), severity_tone(sev), p)),
                )
                .when(!evidence.is_empty(), |el| {
                    el.child(
                        mono_text(p)
                            .text_color(p.text_secondary)
                            .child(ltr_isolate(evidence)),
                    )
                })
                .when(!rec.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.accent_text)
                            .child(format!("Recommendation: {rec}")),
                    )
                }),
        );
    }

    Some(
        bento_card(p)
            .child(card_header(
                "Security Findings",
                Some(
                    "Read-only checks across Defender, Firewall, TPM, and listening network ports.",
                ),
                Some(pill_badge(
                    format!("{} finding(s)", issues.len()),
                    BadgeTone::Coral,
                    p,
                )),
                p,
            ))
            .child(list),
    )
}

fn render_privacy_blueprints_card(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let mut list = div().flex().flex_col().gap(px(10.0));
    if app.privacy_blueprints.is_empty() {
        list = list.child(
            div()
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(p.border_subtle)
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "p5.privacyHint")),
        );
    } else {
        for (idx, bp) in app.privacy_blueprints.iter().enumerate() {
            let bp_id_toggle = bp.id.clone();
            let bp_id_apply = bp.id.clone();
            let bp_id_revert = bp.id.clone();
            let preview_open = app.privacy_preview_open.contains(&bp.id);

            let mut row = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .p(px(12.0))
                .rounded(px(12.0))
                .bg(p.bg_surface_alt)
                .border_1()
                .border_color(if bp.is_applied {
                    p.border_strong
                } else {
                    p.border
                })
                .child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_start()
                        .justify_between()
                        .gap(px(10.0))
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
                                                .child(bp.title.clone()),
                                        )
                                        .child(pill_badge(
                                            if bp.is_applied {
                                                t(lang, "p5.privacyAppliedBadge")
                                            } else {
                                                t(lang, "p5.privacyDefaultBadge")
                                            },
                                            if bp.is_applied {
                                                BadgeTone::Blue
                                            } else {
                                                BadgeTone::Neutral
                                            },
                                            p,
                                        ))
                                        .child(pill_badge(
                                            bp.category.clone(),
                                            BadgeTone::Neutral,
                                            p,
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .text_color(p.text_secondary)
                                        .child(bp.description.clone()),
                                ),
                        )
                        .child(
                            rtl_row(is_rtl)
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    secondary_button(
                                        format!("bp-prev-{idx}"),
                                        t(lang, "p5.privacyPreviewBtn"),
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if !this.privacy_preview_open.remove(&bp_id_toggle) {
                                                this.privacy_preview_open
                                                    .insert(bp_id_toggle.clone());
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(if bp.is_applied {
                                    secondary_button(
                                        format!("bp-rev-{idx}"),
                                        t(lang, "p5.privacyRevertBtn"),
                                        p,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_revert_privacy_blueprint(
                                            bp_id_revert.clone(),
                                            cx,
                                        );
                                    }))
                                    .into_any_element()
                                } else {
                                    primary_button(
                                        format!("bp-app-{idx}"),
                                        t(lang, "p5.privacyApplyBtn"),
                                        p,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_apply_privacy_blueprint(
                                            bp_id_apply.clone(),
                                            cx,
                                        );
                                    }))
                                    .into_any_element()
                                }),
                        ),
                );

            if preview_open {
                row = row.child(
                    rtl_row(is_rtl)
                        .flex_wrap()
                        .items_start()
                        .gap(px(10.0))
                        .pt(px(6.0))
                        .border_t_1()
                        .border_color(p.border_subtle)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(260.0))
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_muted)
                                        .child(t(lang, "p5.privacyApplyCode")),
                                )
                                .child(
                                    div()
                                        .p(px(10.0))
                                        .rounded(px(8.0))
                                        .bg(p.bg_surface)
                                        .border_1()
                                        .border_color(p.border)
                                        .child(
                                            mono_text(p)
                                                .text_color(p.text_primary)
                                                .child(ltr_isolate(&bp.code_preview)),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w(px(260.0))
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(p.text_xs_px())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_muted)
                                        .child(t(lang, "p5.privacyRevertCode")),
                                )
                                .child(
                                    div()
                                        .p(px(10.0))
                                        .rounded(px(8.0))
                                        .bg(p.bg_surface)
                                        .border_1()
                                        .border_color(p.border)
                                        .child(
                                            mono_text(p)
                                                .text_color(p.text_primary)
                                                .child(ltr_isolate(&bp.revert_preview)),
                                        ),
                                ),
                        ),
                );
            }

            list = list.child(row);
        }
    }

    bento_card(p)
        .child(card_header(
            t(lang, "p5.privacyTitle"),
            Some(t(lang, "p5.privacySub")),
            Some(div().child(
                secondary_button("bp-refresh", t(lang, "p5.refreshBtn"), p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.refresh_privacy_blueprints(cx);
                    },
                )),
            )),
            p,
        ))
        .child(list)
}

pub(super) fn render_security_privacy(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_freshness_bar(app, p))
        .child(render_security_posture_kpis(app, p))
        .when_some(render_security_findings_card(app, p), |el, card| {
            el.child(card)
        })
        .child(render_privacy_blueprints_card(app, p, cx))
}
