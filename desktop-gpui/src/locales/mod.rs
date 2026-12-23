pub mod ar;
pub mod de;
pub mod en;
pub mod es;
pub mod ja;
pub mod ko;
pub mod tr;
pub mod zh;

#[cfg(test)]
mod parity_tests {
    use crate::backend::{
        executable_safe_cleaners_bytes, is_executable_cleaner_item, is_guided_cli_cleaner_item,
    };
    use crate::i18n::{en_keys, locale_entries, t, t_fmt, Lang};
    use crate::theme::{ChartPaletteId, ThemeMode, ThemePalette, TREEMAP_OTHER_COLOR};
    use crate::views::primitives::{wildcard_match_linear, PrecisionFilterState};
    use atlas_scanner::cleaners::{AllCleanersReport, CleanerItem, CleanerScanReport};
    use gpui::{px, rgb};
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::Instant;

    fn extract_placeholders(value: &str) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        let bytes = value.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                if let Some(rel_end) = value[i + 1..].find('}') {
                    let end = i + 1 + rel_end;
                    let token = &value[i + 1..end];
                    if !token.is_empty()
                        && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        *counts.entry(token.to_string()).or_insert(0) += 1;
                    }
                    i = end + 1;
                    continue;
                }
            }
            i += 1;
        }
        counts
    }

    fn sample_cleaner_item(
        action_kind: &str,
        info_only: bool,
        blocked_reason: Option<&str>,
        command_preview: Option<&str>,
        risk: &str,
        requires_admin: bool,
        size_bytes: u64,
    ) -> CleanerItem {
        CleanerItem {
            id: "test-cleaner-1".to_string(),
            cleaner: "Windows Update".to_string(),
            subcategory: "Cache".to_string(),
            label: "Sample Cleaner Item".to_string(),
            path: r"C:\Temp\sample_cache.tmp".to_string(),
            size_bytes,
            size_mb: (size_bytes as f64) / 1_048_576.0,
            age_days: Some(14),
            last_used: None,
            risk: risk.to_string(),
            preselected: true,
            action_kind: action_kind.to_string(),
            command_preview: command_preview.map(str::to_string),
            requires_admin,
            info_only,
            reason: "Reproducible cache".to_string(),
            blocked_reason: blocked_reason.map(str::to_string),
            model_name: None,
            is_dir: action_kind == "recycle_dir",
        }
    }

    #[test]
    fn all_eight_locales_have_exact_key_and_placeholder_parity() {
        let canonical_keys = en_keys();
        assert!(
            !canonical_keys.is_empty(),
            "canonical English catalog must not be empty"
        );

        // Verify English itself has zero duplicate keys and zero empty values.
        let mut en_map: BTreeMap<&'static str, &'static str> = BTreeMap::new();
        for &(k, v) in locale_entries(Lang::En) {
            assert!(
                en_map.insert(k, v).is_none(),
                "duplicate key in en locale: {k}"
            );
            assert!(!v.trim().is_empty(), "empty value in en locale for key {k}");
        }
        let expected_key_set: BTreeSet<&'static str> = canonical_keys.iter().copied().collect();
        assert_eq!(en_map.len(), expected_key_set.len());

        for lang in Lang::ALL {
            let entries = locale_entries(lang);
            let mut seen: BTreeMap<&'static str, &'static str> = BTreeMap::new();
            for &(k, v) in entries {
                assert!(
                    seen.insert(k, v).is_none(),
                    "duplicate key in {lang:?} locale: {k}"
                );
                assert!(
                    !v.trim().is_empty(),
                    "empty translation in {lang:?} for key {k}"
                );
            }

            let actual_key_set: BTreeSet<&'static str> = seen.keys().copied().collect();
            let missing: Vec<_> = expected_key_set
                .difference(&actual_key_set)
                .copied()
                .collect();
            let extra: Vec<_> = actual_key_set
                .difference(&expected_key_set)
                .copied()
                .collect();

            assert!(
                missing.is_empty(),
                "{lang:?} is missing {} key(s): {missing:?}",
                missing.len()
            );
            assert!(
                extra.is_empty(),
                "{lang:?} has {} extra key(s): {extra:?}",
                extra.len()
            );

            // Verify every placeholder token matches en.rs identically and t()/t_fmt() work.
            for (&k, &en_val) in &en_map {
                let loc_val = seen[k];
                let en_ph = extract_placeholders(en_val);
                let loc_ph = extract_placeholders(loc_val);
                assert_eq!(
                    loc_ph, en_ph,
                    "placeholder mismatch for key `{k}` in {lang:?}: expected {en_ph:?}, got {loc_ph:?} (value: `{loc_val}`)"
                );
                assert_eq!(t(lang, k), loc_val, "t({lang:?}, `{k}`) mismatch");

                if !en_ph.is_empty() {
                    let params: Vec<(&str, String)> = en_ph
                        .keys()
                        .map(|name| (name.as_str(), format!("VAL_{name}")))
                        .collect();
                    let rendered = t_fmt(lang, k, &params);
                    for name in en_ph.keys() {
                        assert!(
                            !rendered.contains(&format!("{{{name}}}")),
                            "unsubstituted placeholder `{{{name}}}` in {lang:?} for `{k}`: `{rendered}`"
                        );
                        assert!(
                            rendered.contains(&format!("VAL_{name}")),
                            "missing substituted value for `{{{name}}}` in {lang:?} for `{k}`: `{rendered}`"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn non_english_locales_are_actually_translated() {
        // Guard against accidental English fallback copies in any of the 7 non-English locales.
        // Intentional brand/technical tokens (ATLAS, Ctrl+K, Simple, Software, Updates, etc.) are a small fraction.
        let en_map: BTreeMap<&'static str, &'static str> =
            locale_entries(Lang::En).iter().copied().collect();
        for lang in Lang::ALL {
            if lang == Lang::En {
                continue;
            }
            let identical_count = locale_entries(lang)
                .iter()
                .filter(|&&(k, v)| en_map.get(k).copied() == Some(v))
                .count();
            assert!(
                identical_count <= 10,
                "{lang:?} has too many untranslated strings identical to English ({identical_count})"
            );
        }
    }

    #[test]
    fn rtl_contract_matches_eight_language_spec() {
        assert_eq!(Lang::ALL.len(), 8);
        assert!(Lang::Ar.is_rtl(), "Arabic must be RTL");
        for lang in Lang::ALL {
            if lang != Lang::Ar {
                assert!(!lang.is_rtl(), "{lang:?} must be LTR");
            }
            assert_eq!(Lang::from_code(lang.code()), lang);
            assert!(!lang.label().trim().is_empty());
            assert!(!lang.english_name().trim().is_empty());
        }
        assert_eq!(Lang::from_code("zh-CN"), Lang::Zh);
        assert_eq!(Lang::from_code("zh-Hans"), Lang::Zh);
        assert_eq!(Lang::from_code("AR"), Lang::Ar);
        assert_eq!(Lang::from_code("unknown-locale"), Lang::En);
    }

    #[test]
    fn theme_palette_tokens_match_dashboard_light_dark_and_high_contrast() {
        let light = ThemePalette::atlas_light();
        assert!(!light.is_dark);
        assert!(!light.high_contrast);
        assert_eq!(light.bg_app, gpui::rgba(0xf3f3f3d8));
        assert_eq!(light.bg_content, gpui::rgba(0xffffffd9));
        assert_eq!(light.bg_sidebar, gpui::rgba(0xf3f3f300));
        assert_eq!(light.bg_topbar, gpui::rgba(0xf3f3f300));
        assert_eq!(light.bg_surface, gpui::rgba(0xffffffeb));
        assert_eq!(light.bg_surface_alt, gpui::rgba(0xf9f9f9e0));
        assert_eq!(light.border, gpui::rgba(0x00000014));
        assert_eq!(light.text_primary, gpui::rgba(0x000000e6));
        assert_eq!(light.accent, rgb(0x005fb8));
        assert_eq!(light.accent_text, rgb(0x005fb8));
        assert_eq!(light.treemap_other, TREEMAP_OTHER_COLOR);
        assert_eq!(light.card_shadows().len(), 2);
        assert_eq!(light.modal_shadows().len(), 1);

        let dark = ThemePalette::atlas_dark();
        assert!(dark.is_dark);
        assert!(!dark.high_contrast);
        assert_eq!(dark.bg_app, gpui::rgba(0x202020d6));
        assert_eq!(dark.bg_content, gpui::rgba(0x141414db));
        assert_eq!(dark.bg_sidebar, gpui::rgba(0x00000000));
        assert_eq!(dark.bg_topbar, gpui::rgba(0x00000000));
        assert_eq!(dark.bg_surface, gpui::rgba(0x2c2c2ce6));
        assert_eq!(dark.bg_surface_alt, gpui::rgba(0xffffff0d));
        assert_eq!(dark.border, gpui::rgba(0xffffff14));
        assert_eq!(dark.text_primary, gpui::rgba(0xffffffef));
        assert_eq!(dark.accent, rgb(0x60cdff));
        assert_eq!(dark.accent_text, rgb(0x60cdff));
        assert_eq!(dark.card_shadows().len(), 1);
        assert_eq!(dark.modal_shadows().len(), 1);

        let hc = ThemePalette::high_contrast();
        assert!(hc.is_dark);
        assert!(hc.high_contrast);
        assert_eq!(hc.bg_app, rgb(0x000000));
        assert_eq!(hc.bg_sidebar, rgb(0x0a0a0a));
        assert_eq!(hc.bg_surface, rgb(0x0a0a0a));
        assert_eq!(hc.border, rgb(0xffffff));
        assert_eq!(hc.text_primary, rgb(0xffffff));
        assert_eq!(hc.accent, rgb(0xffff00));
        assert_eq!(hc.accent_fg, rgb(0x000000));
        assert_eq!(hc.chart_palette, ChartPaletteId::OkabeIto);
        assert!(hc.card_shadows().is_empty());
        assert!(hc.modal_shadows().is_empty());

        // ThemePalette::resolve respects explicit modes and HC Okabe-Ito default promotion.
        let resolved_dark =
            ThemePalette::resolve(ThemeMode::Dark, false, ChartPaletteId::Viridis, 115);
        assert!(resolved_dark.is_dark);
        assert!(!resolved_dark.high_contrast);
        assert_eq!(resolved_dark.bg_app, gpui::rgba(0x202020d6));
        assert_eq!(resolved_dark.chart_palette, ChartPaletteId::Viridis);
        assert_eq!(resolved_dark.treemap_bars, ChartPaletteId::Viridis.colors());
        assert_eq!(resolved_dark.font_scale, 115);

        let resolved_hc =
            ThemePalette::resolve(ThemeMode::Light, true, ChartPaletteId::Default, 125);
        assert!(resolved_hc.high_contrast);
        assert_eq!(resolved_hc.bg_app, rgb(0x000000));
        assert_eq!(resolved_hc.chart_palette, ChartPaletteId::OkabeIto);
        assert_eq!(resolved_hc.treemap_bars, ChartPaletteId::OkabeIto.colors());
    }

    #[test]
    fn all_four_chart_palettes_and_treemap_tail_color_match_blueprint() {
        assert_eq!(ChartPaletteId::ALL.len(), 4);
        assert_eq!(TREEMAP_OTHER_COLOR, rgb(0x64748b));

        assert_eq!(
            ChartPaletteId::Default.colors(),
            [
                rgb(0x3b82f6),
                rgb(0x7c3aed),
                rgb(0xf43f5e),
                rgb(0xf59e0b),
                rgb(0x0ea5e9),
                rgb(0x6366f1),
                rgb(0xfb7185),
                rgb(0x94a3b8),
            ]
        );
        assert_eq!(
            ChartPaletteId::OkabeIto.colors(),
            [
                rgb(0x0072b2),
                rgb(0xe69f00),
                rgb(0x009e73),
                rgb(0xd55e00),
                rgb(0xcc79a7),
                rgb(0x56b4e9),
                rgb(0xf0e442),
                rgb(0x332288),
            ]
        );
        assert_eq!(
            ChartPaletteId::Viridis.colors(),
            [
                rgb(0x440154),
                rgb(0x46327e),
                rgb(0x365c8d),
                rgb(0x277f8e),
                rgb(0x1fa187),
                rgb(0x4ac16d),
                rgb(0xa0da39),
                rgb(0xfde725),
            ]
        );
        assert_eq!(
            ChartPaletteId::Cividis.colors(),
            [
                rgb(0x00224e),
                rgb(0x123570),
                rgb(0x3b496c),
                rgb(0x575d6d),
                rgb(0x707173),
                rgb(0x8a8678),
                rgb(0xa59c74),
                rgb(0xfdea45),
            ]
        );

        for palette in ChartPaletteId::ALL {
            assert_eq!(ChartPaletteId::from_str_lossy(palette.as_str()), palette);
            assert!(!palette.label().is_empty());
        }
    }

    #[test]
    fn font_px_scales_monotonically_across_90_to_150_percent_and_clamps() {
        let mut prev_body = px(0.0);
        for scale in 90u16..=150u16 {
            let p = ThemePalette::atlas_light().with_font_scale(scale);
            assert_eq!(p.font_scale, scale);

            let expected_body = px((13.0 * (scale as f32) / 100.0).round());
            assert_eq!(p.text_body_px(), expected_body);
            assert!(
                p.text_body_px() >= prev_body,
                "font_px must be monotonically non-decreasing at scale={scale}"
            );
            prev_body = p.text_body_px();

            // Verify typography hierarchy holds at every scale step.
            assert!(p.text_xs_px() <= p.text_sm_px());
            assert!(p.text_sm_px() <= p.text_body_px());
            assert!(p.text_body_px() <= p.text_card_title_px());
            assert!(p.text_card_title_px() <= p.text_heading_px());
            assert!(p.text_heading_px() <= p.text_kpi_px());
            assert!(p.text_kpi_px() <= p.text_hero_px());
        }

        // Clamping boundaries below 90 and above 150.
        let p_low = ThemePalette::atlas_light().with_font_scale(50);
        assert_eq!(p_low.font_scale, 90);
        assert_eq!(p_low.font_px(20.0), px(18.0));

        let p_high = ThemePalette::atlas_light().with_font_scale(220);
        assert_eq!(p_high.font_scale, 150);
        assert_eq!(p_high.font_px(20.0), px(30.0));
        assert_eq!(p_high.text_hero_px(), px(60.0));
    }

    #[test]
    fn cleaner_item_executable_and_guided_cli_contracts_align() {
        let exec_file = sample_cleaner_item("recycle_file", false, None, None, "safe", false, 1000);
        assert!(is_executable_cleaner_item(&exec_file));
        assert!(!is_guided_cli_cleaner_item(&exec_file));

        let exec_dir = sample_cleaner_item("recycle_dir", false, None, None, "safe", false, 2000);
        assert!(is_executable_cleaner_item(&exec_dir));
        assert!(!is_guided_cli_cleaner_item(&exec_dir));

        let blocked = sample_cleaner_item(
            "recycle_file",
            false,
            Some("Protected by exclusion rule"),
            None,
            "safe",
            false,
            4000,
        );
        assert!(!is_executable_cleaner_item(&blocked));
        assert!(!is_guided_cli_cleaner_item(&blocked));

        let guided_cli = sample_cleaner_item(
            "info_only",
            true,
            None,
            Some("docker system prune --volumes"),
            "moderate",
            false,
            8000,
        );
        assert!(!is_executable_cleaner_item(&guided_cli));
        assert!(is_guided_cli_cleaner_item(&guided_cli));

        let info_no_cmd = sample_cleaner_item("info_only", true, None, None, "safe", false, 16000);
        assert!(!is_executable_cleaner_item(&info_no_cmd));
        assert!(!is_guided_cli_cleaner_item(&info_no_cmd));

        let info_blank_cmd = sample_cleaner_item(
            "info_only",
            true,
            None,
            Some("   \t  "),
            "safe",
            false,
            16000,
        );
        assert!(!is_executable_cleaner_item(&info_blank_cmd));
        assert!(!is_guided_cli_cleaner_item(&info_blank_cmd));

        let non_recycle_action = sample_cleaner_item(
            "shell_command",
            false,
            None,
            Some("cleanmgr"),
            "safe",
            false,
            500,
        );
        assert!(!is_executable_cleaner_item(&non_recycle_action));
        assert!(!is_guided_cli_cleaner_item(&non_recycle_action));

        // Verify executable_safe_cleaners_bytes excludes admin, non-safe, blocked, and guided CLI items.
        let admin_safe = sample_cleaner_item("recycle_file", false, None, None, "safe", true, 5000);
        let moderate_exec =
            sample_cleaner_item("recycle_file", false, None, None, "moderate", false, 9000);

        let report = AllCleanersReport {
            generated_at: "2026-12-18T00:00:00Z".to_string(),
            total_cleanable_bytes: 0,
            total_cleanable_mb: 0.0,
            total_items: 7,
            reports: vec![CleanerScanReport {
                cleaner: "Mixed".to_string(),
                min_age_days: 7,
                scanned_roots: Vec::new(),
                total_cleanable_bytes: 0,
                total_cleanable_mb: 0.0,
                item_count: 7,
                info_items: Vec::new(),
                items: vec![
                    exec_file,
                    exec_dir,
                    blocked,
                    guided_cli,
                    info_no_cmd,
                    admin_safe,
                    moderate_exec,
                ],
                notes: Vec::new(),
            }],
        };
        assert_eq!(executable_safe_cleaners_bytes(&report), 3000);
    }

    #[test]
    fn precision_filter_wildcard_match_is_redos_safe_and_accurate() {
        // Basic glob correctness
        assert!(wildcard_match_linear("*.mp4", "demo_video.mp4"));
        assert!(wildcard_match_linear("report_202?.pdf", "report_2026.pdf"));
        assert!(!wildcard_match_linear(
            "report_202?.pdf",
            "report_20260.pdf"
        ));
        assert!(wildcard_match_linear("a*b*c", "axxxbyyyc"));
        assert!(wildcard_match_linear("***", "anything"));
        assert!(wildcard_match_linear("", ""));
        assert!(!wildcard_match_linear("", "nonempty"));

        // Pathological ReDoS patterns that cause exponential backtracking in naive regex/glob engines.
        let long_a = "a".repeat(25_000);
        let start = Instant::now();
        assert!(!wildcard_match_linear("a*a*a*a*a*b", &long_a));
        assert!(!wildcard_match_linear(
            "*a*a*a*a*a*a*a*a*a*a*a*a*b",
            &long_a
        ));
        let elapsed = start.elapsed();
        assert!(
            elapsed.as_millis() < 250,
            "wildcard_match_linear took too long ({elapsed:?}) on pathological input"
        );

        // Multi-facet PrecisionFilterState::matches check
        let filter = PrecisionFilterState {
            ext_include: "mp4, mkv".to_string(),
            ext_exclude: "tmp".to_string(),
            min_mb: "10".to_string(),
            max_mb: "500".to_string(),
            min_age_days: "30".to_string(),
            max_age_days: "365".to_string(),
            folder_scope: r"c:\users\videos".to_string(),
            pattern: "clip_*.mp4".to_string(),
        };
        assert_eq!(filter.active_count(), 8);
        assert!(filter.matches(
            "Clip_01.mp4",
            r"C:\Users\Videos\Clip_01.mp4",
            50 * 1_048_576,
            Some(90),
        ));
        // Wrong extension
        assert!(!filter.matches(
            "Clip_01.zip",
            r"C:\Users\Videos\Clip_01.zip",
            50 * 1_048_576,
            Some(90),
        ));
        // Below min_mb
        assert!(!filter.matches(
            "Clip_01.mp4",
            r"C:\Users\Videos\Clip_01.mp4",
            2 * 1_048_576,
            Some(90),
        ));
        // Too young
        assert!(!filter.matches(
            "Clip_01.mp4",
            r"C:\Users\Videos\Clip_01.mp4",
            50 * 1_048_576,
            Some(5),
        ));
        // Pathological pattern via PrecisionFilterState::matches
        let redos_filter = PrecisionFilterState {
            pattern: "a*a*a*a*a*b".to_string(),
            ..PrecisionFilterState::default()
        };
        let t0 = Instant::now();
        assert!(!redos_filter.matches(&long_a, r"C:\Temp\file", 1024, Some(1)));
        assert!(
            t0.elapsed().as_millis() < 250,
            "PrecisionFilterState::matches must remain linear-time on pathological glob"
        );
    }
}
