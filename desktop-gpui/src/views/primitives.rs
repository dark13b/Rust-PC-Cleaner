#![allow(dead_code)]

use crate::app::AtlasDesktopApp;
use crate::backend::DriveItem;
use crate::i18n::{t, t_fmt, Lang};
use crate::theme::{format_gb, ThemePalette};
use atlas_scanner::action::duplicate_proof::GroupParanoiaReport;
use atlas_scanner::ai_advisor::{OllamaLocalAuditOutcome, OllamaLocalStatus, SpaceStory};
use atlas_scanner::cleaners::audio_dups::AudioDupReport;
use atlas_scanner::cleaners::compress::{CompactAlgo, EntropyEstimate};
use atlas_scanner::cleaners::hygiene::CorruptFilesReport;
use atlas_scanner::cleaners::phase5_storage::{VssAuditReport, WslVhdxWorkflowReport};
use atlas_scanner::cleaners::sqlite_vacuum::SqliteVacuumScanReport;
use atlas_scanner::cleaners::winapp2_import::Winapp2ImportReport;
use gpui::{div, prelude::*, px, rgb, Context, Div, FontWeight, Rgba, SharedString};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Shared in-process state store for Phase 5 core views (`overview`, `storage`, `duplicates`, `cleaners`).
/// Lives in `primitives.rs` so core view polish compiles standalone without touching `app.rs`.
#[derive(Debug, Default)]
pub struct CorePhase5Store {
    /// Disk Map visualization mode: `0` = Treemap, `1` = Flame Graph, `2` = Table.
    pub storage_viz_mode: u8,

    // Overview: Cached Space Story + Local Ollama Auditor
    pub space_story_cache: Option<(String, SpaceStory)>,
    pub ollama_expanded: bool,
    pub ollama_status: Option<OllamaLocalStatus>,
    pub ollama_audit: Option<OllamaLocalAuditOutcome>,
    pub ollama_model: String,
    pub ollama_loading: bool,
    pub ollama_error: Option<String>,

    // Duplicates: Paranoia Byte-Verify, Hardlink Dedup, Similar Audio
    pub paranoia_verify_bytes: bool,
    pub paranoia_results: HashMap<String, GroupParanoiaReport>,
    pub last_hardlinked_paths: Vec<String>,
    pub audio_dup_report: Option<AudioDupReport>,
    pub selected_audio_paths: HashMap<String, HashSet<String>>,
    pub audio_loading: bool,
    pub audio_error: Option<String>,

    // Cleaners: Compact Algo + Shannon Entropy + Deep Hygiene panels
    pub compress_algo: CompactAlgo,
    pub entropy_cache: HashMap<String, EntropyEstimate>,
    pub corrupt_report: Option<CorruptFilesReport>,
    pub corrupt_loading: bool,
    pub corrupt_error: Option<String>,
    pub sqlite_scan: Option<SqliteVacuumScanReport>,
    pub sqlite_selected: HashSet<String>,
    pub sqlite_loading: bool,
    pub sqlite_error: Option<String>,
    pub vss_wsl: Option<(VssAuditReport, WslVhdxWorkflowReport)>,
    pub vss_loading: bool,
    pub vss_error: Option<String>,
    pub winapp2_report: Option<Winapp2ImportReport>,
    pub winapp2_error: Option<String>,

    // Shared UI polish state: collapsible PrecisionFilterBar prefixes & text_input cursor char indices
    pub filter_bars_collapsed: HashSet<String>,
    pub input_cursors: HashMap<String, usize>,
}

static CORE_PHASE5_STORE: OnceLock<Mutex<CorePhase5Store>> = OnceLock::new();

pub fn core_p5() -> MutexGuard<'static, CorePhase5Store> {
    CORE_PHASE5_STORE
        .get_or_init(|| Mutex::new(CorePhase5Store::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Toggles an audio duplicate copy while enforcing strict primary-copy protection
/// and the keep-at-least-one invariant. Returns `true` when the selection changed.
pub fn toggle_audio_selection(
    store: &mut CorePhase5Store,
    group_id: &str,
    total_items: usize,
    path: &str,
    is_primary: bool,
) -> bool {
    if is_primary {
        return false;
    }
    let set = store
        .selected_audio_paths
        .entry(group_id.to_string())
        .or_default();
    let already_selected = set.contains(path);
    if !already_selected && set.len().saturating_add(1) >= total_items {
        return false;
    }
    if already_selected {
        set.remove(path);
    } else {
        set.insert(path.to_string());
    }
    store.selected_audio_paths.retain(|_, s| !s.is_empty());
    true
}

/// Guards non-finite floats (`NaN`, `+-inf`) before clamping so GPUI `relative()` / `px()`
/// layout calculations never receive `NaN`.
pub fn finite_clamp_f64(value: f64, min: f64, max: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    }
}

pub fn finite_clamp_f32(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    }
}

/// Converts civil date (YYYY, MM, DD) to days since 1970-01-01 (Howard Hinnant's algorithm).
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Estimates age in whole days from an ISO-8601 date prefix (`YYYY-MM-DD...`).
/// Byte-boundary safe against non-ASCII strings.
pub fn estimate_age_days(mtime: &str) -> Option<u64> {
    let trimmed = mtime.trim();
    let b = trimmed.as_bytes();
    if b.len() < 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let y: i64 = trimmed[0..4].parse().ok()?;
    let m: u32 = trimmed[5..7].parse().ok()?;
    let d: u32 = trimmed[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let now_days = (SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() / 86_400) as i64;
    let file_days = days_from_civil(y, m, d);
    Some(now_days.saturating_sub(file_days).max(0) as u64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    Blue,
    Violet,
    Coral,
    Amber,
    Green,
    Neutral,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastVariant {
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub struct ToastNotification {
    pub id: u64,
    pub variant: ToastVariant,
    pub message: SharedString,
}

/// Reusable multi-facet precision filter state shared across Storage, Duplicates, Cleaners & Files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrecisionFilterState {
    pub ext_include: String,
    pub ext_exclude: String,
    pub min_mb: String,
    pub max_mb: String,
    pub min_age_days: String,
    pub max_age_days: String,
    pub folder_scope: String,
    pub pattern: String,
}

impl PrecisionFilterState {
    pub fn active_count(&self) -> usize {
        [
            &self.ext_include,
            &self.ext_exclude,
            &self.min_mb,
            &self.max_mb,
            &self.min_age_days,
            &self.max_age_days,
            &self.folder_scope,
            &self.pattern,
        ]
        .iter()
        .filter(|s| !s.trim().is_empty())
        .count()
    }

    pub fn is_empty(&self) -> bool {
        self.active_count() == 0
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Live validation for numeric Precision Filter inputs (`min_mb`, `max_mb`, `min_age_days`).
    pub fn validate(&self) -> PrecisionFilterValidation {
        let mut out = PrecisionFilterValidation::default();

        let parsed_min = if self.min_mb.trim().is_empty() {
            None
        } else {
            match self.min_mb.trim().parse::<f64>() {
                Ok(v) if v.is_finite() && v >= 0.0 => Some(v),
                _ => {
                    out.min_mb_err = Some("Number >= 0".to_string());
                    None
                }
            }
        };

        let parsed_max = if self.max_mb.trim().is_empty() {
            None
        } else {
            match self.max_mb.trim().parse::<f64>() {
                Ok(v) if v.is_finite() && v >= 0.0 => Some(v),
                _ => {
                    out.max_mb_err = Some("Number >= 0".to_string());
                    None
                }
            }
        };

        if let (Some(min_v), Some(max_v)) = (parsed_min, parsed_max) {
            if min_v > max_v {
                out.max_mb_err = Some("Must be >= Min MB".to_string());
            }
        }

        if !self.min_age_days.trim().is_empty() && self.min_age_days.trim().parse::<u64>().is_err()
        {
            out.min_age_err = Some("Whole days >= 0".to_string());
        }

        out
    }

    /// Evaluates an item against all active filter facets using ReDoS-safe linear wildcard matching
    /// and full Unicode case-folding (supporting DE/TR/ES/FR/AR filenames & paths).
    pub fn matches(&self, name: &str, path: &str, size_bytes: u64, age_days: Option<u64>) -> bool {
        let lower_name = name.to_lowercase();
        let lower_path = path.to_lowercase();
        let ext = lower_name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");

        if !self.ext_include.trim().is_empty() {
            let allowed = self
                .ext_include
                .split([',', ';', ' '])
                .map(|s| s.trim().trim_start_matches('.').to_lowercase())
                .filter(|s| !s.is_empty())
                .any(|e| e == ext);
            if !allowed {
                return false;
            }
        }

        if !self.ext_exclude.trim().is_empty() {
            let excluded = self
                .ext_exclude
                .split([',', ';', ' '])
                .map(|s| s.trim().trim_start_matches('.').to_lowercase())
                .filter(|s| !s.is_empty())
                .any(|e| e == ext);
            if excluded {
                return false;
            }
        }

        let size_mb = (size_bytes as f64) / 1_048_576.0;
        if let Ok(min_mb) = self.min_mb.trim().parse::<f64>() {
            if min_mb.is_finite() && size_mb < min_mb {
                return false;
            }
        }
        if let Ok(max_mb) = self.max_mb.trim().parse::<f64>() {
            if max_mb.is_finite() && size_mb > max_mb {
                return false;
            }
        }

        if let Ok(min_age) = self.min_age_days.trim().parse::<u64>() {
            if age_days.unwrap_or(0) < min_age {
                return false;
            }
        }
        if let Ok(max_age) = self.max_age_days.trim().parse::<u64>() {
            if age_days.unwrap_or(u64::MAX) > max_age {
                return false;
            }
        }

        let scope = self.folder_scope.trim().to_lowercase();
        if !scope.is_empty() && !lower_path.contains(&scope) {
            return false;
        }

        let pat = self.pattern.trim().to_lowercase();
        if !pat.is_empty()
            && !wildcard_match_linear(&pat, &lower_name)
            && !lower_path.contains(&pat)
        {
            return false;
        }

        true
    }
}

/// Validation feedback for `PrecisionFilterState` numeric inputs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrecisionFilterValidation {
    pub min_mb_err: Option<String>,
    pub max_mb_err: Option<String>,
    pub min_age_err: Option<String>,
}

impl PrecisionFilterValidation {
    pub fn error_count(&self) -> usize {
        [&self.min_mb_err, &self.max_mb_err, &self.min_age_err]
            .iter()
            .filter(|e| e.is_some())
            .count()
    }

    pub fn has_errors(&self) -> bool {
        self.error_count() > 0
    }
}

/// Linear-time glob matcher supporting `*` and `?` (strictly immune to catastrophic backtracking / ReDoS).
pub fn wildcard_match_linear(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Horizontal row helper that mirrors to `flex_row_reverse()` in Arabic RTL mode
/// while keeping paths, sizes, and CLI commands LTR when explicitly styled.
pub fn rtl_row(is_rtl: bool) -> Div {
    if is_rtl {
        div().flex().flex_row_reverse()
    } else {
        div().flex().flex_row()
    }
}

/// Scaled typography helpers respecting `ThemePalette::font_scale` (90..=150%).
pub fn scaled_xs(p: ThemePalette) -> Div {
    div().text_size(p.text_xs_px())
}

pub fn scaled_sm(p: ThemePalette) -> Div {
    div().text_size(p.text_sm_px())
}

pub fn scaled_body(p: ThemePalette) -> Div {
    div().text_size(p.text_body_px())
}

pub fn scaled_title(p: ThemePalette) -> Div {
    div()
        .text_size(p.text_card_title_px())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary)
}

pub fn scaled_heading(p: ThemePalette) -> Div {
    div()
        .text_size(p.text_heading_px())
        .font_weight(FontWeight::BOLD)
        .text_color(p.text_primary)
}

pub fn mono_text(p: ThemePalette) -> Div {
    div().font_family("Cascadia Code").text_size(p.text_xs_px())
}

/// Wraps a file path or command in Unicode LTR isolate markers (`U+2066` .. `U+2069`)
/// so paths containing Arabic characters or trailing backslashes/punctuation render
/// in exact logical order inside Arabic RTL rows. Idempotent if already wrapped.
pub fn ltr_isolate(s: impl AsRef<str>) -> String {
    let raw = s.as_ref();
    if raw.starts_with('\u{2066}') && raw.ends_with('\u{2069}') {
        raw.to_string()
    } else {
        format!("\u{2066}{raw}\u{2069}")
    }
}

/// Monospace file-path display with Unicode LTR isolation for RTL safety.
pub fn mono_path_text(path: impl AsRef<str>, p: ThemePalette) -> Div {
    mono_text(p).child(ltr_isolate(path))
}

/// Monospace tabular-numeric readout isolated LTR so byte counts, ratios, and percentages
/// stay aligned and unscrambled inside Arabic RTL layouts.
pub fn tabular_num(s: impl AsRef<str>, p: ThemePalette) -> Div {
    mono_text(p).child(ltr_isolate(s))
}

fn badge_colors(tone: BadgeTone, p: ThemePalette) -> (Rgba, Rgba, Rgba) {
    match tone {
        BadgeTone::Blue => (p.accent_soft, p.accent_text, p.border_strong),
        BadgeTone::Violet => (p.violet_soft, p.violet, p.violet_border),
        BadgeTone::Coral => (p.danger_soft, p.danger_text, p.danger_border),
        BadgeTone::Amber => (p.warning_soft, p.warning_text, p.warning_border),
        BadgeTone::Green => (p.success_soft, p.success, p.success_border),
        BadgeTone::Neutral => (p.bg_hover, p.text_secondary, p.border),
    }
}

pub fn pill_badge(label: impl Into<SharedString>, tone: BadgeTone, p: ThemePalette) -> Div {
    let (bg, fg, border) = badge_colors(tone, p);
    div()
        .flex_shrink_0()
        .px(px(10.0))
        .py(px(3.0))
        .rounded(px(999.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(p.text_xs_px())
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(label.into())
}

/// Returns the keyboard focus ring border color (`#2563EB` in Light/Dark, `#FFFF00` in High Contrast).
pub fn focus_ring_border(p: ThemePalette) -> Rgba {
    p.focus_ring_color()
}

/// Applies a crisp 2px keyboard focus ring (`#2563EB` / `#FFFF00` in High Contrast) when `focused`.
pub fn focus_ring<E: Styled>(el: E, focused: bool, p: ThemePalette) -> E {
    if focused {
        el.border_2().border_color(focus_ring_border(p))
    } else {
        el
    }
}

pub(crate) fn pressed_neutral_bg(p: ThemePalette) -> Rgba {
    if p.high_contrast {
        rgb(0x374151)
    } else if p.is_dark {
        rgb(0x334155)
    } else {
        rgb(0xe2e8f0)
    }
}

/// Formats a focused text input value with a visible `|` caret at `cursor_char_idx`
/// (clamped safely to `0..=value.chars().count()` on UTF-8 char boundaries).
pub fn format_text_with_cursor(value: &str, cursor_char_idx: Option<usize>) -> String {
    let char_count = value.chars().count();
    let idx = cursor_char_idx.unwrap_or(char_count).min(char_count);
    let byte_idx = value
        .char_indices()
        .nth(idx)
        .map(|(b, _)| b)
        .unwrap_or(value.len());
    let mut out = String::with_capacity(value.len() + 1);
    out.push_str(&value[..byte_idx]);
    out.push('|');
    out.push_str(&value[byte_idx..]);
    out
}

/// Updates the stored visual cursor char index for a text input field (`None` resets to end-of-string).
pub fn set_input_cursor(field_id: &str, cursor_char_idx: Option<usize>) {
    let mut store = core_p5();
    match cursor_char_idx {
        Some(idx) => {
            store.input_cursors.insert(field_id.to_string(), idx);
        }
        None => {
            store.input_cursors.remove(field_id);
        }
    }
}

/// Reads the stored visual cursor char index for a text input field, if explicitly set.
pub fn get_input_cursor(field_id: &str) -> Option<usize> {
    core_p5().input_cursors.get(field_id).copied()
}

/// Clears any stored visual cursor char index for a text input field.
pub fn clear_input_cursor(field_id: &str) {
    core_p5().input_cursors.remove(field_id);
}

/// `.bento-card` equivalent matching `dashboard/src/index.css`: `16px` (`1rem`) radius,
/// flat calm surface in Light/HC (subtle shadow only in Dark), with no misleading hover affordance.
pub fn bento_card(p: ThemePalette) -> Div {
    let base = div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .p(px(20.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.bento_shadows());
    if p.high_contrast {
        base.border_2()
    } else {
        base.border_1()
    }
}

pub fn card_header(
    title: &str,
    subtitle: Option<&str>,
    right: Option<Div>,
    p: ThemePalette,
) -> Div {
    let mut left = div().flex().flex_col().gap(px(2.0)).child(
        div()
            .text_size(p.text_card_title_px())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_primary)
            .child(title.to_string()),
    );
    if let Some(sub) = subtitle {
        left = left.child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(sub.to_string()),
        );
    }

    let mut row = rtl_row(p.is_rtl)
        .items_start()
        .justify_between()
        .gap(px(12.0))
        .child(left);
    if let Some(action_el) = right {
        row = row.child(action_el);
    }
    row
}

pub fn primary_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let hover_bg = if p.high_contrast {
        rgb(0xfef08a)
    } else {
        rgb(0x1d4ed8)
    };
    let active_bg = if p.high_contrast {
        rgb(0xeab308)
    } else {
        rgb(0x1e40af)
    };
    let hover_border = if p.high_contrast { p.border } else { hover_bg };
    let active_border = if p.high_contrast { p.border } else { active_bg };
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(8.0))
        .rounded(px(12.0))
        .bg(p.accent)
        .text_color(p.accent_fg)
        .border_1()
        .border_color(if p.high_contrast { p.border } else { p.accent })
        .text_size(p.text_xs_px())
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .active(move |s| s.bg(active_bg).border_color(active_border))
        .child(label.into())
}

pub fn secondary_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let active_bg = pressed_neutral_bg(p);
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(12.0))
        .bg(p.bg_surface)
        .text_color(p.text_primary)
        .border_1()
        .border_color(p.border_input)
        .text_size(p.text_xs_px())
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |s| s.bg(p.bg_hover).border_color(p.border_hover))
        .active(move |s| s.bg(active_bg).border_color(p.border_strong))
        .child(label.into())
}

pub fn disabled_button(label: impl Into<SharedString>, p: ThemePalette) -> Div {
    div()
        .flex_shrink_0()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(12.0))
        .bg(p.bg_surface_alt)
        .text_color(p.text_muted)
        .border_1()
        .border_color(p.border)
        .text_size(p.text_xs_px())
        .font_weight(FontWeight::MEDIUM)
        .cursor_not_allowed()
        .opacity(0.62)
        .child(label.into())
}

/// Disabled button paired with a compact muted reason hint explaining why the action is unavailable.
pub fn disabled_button_with_reason(
    label: impl Into<SharedString>,
    reason: impl Into<SharedString>,
    p: ThemePalette,
) -> Div {
    let reason_text: SharedString = reason.into();
    div()
        .flex()
        .flex_col()
        .when(p.is_rtl, |el| el.items_end())
        .when(!p.is_rtl, |el| el.items_start())
        .gap(px(3.0))
        .child(disabled_button(label, p))
        .when(!reason_text.is_empty(), |el| {
            el.child(
                div()
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .child(reason_text),
            )
        })
}

pub fn danger_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let (bg, fg, border, hover_bg, active_bg) = if p.high_contrast {
        (
            p.accent,
            p.accent_fg,
            p.border,
            rgb(0xfef08a),
            rgb(0xeab308),
        )
    } else {
        (
            p.danger,
            rgb(0xffffff),
            p.danger,
            rgb(0xbe123c),
            rgb(0x9f1239),
        )
    };
    let hover_border = if p.high_contrast { p.border } else { hover_bg };
    let active_border = if p.high_contrast { p.border } else { active_bg };
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(8.0))
        .rounded(px(12.0))
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(border)
        .text_size(p.text_xs_px())
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .active(move |s| s.bg(active_bg).border_color(active_border))
        .child(label.into())
}

pub fn subtle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    tone: BadgeTone,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let (bg, fg, border) = badge_colors(tone, p);
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(10.0))
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(border)
        .text_size(p.text_xs_px())
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.border_color(fg).opacity(0.92))
        .active(move |s| s.border_color(fg).opacity(0.78))
        .child(label.into())
}

fn render_text_input_box(
    app: &AtlasDesktopApp,
    field_id: &str,
    placeholder: &str,
    has_error: bool,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> gpui::Stateful<Div> {
    let value = app.input_value(field_id).to_string();
    let is_focused = app.active_input.as_deref() == Some(field_id);
    let has_value = !value.is_empty();
    let id_focus = field_id.to_string();
    let id_clear = field_id.to_string();
    let active_clear_bg = pressed_neutral_bg(p);

    let border_col = if has_error {
        p.danger
    } else if is_focused {
        p.accent
    } else {
        p.border_input
    };

    let display = if has_value {
        if is_focused {
            format_text_with_cursor(&value, get_input_cursor(field_id))
        } else {
            value
        }
    } else if is_focused {
        format!("| {placeholder}")
    } else {
        placeholder.to_string()
    };

    let base = div()
        .id(SharedString::from(format!("input-{field_id}")))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .w_full()
        .min_w(px(64.0))
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(12.0))
        .bg(p.bg_input)
        .border_color(border_col)
        .cursor_text()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.focus_input(&id_focus, window, cx);
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_size(p.text_xs_px())
                .text_color(if has_value {
                    p.text_primary
                } else {
                    p.text_muted
                })
                .child(display),
        )
        .when(has_value, |el| {
            el.child(
                div()
                    .id(SharedString::from(format!("input-clear-{field_id}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .min_w(px(24.0))
                    .min_h(px(24.0))
                    .rounded(px(6.0))
                    .text_size(p.text_xs_px())
                    .text_color(p.text_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
                    .active(move |s| s.bg(active_clear_bg).text_color(p.text_primary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        clear_input_cursor(&id_clear);
                        this.clear_input(&id_clear, cx);
                    }))
                    .child("×"),
            )
        });

    if has_error || is_focused || p.high_contrast {
        base.border_2()
    } else {
        base.border_1()
    }
}

/// Native GPUI interactive text input backed by `AtlasDesktopApp::active_input` and `input_values`.
/// Supports live typing, cursor positioning, Backspace, Ctrl+V paste, Ctrl+U clear, and Esc blur.
pub fn text_input(
    app: &AtlasDesktopApp,
    field_id: &str,
    placeholder: &str,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> gpui::Stateful<Div> {
    render_text_input_box(app, field_id, placeholder, false, p, cx)
}

/// Text input with live inline validation feedback: highlights border in `p.danger` and renders
/// a compact error message below the field when `error` is `Some` and non-empty.
pub fn text_input_with_error(
    app: &AtlasDesktopApp,
    field_id: &str,
    placeholder: &str,
    error: Option<&str>,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let err_msg = error.map(str::trim).filter(|s| !s.is_empty());
    let has_error = err_msg.is_some();
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(3.0))
        .child(render_text_input_box(
            app,
            field_id,
            placeholder,
            has_error,
            p,
            cx,
        ))
        .when_some(err_msg, |el, msg| {
            el.child(
                div()
                    .px(px(4.0))
                    .text_size(p.text_xs_px())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.danger_text)
                    .child(msg.to_string()),
            )
        })
}

/// Accessible binary toggle switch (`SwitchToggle`, 44×24px WCAG 2.5.8 target).
pub fn switch_toggle(
    id: impl Into<SharedString>,
    checked: bool,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let track = if checked { p.accent } else { p.track_bg };
    let thumb = if checked && p.high_contrast {
        p.accent_fg
    } else {
        rgb(0xffffff)
    };

    div()
        .id(id.into())
        .flex()
        .flex_row()
        .items_center()
        .w(px(44.0))
        .h(px(24.0))
        .p(px(2.0))
        .rounded(px(999.0))
        .bg(track)
        .border_1()
        .border_color(if checked { p.accent } else { p.border_input })
        .cursor_pointer()
        .hover(move |s| s.border_color(p.border_strong).opacity(0.92))
        .active(|s| s.opacity(0.80))
        .when(checked, |el| el.justify_end())
        .when(!checked, |el| el.justify_start())
        .child(div().w(px(18.0)).h(px(18.0)).rounded(px(999.0)).bg(thumb))
}

/// Reusable horizontal sub-tab pill button.
pub fn tab_pill(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let (bg, fg, border) = if active {
        (p.accent_soft, p.accent_text, p.border_strong)
    } else {
        (p.bg_surface, p.text_secondary, p.border)
    };
    let pressed_bg = pressed_neutral_bg(p);
    div()
        .id(id.into())
        .flex_shrink_0()
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(12.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(p.text_xs_px())
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| {
            if active {
                s.border_color(p.accent)
            } else {
                s.bg(p.bg_hover).border_color(p.border_hover)
            }
        })
        .active(move |s| {
            if active {
                s.opacity(0.85)
            } else {
                s.bg(pressed_bg).border_color(p.border_strong)
            }
        })
        .child(label.into())
}

/// Reusable segmented tab bar wrapper.
pub fn tab_bar_container(is_rtl: bool, p: ThemePalette) -> Div {
    rtl_row(is_rtl)
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .p(px(4.0))
        .rounded(px(14.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
}

/// Accessible `Chart | Table` segmented toggle matching `dashboard/src/components/UiPrimitives.tsx`.
pub fn chart_table_toggle(
    id_prefix: &str,
    is_table: bool,
    lang: Lang,
    p: ThemePalette,
    on_toggle: impl Fn(&mut AtlasDesktopApp, bool, &mut Context<AtlasDesktopApp>) + Copy + 'static,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    rtl_row(lang.is_rtl())
        .items_center()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .child(
            tab_pill(
                format!("{id_prefix}-chart"),
                t(lang, "common.chartView"),
                !is_table,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| on_toggle(this, false, cx))),
        )
        .child(
            tab_pill(
                format!("{id_prefix}-table"),
                t(lang, "common.tableView"),
                is_table,
                p,
            )
            .on_click(cx.listener(move |this, _, _, cx| on_toggle(this, true, cx))),
        )
}

/// Clickable Drive Usage Card matching `dashboard/src/components/DriveUsageCard.tsx`.
pub fn drive_usage_card(
    id: impl Into<SharedString>,
    drive: &DriveItem,
    is_focused: bool,
    lang: Lang,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let pct = finite_clamp_f64(drive.used_pct, 0.0, 100.0);
    let (bar_color, tone) = if pct >= 90.0 {
        (p.danger, BadgeTone::Coral)
    } else if pct >= 75.0 {
        (p.warning, BadgeTone::Amber)
    } else {
        (p.treemap_bars[0], BadgeTone::Blue)
    };
    let fill_pct = finite_clamp_f32(pct as f32, 2.0, 100.0);
    let base = div()
        .id(id.into())
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(210.0))
        .gap(px(8.0))
        .p(px(14.0))
        .rounded(px(16.0))
        .bg(if is_focused {
            p.accent_soft
        } else {
            p.bg_surface_alt
        })
        .border_color(if is_focused {
            p.border_strong
        } else {
            p.border
        })
        .cursor_pointer()
        .hover(move |s| s.border_color(p.border_strong))
        .active(move |s| s.bg(p.bg_hover).border_color(p.accent))
        .child(
            rtl_row(lang.is_rtl())
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(p.text_body_px())
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_primary)
                        .child(drive.root.clone()),
                )
                .child(pill_badge(format!("{pct:.0}%"), tone, p)),
        )
        .child(
            div()
                .w_full()
                .h(px(8.0))
                .rounded(px(999.0))
                .bg(p.track_bg)
                .overflow_hidden()
                .child(
                    div()
                        .w(gpui::relative(fill_pct / 100.0))
                        .h_full()
                        .rounded(px(999.0))
                        .bg(bar_color),
                ),
        )
        .child(
            rtl_row(lang.is_rtl())
                .justify_between()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(t_fmt(
                    lang,
                    "common.used",
                    &[("size", format_gb(drive.used_gb))],
                ))
                .child(t_fmt(
                    lang,
                    "common.free",
                    &[("size", format_gb(drive.free_gb))],
                )),
        );

    if p.high_contrast || is_focused {
        base.border_2()
    } else {
        base.border_1()
    }
}

/// Reusable Precision Filter Bar UI wired to `AtlasDesktopApp::input_values` under `<prefix>.*`.
/// Includes live numeric validation for `min_mb`, `max_mb`, `min_age` and a collapsible header with count badge.
pub fn render_precision_filter_bar(
    app: &AtlasDesktopApp,
    prefix: &str,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    let lang = app.lang;
    let is_rtl = lang.is_rtl();
    let state = app.read_precision_filter(prefix);
    let validation = state.validate();
    let active = state.active_count();
    let err_count = validation.error_count();
    let is_collapsed = core_p5().filter_bars_collapsed.contains(prefix);
    let prefix_reset = prefix.to_string();
    let prefix_toggle = prefix.to_string();
    let toggle_glyph = if is_collapsed {
        if is_rtl {
            "◂"
        } else {
            "▸"
        }
    } else {
        "▾"
    };
    let toggle_active_bg = pressed_neutral_bg(p);

    let bar = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(14.0))
        .rounded(px(16.0))
        .bg(p.bg_surface_alt)
        .border_color(if validation.has_errors() {
            p.danger_border
        } else {
            p.border
        })
        .child(
            rtl_row(is_rtl)
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    rtl_row(is_rtl)
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("flt-toggle-{prefix}")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .min_w(px(24.0))
                                .min_h(px(24.0))
                                .rounded(px(6.0))
                                .text_size(p.text_xs_px())
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.bg_hover).text_color(p.text_primary))
                                .active(move |s| s.bg(toggle_active_bg).text_color(p.text_primary))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    let mut store = core_p5();
                                    if !store.filter_bars_collapsed.remove(&prefix_toggle) {
                                        store.filter_bars_collapsed.insert(prefix_toggle.clone());
                                    }
                                    drop(store);
                                    cx.notify();
                                }))
                                .child(toggle_glyph),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(t(lang, "filter.title")),
                        )
                        .child(pill_badge(
                            if active > 0 {
                                t_fmt(lang, "filter.activeCount", &[("count", active.to_string())])
                            } else {
                                "0".to_string()
                            },
                            if active > 0 {
                                BadgeTone::Blue
                            } else {
                                BadgeTone::Neutral
                            },
                            p,
                        ))
                        .when(err_count > 0, |el| {
                            el.child(pill_badge(
                                format!("{err_count} !"),
                                BadgeTone::Coral,
                                p,
                            ))
                        }),
                )
                .when(active > 0, |el| {
                    el.child(
                        secondary_button(format!("flt-reset-{prefix}"), t(lang, "filter.reset"), p)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                for suffix in [
                                    "ext_include",
                                    "ext_exclude",
                                    "min_mb",
                                    "max_mb",
                                    "min_age",
                                    "max_age",
                                    "folder_scope",
                                    "pattern",
                                ] {
                                    clear_input_cursor(&format!("{prefix_reset}.{suffix}"));
                                }
                                this.reset_precision_filter(&prefix_reset, cx);
                            })),
                    )
                }),
        )
        .when(!is_collapsed, |el| {
            el.child(
                rtl_row(is_rtl)
                    .flex_wrap()
                    .items_start()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w(px(140.0)).child(text_input(
                        app,
                        &format!("{prefix}.ext_include"),
                        t(lang, "filter.extInclude"),
                        p,
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(120.0)).child(text_input(
                        app,
                        &format!("{prefix}.ext_exclude"),
                        t(lang, "filter.extExclude"),
                        p,
                        cx,
                    )))
                    .child(div().w(px(116.0)).child(text_input_with_error(
                        app,
                        &format!("{prefix}.min_mb"),
                        t(lang, "filter.minMb"),
                        validation.min_mb_err.as_deref(),
                        p,
                        cx,
                    )))
                    .child(div().w(px(124.0)).child(text_input_with_error(
                        app,
                        &format!("{prefix}.max_mb"),
                        t(lang, "filter.maxMb"),
                        validation.max_mb_err.as_deref(),
                        p,
                        cx,
                    )))
                    .child(div().w(px(124.0)).child(text_input_with_error(
                        app,
                        &format!("{prefix}.min_age"),
                        t(lang, "filter.minAge"),
                        validation.min_age_err.as_deref(),
                        p,
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(150.0)).child(text_input(
                        app,
                        &format!("{prefix}.folder_scope"),
                        t(lang, "filter.folderScope"),
                        p,
                        cx,
                    )))
                    .child(div().flex_1().min_w(px(150.0)).child(text_input(
                        app,
                        &format!("{prefix}.pattern"),
                        t(lang, "filter.pattern"),
                        p,
                        cx,
                    ))),
            )
        });

    if p.high_contrast {
        bar.border_2()
    } else {
        bar.border_1()
    }
}

/// Floating top-end (top-left in Arabic RTL) semantic Toast overlay with optional inline action button.
pub fn render_toast_overlay_with_action<F>(
    toast: &ToastNotification,
    action_label: Option<&str>,
    on_action: Option<F>,
    lang: Lang,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div
where
    F: Fn(&mut AtlasDesktopApp, &mut gpui::Window, &mut Context<AtlasDesktopApp>) + 'static,
{
    let (bg, fg, border, icon) = match toast.variant {
        ToastVariant::Success => (p.success_soft, p.success, p.success_border, "✓"),
        ToastVariant::Warning => (p.warning_soft, p.warning_text, p.warning_border, "⚠"),
        ToastVariant::Error => (p.danger_soft, p.danger_text, p.danger_border, "✕"),
    };

    let mut card = rtl_row(lang.is_rtl())
        .items_center()
        .gap(px(10.0))
        .max_w(px(480.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(14.0))
        .bg(bg)
        .border_color(border)
        .shadow(p.modal_shadows())
        .child(
            div()
                .flex_shrink_0()
                .text_size(p.text_body_px())
                .font_weight(FontWeight::BOLD)
                .text_color(fg)
                .child(icon),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(toast.message.clone()),
        );

    if let (Some(label), Some(handler)) = (action_label, on_action) {
        let label_trimmed = label.trim();
        if !label_trimmed.is_empty() {
            card = card.child(
                div()
                    .id("toast-action")
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .min_h(px(26.0))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(border)
                    .text_size(p.text_xs_px())
                    .font_weight(FontWeight::BOLD)
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(move |s| s.border_color(fg).opacity(0.90))
                    .active(move |s| s.border_color(fg).opacity(0.76))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        handler(this, window, cx);
                    }))
                    .child(label_trimmed.to_string()),
            );
        }
    }

    card = card.child(
        div()
            .id("toast-dismiss")
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .min_h(px(26.0))
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(8.0))
            .text_size(p.text_xs_px())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg)
            .cursor_pointer()
            .hover(move |s| s.bg(p.bg_hover).opacity(0.92))
            .active(|s| s.opacity(0.76))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toast = None;
                this.notice = None;
                cx.notify();
            }))
            .child(t(lang, "common.dismiss")),
    );

    let styled_card = if p.high_contrast {
        card.border_2()
    } else {
        card.border_1()
    };

    let anchor = div().absolute().top(px(70.0)).child(styled_card);
    if lang.is_rtl() {
        anchor.left(px(24.0))
    } else {
        anchor.right(px(24.0))
    }
}

/// Floating top-end (top-left in Arabic RTL) semantic Toast overlay matching `ToastBanner.tsx`.
pub fn render_toast_overlay(
    toast: &ToastNotification,
    lang: Lang,
    p: ThemePalette,
    cx: &mut Context<AtlasDesktopApp>,
) -> Div {
    render_toast_overlay_with_action(
        toast,
        None,
        None::<fn(&mut AtlasDesktopApp, &mut gpui::Window, &mut Context<AtlasDesktopApp>)>,
        lang,
        p,
        cx,
    )
}

pub fn score_color(score: f64, p: ThemePalette) -> Rgba {
    if p.high_contrast {
        if score >= 60.0 {
            p.accent_text
        } else if score >= 45.0 {
            p.warning
        } else {
            p.danger
        }
    } else if score >= 80.0 {
        rgb(0x3b82f6)
    } else if score >= 60.0 {
        rgb(0x7c3aed)
    } else if score >= 45.0 {
        rgb(0xf59e0b)
    } else {
        rgb(0xf43f5e)
    }
}

/// Visual ring indicator matching `ScoreRing` from `dashboard/src/components/UiPrimitives.tsx`.
pub fn score_ring_widget(score: f64, label: &str, p: ThemePalette) -> Div {
    let clamped = finite_clamp_f64(score, 0.0, 100.0);
    let ring_col = score_color(clamped, p);
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(116.0))
                .h(px(116.0))
                .rounded(px(999.0))
                .bg(p.track_bg)
                .p(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size_full()
                        .rounded(px(999.0))
                        .bg(p.bg_surface)
                        .border_2()
                        .border_color(ring_col)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .text_size(p.text_kpi_px())
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(format!("{:.0}", clamped)),
                        )
                        .child(
                            div()
                                .text_size(p.text_xs_px())
                                .text_color(p.text_muted)
                                .child("/100"),
                        ),
                ),
        )
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_secondary)
                .child(label.to_string()),
        )
}

pub fn kpi_tile(
    id: impl Into<SharedString>,
    label: &str,
    value: String,
    sub: String,
    accent: Rgba,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    let chevron = if p.is_rtl { "‹" } else { "›" };
    let card = div()
        .id(id.into())
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(180.0))
        .gap(px(6.0))
        .p(px(16.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.bento_shadows())
        .cursor_pointer()
        .hover(move |s| s.border_color(p.border_strong))
        .active(move |s| s.bg(p.bg_hover).border_color(p.accent))
        .child(
            rtl_row(p.is_rtl)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child(label.to_uppercase()),
                )
                .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(accent)),
        )
        .child(
            div()
                .text_size(p.text_kpi_px())
                .font_weight(FontWeight::BOLD)
                .text_color(accent)
                .child(value),
        )
        .child(
            rtl_row(p.is_rtl)
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(sub),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(p.text_sm_px())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_muted)
                        .child(chevron),
                ),
        );

    if p.high_contrast {
        card.border_2()
    } else {
        card.border_1()
    }
}

/// Non-interactive display-only KPI tile without clickable pointer/hover affordances.
pub fn static_kpi_tile(
    label: &str,
    value: String,
    sub: String,
    accent: Rgba,
    p: ThemePalette,
) -> Div {
    let card = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(180.0))
        .gap(px(6.0))
        .p(px(16.0))
        .rounded(px(16.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .shadow(p.bento_shadows())
        .child(
            rtl_row(p.is_rtl)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child(label.to_uppercase()),
                )
                .child(div().w(px(8.0)).h(px(8.0)).rounded(px(999.0)).bg(accent)),
        )
        .child(
            div()
                .text_size(p.text_kpi_px())
                .font_weight(FontWeight::BOLD)
                .text_color(accent)
                .child(value),
        )
        .child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(sub),
        );

    if p.high_contrast {
        card.border_2()
    } else {
        card.border_1()
    }
}

pub fn render_freshness_bar(app: &AtlasDesktopApp, p: ThemePalette) -> Div {
    let s = &app.snapshot.summary;
    let machine_note = if s.machine_model.is_empty() {
        format!("{} · {}", s.machine_name, s.os_caption)
    } else {
        format!(
            "{} · {} · {}",
            s.machine_name, s.machine_model, s.os_caption
        )
    };

    let bar = rtl_row(app.lang.is_rtl())
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(9.0))
        .rounded(px(12.0))
        .bg(p.bg_surface)
        .border_color(p.border)
        .child(
            rtl_row(app.lang.is_rtl())
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(7.0)).h(px(7.0)).rounded(px(999.0)).bg(p.accent))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .text_color(p.text_muted)
                        .child(t_fmt(
                            app.lang,
                            "common.snapshotMeasured",
                            &[("time", s.generated_at.clone())],
                        )),
                ),
        )
        .child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_secondary)
                .child(machine_note),
        );

    if p.high_contrast {
        bar.border_2()
    } else {
        bar.border_1()
    }
}

pub fn short_folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

pub fn truncate_str(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        s.to_string()
    } else if max_chars > 1 {
        let mut out: String = chars[..max_chars - 1].iter().collect();
        out.push('…');
        out
    } else {
        chars.first().map(|c| c.to_string()).unwrap_or_default()
    }
}

pub fn metric_row(label: &str, value: String, val_color: Rgba, p: ThemePalette) -> Div {
    rtl_row(p.is_rtl)
        .items_center()
        .justify_between()
        .pb(px(6.0))
        .border_b_1()
        .border_color(p.border_subtle)
        .child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::BOLD)
                .text_color(val_color)
                .child(value),
        )
}

pub fn roadmap_tile(
    id: impl Into<SharedString>,
    step: &str,
    title: &str,
    desc: &str,
    impact: impl Into<SharedString>,
    tone: BadgeTone,
    p: ThemePalette,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(210.0))
        .gap(px(6.0))
        .p(px(14.0))
        .rounded(px(16.0))
        .bg(p.bg_surface_alt)
        .border_1()
        .border_color(p.border)
        .cursor_pointer()
        .hover(move |s| s.border_color(p.border_strong).bg(p.accent_soft))
        .active(move |s| s.border_color(p.accent).opacity(0.90))
        .child(
            rtl_row(p.is_rtl)
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(p.text_xs_px())
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(p.accent_text)
                        .child(step.to_string()),
                )
                .child(pill_badge(impact, tone, p)),
        )
        .child(
            div()
                .text_size(p.text_xs_px())
                .font_weight(FontWeight::BOLD)
                .text_color(p.text_primary)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_size(p.text_xs_px())
                .text_color(p.text_muted)
                .child(desc.to_string()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precision_filter_matches_facets_and_avoids_redos() {
        let mut f = PrecisionFilterState {
            ext_include: "mp4, mkv".to_string(),
            ext_exclude: "tmp".to_string(),
            min_mb: "10".to_string(),
            max_mb: "500".to_string(),
            min_age_days: "30".to_string(),
            max_age_days: "365".to_string(),
            folder_scope: "videos".to_string(),
            pattern: "*demo*".to_string(),
        };
        assert!(f.matches(
            "project_demo_final.mp4",
            r"D:\Videos\project_demo_final.mp4",
            50 * 1_048_576,
            Some(90)
        ));
        assert!(!f.matches(
            "project_demo_final.mp4",
            r"D:\Videos\project_demo_final.mp4",
            5 * 1_048_576,
            Some(90)
        ));
        // Adversarial pathological wildcard pattern completes instantly in O(N)
        let evil = "*a*a*a*a*a*a*a*a*a*a*a*b";
        let input = "a".repeat(200);
        assert!(!wildcard_match_linear(evil, &input));
        f.reset();
        assert!(f.is_empty());
    }

    #[test]
    fn precision_filter_supports_unicode_case_folding_and_age_estimation() {
        let f = PrecisionFilterState {
            folder_scope: "münchen".to_string(),
            pattern: "*übersicht*".to_string(),
            min_age_days: "30".to_string(),
            ..Default::default()
        };
        let age = estimate_age_days("2020-01-15T10:00:00Z");
        assert!(age.is_some_and(|d| d >= 30));
        assert!(f.matches(
            "ÜBERSICHT_2020.PDF",
            r"C:\Users\Max\München\ÜBERSICHT_2020.PDF",
            2_097_152,
            age,
        ));
        assert_eq!(estimate_age_days("2026-日本語-01"), None);
    }

    #[test]
    fn finite_clamp_guards_nan_and_infinities() {
        assert_eq!(finite_clamp_f64(f64::NAN, 0.0, 100.0), 0.0);
        assert_eq!(finite_clamp_f64(f64::INFINITY, 0.0, 100.0), 0.0);
        assert_eq!(finite_clamp_f64(150.0, 0.0, 100.0), 100.0);
        assert_eq!(finite_clamp_f32(f32::NAN, 0.02, 1.0), 0.02);
        assert_eq!(finite_clamp_f32(0.5, 0.02, 1.0), 0.5);
    }

    #[test]
    fn ltr_isolate_wraps_arabic_paths_and_is_idempotent() {
        let path = r"C:\Work\مشروع\app.rs";
        let wrapped = ltr_isolate(path);
        assert!(wrapped.starts_with('\u{2066}'));
        assert!(wrapped.ends_with('\u{2069}'));
        assert!(wrapped.contains(path));
        // Idempotent when already wrapped
        assert_eq!(ltr_isolate(&wrapped), wrapped);
    }

    #[test]
    fn audio_selection_enforces_primary_and_keep_at_least_one_guard() {
        let mut store = CorePhase5Store::default();
        assert!(!toggle_audio_selection(
            &mut store,
            "grp1",
            3,
            r"C:\Music\track.flac",
            true
        ));
        assert!(toggle_audio_selection(
            &mut store,
            "grp1",
            3,
            r"C:\Music\track_1.mp3",
            false
        ));
        assert!(toggle_audio_selection(
            &mut store,
            "grp1",
            3,
            r"C:\Music\track_2.mp3",
            false
        ));
        // Cannot select the 3rd copy of 3
        assert!(!toggle_audio_selection(
            &mut store,
            "grp1",
            3,
            r"C:\Music\track_3.mp3",
            false
        ));
        assert_eq!(
            store.selected_audio_paths.get("grp1").map(HashSet::len),
            Some(2)
        );
        // Deselect works and removes empty group map entry
        assert!(toggle_audio_selection(
            &mut store,
            "grp1",
            3,
            r"C:\Music\track_1.mp3",
            false
        ));
        assert!(toggle_audio_selection(
            &mut store,
            "grp1",
            3,
            r"C:\Music\track_2.mp3",
            false
        ));
        assert!(store.selected_audio_paths.is_empty());
    }

    #[test]
    fn precision_filter_validation_flags_bad_numbers_and_inverted_bounds() {
        let valid = PrecisionFilterState {
            min_mb: "10".into(),
            max_mb: "250.5".into(),
            min_age_days: "30".into(),
            ..Default::default()
        };
        assert!(!valid.validate().has_errors());

        let bad = PrecisionFilterState {
            min_mb: "abc".into(),
            max_mb: "-5".into(),
            min_age_days: "3.5".into(),
            ..Default::default()
        };
        let v_bad = bad.validate();
        assert!(v_bad.min_mb_err.is_some());
        assert!(v_bad.max_mb_err.is_some());
        assert!(v_bad.min_age_err.is_some());
        assert_eq!(v_bad.error_count(), 3);

        let inverted = PrecisionFilterState {
            min_mb: "500".into(),
            max_mb: "100".into(),
            ..Default::default()
        };
        let v_inv = inverted.validate();
        assert!(v_inv.min_mb_err.is_none());
        assert!(v_inv.max_mb_err.is_some());
        assert_eq!(v_inv.error_count(), 1);
    }

    #[test]
    fn format_text_with_cursor_is_utf8_char_boundary_safe() {
        assert_eq!(format_text_with_cursor("hello", None), "hello|");
        assert_eq!(format_text_with_cursor("hello", Some(0)), "|hello");
        assert_eq!(format_text_with_cursor("hello", Some(2)), "he|llo");
        assert_eq!(format_text_with_cursor("hello", Some(99)), "hello|");
        assert_eq!(format_text_with_cursor("", Some(3)), "|");
        // Multi-byte UTF-8: Arabic, German umlaut, CJK, emoji
        assert_eq!(format_text_with_cursor("München", Some(2)), "Mü|nchen");
        assert_eq!(format_text_with_cursor("مشروع", Some(2)), "مش|روع");
        assert_eq!(format_text_with_cursor("日本語🚀", Some(3)), "日本語|🚀");
        assert_eq!(format_text_with_cursor("日本語🚀", Some(4)), "日本語🚀|");
    }

    #[test]
    fn focus_ring_border_uses_brand_blue_and_high_contrast_yellow() {
        assert_eq!(focus_ring_border(ThemePalette::atlas_light()), rgb(0x2563eb));
        assert_eq!(focus_ring_border(ThemePalette::atlas_dark()), rgb(0x2563eb));
        assert_eq!(
            focus_ring_border(ThemePalette::high_contrast()),
            rgb(0xffff00)
        );
    }
}
