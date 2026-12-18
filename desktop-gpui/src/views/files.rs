use super::primitives::{
    bento_card, card_header, mono_text, pill_badge, render_freshness_bar,
    render_precision_filter_bar, rtl_row, secondary_button, subtle_button, tab_bar_container,
    tab_pill, text_input, truncate_str, BadgeTone,
};
use crate::app::AtlasDesktopApp;
use crate::backend::LargeFileItem;
use crate::i18n::{t, t_fmt, Lang};
use crate::theme::{format_bytes, format_gb, ThemePalette};
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

/// Converts civil date (YYYY, MM, DD) to days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn estimate_age_days(mtime: &str) -> Option<u64> {
    let date_part = mtime.trim().get(0..10)?;
    let mut parts = date_part.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let now_days = (SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() / 86_400) as i64;
    let file_days = days_from_civil(y, m, d);
    Some(now_days.saturating_sub(file_days).max(0) as u64)
}

fn localized_clutter_label(lang: Lang, key: &str, fallback: &str) -> String {
    let lower = key.to_ascii_lowercase();
    if lower.contains("temp") {
        t(lang, "files.tempFiles").to_string()
    } else if lower.contains("installer") {
        t(lang, "files.installers").to_string()
    } else if lower.contains("incomplete") || lower.contains("partial") {
        t(lang, "files.incomplete").to_string()
    } else if lower.contains("crash") || lower.contains("dump") {
        t(lang, "files.crashDumps").to_string()
    } else if !fallback.is_empty() {
        fallback.to_string()
    } else {
        key.replace('_', " ")
    }
}

/// File Intelligence page matching `dashboard/src/pages/FileIntelligencePage.tsx`.
pub(super) fn render_files(
    app: &AtlasDesktopApp,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let unnec = &app.snapshot.unnecessary;
    let all_files = &app.snapshot.largest_files;

    // 1. 4 Clutter Category KPI cards from `snapshot.unnecessary`
    let mut clutter_cards = rtl_row(is_rtl).flex_wrap().gap(px(14.0));
    if unnec.categories.is_empty() {
        let default_keys = [
            ("temp", "files.tempFiles", p.accent_text),
            ("installers", "files.installers", p.violet),
            ("incomplete", "files.incomplete", p.warning),
            ("crash", "files.crashDumps", p.danger_text),
        ];
        for (key, i18n_key, accent) in default_keys {
            clutter_cards = clutter_cards.child(
                bento_card(p)
                    .flex_1()
                    .min_w(px(190.0))
                    .p(px(16.0))
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .child(t(lang, i18n_key)),
                    )
                    .child(
                        div()
                            .text_size(p.text_kpi_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(accent)
                            .child("0.00 GB"),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child(format!(
                                "{} · {}",
                                t_fmt(lang, "common.items", &[("count", "0".to_string())]),
                                key
                            )),
                    ),
            );
        }
    } else {
        for (idx, cat) in unnec.categories.iter().take(4).enumerate() {
            let accent = p.treemap_bars[idx % p.treemap_bars.len()];
            let label = localized_clutter_label(lang, &cat.key, &cat.label);
            let metric = if cat.bytes > 0 || cat.gb > 0.0 {
                format_gb(cat.gb)
            } else {
                cat.count.to_string()
            };
            clutter_cards = clutter_cards.child(
                bento_card(p)
                    .flex_1()
                    .min_w(px(190.0))
                    .p(px(16.0))
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .child(label),
                    )
                    .child(
                        mono_text(p)
                            .text_size(p.text_kpi_px())
                            .font_weight(FontWeight::BOLD)
                            .text_color(accent)
                            .child(metric),
                    )
                    .child(
                        div()
                            .text_size(p.text_xs_px())
                            .text_color(p.text_muted)
                            .child(t_fmt(
                                lang,
                                "common.items",
                                &[("count", cat.count.to_string())],
                            )),
                    ),
            );
        }
    }

    // Build category filter list
    let mut category_set: BTreeSet<String> = BTreeSet::new();
    for f in all_files {
        if !f.category.trim().is_empty() {
            category_set.insert(f.category.clone());
        }
    }
    let mut categories = vec!["All".to_string()];
    categories.extend(category_set);

    // Filter + Sort
    let search_q = app.input_value("files.search").trim().to_ascii_lowercase();
    let precision = app.read_precision_filter("files");
    let verified_missing = all_files
        .iter()
        .filter(|f| app.files_live_status.get(&f.path) == Some(&false))
        .count();

    let mut filtered: Vec<&LargeFileItem> = all_files
        .iter()
        .filter(|f| {
            if app.files_category_filter != "All" && f.category != app.files_category_filter {
                return false;
            }
            if app.files_live_status.get(&f.path) == Some(&false) {
                return false;
            }
            if !search_q.is_empty() {
                let name_l = f.name.to_ascii_lowercase();
                let path_l = f.path.to_ascii_lowercase();
                let ext_l = f.ext.to_ascii_lowercase();
                if !name_l.contains(&search_q)
                    && !path_l.contains(&search_q)
                    && !ext_l.contains(&search_q)
                {
                    return false;
                }
            }
            if !precision.is_empty() {
                let age = estimate_age_days(&f.mtime);
                if !precision.matches(&f.name, &f.path, f.bytes, age) {
                    return false;
                }
            }
            true
        })
        .collect();

    match app.files_sort_by.as_str() {
        "name" => filtered.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        }),
        "mtime" => filtered.sort_by(|a, b| b.mtime.cmp(&a.mtime)),
        _ => filtered.sort_by_key(|a| std::cmp::Reverse(a.bytes)),
    }

    let verify_paths: Vec<String> = all_files.iter().take(150).map(|f| f.path.clone()).collect();

    let header_actions = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(pill_badge(
            format!("{} / {}", filtered.len(), all_files.len()),
            BadgeTone::Blue,
            p,
        ))
        .when(verified_missing > 0, |el| {
            el.child(pill_badge(
                format!("{verified_missing} missing hidden"),
                BadgeTone::Amber,
                p,
            ))
        })
        .when(unnec.empty_dirs_count > 0, |el| {
            el.child(pill_badge(
                format!("{} empty dirs", unnec.empty_dirs_count),
                BadgeTone::Neutral,
                p,
            ))
        })
        .child(
            subtle_button(
                "files-verify-live",
                t(lang, "common.verifyLive"),
                BadgeTone::Blue,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.verify_paths_live(verify_paths.clone(), cx);
            })),
        )
        .child(
            secondary_button("files-export-csv", t(lang, "common.exportCsv"), p).on_click(
                cx.listener(|this, _, _, cx| {
                    this.trigger_export_files_csv(cx);
                }),
            ),
        );

    // Search + Sort bar
    let search_and_sort = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(div().flex_1().min_w(px(240.0)).child(text_input(
            app,
            "files.search",
            t(lang, "files.searchPlaceholder"),
            p,
            cx,
        )))
        .child(
            tab_bar_container(is_rtl, p)
                .child(
                    tab_pill(
                        "files-sort-size",
                        t(lang, "common.size"),
                        app.files_sort_by != "mtime" && app.files_sort_by != "name",
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files_sort_by = "size".to_string();
                        cx.notify();
                    })),
                )
                .child(
                    tab_pill(
                        "files-sort-mtime",
                        t(lang, "common.modified"),
                        app.files_sort_by == "mtime",
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.files_sort_by = "mtime".to_string();
                        cx.notify();
                    })),
                )
                .child(
                    tab_pill("files-sort-name", "Name", app.files_sort_by == "name", p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.files_sort_by = "name".to_string();
                            cx.notify();
                        }),
                    ),
                ),
        );

    // Category filter chips
    let mut cat_chips = rtl_row(is_rtl).flex_wrap().items_center().gap(px(6.0));
    for (idx, cat) in categories.iter().take(12).enumerate() {
        let is_active = app.files_category_filter == *cat;
        let label = if cat == "All" {
            t(lang, "common.all").to_string()
        } else {
            cat.clone()
        };
        let cat_val = cat.clone();
        cat_chips = cat_chips.child(
            tab_pill(format!("files-cat-{idx}"), label, is_active, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.files_category_filter = cat_val.clone();
                    cx.notify();
                },
            )),
        );
    }

    // Quick Size / Extension / Age preset chips
    let cur_min_mb = app.input_value("files.min_mb").trim().to_string();
    let cur_ext = app.input_value("files.ext_include").trim().to_string();
    let cur_age = app.input_value("files.min_age").trim().to_string();

    let quick_chips = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            tab_pill("files-q-100mb", ">= 100 MB", cur_min_mb == "100", p).on_click(cx.listener(
                |this, _, _, cx| {
                    let next = if this.input_value("files.min_mb").trim() == "100" {
                        String::new()
                    } else {
                        "100".to_string()
                    };
                    this.set_input_value("files.min_mb", next, cx);
                },
            )),
        )
        .child(
            tab_pill("files-q-1gb", ">= 1 GB", cur_min_mb == "1024", p).on_click(cx.listener(
                |this, _, _, cx| {
                    let next = if this.input_value("files.min_mb").trim() == "1024" {
                        String::new()
                    } else {
                        "1024".to_string()
                    };
                    this.set_input_value("files.min_mb", next, cx);
                },
            )),
        )
        .child(
            tab_pill(
                "files-q-video",
                "Videos (mp4,mkv,mov)",
                cur_ext.eq_ignore_ascii_case("mp4,mkv,mov,avi"),
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let next = if this
                    .input_value("files.ext_include")
                    .trim()
                    .eq_ignore_ascii_case("mp4,mkv,mov,avi")
                {
                    String::new()
                } else {
                    "mp4,mkv,mov,avi".to_string()
                };
                this.set_input_value("files.ext_include", next, cx);
            })),
        )
        .child(
            tab_pill(
                "files-q-arch",
                "Archives (zip,7z,iso)",
                cur_ext.eq_ignore_ascii_case("zip,7z,rar,iso,tar,gz"),
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let next = if this
                    .input_value("files.ext_include")
                    .trim()
                    .eq_ignore_ascii_case("zip,7z,rar,iso,tar,gz")
                {
                    String::new()
                } else {
                    "zip,7z,rar,iso,tar,gz".to_string()
                };
                this.set_input_value("files.ext_include", next, cx);
            })),
        )
        .child(
            tab_pill(
                "files-q-inst",
                "Installers (exe,msi)",
                cur_ext.eq_ignore_ascii_case("exe,msi,msix"),
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let next = if this
                    .input_value("files.ext_include")
                    .trim()
                    .eq_ignore_ascii_case("exe,msi,msix")
                {
                    String::new()
                } else {
                    "exe,msi,msix".to_string()
                };
                this.set_input_value("files.ext_include", next, cx);
            })),
        )
        .child(
            tab_pill("files-q-old", "Age >= 180d", cur_age == "180", p).on_click(cx.listener(
                |this, _, _, cx| {
                    let next = if this.input_value("files.min_age").trim() == "180" {
                        String::new()
                    } else {
                        "180".to_string()
                    };
                    this.set_input_value("files.min_age", next, cx);
                },
            )),
        );

    // Bulk selection toolbar for visible rows
    let visible_paths: Vec<String> = filtered.iter().take(80).map(|f| f.path.clone()).collect();
    let bulk_bar = rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(format!(
                    "Showing {} of {} matching file(s) · Click any row to open Live Inspector",
                    visible_paths.len(),
                    filtered.len()
                )),
        )
        .child(
            rtl_row(is_rtl)
                .items_center()
                .gap(px(6.0))
                .when(!visible_paths.is_empty(), |el| {
                    let to_sel = visible_paths.clone();
                    el.child(
                        secondary_button("files-select-visible", "Select Visible", p).on_click(
                            cx.listener(move |this, _, _, cx| {
                                for path in &to_sel {
                                    this.selected_file_paths.insert(path.clone());
                                }
                                cx.notify();
                            }),
                        ),
                    )
                })
                .when(!app.selected_file_paths.is_empty(), |el| {
                    el.child(
                        secondary_button("files-clear-sel", t(lang, "common.clear"), p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.selected_file_paths.clear();
                                cx.notify();
                            }),
                        ),
                    )
                }),
        );

    // Table rows
    let mut rows = div().flex().flex_col().gap(px(8.0));
    if filtered.is_empty() {
        rows = rows.child(
            div()
                .py(px(20.0))
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t(lang, "common.noData")),
        );
    } else {
        for (idx, f) in filtered.iter().take(80).enumerate() {
            let is_sel = app.selected_file_paths.contains(&f.path);
            let is_fav = app.is_favorite(&f.path);
            let is_live_verified = app.files_live_status.get(&f.path) == Some(&true);

            let path_sel = f.path.clone();
            let path_inspect = f.path.clone();
            let path_recycle = f.path.clone();
            let path_copy = f.path.clone();
            let path_open = f.path.clone();
            let path_fav = f.path.clone();

            let size_label = if f.bytes > 0 {
                format_bytes(f.bytes)
            } else {
                format_gb(f.gb)
            };

            rows = rows.child(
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
                            .min_w(px(280.0))
                            .gap(px(10.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .id(SharedString::from(format!("fi-chk-{idx}")))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.selected_file_paths.remove(&path_sel) {
                                            this.selected_file_paths.insert(path_sel.clone());
                                        }
                                        cx.notify();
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
                                    .id(SharedString::from(format!("fi-row-{idx}")))
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .gap(px(3.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_inspector(path_inspect.clone(), cx);
                                    }))
                                    .child(
                                        rtl_row(is_rtl)
                                            .items_center()
                                            .gap(px(6.0))
                                            .when(is_live_verified, |el| {
                                                el.child(pill_badge("✓ Live", BadgeTone::Green, p))
                                            })
                                            .child(
                                                div()
                                                    .text_size(p.text_sm_px())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(truncate_str(&f.name, 48)),
                                            )
                                            .child(pill_badge(
                                                f.category.clone(),
                                                BadgeTone::Violet,
                                                p,
                                            ))
                                            .when(!f.ext.is_empty(), |el| {
                                                el.child(pill_badge(
                                                    f.ext.clone(),
                                                    BadgeTone::Neutral,
                                                    p,
                                                ))
                                            }),
                                    )
                                    .child(
                                        mono_text(p)
                                            .text_color(p.text_muted)
                                            .overflow_hidden()
                                            .child(truncate_str(&f.path, 96)),
                                    ),
                            ),
                    )
                    .child(
                        rtl_row(is_rtl)
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .px(px(6.0))
                                    .child(
                                        mono_text(p)
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(p.accent_text)
                                            .child(size_label),
                                    )
                                    .when(!f.mtime.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_size(p.font_px(10.0))
                                                .text_color(p.text_muted)
                                                .child(truncate_str(&f.mtime, 16)),
                                        )
                                    }),
                            )
                            .child(
                                subtle_button(
                                    SharedString::from(format!("fi-rec-{idx}")),
                                    t(lang, "common.moveToRecycleBin"),
                                    BadgeTone::Coral,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_dry_run_preview(
                                            vec![path_recycle.clone()],
                                            "File Intelligence",
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(
                                subtle_button(
                                    SharedString::from(format!("fi-copy-{idx}")),
                                    t(lang, "common.copyPath"),
                                    BadgeTone::Neutral,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.copy_text(path_copy.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                subtle_button(
                                    SharedString::from(format!("fi-open-{idx}")),
                                    t(lang, "common.openExplorer"),
                                    BadgeTone::Neutral,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_path_in_explorer(&path_open, cx);
                                    },
                                )),
                            )
                            .child(
                                subtle_button(
                                    SharedString::from(format!("fi-fav-{idx}")),
                                    if is_fav {
                                        t(lang, "common.unpinFavorite")
                                    } else {
                                        t(lang, "common.pinFavorite")
                                    },
                                    if is_fav {
                                        BadgeTone::Amber
                                    } else {
                                        BadgeTone::Neutral
                                    },
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.toggle_favorite(path_fav.clone(), cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
    }

    let files_table_card = bento_card(p)
        .child(card_header(
            t(lang, "files.title"),
            Some(t(lang, "files.subtitle")),
            Some(header_actions),
            p,
        ))
        .child(search_and_sort)
        .child(cat_chips)
        .child(quick_chips)
        .child(render_precision_filter_bar(app, "files", p, cx))
        .child(bulk_bar)
        .child(rows);

    div()
        .flex()
        .flex_col()
        .gap(px(18.0))
        .child(render_freshness_bar(app, p))
        .child(clutter_cards)
        .child(files_table_card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_conversion_and_age_estimator_are_safe() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10_957);
        assert!(estimate_age_days("2020-01-15T10:30:00Z").is_some_and(|d| d >= 365));
        assert!(estimate_age_days("not-a-date").is_none());
        assert!(estimate_age_days("مرحبا").is_none());
    }
}
