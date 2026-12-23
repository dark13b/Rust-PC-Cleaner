#![allow(dead_code)]

use gpui::{div, point, px, rgb, rgba, BoxShadow, Div, Hsla, Pixels, Rgba, Styled};

/// RustyFiles-inspired Windows 11 Fluent geometry constants.
pub const RADIUS: Pixels = px(8.0);
pub const RADIUS_SM: Pixels = px(6.0);
pub const RADIUS_PANE: Pixels = px(10.0);
pub const TITLEBAR_H: Pixels = px(40.0);
pub const ADDRESS_BAR_H: Pixels = px(44.0);
pub const STATUS_BAR_H: Pixels = px(28.0);
pub const SIDEBAR_W: Pixels = px(224.0);

/// User-selectable color theme mode matching `dashboard/src/types.ts` (`ThemeMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" | "warm-light" | "warm_light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Warm Light",
            Self::Dark => "Dark",
        }
    }

    /// Resolves whether dark mode should be active (detecting Windows HKCU `AppsUseLightTheme`
    /// when set to `System`).
    pub fn resolves_dark(self) -> bool {
        match self {
            Self::Light => false,
            Self::Dark => true,
            Self::System => detect_system_dark_mode(),
        }
    }
}

/// Detects Windows OS Dark Mode via HKCU `Personalize\AppsUseLightTheme` (`0` = Dark, `1` = Light).
/// Falls back to `false` (Warm Light) on non-Windows or when the registry key cannot be read.
pub fn detect_system_dark_mode() -> bool {
    #[cfg(target_os = "windows")]
    {
        use atlas_scanner::platform::registry::{RegKey, HKEY_CURRENT_USER, KEY_READ};
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if let Ok(key) = hkcu.open_subkey_with_flags(
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            KEY_READ,
        ) {
            if let Ok(apps_use_light) = key.get_value::<u32>("AppsUseLightTheme") {
                return apps_use_light == 0;
            }
        }
        false
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Selectable 8-color chart & treemap palettes matching `dashboard/src/components/UiPrimitives.tsx`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChartPaletteId {
    #[default]
    Default,
    OkabeIto,
    Viridis,
    Cividis,
}

impl ChartPaletteId {
    pub const ALL: [ChartPaletteId; 4] = [
        ChartPaletteId::Default,
        ChartPaletteId::OkabeIto,
        ChartPaletteId::Viridis,
        ChartPaletteId::Cividis,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::OkabeIto => "okabe-ito",
            Self::Viridis => "viridis",
            Self::Cividis => "cividis",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "okabe-ito" | "okabe_ito" | "colorblind" => Self::OkabeIto,
            "viridis" => Self::Viridis,
            "cividis" => Self::Cividis,
            _ => Self::Default,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "ATLAS Default",
            Self::OkabeIto => "Okabe-Ito (Colorblind-Safe)",
            Self::Viridis => "Viridis",
            Self::Cividis => "Cividis",
        }
    }

    pub fn colors(self) -> [Rgba; 8] {
        match self {
            Self::Default => [
                rgb(0x3b82f6),
                rgb(0x7c3aed),
                rgb(0xf43f5e),
                rgb(0xf59e0b),
                rgb(0x0ea5e9),
                rgb(0x6366f1),
                rgb(0xfb7185),
                rgb(0x94a3b8),
            ],
            Self::OkabeIto => [
                rgb(0x0072b2),
                rgb(0xe69f00),
                rgb(0x009e73),
                rgb(0xd55e00),
                rgb(0xcc79a7),
                rgb(0x56b4e9),
                rgb(0xf0e442),
                rgb(0x332288),
            ],
            Self::Viridis => [
                rgb(0x440154),
                rgb(0x46327e),
                rgb(0x365c8d),
                rgb(0x277f8e),
                rgb(0x1fa187),
                rgb(0x4ac16d),
                rgb(0xa0da39),
                rgb(0xfde725),
            ],
            Self::Cividis => [
                rgb(0x00224e),
                rgb(0x123570),
                rgb(0x3b496c),
                rgb(0x575d6d),
                rgb(0x707173),
                rgb(0x8a8678),
                rgb(0xa59c74),
                rgb(0xfdea45),
            ],
        }
    }
}

/// Tail aggregation color for Treemap "Other (N)" buckets (`#64748B`).
pub const TREEMAP_OTHER_COLOR: Rgba = Rgba {
    r: 100.0 / 255.0,
    g: 116.0 / 255.0,
    b: 139.0 / 255.0,
    a: 1.0,
};

/// Color, shadow, and typography-scale palette for ATLAS native GPUI desktop UI.
/// Matches `dashboard/src/index.css` & `UiPrimitives.tsx` across Warm Light, Standard Dark,
/// and WCAG AAA High-Contrast modes.
#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub high_contrast: bool,
    pub is_rtl: bool,
    pub font_scale: u16,
    pub chart_palette: ChartPaletteId,
    pub bg_app: Rgba,
    pub bg_window: Rgba,
    pub bg_content: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_topbar: Rgba,
    pub bg_address: Rgba,
    pub bg_tab_active: Rgba,
    pub bg_selection: Rgba,
    pub bg_status_bar: Rgba,
    pub bg_surface: Rgba,
    pub bg_surface_alt: Rgba,
    pub bg_input: Rgba,
    pub bg_hover: Rgba,
    pub border: Rgba,
    pub border_hover: Rgba,
    pub border_subtle: Rgba,
    pub border_input: Rgba,
    pub border_strong: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub accent_soft: Rgba,
    pub accent_fg: Rgba,
    pub violet: Rgba,
    pub violet_soft: Rgba,
    pub violet_border: Rgba,
    pub success: Rgba,
    pub success_soft: Rgba,
    pub success_border: Rgba,
    pub warning: Rgba,
    pub warning_text: Rgba,
    pub warning_soft: Rgba,
    pub warning_border: Rgba,
    pub danger: Rgba,
    pub danger_text: Rgba,
    pub danger_soft: Rgba,
    pub danger_border: Rgba,
    pub track_bg: Rgba,
    pub brand_bg: Rgba,
    pub brand_fg: Rgba,
    pub hero_start: Rgba,
    pub hero_mid: Rgba,
    pub hero_end: Rgba,
    pub modal_backdrop: Rgba,
    pub treemap_bars: [Rgba; 8],
    pub treemap_other: Rgba,
}

impl ThemePalette {
    /// RustyFiles-inspired Windows 11 Fluent Light palette over Acrylic/Mica backdrop.
    pub fn atlas_light() -> Self {
        Self {
            is_dark: false,
            high_contrast: false,
            is_rtl: false,
            font_scale: 100,
            chart_palette: ChartPaletteId::Default,
            bg_app: rgba(0xf3f3f3d8),
            bg_window: rgba(0xf3f3f3d8),
            bg_content: rgba(0xffffffd9),
            bg_sidebar: rgba(0xf3f3f300),
            bg_topbar: rgba(0xf3f3f300),
            bg_address: rgba(0xffffffa6),
            bg_tab_active: rgba(0xffffffcc),
            bg_selection: rgba(0x0000000f),
            bg_status_bar: rgba(0xf9f9f9d9),
            bg_surface: rgba(0xffffffeb),
            bg_surface_alt: rgba(0xf9f9f9e0),
            bg_input: rgba(0xffffffd9),
            bg_hover: rgba(0x0000000a),
            border: rgba(0x00000014),
            border_hover: rgba(0x00000024),
            border_subtle: rgba(0x00000012),
            border_input: rgba(0x0000001f),
            border_strong: rgba(0x005fb88c),
            text_primary: rgba(0x000000e6),
            text_secondary: rgba(0x0000009e),
            text_muted: rgba(0x00000073),
            accent: rgb(0x005fb8),
            accent_text: rgb(0x005fb8),
            accent_soft: rgba(0x005fb81a),
            accent_fg: rgb(0xffffff),
            violet: rgb(0x7c3aed),
            violet_soft: rgba(0x7c3aed18),
            violet_border: rgba(0x7c3aed4d),
            success: rgb(0x0f7b0f),
            success_soft: rgba(0x0f7b0f18),
            success_border: rgba(0x0f7b0f4d),
            warning: rgb(0x9d5d00),
            warning_text: rgb(0x92400e),
            warning_soft: rgba(0xf59e0b1f),
            warning_border: rgba(0xf59e0b59),
            danger: rgb(0xc42b1c),
            danger_text: rgb(0xb42318),
            danger_soft: rgba(0xc42b1c18),
            danger_border: rgba(0xc42b1c4d),
            track_bg: rgba(0x00000014),
            brand_bg: rgb(0x005fb8),
            brand_fg: rgb(0xffffff),
            hero_start: rgb(0x005fb8),
            hero_mid: rgb(0x005fb8),
            hero_end: rgb(0x005fb8),
            modal_backdrop: rgba(0x00000040),
            treemap_bars: ChartPaletteId::Default.colors(),
            treemap_other: TREEMAP_OTHER_COLOR,
        }
    }

    /// RustyFiles-inspired Windows 11 Fluent Dark palette (`#202020` wash, `#141414` content pane, `#2C2C2C` cards).
    pub fn atlas_dark() -> Self {
        Self {
            is_dark: true,
            high_contrast: false,
            is_rtl: false,
            font_scale: 100,
            chart_palette: ChartPaletteId::Default,
            bg_app: rgba(0x202020d6),
            bg_window: rgba(0x202020d6),
            bg_content: rgba(0x141414db),
            bg_sidebar: rgba(0x00000000),
            bg_topbar: rgba(0x00000000),
            bg_address: rgba(0xffffff0f),
            bg_tab_active: rgba(0xffffff14),
            bg_selection: rgba(0xffffff16),
            bg_status_bar: rgba(0x141414e6),
            bg_surface: rgba(0x2c2c2ce6),
            bg_surface_alt: rgba(0xffffff0d),
            bg_input: rgba(0x141414cc),
            bg_hover: rgba(0xffffff10),
            border: rgba(0xffffff14),
            border_hover: rgba(0xffffff26),
            border_subtle: rgba(0xffffff12),
            border_input: rgba(0xffffff1f),
            border_strong: rgba(0x60cdff8c),
            text_primary: rgba(0xffffffef),
            text_secondary: rgba(0xffffffb3),
            text_muted: rgba(0xffffff75),
            accent: rgb(0x60cdff),
            accent_text: rgb(0x60cdff),
            accent_soft: rgba(0x60cdff20),
            accent_fg: rgba(0x000000e6),
            violet: rgb(0xc4b5fd),
            violet_soft: rgba(0x7c3aed2e),
            violet_border: rgba(0xc4b5fd59),
            success: rgb(0x6ccb5f),
            success_soft: rgba(0x6ccb5f24),
            success_border: rgba(0x6ccb5f59),
            warning: rgb(0xfce100),
            warning_text: rgb(0xfcd34d),
            warning_soft: rgba(0xf59e0b29),
            warning_border: rgba(0xf59e0b59),
            danger: rgb(0xc42b1c),
            danger_text: rgb(0xff99a4),
            danger_soft: rgba(0xc42b1c2e),
            danger_border: rgba(0xff99a459),
            track_bg: rgba(0xffffff18),
            brand_bg: rgb(0x60cdff),
            brand_fg: rgba(0x000000e6),
            hero_start: rgb(0x1b3a54),
            hero_mid: rgb(0x1b3a54),
            hero_end: rgb(0x1b3a54),
            modal_backdrop: rgba(0x00000099),
            treemap_bars: ChartPaletteId::Default.colors(),
            treemap_other: TREEMAP_OTHER_COLOR,
        }
    }

    /// WCAG AAA High-Contrast palette matching `.high-contrast` in `dashboard/src/index.css`:
    /// `#000000` background, `#0A0A0A` surfaces, 2px `#FFFFFF` borders, `#FFFF00` primary accent.
    pub fn high_contrast() -> Self {
        Self {
            is_dark: true,
            high_contrast: true,
            is_rtl: false,
            font_scale: 100,
            chart_palette: ChartPaletteId::OkabeIto,
            bg_app: rgb(0x000000),
            bg_window: rgb(0x000000),
            bg_content: rgb(0x000000),
            bg_sidebar: rgb(0x0a0a0a),
            bg_topbar: rgb(0x0a0a0a),
            bg_address: rgb(0x0a0a0a),
            bg_tab_active: rgb(0x111827),
            bg_selection: rgb(0x1f2937),
            bg_status_bar: rgb(0x0a0a0a),
            bg_surface: rgb(0x0a0a0a),
            bg_surface_alt: rgb(0x111827),
            bg_input: rgb(0x0a0a0a),
            bg_hover: rgb(0x1f2937),
            border: rgb(0xffffff),
            border_hover: rgb(0xffff00),
            border_subtle: rgb(0xffffff),
            border_input: rgb(0xffffff),
            border_strong: rgb(0xffff00),
            text_primary: rgb(0xffffff),
            text_secondary: rgb(0xe5e7eb),
            text_muted: rgb(0xe5e7eb),
            accent: rgb(0xffff00),
            accent_text: rgb(0x7dd3fc),
            accent_soft: rgb(0x111827),
            accent_fg: rgb(0x000000),
            violet: rgb(0x7dd3fc),
            violet_soft: rgb(0x111827),
            violet_border: rgb(0xffffff),
            success: rgb(0x4ade80),
            success_soft: rgb(0x111827),
            success_border: rgb(0xffffff),
            warning: rgb(0xfde047),
            warning_text: rgb(0xfde047),
            warning_soft: rgb(0x111827),
            warning_border: rgb(0xffffff),
            danger: rgb(0xfca5a5),
            danger_text: rgb(0xfca5a5),
            danger_soft: rgb(0x111827),
            danger_border: rgb(0xffffff),
            track_bg: rgb(0x1f2937),
            brand_bg: rgb(0xffff00),
            brand_fg: rgb(0x000000),
            hero_start: rgb(0x0a0a0a),
            hero_mid: rgb(0x0a0a0a),
            hero_end: rgb(0x0a0a0a),
            modal_backdrop: rgba(0x000000cc),
            treemap_bars: ChartPaletteId::OkabeIto.colors(),
            treemap_other: TREEMAP_OTHER_COLOR,
        }
    }

    /// Backwards-compatible constructor for Light vs High Contrast.
    pub fn for_mode(high_contrast: bool) -> Self {
        if high_contrast {
            Self::high_contrast()
        } else {
            Self::atlas_light()
        }
    }

    /// Full theme resolver applying `ThemeMode`, WCAG AAA High Contrast override,
    /// `ChartPaletteId`, and live `font_scale` (90..=150%).
    pub fn resolve(
        theme_mode: ThemeMode,
        high_contrast: bool,
        chart_palette: ChartPaletteId,
        font_scale: u16,
    ) -> Self {
        let base = if high_contrast {
            Self::high_contrast()
        } else if theme_mode.resolves_dark() {
            Self::atlas_dark()
        } else {
            Self::atlas_light()
        };
        let effective_palette = if high_contrast && chart_palette == ChartPaletteId::Default {
            ChartPaletteId::OkabeIto
        } else {
            chart_palette
        };
        base.with_chart_palette(effective_palette)
            .with_font_scale(font_scale)
    }

    pub fn with_chart_palette(mut self, palette: ChartPaletteId) -> Self {
        self.chart_palette = palette;
        self.treemap_bars = palette.colors();
        self
    }

    pub fn with_font_scale(mut self, scale: u16) -> Self {
        self.font_scale = scale.clamp(90, 150);
        self
    }

    pub fn with_rtl(mut self, is_rtl: bool) -> Self {
        self.is_rtl = is_rtl;
        self
    }

    /// Live typography scaler (`base * font_scale / 100.0`) so all text scales smoothly
    /// across `90..=150%` HiDPI presets.
    pub fn font_px(&self, base: f32) -> Pixels {
        px((base * (self.font_scale.clamp(90, 150) as f32) / 100.0).round())
    }

    pub fn text_xs_px(&self) -> Pixels {
        self.font_px(11.0)
    }

    pub fn text_sm_px(&self) -> Pixels {
        self.font_px(12.0)
    }

    pub fn text_body_px(&self) -> Pixels {
        self.font_px(13.0)
    }

    pub fn text_card_title_px(&self) -> Pixels {
        self.font_px(15.0)
    }

    pub fn text_heading_px(&self) -> Pixels {
        self.font_px(18.0)
    }

    pub fn text_kpi_px(&self) -> Pixels {
        self.font_px(24.0)
    }

    pub fn text_hero_px(&self) -> Pixels {
        self.font_px(40.0)
    }

    /// Subtle Bento card `BoxShadow` presets matching `dashboard/src/index.css`.
    /// High-contrast mode disables shadows in favor of crisp 2px `#FFFFFF` borders.
    pub fn card_shadows(&self) -> Vec<BoxShadow> {
        if self.high_contrast {
            Vec::new()
        } else if self.is_dark {
            vec![BoxShadow {
                color: Hsla::from(rgba(0x00000059)),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(12.0),
                spread_radius: px(0.0),
            }]
        } else {
            vec![
                BoxShadow {
                    color: Hsla::from(rgba(0x0f172a08)),
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(2.0),
                    spread_radius: px(0.0),
                },
                BoxShadow {
                    color: Hsla::from(rgba(0x0f172a07)),
                    offset: point(px(0.0), px(4.0)),
                    blur_radius: px(16.0),
                    spread_radius: px(0.0),
                },
            ]
        }
    }

    /// Calm rest shadow preset for `.bento-card` matching `dashboard/src/index.css`:
    /// flat surface (zero rest shadow) in Warm Light and High-Contrast modes; subtle dark depth in Dark mode.
    pub fn bento_shadows(&self) -> Vec<BoxShadow> {
        if self.high_contrast || !self.is_dark {
            Vec::new()
        } else {
            self.card_shadows()
        }
    }

    /// Elevated shadow preset for Modals, Inspector Drawer, Command Palette, and Toast overlays.
    pub fn modal_shadows(&self) -> Vec<BoxShadow> {
        if self.high_contrast {
            Vec::new()
        } else if self.is_dark {
            vec![BoxShadow {
                color: Hsla::from(rgba(0x0000008c)),
                offset: point(px(0.0), px(12.0)),
                blur_radius: px(32.0),
                spread_radius: px(0.0),
            }]
        } else {
            vec![BoxShadow {
                color: Hsla::from(rgba(0x0f172a33)),
                offset: point(px(0.0), px(12.0)),
                blur_radius: px(32.0),
                spread_radius: px(0.0),
            }]
        }
    }
}

/// Signature RustyFiles left-edge (or right-edge in RTL) rounded 3px accent selection pill.
/// The parent row must be `.relative()`.
pub fn selection_pill(p: ThemePalette) -> Div {
    let pill = div()
        .absolute()
        .top(px(6.0))
        .bottom(px(6.0))
        .w(px(3.0))
        .rounded(px(1.5))
        .bg(p.accent);
    if p.is_rtl {
        pill.right(px(0.0))
    } else {
        pill.left(px(0.0))
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_gb(gb: f64) -> String {
    if gb >= 1024.0 {
        format!("{:.2} TB", gb / 1024.0)
    } else if gb >= 10.0 {
        format!("{:.1} GB", gb)
    } else if gb > 0.0 && gb < 0.01 {
        format!("{:.1} MB", gb * 1024.0)
    } else {
        format!("{:.2} GB", gb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_scales_cleanly() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn atlas_light_matches_fluent_light_tokens() {
        let light = ThemePalette::atlas_light();
        assert!(!light.high_contrast);
        assert!(!light.is_dark);
        assert_eq!(light.bg_app, rgba(0xf3f3f3d8));
        assert_eq!(light.bg_content, rgba(0xffffffd9));
        assert_eq!(light.accent, rgb(0x005fb8));
        assert_eq!(light.accent_text, rgb(0x005fb8));
        assert_eq!(light.treemap_bars[0], rgb(0x3b82f6));
        assert_eq!(light.card_shadows().len(), 2);
    }

    #[test]
    fn atlas_dark_matches_fluent_dark_tokens() {
        let dark = ThemePalette::atlas_dark();
        assert!(dark.is_dark);
        assert!(!dark.high_contrast);
        assert_eq!(dark.bg_app, rgba(0x202020d6));
        assert_eq!(dark.bg_content, rgba(0x141414db));
        assert_eq!(dark.bg_surface, rgba(0x2c2c2ce6));
        assert_eq!(dark.accent, rgb(0x60cdff));
        assert_eq!(dark.accent_text, rgb(0x60cdff));
        assert_eq!(dark.card_shadows().len(), 1);
    }

    #[test]
    fn high_contrast_palette_matches_dashboard_wcag_tokens() {
        let light = ThemePalette::atlas_light();
        let hc = ThemePalette::high_contrast();
        assert!(hc.high_contrast);
        assert_eq!(hc.bg_app, rgb(0x000000));
        assert_eq!(hc.bg_surface, rgb(0x0a0a0a));
        assert_eq!(hc.border, rgb(0xffffff));
        assert_eq!(hc.accent, rgb(0xffff00));
        assert_ne!(light.bg_app, hc.bg_app);
        assert_ne!(light.border, hc.border);
        assert!(hc.card_shadows().is_empty());
        assert!(hc.modal_shadows().is_empty());
    }

    #[test]
    fn font_px_scales_and_clamps_correctly() {
        let p100 = ThemePalette::atlas_light().with_font_scale(100);
        let p125 = ThemePalette::atlas_light().with_font_scale(125);
        let p150 = ThemePalette::atlas_light().with_font_scale(200); // clamped to 150
        assert_eq!(p100.font_px(12.0), px(12.0));
        assert_eq!(p125.font_px(12.0), px(15.0));
        assert_eq!(p150.font_px(12.0), px(18.0));
    }

    #[test]
    fn chart_palettes_have_distinct_verified_colors() {
        assert_eq!(ChartPaletteId::Default.colors()[0], rgb(0x3b82f6));
        assert_eq!(ChartPaletteId::OkabeIto.colors()[0], rgb(0x0072b2));
        assert_eq!(ChartPaletteId::Viridis.colors()[0], rgb(0x440154));
        assert_eq!(ChartPaletteId::Cividis.colors()[0], rgb(0x00224e));
        assert_eq!(TREEMAP_OTHER_COLOR, rgb(0x64748b));
    }

    #[test]
    fn fluent_hero_and_calm_bento_shadows_are_consistent() {
        let light = ThemePalette::atlas_light();
        let dark = ThemePalette::atlas_dark();
        let hc = ThemePalette::high_contrast();

        assert_eq!(light.hero_start, rgb(0x005fb8));
        assert_eq!(light.hero_mid, rgb(0x005fb8));
        assert_eq!(light.hero_end, rgb(0x005fb8));
        assert_eq!(light.brand_bg, rgb(0x005fb8));

        assert_eq!(dark.hero_start, rgb(0x1b3a54));
        assert_eq!(dark.hero_end, rgb(0x1b3a54));
        assert_eq!(dark.brand_bg, rgb(0x60cdff));

        assert!(light.bento_shadows().is_empty());
        assert_eq!(dark.bento_shadows().len(), 1);
        assert!(hc.bento_shadows().is_empty());
    }
}
