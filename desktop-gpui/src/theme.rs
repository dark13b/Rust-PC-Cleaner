#![allow(dead_code)]

use gpui::{point, px, rgb, rgba, BoxShadow, Hsla, Pixels, Rgba};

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
    pub bg_sidebar: Rgba,
    pub bg_topbar: Rgba,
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
    /// Signature ATLAS Warm Light Bento palette (`#FAF9F6` app bg, `#FFFFFF` cards, `#ECEAE4` borders).
    pub fn atlas_light() -> Self {
        Self {
            is_dark: false,
            high_contrast: false,
            is_rtl: false,
            font_scale: 100,
            chart_palette: ChartPaletteId::Default,
            bg_app: rgb(0xfaf9f6),
            bg_sidebar: rgb(0xffffff),
            bg_topbar: rgb(0xfaf9f6),
            bg_surface: rgb(0xffffff),
            bg_surface_alt: rgb(0xf8fafc),
            bg_input: rgb(0xffffff),
            bg_hover: rgb(0xf1f5f9),
            border: rgb(0xeceae4),
            border_hover: rgb(0xd8d4cb),
            border_subtle: rgb(0xf1efea),
            border_input: rgb(0xe5e2dc),
            border_strong: rgb(0xbfdbfe),
            text_primary: rgb(0x0f172a),
            text_secondary: rgb(0x475569),
            text_muted: rgb(0x53647c),
            accent: rgb(0x2563eb),
            accent_text: rgb(0x1d4ed8),
            accent_soft: rgb(0xeff6ff),
            accent_fg: rgb(0xffffff),
            violet: rgb(0x7c3aed),
            violet_soft: rgb(0xf5f3ff),
            violet_border: rgb(0xddd6fe),
            success: rgb(0x047857),
            success_soft: rgb(0xecfdf5),
            success_border: rgb(0xa7f3d0),
            warning: rgb(0xf59e0b),
            warning_text: rgb(0x92400e),
            warning_soft: rgb(0xfffbeb),
            warning_border: rgb(0xfde68a),
            danger: rgb(0xe11d48),
            danger_text: rgb(0xbe123c),
            danger_soft: rgb(0xfff1f2),
            danger_border: rgb(0xfecdd3),
            track_bg: rgb(0xf1efea),
            brand_bg: rgb(0x1d4ed8),
            brand_fg: rgb(0xffffff),
            hero_start: rgb(0x1d4ed8),
            hero_mid: rgb(0x1d4ed8),
            hero_end: rgb(0x1d4ed8),
            modal_backdrop: rgba(0x0f172a66),
            treemap_bars: ChartPaletteId::Default.colors(),
            treemap_other: TREEMAP_OTHER_COLOR,
        }
    }

    /// Standard Dark palette matching `html.dark` in `dashboard/src/index.css` (`#0B1120` bg, `#111827` cards).
    pub fn atlas_dark() -> Self {
        Self {
            is_dark: true,
            high_contrast: false,
            is_rtl: false,
            font_scale: 100,
            chart_palette: ChartPaletteId::Default,
            bg_app: rgb(0x0b1120),
            bg_sidebar: rgb(0x111827),
            bg_topbar: rgb(0x111827),
            bg_surface: rgb(0x111827),
            bg_surface_alt: rgb(0x1e293b),
            bg_input: rgb(0x0f172a),
            bg_hover: rgb(0x1e293b),
            border: rgb(0x334155),
            border_hover: rgb(0x475569),
            border_subtle: rgb(0x1e293b),
            border_input: rgb(0x334155),
            border_strong: rgb(0x3b82f6),
            text_primary: rgb(0xf1f5f9),
            text_secondary: rgb(0xcbd5e1),
            text_muted: rgb(0x94a3b8),
            accent: rgb(0x2563eb),
            accent_text: rgb(0x93c5fd),
            accent_soft: rgba(0x1e3a8a47),
            accent_fg: rgb(0xffffff),
            violet: rgb(0xc4b5fd),
            violet_soft: rgba(0x4c1d9552),
            violet_border: rgb(0x5b21b6),
            success: rgb(0x6ee7b7),
            success_soft: rgba(0x064e3b52),
            success_border: rgb(0x047857),
            warning: rgb(0xf59e0b),
            warning_text: rgb(0xfcd34d),
            warning_soft: rgba(0x78350f59),
            warning_border: rgb(0xb45309),
            danger: rgb(0xe11d48),
            danger_text: rgb(0xfda4af),
            danger_soft: rgba(0x88133752),
            danger_border: rgb(0x9f1239),
            track_bg: rgb(0x1e293b),
            brand_bg: rgb(0x1d4ed8),
            brand_fg: rgb(0xffffff),
            hero_start: rgb(0x1d4ed8),
            hero_mid: rgb(0x1d4ed8),
            hero_end: rgb(0x1d4ed8),
            modal_backdrop: rgba(0x020617bf),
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
            bg_sidebar: rgb(0x0a0a0a),
            bg_topbar: rgb(0x0a0a0a),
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

    /// Keyboard focus ring color: `#2563EB` in Warm Light / Dark, `#FFFF00` in WCAG High Contrast.
    pub fn focus_ring_color(&self) -> Rgba {
        if self.high_contrast {
            rgb(0xffff00)
        } else {
            rgb(0x2563eb)
        }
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
                color: Hsla::from(rgba(0x000000a6)),
                offset: point(px(0.0), px(16.0)),
                blur_radius: px(40.0),
                spread_radius: px(0.0),
            }]
        } else {
            vec![BoxShadow {
                color: Hsla::from(rgba(0x0f172a3d)),
                offset: point(px(0.0), px(16.0)),
                blur_radius: px(36.0),
                spread_radius: px(0.0),
            }]
        }
    }

    /// Subtle lift shadow for active segmented tab/mode pills (#21). Empty in High Contrast.
    pub fn active_pill_shadows(&self) -> Vec<BoxShadow> {
        if self.high_contrast {
            Vec::new()
        } else if self.is_dark {
            vec![BoxShadow {
                color: Hsla::from(rgba(0x00000047)),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
            }]
        } else {
            vec![BoxShadow {
                color: Hsla::from(rgba(0x0f172a14)),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
            }]
        }
    }
}

/// Computes optically concentric inner corner radius (`outer - pad`, clamped >= `2.0px`).
/// Non-finite inputs safely fall back to `2.0px`.
pub fn concentric_radius_f32(outer: f32, pad: f32) -> f32 {
    if !outer.is_finite() || !pad.is_finite() {
        return 2.0;
    }
    (outer - pad).max(2.0)
}

/// Returns the GPUI `Pixels` concentric inner corner radius for a nested surface.
pub fn concentric_radius(outer: f32, pad: f32) -> Pixels {
    px(concentric_radius_f32(outer, pad))
}

/// Computes WCAG 2.1 relative luminance for an sRGB `Rgba` color (`0.0` black .. `1.0` white).
pub fn srgb_relative_luminance(c: Rgba) -> f32 {
    let linearize = |v: f32| -> f32 {
        let v = if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(c.r) + 0.7152 * linearize(c.g) + 0.0722 * linearize(c.b)
}

/// Alpha-composites a semi-transparent foreground `fg` over an opaque background `bg`.
pub fn composite_over(fg: Rgba, bg: Rgba) -> Rgba {
    let a = if fg.a.is_finite() {
        fg.a.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let inv = 1.0 - a;
    Rgba {
        r: fg.r * a + bg.r * inv,
        g: fg.g * a + bg.g * inv,
        b: fg.b * a + bg.b * inv,
        a: 1.0,
    }
}

/// Computes the WCAG 2.1 contrast ratio (`1.0..=21.0`) between `fg` and `bg`.
/// If `fg` has alpha < 1.0, it is composited over `bg` before computing luminance.
pub fn wcag_contrast_ratio(fg: Rgba, bg: Rgba) -> f32 {
    let eff_fg = if fg.a < 1.0 {
        composite_over(fg, bg)
    } else {
        fg
    };
    let l1 = srgb_relative_luminance(eff_fg);
    let l2 = srgb_relative_luminance(bg);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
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
    fn atlas_light_matches_dashboard_css_tokens() {
        let light = ThemePalette::atlas_light();
        assert!(!light.high_contrast);
        assert!(!light.is_dark);
        assert_eq!(light.bg_app, rgb(0xfaf9f6));
        assert_eq!(light.bg_surface, rgb(0xffffff));
        assert_eq!(light.border, rgb(0xeceae4));
        assert_eq!(light.text_muted, rgb(0x53647c));
        assert_eq!(light.success, rgb(0x047857));
        assert_eq!(light.accent_text, rgb(0x1d4ed8));
        assert_eq!(light.treemap_bars[0], rgb(0x3b82f6));
        assert_eq!(light.card_shadows().len(), 2);
    }

    #[test]
    fn atlas_dark_matches_dashboard_dark_tokens() {
        let dark = ThemePalette::atlas_dark();
        assert!(dark.is_dark);
        assert!(!dark.high_contrast);
        assert_eq!(dark.bg_app, rgb(0x0b1120));
        assert_eq!(dark.bg_surface, rgb(0x111827));
        assert_eq!(dark.border, rgb(0x334155));
        assert_eq!(dark.text_primary, rgb(0xf1f5f9));
        assert_eq!(dark.accent_text, rgb(0x93c5fd));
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
    fn flat_blue_hero_and_calm_bento_shadows_match_index_css() {
        let light = ThemePalette::atlas_light();
        let dark = ThemePalette::atlas_dark();
        let hc = ThemePalette::high_contrast();

        assert_eq!(light.hero_start, rgb(0x1d4ed8));
        assert_eq!(light.hero_mid, rgb(0x1d4ed8));
        assert_eq!(light.hero_end, rgb(0x1d4ed8));
        assert_eq!(light.brand_bg, rgb(0x1d4ed8));
        assert_eq!(light.border_hover, rgb(0xd8d4cb));

        assert_eq!(dark.hero_start, rgb(0x1d4ed8));
        assert_eq!(dark.hero_end, rgb(0x1d4ed8));
        assert_eq!(dark.brand_bg, rgb(0x1d4ed8));

        assert!(light.bento_shadows().is_empty());
        assert_eq!(dark.bento_shadows().len(), 1);
        assert!(hc.bento_shadows().is_empty());
    }

    #[test]
    fn wcag_aa_contrast_passes_across_warm_light_dark_and_high_contrast() {
        let light = ThemePalette::atlas_light();
        let dark = ThemePalette::atlas_dark();
        let hc = ThemePalette::high_contrast();

        let assert_pair = |mode: &str, name: &str, fg: Rgba, bg: Rgba, min_ratio: f32| {
            let ratio = wcag_contrast_ratio(fg, bg);
            assert!(
                ratio >= min_ratio,
                "{mode} {name} contrast {ratio:.2}:1 is below {min_ratio:.1}:1"
            );
        };

        // Warm Light (WCAG AA >= 4.5:1; text_muted >= 4.9 on bg_app & >= 4.7 on bg_hover; success >= 4.9 on success_soft)
        assert_pair(
            "light",
            "text_primary/bg_app",
            light.text_primary,
            light.bg_app,
            4.5,
        );
        assert_pair(
            "light",
            "text_secondary/bg_app",
            light.text_secondary,
            light.bg_app,
            4.5,
        );
        assert_pair(
            "light",
            "text_muted/bg_app",
            light.text_muted,
            light.bg_app,
            4.9,
        );
        assert_pair(
            "light",
            "text_muted/bg_surface",
            light.text_muted,
            light.bg_surface,
            4.9,
        );
        assert_pair(
            "light",
            "text_muted/bg_hover",
            light.text_muted,
            light.bg_hover,
            4.7,
        );
        assert_pair(
            "light",
            "accent_text/accent_soft",
            light.accent_text,
            light.accent_soft,
            4.5,
        );
        assert_pair(
            "light",
            "accent_fg/accent",
            light.accent_fg,
            light.accent,
            4.5,
        );
        assert_pair(
            "light",
            "success/success_soft",
            light.success,
            light.success_soft,
            4.9,
        );
        assert_pair(
            "light",
            "success/bg_surface",
            light.success,
            light.bg_surface,
            4.9,
        );
        assert_pair(
            "light",
            "warning_text/warning_soft",
            light.warning_text,
            light.warning_soft,
            4.5,
        );
        assert_pair(
            "light",
            "danger_text/danger_soft",
            light.danger_text,
            light.danger_soft,
            4.5,
        );
        assert_pair("light", "white/danger", rgb(0xffffff), light.danger, 4.5);
        assert_pair(
            "light",
            "brand_fg/brand_bg",
            light.brand_fg,
            light.brand_bg,
            4.5,
        );

        // Standard Dark (alpha-composited soft chips over bg_surface)
        let dark_accent_soft = composite_over(dark.accent_soft, dark.bg_surface);
        let dark_success_soft = composite_over(dark.success_soft, dark.bg_surface);
        let dark_warning_soft = composite_over(dark.warning_soft, dark.bg_surface);
        let dark_danger_soft = composite_over(dark.danger_soft, dark.bg_surface);

        assert_pair(
            "dark",
            "text_primary/bg_app",
            dark.text_primary,
            dark.bg_app,
            4.5,
        );
        assert_pair(
            "dark",
            "text_secondary/bg_surface",
            dark.text_secondary,
            dark.bg_surface,
            4.5,
        );
        assert_pair(
            "dark",
            "text_muted/bg_app",
            dark.text_muted,
            dark.bg_app,
            4.5,
        );
        assert_pair(
            "dark",
            "text_muted/bg_surface",
            dark.text_muted,
            dark.bg_surface,
            4.5,
        );
        assert_pair(
            "dark",
            "text_muted/bg_hover",
            dark.text_muted,
            dark.bg_hover,
            4.5,
        );
        assert_pair(
            "dark",
            "accent_text/accent_soft",
            dark.accent_text,
            dark_accent_soft,
            4.5,
        );
        assert_pair("dark", "accent_fg/accent", dark.accent_fg, dark.accent, 4.5);
        assert_pair(
            "dark",
            "success/success_soft",
            dark.success,
            dark_success_soft,
            4.5,
        );
        assert_pair(
            "dark",
            "warning_text/warning_soft",
            dark.warning_text,
            dark_warning_soft,
            4.5,
        );
        assert_pair(
            "dark",
            "danger_text/danger_soft",
            dark.danger_text,
            dark_danger_soft,
            4.5,
        );
        assert_pair("dark", "white/danger", rgb(0xffffff), dark.danger, 4.5);

        // High Contrast (WCAG AAA >= 7.0:1 across text and semantic chips)
        assert_pair("hc", "text_primary/bg_app", hc.text_primary, hc.bg_app, 7.0);
        assert_pair(
            "hc",
            "text_secondary/bg_surface",
            hc.text_secondary,
            hc.bg_surface,
            7.0,
        );
        assert_pair("hc", "text_muted/bg_hover", hc.text_muted, hc.bg_hover, 7.0);
        assert_pair("hc", "accent_fg/accent", hc.accent_fg, hc.accent, 7.0);
        assert_pair(
            "hc",
            "accent_text/accent_soft",
            hc.accent_text,
            hc.accent_soft,
            7.0,
        );
        assert_pair(
            "hc",
            "success/success_soft",
            hc.success,
            hc.success_soft,
            7.0,
        );
        assert_pair(
            "hc",
            "warning_text/warning_soft",
            hc.warning_text,
            hc.warning_soft,
            7.0,
        );
        assert_pair(
            "hc",
            "danger_text/danger_soft",
            hc.danger_text,
            hc.danger_soft,
            7.0,
        );
        assert_eq!(light.focus_ring_color(), rgb(0x2563eb));
        assert_eq!(dark.focus_ring_color(), rgb(0x2563eb));
        assert_eq!(hc.focus_ring_color(), rgb(0xffff00));
    }

    #[test]
    fn concentric_radius_clamps_and_guards_non_finite() {
        assert_eq!(concentric_radius(16.0, 6.0), px(10.0));
        assert_eq!(concentric_radius(14.0, 4.0), px(10.0));
        assert_eq!(concentric_radius(12.0, 3.0), px(9.0));
        assert_eq!(concentric_radius(8.0, 12.0), px(2.0));
        assert_eq!(concentric_radius(f32::NAN, 4.0), px(2.0));
        assert_eq!(concentric_radius(16.0, f32::INFINITY), px(2.0));
        assert!(ThemePalette::high_contrast()
            .active_pill_shadows()
            .is_empty());
        assert_eq!(ThemePalette::atlas_light().active_pill_shadows().len(), 1);
        assert_eq!(ThemePalette::atlas_dark().active_pill_shadows().len(), 1);
    }
}
