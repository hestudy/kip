use gpui::{
    Background, BoxShadow, Hsla, IntoElement, div, hsla, linear_color_stop, linear_gradient, point,
    prelude::*, px, rgba,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// Liquid Glass optical palette (unified upper-left 150° sky lighting).
///
/// - Dark mode ("Liquid Dark · 液态暗镜"): smoked glacial obsidian glass with directional
///   Fresnel white specular rims, curved meniscus sheen, pure-Gaussian sapphire-cyan caustics
///   flowing behind translucent panels, and deep floating elevation.
/// - Light mode ("Liquid Light · 冰晶玻璃"): frosted crystal glass sheets over a crisp
///   neutral pearl-silver atmospheric canvas with subtle glacial-indigo caustics, bright
///   top-left specular catchlights, cool hairline outer definition, and sculpted droplet pills.
#[derive(Clone, Copy, Debug)]
pub struct KipPalette {
    pub mode: ThemeMode,
    pub window_bg_top: Hsla,
    pub window_bg_bottom: Hsla,
    pub window_bg_live_top: Hsla,
    pub window_bg_live_bottom: Hsla,
    pub window_border: Hsla,
    pub header_bg: Hsla,
    pub header_top: Hsla,
    pub footer_top: Hsla,
    pub footer_bottom: Hsla,
    pub sidebar_top: Hsla,
    pub sidebar_bottom: Hsla,
    pub surface_bg: Hsla,
    pub surface_top: Hsla,
    pub surface_recessed: Hsla,
    pub surface_hover: Hsla,
    pub surface_active: Hsla,
    pub surface_border: Hsla,
    pub surface_border_strong: Hsla,
    pub specular_top: Hsla,
    pub specular_sheen: Hsla,
    pub specular_bottom: Hsla,
    pub glass_outline: Hsla,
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
    pub pill_top: Hsla,
    pub pill_border: Hsla,
    pub keycap_bg: Hsla,
    pub keycap_border: Hsla,
    pub switch_track_off: Hsla,
    pub switch_border_off: Hsla,
    pub skeleton_bg: Hsla,
    pub caustic_primary: Hsla,
    pub caustic_secondary: Hsla,
    pub caustic_tertiary: Hsla,
}

impl KipPalette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                mode,
                window_bg_top: rgba(0x0f1c33ff).into(),
                window_bg_bottom: rgba(0x070d18ff).into(),
                // Translucent root tint when OS Acrylic / Vibrancy live blur is active (~52–59% alpha)
                window_bg_live_top: rgba(0x0d192e8c).into(),
                window_bg_live_bottom: rgba(0x070d1899).into(),
                window_border: rgba(0xe4f2ff3d).into(),
                header_bg: rgba(0x14223b8f).into(),
                header_top: rgba(0x283e6399).into(),
                footer_top: rgba(0x111d3385).into(),
                footer_bottom: rgba(0x0a132494).into(),
                sidebar_top: rgba(0x13213985).into(),
                sidebar_bottom: rgba(0x0a132494).into(),
                surface_bg: rgba(0x15233c70).into(),
                surface_top: rgba(0x3a55827d).into(),
                // Translucent smoked-indigo concave crystal well (never a flat black slab)
                surface_recessed: rgba(0x0a152968).into(),
                surface_hover: rgba(0xffffff21).into(),
                surface_active: rgba(0xffffff14).into(),
                surface_border: rgba(0xe8f5ff36).into(),
                surface_border_strong: rgba(0xf4faff59).into(),
                specular_top: rgba(0xffffff7a).into(),
                specular_sheen: rgba(0xd8eeff24).into(),
                specular_bottom: rgba(0x7dd3fc33).into(),
                glass_outline: rgba(0x02051066).into(),
                divider: rgba(0xe4f2ff24).into(),
                text_primary: rgba(0xf6f9ffff).into(),
                text_secondary: rgba(0xc4d3eaff).into(),
                text_muted: rgba(0x91a5c4ff).into(),
                accent: rgba(0x3c7cf6ff).into(),
                accent_text: rgba(0x96ceffff).into(),
                // Deepened optical cobalt-sapphire gradient for >=4.5:1 crisp white CTA contrast
                accent_top: rgba(0x4b92ffff).into(),
                accent_bottom: rgba(0x2551e4ff).into(),
                accent_soft: rgba(0x529eff36).into(),
                accent_border: rgba(0x9bd2ff80).into(),
                accent_glow: rgba(0x3b7ef666).into(),
                success: rgba(0x42ebb0ff).into(),
                success_soft: rgba(0x10b98130).into(),
                success_border: rgba(0x5eead466).into(),
                warning: rgba(0xfcd34dff).into(),
                warning_soft: rgba(0xf59e0b30).into(),
                warning_border: rgba(0xfcd34d66).into(),
                danger: rgba(0xfb7185ff).into(),
                danger_soft: rgba(0xf43f5e30).into(),
                danger_border: rgba(0xfb71856e).into(),
                selection: rgba(0x60a5fa5c).into(),
                pill_bg: rgba(0xffffff17).into(),
                pill_top: rgba(0xffffff30).into(),
                pill_border: rgba(0xe8f5ff36).into(),
                keycap_bg: rgba(0x1e3152a6).into(),
                keycap_border: rgba(0xe4f2ff42).into(),
                switch_track_off: rgba(0xffffff21).into(),
                switch_border_off: rgba(0xe8f5ff42).into(),
                skeleton_bg: rgba(0xdbeafe2b).into(),
                caustic_primary: rgba(0x38bdf84a).into(),
                caustic_secondary: rgba(0x6366f145).into(),
                caustic_tertiary: rgba(0x3b82f636).into(),
            },
            ThemeMode::Light => Self {
                mode,
                // Clean neutral pearl-silver glass substrate (never chalky baby-blue)
                window_bg_top: rgba(0xe5ecf7ff).into(),
                window_bg_bottom: rgba(0xf1f5fbff).into(),
                // Translucent root tint when OS Acrylic / Vibrancy live blur is active (~56–65% alpha)
                window_bg_live_top: rgba(0xe5ecf794).into(),
                window_bg_live_bottom: rgba(0xf1f5fba6).into(),
                window_border: rgba(0x142b5226).into(),
                header_bg: rgba(0xf3f7fd8c).into(),
                header_top: rgba(0xffffffad).into(),
                footer_top: rgba(0xeaf1fa82).into(),
                footer_bottom: rgba(0xe5edf994).into(),
                sidebar_top: rgba(0xf4f8fe8c).into(),
                sidebar_bottom: rgba(0xe8effa8c).into(),
                surface_bg: rgba(0xf6f9ff8f).into(),
                surface_top: rgba(0xffffffcf).into(),
                surface_recessed: rgba(0xd6e1f254).into(),
                surface_hover: rgba(0xffffffbf).into(),
                surface_active: rgba(0xdbe6f899).into(),
                // Subtle cool-slate hairline rim so bright white specular inset gleams cleanly!
                surface_border: rgba(0x18346422).into(),
                surface_border_strong: rgba(0x18346433).into(),
                specular_top: rgba(0xffffffff).into(),
                specular_sheen: rgba(0xffffff75).into(),
                specular_bottom: rgba(0x88ade03b).into(),
                glass_outline: rgba(0x142b520f).into(),
                divider: rgba(0x18346426).into(),
                text_primary: rgba(0x0b172aff).into(),
                text_secondary: rgba(0x344968ff).into(),
                text_muted: rgba(0x526888ff).into(),
                accent: rgba(0x2563ebff).into(),
                accent_text: rgba(0x1d4ed8ff).into(),
                // Rich optical sapphire gradient for crisp >=4.5:1 white CTA contrast
                accent_top: rgba(0x3b7ef6ff).into(),
                accent_bottom: rgba(0x1d4ed8ff).into(),
                accent_soft: rgba(0x3b82f621).into(),
                accent_border: rgba(0x2563eb66).into(),
                accent_glow: rgba(0x2563eb48).into(),
                success: rgba(0x059669ff).into(),
                success_soft: rgba(0x10b98124).into(),
                success_border: rgba(0x0596695c).into(),
                warning: rgba(0xc26d08ff).into(),
                warning_soft: rgba(0xf59e0b24).into(),
                warning_border: rgba(0xd977065c).into(),
                danger: rgba(0xdc2626ff).into(),
                danger_soft: rgba(0xef444421).into(),
                danger_border: rgba(0xdc262654).into(),
                selection: rgba(0x3b82f63a).into(),
                pill_bg: rgba(0xe4edf9a6).into(),
                pill_top: rgba(0xffffffeb).into(),
                pill_border: rgba(0x18346429).into(),
                keycap_bg: rgba(0xf4f8ffd9).into(),
                keycap_border: rgba(0x18346430).into(),
                switch_track_off: rgba(0xa9bdd98c).into(),
                switch_border_off: rgba(0x1834642e).into(),
                skeleton_bg: rgba(0x1e3a5f1f).into(),
                // Cohesive glacial sky + soft periwinkle-indigo caustics (no off-hue greenish teal)
                caustic_primary: rgba(0x38bdf84a).into(),
                caustic_secondary: rgba(0x818cf840).into(),
                caustic_tertiary: rgba(0x60a5fa36).into(),
            },
        }
    }

    /// Root window backdrop gradient. Uses translucent alpha when OS real-time blur
    /// (`WindowBackgroundAppearance::Blurred`) is active, and opaque atmospheric glass
    /// in headless off-screen acceptance mode so `PrintWindow` never creates edge halos.
    pub fn window_gradient(&self, live_blur: bool) -> Background {
        let (top, bottom) = if live_blur {
            (self.window_bg_live_top, self.window_bg_live_bottom)
        } else {
            (self.window_bg_top, self.window_bg_bottom)
        };
        linear_gradient(
            150.0,
            linear_color_stop(top, 0.0),
            linear_color_stop(bottom, 1.0),
        )
    }

    pub fn header_gradient(&self) -> Background {
        linear_gradient(
            168.0,
            linear_color_stop(self.header_top, 0.0),
            linear_color_stop(self.header_bg, 1.0),
        )
    }

    pub fn footer_gradient(&self) -> Background {
        linear_gradient(
            180.0,
            linear_color_stop(self.footer_top, 0.0),
            linear_color_stop(self.footer_bottom, 1.0),
        )
    }

    pub fn header_shadows(&self) -> Vec<BoxShadow> {
        match self.mode {
            ThemeMode::Dark => vec![
                BoxShadow::new(px(0.0), px(1.2), self.specular_top)
                    .blur_radius(px(0.5))
                    .inset(),
                BoxShadow::new(px(0.0), px(-1.0), self.specular_bottom).inset(),
                BoxShadow::new(px(0.0), px(6.0), rgba(0x02051040).into()).blur_radius(px(14.0)),
            ],
            ThemeMode::Light => vec![
                BoxShadow::new(px(0.0), px(1.5), self.specular_top).inset(),
                BoxShadow::new(px(0.0), px(-1.0), self.specular_bottom).inset(),
                BoxShadow::new(px(0.0), px(4.0), rgba(0x142b5212).into()).blur_radius(px(12.0)),
            ],
        }
    }

    pub fn sidebar_gradient(&self) -> Background {
        linear_gradient(
            165.0,
            linear_color_stop(self.sidebar_top, 0.0),
            linear_color_stop(self.sidebar_bottom, 1.0),
        )
    }

    /// Diagonal frosted Liquid Glass card surface (top-left bright frost -> lower-right clear crystal).
    pub fn card_bg(&self) -> Background {
        linear_gradient(
            148.0,
            linear_color_stop(self.surface_top, 0.0),
            linear_color_stop(self.surface_bg, 1.0),
        )
    }

    /// Directional multi-layer Liquid Glass optics:
    /// 1) Crisp upper-left Fresnel meniscus catchlight
    /// 2) Soft curved upper glass-thickness sheen
    /// 3) Cool lower-right caustic bounce
    /// 4) Contact rim definition + floating elevation shadow
    pub fn card_shadows(&self) -> Vec<BoxShadow> {
        match self.mode {
            ThemeMode::Dark => vec![
                BoxShadow::new(px(0.6), px(1.5), self.specular_top)
                    .blur_radius(px(0.5))
                    .inset(),
                BoxShadow::new(px(0.0), px(4.5), self.specular_sheen)
                    .blur_radius(px(11.0))
                    .spread_radius(px(-2.0))
                    .inset(),
                BoxShadow::new(px(-0.5), px(-1.2), self.specular_bottom)
                    .blur_radius(px(1.5))
                    .inset(),
                BoxShadow::new(px(0.0), px(0.0), self.glass_outline).spread_radius(px(0.75)),
                BoxShadow::new(px(0.0), px(10.0), rgba(0x01040e66).into())
                    .blur_radius(px(24.0))
                    .spread_radius(px(-6.0)),
                BoxShadow::new(px(0.0), px(2.0), rgba(0x01040e38).into()).blur_radius(px(6.0)),
            ],
            ThemeMode::Light => vec![
                BoxShadow::new(px(0.8), px(1.8), self.specular_top)
                    .blur_radius(px(0.5))
                    .inset(),
                BoxShadow::new(px(0.0), px(5.0), self.specular_sheen)
                    .blur_radius(px(10.0))
                    .spread_radius(px(-2.0))
                    .inset(),
                BoxShadow::new(px(-0.5), px(-1.2), self.specular_bottom)
                    .blur_radius(px(1.5))
                    .inset(),
                BoxShadow::new(px(0.0), px(0.0), self.glass_outline).spread_radius(px(0.5)),
                BoxShadow::new(px(0.0), px(10.0), rgba(0x1430601a).into())
                    .blur_radius(px(24.0))
                    .spread_radius(px(-6.0)),
                BoxShadow::new(px(0.0), px(2.0), rgba(0x14306010).into()).blur_radius(px(6.0)),
            ],
        }
    }

    pub fn focus_ring_shadows(&self) -> Vec<BoxShadow> {
        let mut s = self.card_shadows();
        s.push(
            BoxShadow::new(px(0.0), px(0.0), self.accent_glow)
                .blur_radius(px(12.0))
                .spread_radius(px(1.5)),
        );
        s
    }

    /// Glossy Liquid Lens capsule gradient for primary focal actions ("翻译", "检查更新", "测试翻译").
    pub fn accent_button_bg(&self) -> Background {
        linear_gradient(
            152.0,
            linear_color_stop(self.accent_top, 0.0),
            linear_color_stop(self.accent_bottom, 1.0),
        )
    }

    /// Crisp razor-sharp top Fresnel catchlight + subtle cyan bottom refraction (zero milky wash).
    pub fn accent_button_shadows(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow::new(px(0.0), px(1.2), rgba(0xffffff6e).into())
                .blur_radius(px(0.5))
                .inset(),
            BoxShadow::new(px(0.0), px(-1.5), rgba(0x93c5fd52).into())
                .blur_radius(px(2.0))
                .inset(),
            BoxShadow::new(px(0.0), px(4.0), self.accent_glow)
                .blur_radius(px(14.0))
                .spread_radius(px(-2.0)),
        ]
    }

    /// Translucent sculpted glass droplet gradient for interactive chips, language selectors, and pills.
    pub fn glass_pill_bg(&self) -> Background {
        linear_gradient(
            162.0,
            linear_color_stop(self.pill_top, 0.0),
            linear_color_stop(self.pill_bg, 1.0),
        )
    }

    pub fn glass_pill_shadows(&self) -> Vec<BoxShadow> {
        match self.mode {
            ThemeMode::Dark => vec![
                BoxShadow::new(px(0.0), px(1.2), rgba(0xffffff48).into())
                    .blur_radius(px(0.5))
                    .inset(),
                BoxShadow::new(px(0.0), px(-1.0), rgba(0x7dd3fc1e).into()).inset(),
                BoxShadow::new(px(0.0), px(2.0), rgba(0x01040e44).into()).blur_radius(px(6.0)),
            ],
            ThemeMode::Light => vec![
                BoxShadow::new(px(0.0), px(1.2), rgba(0xffffffff).into()).inset(),
                BoxShadow::new(px(0.0), px(-1.0), rgba(0x7aa7e030).into()).inset(),
                BoxShadow::new(px(0.0), px(2.0), rgba(0x14306016).into()).blur_radius(px(6.0)),
            ],
        }
    }

    /// Luminous crystal-drop brand emblem background.
    pub fn brand_mark_bg(&self) -> Background {
        linear_gradient(
            142.0,
            linear_color_stop(rgba(0x52b6ffff), 0.0),
            linear_color_stop(rgba(0x2856ebff), 1.0),
        )
    }

    pub fn keycap_shadows(&self) -> Vec<BoxShadow> {
        match self.mode {
            ThemeMode::Dark => vec![
                BoxShadow::new(px(0.0), px(1.2), rgba(0xffffff42).into()).inset(),
                BoxShadow::new(px(0.0), px(-1.0), rgba(0x7dd3fc20).into()).inset(),
                BoxShadow::new(px(0.0), px(2.0), rgba(0x01040e66).into()).blur_radius(px(5.0)),
            ],
            ThemeMode::Light => vec![
                BoxShadow::new(px(0.0), px(1.2), rgba(0xffffffff).into()).inset(),
                BoxShadow::new(px(0.0), px(1.5), rgba(0x1430601c).into()).blur_radius(px(4.0)),
            ],
        }
    }

    /// Carved concave glass basin: soft inner top shadow + crisp bottom-edge rim highlight.
    pub fn recessed_shadows(&self) -> Vec<BoxShadow> {
        match self.mode {
            ThemeMode::Dark => vec![
                BoxShadow::new(px(0.0), px(1.5), rgba(0x01040e6e).into())
                    .blur_radius(px(5.0))
                    .inset(),
                BoxShadow::new(px(0.0), px(-1.0), rgba(0xdbeafe30).into()).inset(),
            ],
            ThemeMode::Light => vec![
                BoxShadow::new(px(0.0), px(1.5), rgba(0x1430601e).into())
                    .blur_radius(px(5.0))
                    .inset(),
                BoxShadow::new(px(0.0), px(-1.0), rgba(0xffffffe8).into()).inset(),
            ],
        }
    }

    pub fn badge_bg(&self, hue: f32) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(hue, 0.80, 0.62, 0.24),
            ThemeMode::Light => hsla(hue, 0.80, 0.52, 0.15),
        }
    }

    pub fn badge_border(&self, hue: f32) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(hue, 0.85, 0.74, 0.44),
            ThemeMode::Light => hsla(hue, 0.76, 0.46, 0.34),
        }
    }

    pub fn badge_fg(&self, hue: f32, mode: ThemeMode) -> Hsla {
        match mode {
            ThemeMode::Dark => hsla(hue, 0.94, 0.82, 1.0),
            ThemeMode::Light => hsla(hue, 0.80, 0.32, 1.0),
        }
    }

    pub fn accent_stripe(&self, hue: f32) -> Hsla {
        match self.mode {
            ThemeMode::Dark => hsla(hue, 0.88, 0.72, 0.95),
            ThemeMode::Light => hsla(hue, 0.80, 0.48, 0.90),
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

/// Non-interactive pure-Gaussian ambient liquid caustic light field placed behind translucent
/// glass panels. Emitters sit across upper-left, center-right, and lower-left zones with zero
/// solid `.bg()` fill so translucent glass cards visibly refract smooth luminance & hue shifts.
pub fn render_liquid_backdrop(p: &KipPalette) -> impl IntoElement + use<> {
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        // Upper-left glacial sky refraction bloom flowing behind header & top card
        .child(
            div()
                .absolute()
                .top(px(-20.0))
                .left(px(15.0))
                .w(px(210.0))
                .h(px(190.0))
                .rounded(px(999.0))
                .shadow(vec![
                    BoxShadow::new(px(0.0), px(0.0), p.caustic_primary)
                        .blur_radius(px(145.0))
                        .spread_radius(px(26.0)),
                ]),
        )
        // Center-right optical sapphire-periwinkle caustic pool refracting through middle cards
        .child(
            div()
                .absolute()
                .top(px(210.0))
                .right(px(-25.0))
                .w(px(240.0))
                .h(px(220.0))
                .rounded(px(999.0))
                .shadow(vec![
                    BoxShadow::new(px(0.0), px(0.0), p.caustic_secondary)
                        .blur_radius(px(155.0))
                        .spread_radius(px(30.0)),
                ]),
        )
        // Lower-left cool azure reflection bounce
        .child(
            div()
                .absolute()
                .bottom(px(10.0))
                .left(px(-20.0))
                .w(px(210.0))
                .h(px(180.0))
                .rounded(px(999.0))
                .shadow(vec![
                    BoxShadow::new(px(0.0), px(0.0), p.caustic_tertiary)
                        .blur_radius(px(145.0))
                        .spread_radius(px(24.0)),
                ]),
        )
}

/// Unused-import guard for `point` if needed externally.
#[allow(dead_code)]
pub fn zero_point() -> gpui::Point<gpui::Pixels> {
    point(px(0.0), px(0.0))
}
