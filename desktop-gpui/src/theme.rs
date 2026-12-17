use gpui::{rgb, Rgba};

/// Color palette for ATLAS native GPUI desktop UI.
/// Supports both the signature ATLAS Dark theme and a WCAG AAA High-Contrast mode.
#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    pub high_contrast: bool,
    pub bg_app: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_surface: Rgba,
    pub bg_surface_alt: Rgba,
    pub bg_hover: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_soft: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
    pub danger: Rgba,
    pub treemap_bars: [Rgba; 6],
}

impl ThemePalette {
    pub fn dark() -> Self {
        Self {
            high_contrast: false,
            bg_app: rgb(0x0b0f17),
            bg_sidebar: rgb(0x0f1623),
            bg_surface: rgb(0x141c2b),
            bg_surface_alt: rgb(0x1a2436),
            bg_hover: rgb(0x223049),
            border: rgb(0x25334a),
            border_strong: rgb(0x38bdf8),
            text_primary: rgb(0xf1f5f9),
            text_secondary: rgb(0xcbd5e1),
            text_muted: rgb(0x94a3b8),
            accent: rgb(0x38bdf8),
            accent_soft: rgb(0x132c42),
            success: rgb(0x22c55e),
            warning: rgb(0xf59e0b),
            danger: rgb(0xef4444),
            treemap_bars: [
                rgb(0x38bdf8),
                rgb(0x818cf8),
                rgb(0x34d399),
                rgb(0xfbbf24),
                rgb(0xf472b6),
                rgb(0x60a5fa),
            ],
        }
    }

    pub fn high_contrast() -> Self {
        Self {
            high_contrast: true,
            bg_app: rgb(0x000000),
            bg_sidebar: rgb(0x050505),
            bg_surface: rgb(0x0a0a0a),
            bg_surface_alt: rgb(0x141414),
            bg_hover: rgb(0x1f2937),
            border: rgb(0xffffff),
            border_strong: rgb(0x00ffff),
            text_primary: rgb(0xffffff),
            text_secondary: rgb(0xf8fafc),
            text_muted: rgb(0xe2e8f0),
            accent: rgb(0x00ffff),
            accent_soft: rgb(0x003344),
            success: rgb(0x4ade80),
            warning: rgb(0xfacc15),
            danger: rgb(0xff5555),
            treemap_bars: [
                rgb(0x00ffff),
                rgb(0xfacc15),
                rgb(0x4ade80),
                rgb(0xff77ff),
                rgb(0x60a5fa),
                rgb(0xff8844),
            ],
        }
    }

    pub fn for_mode(high_contrast: bool) -> Self {
        if high_contrast {
            Self::high_contrast()
        } else {
            Self::dark()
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
    fn high_contrast_palette_differs_from_dark() {
        let dark = ThemePalette::dark();
        let hc = ThemePalette::high_contrast();
        assert!(!dark.high_contrast);
        assert!(hc.high_contrast);
        assert_ne!(dark.bg_app, hc.bg_app);
        assert_ne!(dark.border, hc.border);
    }
}
