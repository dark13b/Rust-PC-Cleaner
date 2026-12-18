use super::primitives::{
    bento_card, card_header, pill_badge, primary_button, secondary_button, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::theme::{format_bytes, ThemePalette};
use atlas_scanner::ai_advisor::LlmProvider;
use gpui::{div, prelude::*, px, Context, Div, FontWeight};
pub(super) fn render_settings(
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
        let btn = if active {
            primary_button(format!("ai-prov-{}", idx), *label, p)
        } else {
            secondary_button(format!("ai-prov-{}", idx), *label, p)
        };
        provider_row = provider_row.child(btn.on_click(cx.listener(move |this, _, _, cx| {
            this.update_ai_advisor(ai_enabled, prov_val, cx);
        })));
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
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.success)
                    .child(format!(
                        "Metadata-only payload preview ({} items, zero file contents):",
                        prev.items.len()
                    )),
            )
            .children(prev.items.iter().take(6).map(|it| {
                div().text_xs().text_color(p.text_secondary).child(format!(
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
        .gap(px(18.0))
        .child(
            bento_card(p)
                .child(card_header(
                    "Accessibility & Safety Preferences",
                    Some("Persisted locally in settings.json alongside the ATLAS web dashboard"),
                    Some(pill_badge("WCAG AAA Ready", BadgeTone::Blue, p)),
                    p,
                ))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(format!("UI Font Scale: {}%", st.font_scale)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.0))
                                .child(
                                    secondary_button("font-dec", "-10%", p).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.adjust_font_scale(-10, cx)
                                        }),
                                    ),
                                )
                                .child(
                                    secondary_button("font-inc", "+10%", p).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.adjust_font_scale(10, cx)
                                        }),
                                    ),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(format!(
                                    "Reduced Motion: {}",
                                    if st.reduced_motion { "ON" } else { "OFF" }
                                )),
                        )
                        .child(
                            secondary_button("toggle-rm", "Toggle Reduced Motion", p).on_click(
                                cx.listener(|this, _, _, cx| this.toggle_reduced_motion(cx)),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(format!(
                                    "Read-Only Tray Growth Alerts: {} ({} GB / {}h)",
                                    if st.tray_alerts_enabled { "ON" } else { "OFF" },
                                    st.tray_alert_threshold_gb,
                                    st.tray_alert_interval_hours
                                )),
                        )
                        .child(
                            secondary_button("toggle-tray", "Toggle Tray Alerts", p).on_click(
                                cx.listener(|this, _, _, cx| this.toggle_tray_alerts(cx)),
                            ),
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
            bento_card(p)
                .child(card_header(
                    "Optional BYO-LLM AI Advisor (Read-Only)",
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
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_xs()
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
                .child(preview_box),
        )
}
