use gpui::{Hsla, hsla, rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// Carefully tuned Bob / Raycast / Zed inspired palette.
#[derive(Clone, Copy, Debug)]
pub struct KipPalette {
    pub window_bg: Hsla,
    pub window_border: Hsla,
    pub surface_bg: Hsla,
    pub surface_hover: Hsla,
    pub surface_border: Hsla,
    pub header_bg: Hsla,
    pub divider: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub accent_border: Hsla,
    pub success: Hsla,
    pub success_soft: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub selection: Hsla,
    pub pill_bg: Hsla,
}

impl KipPalette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                // Deep obsidian surface with crisp hairline contrast
                window_bg: rgba(0x13151aff).into(),
                window_border: rgba(0xffffff22).into(),
                surface_bg: rgba(0x1c1f27ff).into(),
                surface_hover: rgba(0x252936ff).into(),
                surface_border: rgba(0xffffff12).into(),
                header_bg: rgba(0x171920ff).into(),
                divider: rgba(0xffffff10).into(),
                text_primary: rgba(0xf3f4f6ff).into(),
                text_secondary: rgba(0xa1a8b8ff).into(),
                text_muted: rgba(0x6b7280ff).into(),
                accent: rgba(0x6366f1ff).into(),
                accent_soft: rgba(0x6366f124).into(),
                accent_border: rgba(0x818cf855).into(),
                success: rgba(0x34d399ff).into(),
                success_soft: rgba(0x10b98122).into(),
                warning: rgba(0xfbbf24ff).into(),
                warning_soft: rgba(0xf59e0b22).into(),
                selection: rgba(0x6366f14d).into(),
                pill_bg: rgba(0xffffff0e).into(),
            },
            ThemeMode::Light => Self {
                // Clean porcelain macOS / Bob light aesthetic
                window_bg: rgba(0xf8f9fcff).into(),
                window_border: rgba(0x0f172a24).into(),
                surface_bg: rgba(0xffffffff).into(),
                surface_hover: rgba(0xf1f5f9ff).into(),
                surface_border: rgba(0x0f172a12).into(),
                header_bg: rgba(0xf1f4f9ff).into(),
                divider: rgba(0x0f172a10).into(),
                text_primary: rgba(0x0f172aff).into(),
                text_secondary: rgba(0x475569ff).into(),
                text_muted: rgba(0x94a3b8ff).into(),
                accent: rgba(0x4f46e5ff).into(),
                accent_soft: rgba(0x4f46e518).into(),
                accent_border: rgba(0x4f46e544).into(),
                success: rgba(0x059669ff).into(),
                success_soft: rgba(0x10b9811a).into(),
                warning: rgba(0xd97706ff).into(),
                warning_soft: rgba(0xf59e0b1a).into(),
                selection: rgba(0x4f46e533).into(),
                pill_bg: rgba(0x0f172a0a).into(),
            },
        }
    }

    pub fn badge_bg(&self, hue: f32) -> Hsla {
        hsla(hue, 0.72, 0.55, 0.16)
    }

    pub fn badge_fg(&self, hue: f32, mode: ThemeMode) -> Hsla {
        match mode {
            ThemeMode::Dark => hsla(hue, 0.85, 0.74, 1.0),
            ThemeMode::Light => hsla(hue, 0.75, 0.38, 1.0),
        }
    }
}
