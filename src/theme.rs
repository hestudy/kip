use gpui::{
    Background, BoxShadow, Hsla, hsla, linear_color_stop, linear_gradient, point, px, rgba,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// Precision Optical Instrument × Crafted Native Desktop palette.
///
/// Dark mode ("Smoked Obsidian"): layered obsidian planes with top-edge specular highlights
/// and luminous indigo accents.
/// Light mode ("Warm Porcelain"): soft alabaster canvas lifting crisp white cards with
/// subtle multi-layer ambient shadows.
#[derive(Clone, Copy, Debug)]
pub struct KipPalette {
    pub mode: ThemeMode,
    pub window_bg: Hsla,
    pub window_border: Hsla,
    pub header_bg: Hsla,
    pub header_top: Hsla,
    pub surface_bg: Hsla,
    pub surface_top: Hsla,
    pub surface_recessed: Hsla,
    pub surface_hover: Hsla,
    pub surface_active: Hsla,
    pub surface_border: Hsla,
    pub surface_border_strong: Hsla,
    pub specular_top: Hsla,
    pub divider: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub accent_top: Hsla,
    pub accent_bottom: Hsla,
    pub accent_soft: Hsla,
    pub accent_border: Hsla,
    pub accent_glow: Hsla,
    pub success: Hsla,
    pub success_soft: Hsla,
    pub success_border: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub warning_border: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub danger_border: Hsla,
    pub selection: Hsla,
    pub pill_bg: Hsla,
    pub keycap_bg: Hsla,
    pub keycap_border: Hsla,
    pub switch_track_off: Hsla,
    pub switch_border_off: Hsla,
    pub skeleton_bg: Hsla,
    pub shadow_color: Hsla,
}

impl KipPalette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                mode,
                window_bg: rgba(0x0d0f15ff).into(),
                window_border: rgba(0xffffff24).into(),
                header_bg: rgba(0x11141dff).into(),
                header_top: rgba(0x151924ff).into(),
                surface_bg: rgba(0x161a24ff).into(),
                surface_top: rgba(0x1b202dff).into(),
                surface_recessed: rgba(0x0f1219ff).into(),
                surface_hover: rgba(0x202636ff).into(),
                surface_active: rgba(0x191e2bff).into(),
                surface_border: rgba(0xffffff14).into(),
                surface_border_strong: rgba(0xffffff24).into(),
                specular_top: rgba(0xffffff11).into(),
                divider: rgba(0xffffff0f).into(),
                text_primary: rgba(0xf3f5f9ff).into(),
                text_secondary: rgba(0xa8b1c4ff).into(),
                text_muted: rgba(0x848fa8ff).into(),
                accent: rgba(0x6366f1ff).into(),
                accent_text: rgba(0x8b90ffff).into(),
                accent_top: rgba(0x7578ffff).into(),
                accent_bottom: rgba(0x5255e5ff).into(),
                accent_soft: rgba(0x6366f124).into(),
                accent_border: rgba(0x818cf85c).into(),
                accent_glow: rgba(0x6366f145).into(),
                success: rgba(0x34d399ff).into(),
                success_soft: rgba(0x10b98120).into(),
                success_border: rgba(0x34d3994d).into(),
                warning: rgba(0xfbbf24ff).into(),
                warning_soft: rgba(0xf59e0b20).into(),
                warning_border: rgba(0xfbbf244d).into(),
                danger: rgba(0xf87171ff).into(),
                danger_soft: rgba(0xef444420).into(),
                danger_border: rgba(0xf8717155).into(),
                selection: rgba(0x6366f154).into(),
                pill_bg: rgba(0xffffff0c).into(),
                keycap_bg: rgba(0x1c2130ff).into(),
                keycap_border: rgba(0xffffff1f).into(),
                switch_track_off: rgba(0xffffff18).into(),
                switch_border_off: rgba(0xffffff2c).into(),
                skeleton_bg: rgba(0xffffff1e).into(),
                shadow_color: rgba(0x00000066).into(),
            },
            ThemeMode::Light => Self {
                mode,
                window_bg: rgba(0xf1f4f9ff).into(),
                window_border: rgba(0x0f172a20).into(),
                header_bg: rgba(0xf8f9fcff).into(),
                header_top: rgba(0xffffffff).into(),
                surface_bg: rgba(0xffffffff).into(),
                surface_top: rgba(0xffffffff).into(),
                surface_recessed: rgba(0xf4f6fbff).into(),
                surface_hover: rgba(0xeef2f8ff).into(),
                surface_active: rgba(0xe4e9f2ff).into(),
                surface_border: rgba(0x0f172a14).into(),
                surface_border_strong: rgba(0x0f172a24).into(),
                specular_top: rgba(0xffffffdd).into(),
                divider: rgba(0x0f172a0f).into(),
                text_primary: rgba(0x0f172aff).into(),
                text_secondary: rgba(0x475569ff).into(),
                text_muted: rgba(0x64748bff).into(),
                accent: rgba(0x4f46e5ff).into(),
                accent_text: rgba(0x4338caff).into(),
                accent_top: rgba(0x5d54f2ff).into(),
                accent_bottom: rgba(0x4338caff).into(),
                accent_soft: rgba(0x4f46e514).into(),
                accent_border: rgba(0x4f46e545).into(),
                accent_glow: rgba(0x4f46e533).into(),
                success: rgba(0x059669ff).into(),
                success_soft: rgba(0x05966916).into(),
                success_border: rgba(0x05966942).into(),
                warning: rgba(0xd97706ff).into(),
                warning_soft: rgba(0xd9770616).into(),
                warning_border: rgba(0xd9770642).into(),
                danger: rgba(0xdc2626ff).into(),
                danger_soft: rgba(0xdc262614).into(),
                danger_border: rgba(0xdc262642).into(),
                selection: rgba(0x4f46e52e).into(),
                pill_bg: rgba(0x0f172a09).into(),
                keycap_bg: rgba(0xffffffff).into(),
                keycap_border: rgba(0x0f172a1f).into(),
                switch_track_off: rgba(0xcbd5e1ff).into(),
                switch_border_off: rgba(0x94a3b888).into(),
                skeleton_bg: rgba(0x0f172a16).into(),
                shadow_color: rgba(0x0f172a14).into(),
            },
        }
    }

    pub fn header_gradient(&self) -> Background {
        linear_gradient(
            180.0,
            linear_color_stop(self.header_top, 0.0),
            linear_color_stop(self.header_bg, 1.0),
        )
    }

    pub fn card_bg(&self) -> Background {
        match self.mode {
            ThemeMode::Dark => linear_gradient(
                180.0,
                linear_color_stop(self.surface_top, 0.0),
                linear_color_stop(self.surface_bg, 1.0),
            ),
            ThemeMode::Light => self.surface_bg.into(),
        }
    }

    pub fn card_shadows(&self) -> Vec<BoxShadow> {
        match self.mode {
            ThemeMode::Dark => vec![
                BoxShadow::new(px(0.0), px(1.0), self.specular_top).inset(),
                BoxShadow::new(px(0.0), px(3.0), rgba(0x00000044).into())
                    .blur_radius(px(10.0))
                    .spread_radius(px(-2.0)),
            ],
            ThemeMode::Light => vec![
                BoxShadow::new(px(0.0), px(1.0), rgba(0x0f172a0d).into()).blur_radius(px(2.0)),
                BoxShadow::new(px(0.0), px(4.0), rgba(0x0f172a0a).into())
                    .blur_radius(px(12.0))
                    .spread_radius(px(-2.0)),
            ],
        }
    }

    pub fn focus_ring_shadows(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(px(0.0), px(1.0), self.specular_top).inset(),
            BoxShadow::new(px(0.0), px(0.0), self.accent_glow)
                .blur_radius(px(0.0))
                .spread_radius(px(2.0)),
            BoxShadow::new(px(0.0), px(4.0), self.shadow_color)
                .blur_radius(px(12.0))
                .spread_radius(px(-2.0)),
        ]
    }

    pub fn accent_button_bg(&self) -> Background {
        linear_gradient(
            180.0,
            linear_color_stop(self.accent_top, 0.0),
            linear_color_stop(self.accent_bottom, 1.0),
        )
    }

    pub fn accent_button_shadows(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(px(0.0), px(1.0), rgba(0xffffff36).into()).inset(),
            BoxShadow::new(px(0.0), px(2.0), self.accent_glow)
                .blur_radius(px(8.0))
                .spread_radius(px(-1.0)),
        ]
    }

    pub fn brand_mark_bg(&self) -> Background {
        linear_gradient(
            145.0,
            linear_color_stop(rgba(0x7c7fffff), 0.0),
            linear_color_stop(rgba(0x4f46e5ff), 1.0),
        )
    }

    pub fn keycap_shadows(&self) -> Vec<BoxShadow> {
        match self.mode {
            ThemeMode::Dark => vec![
                BoxShadow::new(px(0.0), px(1.0), rgba(0xffffff18).into()).inset(),
                BoxShadow::new(px(0.0), px(2.0), rgba(0x00000066).into()),
            ],
            ThemeMode::Light => vec![
                BoxShadow::new(px(0.0), px(1.5), rgba(0x0f172a16).into()),
                BoxShadow::new(px(0.0), px(1.0), rgba(0x0f172a0a).into()).blur_radius(px(2.0)),
            ],
        }
    }

    pub fn recessed_shadows(&self) -> Vec<BoxShadow> {
        match self.mode {
            ThemeMode::Dark => {
                vec![
                    BoxShadow::new(px(0.0), px(1.0), rgba(0x00000050).into())
                        .blur_radius(px(3.0))
                        .inset(),
                ]
            }
            ThemeMode::Light => {
                vec![
                    BoxShadow::new(px(0.0), px(1.0), rgba(0x0f172a0e).into())
                        .blur_radius(px(2.5))
                        .inset(),
                ]
            }
        }
    }

    pub fn badge_bg(&self, hue: f32) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(hue, 0.72, 0.56, 0.17),
            ThemeMode::Light => hsla(hue, 0.75, 0.50, 0.12),
        }
    }

    pub fn badge_border(&self, hue: f32) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(hue, 0.75, 0.65, 0.30),
            ThemeMode::Light => hsla(hue, 0.72, 0.46, 0.24),
        }
    }

    pub fn badge_fg(&self, hue: f32, mode: ThemeMode) -> Hsla {
        match mode {
            ThemeMode::Dark => hsla(hue, 0.88, 0.76, 1.0),
            ThemeMode::Light => hsla(hue, 0.78, 0.36, 1.0),
        }
    }

    pub fn accent_stripe(&self, hue: f32) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(hue, 0.82, 0.66, 0.88),
            ThemeMode::Light => hsla(hue, 0.78, 0.50, 0.85),
        }
    }

    /// Blend two HSLA colors linearly in RGBA space for smooth spring color transitions.
    pub fn lerp_hsla(from: Hsla, to: Hsla, t: f32) -> Hsla {
        let t = t.clamp(0.0, 1.0);
        let a = from.to_rgb();
        let b = to.to_rgb();
        gpui::Rgba {
            r: a.r + (b.r - a.r) * t,
            g: a.g + (b.g - a.g) * t,
            b: a.b + (b.b - a.b) * t,
            a: a.a + (b.a - a.a) * t,
        }
        .into()
    }
}

/// Unused-import guard for `point` if needed externally.
#[allow(dead_code)]
pub fn zero_point() -> gpui::Point<gpui::Pixels> {
    point(px(0.0), px(0.0))
}
