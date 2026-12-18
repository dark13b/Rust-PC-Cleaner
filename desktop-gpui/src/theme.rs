use gpui::{rgb, rgba, Rgba};

/// Color palette for ATLAS native GPUI desktop UI.
/// Matches the original ATLAS web dashboard (`dashboard/src/index.css` & `UiPrimitives.tsx`)
/// in both its signature Warm Light Bento theme and WCAG AAA High-Contrast mode (`Ctrl+H`).
#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    pub high_contrast: bool,
    pub bg_app: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_topbar: Rgba,
    pub bg_surface: Rgba,
    pub bg_surface_alt: Rgba,
    pub bg_hover: Rgba,
    pub border: Rgba,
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
    pub modal_backdrop: Rgba,
    pub treemap_bars: [Rgba; 8],
}

impl ThemePalette {
    /// Signature ATLAS Warm Light Bento palette (`--atlas-bg: #FAF9F6`, `--atlas-surface: #FFFFFF`,
    /// `--atlas-border: #ECEAE4`, `--atlas-accent: #1D4ED8`, `CHART_PALETTES.default`).
    pub fn atlas_light() -> Self {
        Self {
            high_contrast: false,
            bg_app: rgb(0xfaf9f6),
            bg_sidebar: rgb(0xffffff),
            bg_topbar: rgb(0xfaf9f6),
            bg_surface: rgb(0xffffff),
            bg_surface_alt: rgb(0xf8fafc),
            bg_hover: rgb(0xf1f5f9),
            border: rgb(0xeceae4),
            border_subtle: rgb(0xf1efea),
            border_input: rgb(0xe5e2dc),
            border_strong: rgb(0xbfdbfe),
            text_primary: rgb(0x0f172a),
            text_secondary: rgb(0x475569),
            text_muted: rgb(0x64748b),
            accent: rgb(0x2563eb),
            accent_text: rgb(0x1d4ed8),
            accent_soft: rgb(0xeff6ff),
            accent_fg: rgb(0xffffff),
            violet: rgb(0x7c3aed),
            violet_soft: rgb(0xf5f3ff),
            violet_border: rgb(0xddd6fe),
            success: rgb(0x059669),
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
            brand_bg: rgb(0x4f46e5),
            brand_fg: rgb(0xffffff),
            modal_backdrop: rgba(0x0f172a4d),
            treemap_bars: [
                rgb(0x3b82f6), // blue-500
                rgb(0x7c3aed), // violet-600
                rgb(0xf43f5e), // rose-500
                rgb(0xf59e0b), // amber-500
                rgb(0x0ea5e9), // sky-500
                rgb(0x6366f1), // indigo-500
                rgb(0xfb7185), // rose-400
                rgb(0x94a3b8), // slate-400
            ],
        }
    }

    /// WCAG AAA High-Contrast palette matching `.high-contrast` in `dashboard/src/index.css`:
    /// `#000000` background, `#0A0A0A` surfaces, `#FFFFFF` borders & text, `#FFFF00` primary accent.
    pub fn high_contrast() -> Self {
        Self {
            high_contrast: true,
            bg_app: rgb(0x000000),
            bg_sidebar: rgb(0x0a0a0a),
            bg_topbar: rgb(0x0a0a0a),
            bg_surface: rgb(0x0a0a0a),
            bg_surface_alt: rgb(0x111827),
            bg_hover: rgb(0x1f2937),
            border: rgb(0xffffff),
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
            modal_backdrop: rgba(0x000000cc),
            treemap_bars: [
                rgb(0x0072b2),
                rgb(0xe69f00),
                rgb(0x009e73),
                rgb(0xd55e00),
                rgb(0xcc79a7),
                rgb(0x56b4e9),
                rgb(0xf0e442),
                rgb(0x332288),
            ],
        }
    }

    pub fn for_mode(high_contrast: bool) -> Self {
        if high_contrast {
            Self::high_contrast()
        } else {
            Self::atlas_light()
        }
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
        assert_eq!(light.bg_app, rgb(0xfaf9f6));
        assert_eq!(light.bg_surface, rgb(0xffffff));
        assert_eq!(light.border, rgb(0xeceae4));
        assert_eq!(light.accent_text, rgb(0x1d4ed8));
        assert_eq!(light.treemap_bars[0], rgb(0x3b82f6));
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
    }
}
