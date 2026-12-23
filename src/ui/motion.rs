use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, AnyView, App, BoxShadow, Context, CursorStyle, ElementId,
    Hsla, SharedString, SpringAnimation, SpringConfig, Window, div, prelude::*, px, rgba,
};

use crate::theme::{KipPalette, ThemeMode};

/// Crisp, tactile detent spring for switches, active pills, chevrons, and swap flips.
pub const SPRING_SNAPPY: SpringConfig = SpringConfig::new(420.0, 32.0, 0.85);

/// Cohesive shell spring for card expand and drawer reveals.
pub const SPRING_SMOOTH: SpringConfig = SpringConfig::new(280.0, 29.0, 1.0);

/// Tighter, faster exit spring for collapsing cards and closing drawers (asymmetric timing).
pub const SPRING_COLLAPSE: SpringConfig = SpringConfig::new(420.0, 40.0, 0.9);

/// Gentle entrance spring for toasts and capture previews.
pub const SPRING_GENTLE: SpringConfig = SpringConfig::new(210.0, 25.0, 1.0);

/// Breathing pulse animation for live telemetry dots & loading indicators.
/// Automatically paused in static state when `App::reduce_motion` is enabled.
pub fn pulse_animation(period_ms: u64) -> Animation {
    Animation::new(Duration::from_millis(period_ms))
        .repeat_synced()
        .with_easing(gpui::pulsating_between(0.42, 1.0))
}

/// Tactile physical sliding toggle switch driven by a continuous stateful GPUI spring.
/// Preserves instantaneous thumb position & velocity under rapid clicking.
pub fn spring_switch(
    id: impl Into<ElementId>,
    enabled: bool,
    p: &KipPalette,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let elem_id: ElementId = id.into();
    let spring_id: ElementId = ElementId::Name(format!("sw-spring-{elem_id:?}").into());
    let track_off = p.switch_track_off;
    let track_on = p.accent;
    let border_off = p.switch_border_off;
    let border_on = p.accent_top;
    let thumb_off: Hsla = match p.mode {
        ThemeMode::Dark => rgba(0xd8e0ecff).into(),
        ThemeMode::Light => rgba(0xffffffff).into(),
    };
    let thumb_on: Hsla = rgba(0xffffffff).into();
    let thumb_shadow = BoxShadow::new(px(0.0), px(1.0), rgba(0x0000003d).into())
        .blur_radius(px(3.0))
        .spread_radius(px(0.0));

    // Outer 36x20 with 1px border => 34x18 inner. 14x14 thumb => 2px symmetric inset on all sides.
    div()
        .id(elem_id)
        .w(px(36.0))
        .h(px(20.0))
        .flex_none()
        .rounded(px(999.0))
        .cursor(CursorStyle::PointingHand)
        .on_click(move |_, window, cx| on_toggle(window, cx))
        .with_spring(
            spring_id,
            SpringAnimation::new(SPRING_SNAPPY).to(enabled),
            move |track, phase| {
                let t = phase.0.clamp(0.0, 1.0);
                let thumb_x = 2.0 + phase.0.clamp(-0.06, 1.06) * 16.0;
                let bg: Hsla = KipPalette::lerp_hsla(track_off, track_on, t);
                let border: Hsla = KipPalette::lerp_hsla(border_off, border_on, t);
                let thumb_bg: Hsla = KipPalette::lerp_hsla(thumb_off, thumb_on, t);

                track
                    .relative()
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .absolute()
                            .top(px(2.0))
                            .left(px(thumb_x))
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded(px(999.0))
                            .bg(thumb_bg)
                            .shadow(vec![thumb_shadow]),
                    )
            },
        )
        .into_any_element()
}

/// Compact sliding switch for dense service rows (32×18px), unified on `p.accent`.
pub fn spring_switch_compact(
    id: impl Into<ElementId>,
    enabled: bool,
    p: &KipPalette,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let elem_id: ElementId = id.into();
    let spring_id: ElementId = ElementId::Name(format!("sw-sm-spring-{elem_id:?}").into());
    let track_off = p.switch_track_off;
    let track_on = p.accent;
    let border_off = p.switch_border_off;
    let border_on = p.accent_top;
    let thumb_off: Hsla = match p.mode {
        ThemeMode::Dark => rgba(0xd8e0ecff).into(),
        ThemeMode::Light => rgba(0xffffffff).into(),
    };
    let thumb_on: Hsla = rgba(0xffffffff).into();
    let thumb_shadow = BoxShadow::new(px(0.0), px(1.0), rgba(0x0000003d).into())
        .blur_radius(px(2.5))
        .spread_radius(px(0.0));

    // Outer 32x18 with 1px border => 30x16 inner. 12x12 thumb => 2px symmetric inset on all sides.
    div()
        .id(elem_id)
        .w(px(32.0))
        .h(px(18.0))
        .flex_none()
        .rounded(px(999.0))
        .cursor(CursorStyle::PointingHand)
        .on_click(move |_, window, cx| on_toggle(window, cx))
        .with_spring(
            spring_id,
            SpringAnimation::new(SPRING_SNAPPY).to(enabled),
            move |track, phase| {
                let t = phase.0.clamp(0.0, 1.0);
                let thumb_x = 2.0 + phase.0.clamp(-0.06, 1.06) * 14.0;
                let bg: Hsla = KipPalette::lerp_hsla(track_off, track_on, t);
                let border: Hsla = KipPalette::lerp_hsla(border_off, border_on, t);
                let thumb_bg: Hsla = KipPalette::lerp_hsla(thumb_off, thumb_on, t);

                track
                    .relative()
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .absolute()
                            .top(px(2.0))
                            .left(px(thumb_x))
                            .w(px(12.0))
                            .h(px(12.0))
                            .rounded(px(999.0))
                            .bg(thumb_bg)
                            .shadow(vec![thumb_shadow]),
                    )
            },
        )
        .into_any_element()
}

struct KipTooltip {
    text: SharedString,
    mode: ThemeMode,
}

impl Render for KipTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let p = KipPalette::for_mode(self.mode);
        div()
            .px(px(8.0))
            .py(px(4.5))
            .rounded(px(7.0))
            .bg(p.surface_top)
            .border_1()
            .border_color(p.surface_border_strong)
            .shadow(vec![
                BoxShadow::new(px(0.0), px(4.0), p.shadow_color).blur_radius(px(12.0)),
            ])
            .font_family("Microsoft YaHei UI")
            .text_size(px(11.0))
            .text_color(p.text_primary)
            .child(self.text.clone())
    }
}

/// Builds a crisp native GPUI tooltip view for icon-only buttons.
pub fn kip_tooltip(
    text: impl Into<SharedString>,
    mode: ThemeMode,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |_window, cx| {
        let t = text.clone();
        cx.new(move |_| KipTooltip { text: t, mode }).into()
    }
}
