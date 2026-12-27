use super::primitives::{
    bento_card, card_header, chart_table_toggle, danger_button, disabled_button, finite_clamp_f32,
    mono_text, pill_badge, primary_button, render_freshness_bar, rtl_row, secondary_button,
    subtle_button, tab_pill, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::backend::CleanupPlanActionItem;
use crate::i18n::t;
use crate::nav::NavTab;
use crate::theme::{format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};
use std::collections::HashSet;

fn normalize_risk_tier(risk: &str, risk_tier: &str) -> &'static str {
    let combined = format!(
        "{} {}",
        risk.to_ascii_lowercase(),
        risk_tier.to_ascii_lowercase()
    );
    if combined.contains("safe") || combined.contains("low") {
        "safe"
    } else if combined.contains("advanced")
        || combined.contains("high")
        || combined.contains("archive")
    {
        "advanced"
    } else {
        "moderate"
    }
}

fn risk_tone(tier: &str) -> BadgeTone {
    match tier {
        "safe" => BadgeTone::Blue,
        "moderate" => BadgeTone::Amber,
        _ => BadgeTone::Coral,
    }
}

fn is_action_selected(app: &AtlasDesktopApp, action: &CleanupPlanActionItem) -> bool {
    let touched = !app.input_value("planner._touched").is_empty();
    if !touched && app.planner_selected_actions.is_empty() {
        normalize_risk_tier(&action.risk, &action.risk_tier) == "safe"
    } else {
        app.planner_selected_actions.contains(&action.id)
    }
}

fn ensure_planner_materialized(app: &mut AtlasDesktopApp) {
    if app.input_value("planner._touched").is_empty() {
        if app.planner_selected_actions.is_empty() {
            for a in &app.snapshot.cleanup_plan.actions {
                if normalize_risk_tier(&a.risk, &a.risk_tier) == "safe" {
                    app.planner_selected_actions.insert(a.id.clone());
                }
            }
        }
        app.input_values
            .insert("planner._touched".to_string(), "1".to_string());
    }
}

/// Typed execution route for a Cleanup Planner recommendation (A07).
#[derive(Debug, Clone, PartialEq, Eq)]
enum PlannerActionRoute {
    CleanerCategories(&'static [&'static str]),
    Duplicates,
    ManualOnly,
}

fn classify_planner_action_route(action: &CleanupPlanActionItem) -> PlannerActionRoute {
    let cat = action.category.trim().to_ascii_lowercase();
    let title = action.title.trim().to_ascii_lowercase();

    // Explicit manual-only recommendations that have no automatic safe cleaner route
    if title.contains("recycle bin")
        || matches!(
            cat.as_str(),
            "recycle bin"
                | "old installers"
                | "installers"
                | "old archives"
                | "archives"
                | "git worktrees"
                | "worktrees"
                | "large files"
                | "forgotten files"
                | "security"
                | "startup"
        )
        || title.contains("old installer")
        || title.contains("old archive")
        || title.contains("worktree")
    {
        return PlannerActionRoute::ManualOnly;
    }

    match cat.as_str() {
        "duplicates" | "duplicate files" | "exact duplicates" => PlannerActionRoute::Duplicates,
        "temp & caches" | "temporary files" | "windows" | "system caches" | "crash dumps" => {
            PlannerActionRoute::CleanerCategories(&["windows"])
        }
        "package caches" | "packages" | "dev environment" | "developer caches" => {
            PlannerActionRoute::CleanerCategories(&["packages", "ide_sdk"])
        }
        "project caches" | "build caches" => {
            PlannerActionRoute::CleanerCategories(&["game_engines", "python_venv"])
        }
        "ai models" | "ai model caches" | "ai hygiene" => {
            PlannerActionRoute::CleanerCategories(&["ai_models"])
        }
        "pro apps" | "creative caches" | "adobe" => {
            PlannerActionRoute::CleanerCategories(&["pro_apps", "creative_caches"])
        }
        "gaming" | "steam" | "gaming launchers" => {
            PlannerActionRoute::CleanerCategories(&["steam", "gaming_launchers"])
        }
        "gpu shaders" | "shader caches" => PlannerActionRoute::CleanerCategories(&["gpu_shaders"]),
        "electron apps" | "electron" | "messaging caches" => {
            PlannerActionRoute::CleanerCategories(&["electron"])
        }
        "browser caches" | "browsers" => PlannerActionRoute::CleanerCategories(&["browsers"]),
        _ => {
            // Structured fallback for legacy localized/free-form category strings
            if cat.contains("duplicate") || title.contains("duplicate") {
                PlannerActionRoute::Duplicates
            } else if cat.contains("temp") || title.contains("crash dump") {
                PlannerActionRoute::CleanerCategories(&["windows"])
            } else if cat.contains("package") {
                PlannerActionRoute::CleanerCategories(&["packages"])
            } else if cat.contains("browser") {
                PlannerActionRoute::CleanerCategories(&["browsers"])
            } else if cat.contains("ai model") {
                PlannerActionRoute::CleanerCategories(&["ai_models"])
            } else if cat.contains("shader") {
                PlannerActionRoute::CleanerCategories(&["gpu_shaders"])
            } else {
                PlannerActionRoute::ManualOnly
            }
        }
    }
}

/// Maps checked Cleanup Planner actions to specific cleaner categories and/or duplicate removal
/// using typed routing so "Preview & Clean Selected" strictly scopes to what the user checked.
fn map_planner_actions_to_targets(selected: &[&CleanupPlanActionItem]) -> (Vec<String>, bool) {
    let mut categories: Vec<String> = Vec::new();
    let mut seen: HashSet<&'static str> = HashSet::new();
    let mut include_duplicates = false;

    for action in selected {
        match classify_planner_action_route(action) {
            PlannerActionRoute::Duplicates => {
                include_duplicates = true;
            }
            PlannerActionRoute::CleanerCategories(cats) => {
                for &cat in cats {
                    if seen.insert(cat) {
                        categories.push(cat.to_string());
                    }
                }
            }
            PlannerActionRoute::ManualOnly => {}
        }
    }

    (categories, include_duplicates)
}

fn render_sim_bar_row(
    label: &str,
    used_gb: f64,
    free_gb: f64,
    total_gb: f64,
    is_rtl: bool,
    p: ThemePalette,
) -> Div {
    let denom = if total_gb.is_finite() {
        total_gb.max(1.0)
    } else {
        1.0
    };
    let used_ratio = finite_clamp_f32((used_gb / denom) as f32, 0.0, 1.0);
    let free_ratio = finite_clamp_f32((free_gb / denom) as f32, 0.0, 1.0);

    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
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
                        .child(label.to_string()),
                )
                .child(mono_text(p).text_color(p.text_secondary).child(format!(
                    "Used {} · Free {}",
                    format_gb(used_gb),
                    format_gb(free_gb)
                ))),
        )
        .child(
            rtl_row(is_rtl)
                .w_full()
                .h(px(16.0))
                .rounded(px(999.0))
                .bg(p.track_bg)
                .overflow_hidden()
                .child(
                    div()
                        .w(gpui::relative(used_ratio))
                        .h_full()
                        .bg(p.treemap_bars[1]),
                )
                .child(
                    div()
                        .w(gpui::relative(free_ratio))
                        .h_full()
                        .bg(p.treemap_bars[0]),
                ),
        )
}

pub(super) fn render_planner(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let plan = &app.snapshot.cleanup_plan;
    let actions = &plan.actions;

    let selected_actions: Vec<&CleanupPlanActionItem> = actions
        .iter()
        .filter(|a| is_action_selected(app, a))
        .collect();
    let selected_gb: f64 = selected_actions.iter().map(|a| a.recoverable_gb).sum();
    let exclusions_count = app.snapshot.settings.exclusions.len();

    let used_before = app.snapshot.summary.total_used_gb.max(0.0);
    let free_before = app.snapshot.summary.total_free_gb.max(0.0);
    let total_gb = (used_before + free_before).max(app.snapshot.summary.total_capacity_gb);
    let used_after = (used_before - selected_gb).max(0.0);
    let free_after = (free_before + selected_gb).min(total_gb);

    // Collect unique categories preserving order
    let mut categories: Vec<String> = Vec::new();
    let mut seen_cats: HashSet<String> = HashSet::new();
    for a in actions {
        let cat = if a.category.trim().is_empty() {
            "General".to_string()
        } else {
            a.category.clone()
        };
        if seen_cats.insert(cat.clone()) {
            categories.push(cat);
        }
    }

    // Active category filter (optional, stored via input_values or toggles all items in category)
    let active_cat_filter = app.input_value("planner.cat_filter").to_string();

    // Left Card: Reclaim Calculator
    let calc_card = bento_card(p)
        .flex_1()
        .min_w(px(340.0))
        .child(card_header(
            t(lang, "planner.selectedReclaim"),
            Some("Interactive dry-run reclaim calculator across approved risk tiers."),
            Some(pill_badge(
                format!("{exclusions_count} exclusion rule(s)"),
                if exclusions_count > 0 {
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
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(p.text_hero_px())
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(p.accent_text)
                        .child(format_gb(selected_gb)),
                )
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(format!(
                            "Selected {} of {} actions (Total recoverable: {})",
                            selected_actions.len(),
                            actions.len(),
                            format_gb(plan.total_recoverable_gb)
                        )),
                ),
        )
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(95.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(t(lang, "common.safe")),
                        )
                        .child(
                            mono_text(p)
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.accent_text)
                                .child(format_gb(plan.safe_gb)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(95.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(t(lang, "common.moderate")),
                        )
                        .child(
                            mono_text(p)
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.warning_text)
                                .child(format_gb(plan.moderate_gb)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(95.0))
                        .p(px(10.0))
                        .rounded(px(12.0))
                        .bg(p.bg_surface_alt)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child(t(lang, "common.advanced")),
                        )
                        .child(
                            mono_text(p)
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.danger_text)
                                .child(format_gb(plan.advanced_gb)),
                        ),
                ),
        )
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child({
                    if selected_actions.is_empty() {
                        disabled_button("Preview & Clean Selected (0)", p).into_any_element()
                    } else {
                        let (mapped_cats, include_dups) =
                            map_planner_actions_to_targets(&selected_actions);
                        let sel_count = selected_actions.len();
                        let label = format!("Cleanup Planner ({sel_count} selected)");
                        danger_button(
                            "plan-preview-clean",
                            format!("Preview & Clean Selected ({sel_count})"),
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_planner_selected_preview(
                                mapped_cats.clone(),
                                include_dups,
                                label.clone(),
                                cx,
                            );
                        }))
                        .into_any_element()
                    }
                })
                .child(
                    primary_button("plan-open-cleaners", t(lang, "planner.openCleaners"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_tab(NavTab::Cleaners, cx);
                        })),
                )
                .child(
                    secondary_button("plan-export-csv", t(lang, "common.exportCsv"), p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.trigger_export_plan_csv(cx);
                        }),
                    ),
                ),
        );

    // Right Card: Before vs After Storage Simulation
    let sim_body = if app.planner_view_table {
        let pct_before = if total_gb > 0.0 {
            (free_before / total_gb) * 100.0
        } else {
            0.0
        };
        let pct_after = if total_gb > 0.0 {
            (free_after / total_gb) * 100.0
        } else {
            0.0
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                rtl_row(is_rtl)
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(10.0))
                    .bg(p.bg_surface_alt)
                    .text_size(p.text_xs_px())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_muted)
                    .child(div().flex_1().child(t(lang, "common.status")))
                    .child(div().w(px(110.0)).child("Used GB"))
                    .child(div().w(px(110.0)).child("Free GB"))
                    .child(div().w(px(80.0)).child("Free %")),
            )
            .child(
                rtl_row(is_rtl)
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.bg_surface_alt)
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(
                        div()
                            .flex_1()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("Before Cleanup"),
                    )
                    .child(
                        mono_text(p)
                            .w(px(110.0))
                            .text_color(p.text_secondary)
                            .child(format_gb(used_before)),
                    )
                    .child(
                        mono_text(p)
                            .w(px(110.0))
                            .text_color(p.accent_text)
                            .child(format_gb(free_before)),
                    )
                    .child(
                        mono_text(p)
                            .w(px(80.0))
                            .text_color(p.text_muted)
                            .child(format!("{pct_before:.1}%")),
                    ),
            )
            .child(
                rtl_row(is_rtl)
                    .p(px(10.0))
                    .rounded(px(12.0))
                    .bg(p.accent_soft)
                    .border_1()
                    .border_color(p.border_strong)
                    .child(
                        div()
                            .flex_1()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.accent_text)
                            .child("After Selected Plan"),
                    )
                    .child(
                        mono_text(p)
                            .w(px(110.0))
                            .text_color(p.text_primary)
                            .child(format_gb(used_after)),
                    )
                    .child(
                        mono_text(p)
                            .w(px(110.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.accent_text)
                            .child(format_gb(free_after)),
                    )
                    .child(
                        mono_text(p)
                            .w(px(80.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.accent_text)
                            .child(format!("{pct_after:.1}%")),
                    ),
            )
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(render_sim_bar_row(
                "Before Cleanup",
                used_before,
                free_before,
                total_gb,
                is_rtl,
                p,
            ))
            .child(render_sim_bar_row(
                "After Selected Plan",
                used_after,
                free_after,
                total_gb,
                is_rtl,
                p,
            ))
            .child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .w(px(10.0))
                                            .h(px(10.0))
                                            .rounded(px(999.0))
                                            .bg(p.treemap_bars[1]),
                                    )
                                    .child(
                                        div()
                                            .text_size(p.text_xs_px())
                                            .text_color(p.text_secondary)
                                            .child("Used GB"),
                                    ),
                            )
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .w(px(10.0))
                                            .h(px(10.0))
                                            .rounded(px(999.0))
                                            .bg(p.treemap_bars[0]),
                                    )
                                    .child(
                                        div()
                                            .text_size(p.text_xs_px())
                                            .text_color(p.text_secondary)
                                            .child("Free GB"),
                                    ),
                            ),
                    )
                    .child(pill_badge(
                        format!("+{} Free Simulated", format_gb(selected_gb)),
                        BadgeTone::Green,
                        p,
                    )),
            )
    };

    let sim_card = bento_card(p)
        .flex_1()
        .min_w(px(380.0))
        .child(card_header(
            t(lang, "planner.beforeAfter"),
            Some("Live projection of total used vs free capacity after executing checked plan actions."),
            Some(chart_table_toggle(
                "planner-sim",
                app.planner_view_table,
                lang,
                p,
                |this, is_table, cx| {
                    this.planner_view_table = is_table;
                    cx.notify();
                },
                cx,
            )),
            p,
        ))
        .child(sim_body);

    // Filter Controls Card (Risk + Confidence + Category chips)
    let risk_opts = [
        ("all", t(lang, "common.all")),
        ("safe", t(lang, "common.safe")),
        ("moderate", t(lang, "common.moderate")),
        ("advanced", t(lang, "common.advanced")),
    ];
    let mut filter_row_1 = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("Risk:"),
        );
    for (id, label) in risk_opts {
        let active = app.planner_risk_filter.eq_ignore_ascii_case(id);
        let id_str = id.to_string();
        filter_row_1 = filter_row_1.child(
            tab_pill(format!("plan-risk-{id}"), label, active, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.planner_risk_filter = id_str.clone();
                    cx.notify();
                },
            )),
        );
    }
    filter_row_1 = filter_row_1.child(
        div()
            .pl(px(8.0))
            .text_size(p.text_xs_px())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_secondary)
            .child("Confidence:"),
    );
    for (id, label) in [
        ("all", t(lang, "common.all")),
        ("High", "High"),
        ("Medium", "Medium"),
    ] {
        let active = app.planner_confidence_filter.eq_ignore_ascii_case(id);
        let id_str = id.to_string();
        filter_row_1 = filter_row_1.child(
            tab_pill(format!("plan-conf-{id}"), label, active, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.planner_confidence_filter = id_str.clone();
                    cx.notify();
                },
            )),
        );
    }

    let mut cat_row = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .pt(px(8.0))
        .border_t_1()
        .border_color(p.border_subtle);

    let mut cat_chips = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_secondary)
                .child("Categories:"),
        )
        .child(
            tab_pill(
                "plan-cat-all",
                t(lang, "common.all"),
                active_cat_filter.is_empty(),
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.clear_input("planner.cat_filter", cx);
            })),
        );
    for (idx, cat) in categories.iter().enumerate() {
        let count_in_cat = actions
            .iter()
            .filter(|a| {
                let c = if a.category.trim().is_empty() {
                    "General"
                } else {
                    a.category.as_str()
                };
                c == cat.as_str()
            })
            .count();
        let active = active_cat_filter == *cat;
        let cat_val = cat.clone();
        cat_chips = cat_chips.child(
            tab_pill(
                format!("plan-cat-{idx}"),
                format!("{cat} ({count_in_cat})"),
                active,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.input_value("planner.cat_filter") == cat_val {
                    this.clear_input("planner.cat_filter", cx);
                } else {
                    this.set_input_value("planner.cat_filter", cat_val.clone(), cx);
                }
            })),
        );
    }

    cat_row = cat_row.child(cat_chips).child(
        rtl_row(is_rtl)
            .items_center()
            .gap(px(6.0))
            .child(
                subtle_button("plan-sel-safe", "Select Safe Only", BadgeTone::Blue, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.planner_selected_actions.clear();
                        for a in &this.snapshot.cleanup_plan.actions {
                            if normalize_risk_tier(&a.risk, &a.risk_tier) == "safe" {
                                this.planner_selected_actions.insert(a.id.clone());
                            }
                        }
                        this.input_values
                            .insert("planner._touched".to_string(), "1".to_string());
                        cx.notify();
                    }),
                ),
            )
            .child(
                secondary_button("plan-desel-all", "Deselect All", p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.planner_selected_actions.clear();
                        this.input_values
                            .insert("planner._touched".to_string(), "1".to_string());
                        cx.notify();
                    },
                )),
            ),
    );

    // Filtered Selectable Action Cards
    let filtered: Vec<&CleanupPlanActionItem> = actions
        .iter()
        .filter(|a| {
            let tier = normalize_risk_tier(&a.risk, &a.risk_tier);
            if app.planner_risk_filter != "all"
                && !app.planner_risk_filter.eq_ignore_ascii_case(tier)
            {
                return false;
            }
            if app.planner_confidence_filter != "all"
                && !a
                    .confidence
                    .eq_ignore_ascii_case(&app.planner_confidence_filter)
            {
                return false;
            }
            if !active_cat_filter.is_empty() {
                let c = if a.category.trim().is_empty() {
                    "General"
                } else {
                    a.category.as_str()
                };
                if c != active_cat_filter {
                    return false;
                }
            }
            true
        })
        .collect();

    let mut actions_list = div().flex().flex_col().gap(px(12.0));
    if filtered.is_empty() {
        actions_list = actions_list.child(
            bento_card(p).child(
                div()
                    .py(px(14.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child("No cleanup plan actions match the current risk, confidence, or category filters."),
            ),
        );
    } else {
        for (idx, a) in filtered.iter().enumerate() {
            let checked = is_action_selected(app, a);
            let tier = normalize_risk_tier(&a.risk, &a.risk_tier);
            let action_id = a.id.clone();

            actions_list = actions_list.child(
                div()
                    .id(SharedString::from(format!("plan-act-{idx}")))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .p(px(18.0))
                    .rounded(px(20.0))
                    .bg(if checked { p.accent_soft } else { p.bg_surface })
                    .border_1()
                    .border_color(if checked { p.border_strong } else { p.border })
                    .shadow(p.card_shadows())
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        ensure_planner_materialized(this);
                        if !this.planner_selected_actions.remove(&action_id) {
                            this.planner_selected_actions.insert(action_id.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        rtl_row(is_rtl)
                            .items_start()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                rtl_row(is_rtl)
                                    .items_start()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(10.0))
                                    .child(pill_badge(
                                        if checked { "[x]" } else { "[ ]" },
                                        if checked {
                                            BadgeTone::Blue
                                        } else {
                                            BadgeTone::Neutral
                                        },
                                        p,
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(5.0))
                                            .child(
                                                rtl_row(is_rtl)
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .text_size(p.text_body_px())
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(p.text_primary)
                                                            .child(a.title.clone()),
                                                    )
                                                    .child(pill_badge(
                                                        tier.to_uppercase(),
                                                        risk_tone(tier),
                                                        p,
                                                    ))
                                                    .when(!a.timeline.is_empty(), |el| {
                                                        el.child(pill_badge(
                                                            a.timeline.clone(),
                                                            BadgeTone::Neutral,
                                                            p,
                                                        ))
                                                    })
                                                    .child(pill_badge(
                                                        format!("Confidence: {}", a.confidence),
                                                        BadgeTone::Violet,
                                                        p,
                                                    )),
                                            )
                                            .when(!a.what_changes.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_size(p.text_xs_px())
                                                        .text_color(p.text_secondary)
                                                        .child(format!(
                                                            "What changes: {}",
                                                            a.what_changes
                                                        )),
                                                )
                                            })
                                            .when(!a.evidence.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .text_size(p.text_xs_px())
                                                        .text_color(p.text_secondary)
                                                        .child(format!("Evidence: {}", a.evidence)),
                                                )
                                            })
                                            .child(
                                                rtl_row(is_rtl)
                                                    .flex_wrap()
                                                    .gap(px(14.0))
                                                    .text_size(p.text_xs_px())
                                                    .text_color(p.text_muted)
                                                    .when(!a.performance_benefit.is_empty(), |r| {
                                                        r.child(format!(
                                                            "Benefit: {}",
                                                            a.performance_benefit
                                                        ))
                                                    })
                                                    .when(!a.reversibility.is_empty(), |r| {
                                                        r.child(format!(
                                                            "Reversibility: {}",
                                                            a.reversibility
                                                        ))
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .flex_shrink_0()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(p.text_heading_px())
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .text_color(p.accent_text)
                                            .child(format_gb(a.recoverable_gb)),
                                    )
                                    .when(!a.item_count.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_size(p.text_xs_px())
                                                .text_color(p.text_muted)
                                                .child(a.item_count.clone()),
                                        )
                                    }),
                            ),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_freshness_bar(app, p))
        .child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_start()
                .gap(px(16.0))
                .child(calc_card)
                .child(sim_card),
        )
        .child(bento_card(p).child(filter_row_1).child(cat_row))
        .child(actions_list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_action(id: &str, title: &str, category: &str) -> CleanupPlanActionItem {
        CleanupPlanActionItem {
            id: id.to_string(),
            title: title.to_string(),
            category: category.to_string(),
            risk: "safe".to_string(),
            risk_tier: "Low-Risk".to_string(),
            timeline: "Quick Wins".to_string(),
            recoverable_gb: 1.5,
            confidence: "High".to_string(),
            what_changes: String::new(),
            why_recommended: String::new(),
            performance_benefit: String::new(),
            risks: String::new(),
            reversibility: String::new(),
            evidence: String::new(),
            item_count: String::new(),
        }
    }

    #[test]
    fn typed_planner_action_route_separates_manual_from_automatic_categories() {
        let mk = |cat: &str, title: &str| sample_action("CLN-1", title, cat);
        assert_eq!(
            classify_planner_action_route(&mk("Duplicates", "Remove duplicates")),
            PlannerActionRoute::Duplicates
        );
        assert_eq!(
            classify_planner_action_route(&mk("Temp & Caches", "Clear temporary files")),
            PlannerActionRoute::CleanerCategories(&["windows"])
        );
        assert_eq!(
            classify_planner_action_route(&mk("Windows", "Empty Recycle Bin")),
            PlannerActionRoute::ManualOnly
        );
        assert_eq!(
            classify_planner_action_route(&mk("Old Installers", "Remove old installers")),
            PlannerActionRoute::ManualOnly
        );
        assert_eq!(
            classify_planner_action_route(&mk("Git Worktrees", "Remove inactive Git worktrees")),
            PlannerActionRoute::ManualOnly
        );
    }

    #[test]
    fn planner_action_mapping_scopes_to_selected_categories_only() {
        let ai = sample_action(
            "a1",
            "Review & Prune Unused Local AI Model Caches (HuggingFace / Ollama)",
            "AI Model Caches",
        );
        let (cats, include_dups) = map_planner_actions_to_targets(&[&ai]);
        assert_eq!(cats, vec!["ai_models".to_string()]);
        assert!(!include_dups);

        let dups = sample_action(
            "a2",
            "Remove Verified Exact Duplicate Files (BLAKE3 Confirmed)",
            "Duplicate Removal",
        );
        let (cats2, include_dups2) = map_planner_actions_to_targets(&[&dups]);
        assert!(cats2.is_empty());
        assert!(include_dups2);

        let temp = sample_action(
            "a3",
            "Clear User Temp Files & Old Crash Dumps",
            "Cache & Temp Cleanup",
        );
        let (cats3, include_dups3) = map_planner_actions_to_targets(&[&temp]);
        assert_eq!(cats3, vec!["windows".to_string()]);
        assert!(!include_dups3);
    }
}
