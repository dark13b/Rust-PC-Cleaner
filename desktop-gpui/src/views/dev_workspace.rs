use super::primitives::{
    bento_card, card_header, ltr_isolate, mono_path_text, mono_text, pill_badge, primary_button,
    render_freshness_bar, rtl_row, secondary_button, static_kpi_tile, tab_bar_container, tab_pill,
    BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::i18n::{t, t_fmt};
use crate::theme::{format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight};
use serde_json::Value;

fn severity_tone(status: &str) -> BadgeTone {
    let lower = status.to_ascii_lowercase();
    if lower.contains("dirty") || lower.contains("critical") || lower.contains("high") {
        BadgeTone::Coral
    } else if lower.contains("stale")
        || lower.contains("inactive")
        || lower.contains("warn")
        || lower.contains("completed")
    {
        BadgeTone::Amber
    } else if lower.contains("clean") || lower.contains("active") {
        BadgeTone::Blue
    } else {
        BadgeTone::Neutral
    }
}

fn fmt_mb_or_gb(mb: f64) -> String {
    if mb >= 1024.0 {
        format_gb(mb / 1024.0)
    } else {
        format!("{mb:.1} MB")
    }
}

fn render_projects_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let is_rtl = app.lang.is_rtl();
    let pro = &app.projects_json;
    let sum = pro.get("summary").unwrap_or(&Value::Null);
    let assets = pro
        .get("assets_by_type")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let caches = pro
        .get("project_caches")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let kpis = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(static_kpi_tile(
            "Protected Project Files",
            ltr_isolate(
                sum.get("total_protected_files")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Auto-shielded creative/dev assets".to_string(),
            p.violet,
            p,
        ))
        .child(static_kpi_tile(
            "Protected Volume",
            ltr_isolate(format_gb(
                sum.get("total_protected_gb")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            )),
            "Excluded from cleanup suggestions".to_string(),
            p.accent_text,
            p,
        ))
        .child(static_kpi_tile(
            "Asset Formats",
            ltr_isolate(
                sum.get("total_asset_types")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Detected project extensions".to_string(),
            p.text_primary,
            p,
        ))
        .child(static_kpi_tile(
            "Project Caches",
            ltr_isolate(format_gb(
                sum.get("project_cache_gb")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            )),
            "Reproducible build artifacts".to_string(),
            p.warning_text,
            p,
        ));

    let mut assets_list = div().flex().flex_col().gap(px(8.0));
    if assets.is_empty() {
        assets_list = assets_list.child(
            rtl_row(is_rtl)
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .py(px(6.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child("No protected project assets recorded yet. Run a scan to detect code and creative projects."),
                )
                .child(
                    primary_button("dev-assets-scan", t(app.lang, "topbar.refreshAudit"), p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_storage_scan(cx);
                        })),
                ),
        );
    } else {
        if assets.len() > 24 {
            assets_list = assets_list.child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(t_fmt(
                        app.lang,
                        "common.showingOf",
                        &[
                            ("shown", "24".to_string()),
                            ("total", assets.len().to_string()),
                        ],
                    )),
            );
        }
        for a in assets.iter().take(24) {
            let tool = a.get("tool").and_then(Value::as_str).unwrap_or("Project");
            let ext = a.get("ext").and_then(Value::as_str).unwrap_or("");
            let gb = a.get("gb").and_then(Value::as_f64).unwrap_or(0.0);
            let count = a.get("count").and_then(Value::as_u64).unwrap_or(0);
            let folders = a.get("folder_count").and_then(Value::as_u64).unwrap_or(0);

            assets_list = assets_list.child(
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
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(p.text_xs_px())
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(p.text_primary)
                                            .child(tool.to_string()),
                                    )
                                    .child(pill_badge(ltr_isolate(ext), BadgeTone::Violet, p)),
                            )
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_muted)
                                    .child(format!("{count} files across {folders} folder(s)")),
                            ),
                    )
                    .child(pill_badge(ltr_isolate(format_gb(gb)), BadgeTone::Blue, p)),
            );
        }
    }

    let assets_card = bento_card(p)
        .child(card_header(
            "Protected Assets by Type",
            Some("Source files and creative projects automatically shielded from cleanup."),
            Some(pill_badge(
                format!("{} type(s)", assets.len()),
                BadgeTone::Violet,
                p,
            )),
            p,
        ))
        .child(assets_list);

    let caches_card = if !caches.is_empty() {
        let mut cache_rows = div().flex().flex_col().gap(px(6.0));
        let shown_caches = caches.len().min(40);
        cache_rows = cache_rows.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t_fmt(
                    app.lang,
                    "common.showingOf",
                    &[
                        ("shown", shown_caches.to_string()),
                        ("total", caches.len().to_string()),
                    ],
                )),
        );
        for (idx, c) in caches.iter().take(40).enumerate() {
            let path = c
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let kind = c.get("kind").and_then(Value::as_str).unwrap_or("cache");
            let mb = c.get("size_mb").and_then(Value::as_f64).unwrap_or(0.0);
            let p_open = path.clone();

            cache_rows = cache_rows.child(
                rtl_row(is_rtl)
                    .flex_wrap()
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
                            .child(mono_path_text(&path, p).text_color(p.text_primary))
                            .child(
                                div()
                                    .text_size(p.text_xs_px())
                                    .text_color(p.text_muted)
                                    .child(kind.to_string()),
                            ),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(pill_badge(
                                ltr_isolate(fmt_mb_or_gb(mb)),
                                BadgeTone::Amber,
                                p,
                            ))
                            .child(
                                secondary_button(
                                    format!("proj-cache-open-{idx}"),
                                    t(app.lang, "common.openExplorer"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_path_in_explorer(&p_open, cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
        Some(
            bento_card(p)
                .child(card_header(
                    "Project Build Caches",
                    Some("Reproducible build/dependency caches inside detected projects."),
                    None,
                    p,
                ))
                .child(cache_rows),
        )
    } else {
        None
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(kpis)
        .child(assets_card)
        .when_some(caches_card, |el, c| el.child(c))
}

fn render_git_repos_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let is_rtl = app.lang.is_rtl();
    let git = &app.git_repos_json;
    let sum = git.get("summary").unwrap_or(&Value::Null);
    let repos = git
        .get("repositories")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let dup_clones = git
        .get("duplicate_clones")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let kpis = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(static_kpi_tile(
            "Repositories",
            ltr_isolate(
                sum.get("total_repositories")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Detected local clones".to_string(),
            p.accent_text,
            p,
        ))
        .child(static_kpi_tile(
            "Dirty / Unpushed",
            ltr_isolate(format!(
                "{} / {}",
                sum.get("dirty_repositories")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                sum.get("unpushed_repositories")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            )),
            "Repos needing attention".to_string(),
            p.danger_text,
            p,
        ))
        .child(static_kpi_tile(
            "Stale Branches",
            ltr_isolate(
                sum.get("total_stale_branches")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Gone or aged branches".to_string(),
            p.warning_text,
            p,
        ))
        .child(static_kpi_tile(
            "Duplicate Clones",
            ltr_isolate(
                sum.get("duplicate_clones_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Matching origin remotes".to_string(),
            p.violet,
            p,
        ))
        .child(static_kpi_tile(
            "Total Git Storage",
            ltr_isolate(format_gb(
                sum.get("total_storage_gb")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            )),
            "Working trees + .git history".to_string(),
            p.text_primary,
            p,
        ));

    let clones_card = if !dup_clones.is_empty() {
        let mut list = div().flex().flex_col().gap(px(8.0));
        for dc in dup_clones.iter().take(20) {
            let remote = dc.get("remote").and_then(Value::as_str).unwrap_or("");
            let count = dc.get("count").and_then(Value::as_u64).unwrap_or(0);
            let paths = dc
                .get("paths")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut item = div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(p.warning_soft)
                .border_1()
                .border_color(p.warning_border)
                .child(
                    mono_text(p)
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.warning_text)
                        .child(ltr_isolate(format!("{remote} ({count}x)"))),
                );
            for path_val in paths.iter().take(6) {
                if let Some(ps) = path_val.as_str() {
                    item = item.child(mono_path_text(ps, p).text_color(p.text_secondary));
                }
            }
            list = list.child(item);
        }
        Some(
            bento_card(p)
                .child(card_header(
                    "Duplicate Remote Clones",
                    Some("Multiple local directories pointing to the same Git remote."),
                    None,
                    p,
                ))
                .child(list),
        )
    } else {
        None
    };

    let mut rows = div().flex().flex_col().gap(px(6.0));
    if repos.is_empty() {
        rows = rows.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No Git repositories recorded in git_repos.json yet."),
        );
    } else {
        for (idx, r) in repos.iter().take(60).enumerate() {
            let name = r.get("name").and_then(Value::as_str).unwrap_or("repo");
            let path = r
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let branch = r
                .get("current_branch")
                .and_then(Value::as_str)
                .unwrap_or("—");
            let mod_cnt = r
                .get("uncommitted_changes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let unt_cnt = r
                .get("untracked_files")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let unpushed = r
                .get("unpushed_commits")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let mb = r.get("total_mb").and_then(Value::as_f64).unwrap_or(0.0);
            let status = r
                .get("activity_status")
                .and_then(Value::as_str)
                .unwrap_or("Active");
            let p_open = path.clone();

            rows = rows.child(
                rtl_row(is_rtl)
                    .flex_wrap()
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
                                rtl_row(is_rtl)
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(p.text_xs_px())
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(p.text_primary)
                                            .child(ltr_isolate(name)),
                                    )
                                    .child(pill_badge(ltr_isolate(branch), BadgeTone::Violet, p))
                                    .child(pill_badge(
                                        if mod_cnt > 0 || unt_cnt > 0 {
                                            format!("{mod_cnt} mod · {unt_cnt} new")
                                        } else {
                                            "Clean".to_string()
                                        },
                                        if mod_cnt > 0 || unt_cnt > 0 {
                                            BadgeTone::Coral
                                        } else {
                                            BadgeTone::Blue
                                        },
                                        p,
                                    ))
                                    .when(unpushed > 0, |el| {
                                        el.child(pill_badge(
                                            ltr_isolate(format!("↑{unpushed}")),
                                            BadgeTone::Amber,
                                            p,
                                        ))
                                    }),
                            )
                            .child(mono_path_text(&path, p).text_color(p.text_muted)),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(pill_badge(
                                ltr_isolate(fmt_mb_or_gb(mb)),
                                BadgeTone::Neutral,
                                p,
                            ))
                            .child(pill_badge(status.to_string(), severity_tone(status), p))
                            .child(
                                secondary_button(
                                    format!("git-open-{idx}"),
                                    t(app.lang, "common.openExplorer"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_path_in_explorer(&p_open, cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(kpis)
        .when_some(clones_card, |el, c| el.child(c))
        .child(
            bento_card(p)
                .child(card_header(
                    "Local Git Repositories",
                    Some(
                        "Branch hygiene, uncommitted state, and disk usage across detected repos.",
                    ),
                    Some(pill_badge(
                        format!("{} repo(s)", repos.len()),
                        BadgeTone::Blue,
                        p,
                    )),
                    p,
                ))
                .child(rows),
        )
}

fn render_worktrees_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let is_rtl = app.lang.is_rtl();
    let wt = &app.worktrees_json;
    let sum = wt.get("summary").unwrap_or(&Value::Null);
    let list = wt
        .get("worktrees")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let secondary: Vec<&Value> = list
        .iter()
        .filter(|w| {
            !w.get("is_primary")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .collect();

    let kpis = rtl_row(is_rtl)
        .flex_wrap()
        .gap(px(14.0))
        .child(static_kpi_tile(
            "Total Worktrees",
            ltr_isolate(
                sum.get("total_worktrees")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Primary + secondary".to_string(),
            p.text_primary,
            p,
        ))
        .child(static_kpi_tile(
            "Secondary Worktrees",
            ltr_isolate(
                sum.get("secondary_worktrees")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Linked extra checkouts".to_string(),
            p.accent_text,
            p,
        ))
        .child(static_kpi_tile(
            "Inactive / Completed",
            ltr_isolate(
                sum.get("inactive_or_completed_worktrees")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Safe to review".to_string(),
            p.warning_text,
            p,
        ))
        .child(static_kpi_tile(
            "Dirty Secondary",
            ltr_isolate(
                sum.get("dirty_secondary_worktrees")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    .to_string(),
            ),
            "Uncommitted changes present".to_string(),
            p.danger_text,
            p,
        ));

    let mut rows = div().flex().flex_col().gap(px(8.0));
    if secondary.is_empty() {
        rows = rows.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(format!(
                    "No secondary Git worktrees found ({} total detected).",
                    list.len()
                )),
        );
    } else {
        for (idx, w) in secondary.iter().take(50).enumerate() {
            let repo = w.get("repo_name").and_then(Value::as_str).unwrap_or("repo");
            let branch = w
                .get("branch")
                .and_then(Value::as_str)
                .unwrap_or("(detached)");
            let path = w
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let status = w.get("status").and_then(Value::as_str).unwrap_or("Active");
            let mb = w.get("size_mb").and_then(Value::as_f64).unwrap_or(0.0);
            let rec = w
                .get("recommendation")
                .and_then(Value::as_str)
                .unwrap_or("");
            let p_open = path.clone();

            rows = rows.child(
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
                                                    .child(ltr_isolate(repo)),
                                            )
                                            .child(pill_badge(
                                                ltr_isolate(branch),
                                                BadgeTone::Violet,
                                                p,
                                            )),
                                    )
                                    .child(mono_path_text(&path, p).text_color(p.text_muted)),
                            )
                            .child(
                                rtl_row(is_rtl)
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(pill_badge(status.to_string(), severity_tone(status), p))
                                    .child(pill_badge(
                                        ltr_isolate(fmt_mb_or_gb(mb)),
                                        BadgeTone::Neutral,
                                        p,
                                    ))
                                    .child(
                                        secondary_button(
                                            format!("wt-open-{idx}"),
                                            t(app.lang, "common.openExplorer"),
                                            p,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.open_path_in_explorer(&p_open, cx);
                                            }),
                                        ),
                                    ),
                            ),
                    )
                    .when(!rec.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_secondary)
                                .child(format!("Guidance: {rec}")),
                        )
                    }),
            );
        }
    }

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(kpis)
        .child(
            bento_card(p)
                .child(card_header(
                    "Secondary Git Worktrees",
                    Some("Review linked worktrees before removing them manually with git worktree remove."),
                    None,
                    p,
                ))
                .child(rows),
        )
}

fn render_ai_workspaces_tab(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let is_rtl = app.lang.is_rtl();
    let ai = &app.ai_workspaces_json;
    let ws = ai
        .get("workspaces")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let scratch = ai
        .get("scratch_projects")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let total_gb = ai
        .get("total_ai_workspace_gb")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);

    let mut ws_rows = div().flex().flex_col().gap(px(6.0));
    if ws.is_empty() {
        ws_rows = ws_rows.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No AI workspaces recorded in ai_workspaces.json yet."),
        );
    } else {
        for (idx, w) in ws.iter().take(40).enumerate() {
            let name = w.get("name").and_then(Value::as_str).unwrap_or("Workspace");
            let path = w
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let gb = w.get("size_gb").and_then(Value::as_f64).unwrap_or(0.0);
            let p_open = path.clone();

            ws_rows = ws_rows.child(
                rtl_row(is_rtl)
                    .flex_wrap()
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
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text_primary)
                                    .child(name.to_string()),
                            )
                            .child(mono_path_text(&path, p).text_color(p.text_muted)),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(pill_badge(ltr_isolate(format_gb(gb)), BadgeTone::Violet, p))
                            .child(
                                secondary_button(
                                    format!("aiws-open-{idx}"),
                                    t(app.lang, "common.openExplorer"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_path_in_explorer(&p_open, cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
    }

    let mut scratch_rows = div().flex().flex_col().gap(px(6.0));
    if scratch.is_empty() {
        scratch_rows = scratch_rows.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child("No scratch projects detected."),
        );
    } else {
        for (idx, sp) in scratch.iter().take(40).enumerate() {
            let name = sp.get("name").and_then(Value::as_str).unwrap_or("Scratch");
            let path = sp
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mb = sp.get("size_mb").and_then(Value::as_f64).unwrap_or(0.0);
            let age = sp.get("age_days").and_then(Value::as_u64).unwrap_or(0);
            let status = sp.get("status").and_then(Value::as_str).unwrap_or("Review");
            let p_open = path.clone();

            scratch_rows = scratch_rows.child(
                rtl_row(is_rtl)
                    .flex_wrap()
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
                                    .child(ltr_isolate(name)),
                            )
                            .child(mono_path_text(&path, p).text_color(p.text_muted)),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .items_center()
                            .gap(px(6.0))
                            .child(pill_badge(
                                ltr_isolate(fmt_mb_or_gb(mb)),
                                BadgeTone::Neutral,
                                p,
                            ))
                            .child(pill_badge(format!("{age}d"), BadgeTone::Neutral, p))
                            .child(pill_badge(status.to_string(), severity_tone(status), p))
                            .child(
                                secondary_button(
                                    format!("scratch-open-{idx}"),
                                    t(app.lang, "common.openExplorer"),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_path_in_explorer(&p_open, cx);
                                    },
                                )),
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
            bento_card(p)
                .child(card_header(
                    "AI & Model Workspaces",
                    Some(&format!(
                        "Total detected AI workspace footprint: {}",
                        format_gb(total_gb)
                    )),
                    Some(pill_badge(
                        ltr_isolate(format_gb(total_gb)),
                        BadgeTone::Violet,
                        p,
                    )),
                    p,
                ))
                .child(ws_rows),
        )
        .child(
            bento_card(p)
                .child(card_header(
                    "Scratch & Experiment Projects",
                    Some("Older prototype directories that may be candidates for archiving."),
                    None,
                    p,
                ))
                .child(scratch_rows),
        )
}

pub(super) fn render_dev_workspace(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();

    let tabs = tab_bar_container(is_rtl, p)
        .child(
            tab_pill(
                "dev-tab-0",
                t(lang, "nav.projects"),
                app.dev_sub_tab == 0,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dev_sub_tab = 0;
                cx.notify();
            })),
        )
        .child(
            tab_pill("dev-tab-1", t(lang, "nav.git"), app.dev_sub_tab == 1, p).on_click(
                cx.listener(|this, _, _, cx| {
                    this.dev_sub_tab = 1;
                    cx.notify();
                }),
            ),
        )
        .child(
            tab_pill(
                "dev-tab-2",
                t(lang, "nav.worktrees"),
                app.dev_sub_tab == 2,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dev_sub_tab = 2;
                cx.notify();
            })),
        )
        .child(
            tab_pill(
                "dev-tab-3",
                t(lang, "nav.aiWorkspaces"),
                app.dev_sub_tab == 3,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dev_sub_tab = 3;
                cx.notify();
            })),
        );

    let body = match app.dev_sub_tab {
        1 => render_git_repos_tab(app, p, cx),
        2 => render_worktrees_tab(app, p, cx),
        3 => render_ai_workspaces_tab(app, p, cx),
        _ => render_projects_tab(app, p, cx),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(render_freshness_bar(app, p))
        .child(tabs)
        .child(body)
}
