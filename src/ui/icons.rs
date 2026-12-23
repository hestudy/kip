use std::f32::consts::PI;

use gpui::{
    AnyElement, Bounds, Hsla, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, StrokeOptions,
    canvas, point, prelude::*, px,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconKind {
    Crop,
    History,
    Settings,
    Pin,
    Sun,
    Moon,
    Close,
    Image,
    MergeLines,
    Volume,
    Trash,
    Copy,
    Check,
    Swap,
    ChevronDown,
    Translate,
    Refresh,
    Keyboard,
    Scan,
    Globe,
    Sliders,
    Download,
    ShieldCheck,
    AlertTriangle,
    ArrowUp,
    ArrowDown,
    Plus,
    Eye,
    EyeOff,
}

fn stroke_builder(width: f32) -> PathBuilder {
    PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }))
}

fn pt(bounds: Bounds<Pixels>, x: f32, y: f32, angle_rad: f32) -> gpui::Point<Pixels> {
    let cx = 12.0;
    let cy = 12.0;
    let dx = x - cx;
    let dy = y - cy;
    let (rx, ry) = if angle_rad.abs() > 1e-4 {
        let (s, c) = angle_rad.sin_cos();
        (dx * c - dy * s + cx, dx * s + dy * c + cy)
    } else {
        (x, y)
    };
    let w: f32 = bounds.size.width.into();
    let h: f32 = bounds.size.height.into();
    let ox: f32 = bounds.origin.x.into();
    let oy: f32 = bounds.origin.y.into();
    point(px(ox + (rx / 24.0) * w), px(oy + (ry / 24.0) * h))
}

fn add_circle(
    builder: &mut PathBuilder,
    bounds: Bounds<Pixels>,
    cx: f32,
    cy: f32,
    r: f32,
    angle: f32,
) {
    const SEGMENTS: usize = 20;
    for i in 0..=SEGMENTS {
        let theta = (i as f32 / SEGMENTS as f32) * 2.0 * PI;
        let x = cx + r * theta.cos();
        let y = cy + r * theta.sin();
        let p = pt(bounds, x, y, angle);
        if i == 0 {
            builder.move_to(p);
        } else {
            builder.line_to(p);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn add_rounded_rect(
    builder: &mut PathBuilder,
    bounds: Bounds<Pixels>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    angle: f32,
) {
    let r = r.min(w * 0.5).min(h * 0.5);
    builder.move_to(pt(bounds, x + r, y, angle));
    builder.line_to(pt(bounds, x + w - r, y, angle));
    builder.curve_to(pt(bounds, x + w, y + r, angle), pt(bounds, x + w, y, angle));
    builder.line_to(pt(bounds, x + w, y + h - r, angle));
    builder.curve_to(
        pt(bounds, x + w - r, y + h, angle),
        pt(bounds, x + w, y + h, angle),
    );
    builder.line_to(pt(bounds, x + r, y + h, angle));
    builder.curve_to(pt(bounds, x, y + h - r, angle), pt(bounds, x, y + h, angle));
    builder.line_to(pt(bounds, x, y + r, angle));
    builder.curve_to(pt(bounds, x + r, y, angle), pt(bounds, x, y, angle));
}

fn paint_icon(
    kind: IconKind,
    bounds: Bounds<Pixels>,
    color: Hsla,
    stroke_width: f32,
    angle_rad: f32,
    window: &mut gpui::Window,
) {
    let p = |x: f32, y: f32| pt(bounds, x, y, angle_rad);
    let mut b = stroke_builder(stroke_width);

    match kind {
        IconKind::Crop => {
            // Optical viewfinder reticle corners + center dot
            b.move_to(p(4.0, 9.0));
            b.line_to(p(4.0, 5.5));
            b.curve_to(p(5.5, 4.0), p(4.0, 4.0));
            b.line_to(p(9.0, 4.0));

            b.move_to(p(15.0, 4.0));
            b.line_to(p(18.5, 4.0));
            b.curve_to(p(20.0, 5.5), p(20.0, 4.0));
            b.line_to(p(20.0, 9.0));

            b.move_to(p(20.0, 15.0));
            b.line_to(p(20.0, 18.5));
            b.curve_to(p(18.5, 20.0), p(20.0, 20.0));
            b.line_to(p(15.0, 20.0));

            b.move_to(p(9.0, 20.0));
            b.line_to(p(5.5, 20.0));
            b.curve_to(p(4.0, 18.5), p(4.0, 20.0));
            b.line_to(p(4.0, 15.0));

            // Center precision crosshair
            b.move_to(p(9.5, 12.0));
            b.line_to(p(14.5, 12.0));
            b.move_to(p(12.0, 9.5));
            b.line_to(p(12.0, 14.5));
        }
        IconKind::History => {
            // Clock arc + reverse arrow + hands
            const N: usize = 18;
            let start = -2.45_f32;
            let end = 2.45_f32;
            for i in 0..=N {
                let a = start + (end - start) * (i as f32 / N as f32);
                let x = 12.0 + 7.6 * a.cos();
                let y = 12.0 + 7.6 * a.sin();
                if i == 0 {
                    b.move_to(p(x, y));
                } else {
                    b.line_to(p(x, y));
                }
            }
            // Arrow head near top-left
            b.move_to(p(4.6, 5.0));
            b.line_to(p(5.2, 8.8));
            b.line_to(p(9.0, 8.2));
            // Clock hands
            b.move_to(p(12.0, 8.0));
            b.line_to(p(12.0, 12.2));
            b.line_to(p(15.0, 14.2));
        }
        IconKind::Settings => {
            // Crisp 8-lug precision gear ring + center bore (distinct from 2-bar Sliders)
            add_circle(&mut b, bounds, 12.0, 12.0, 6.2, angle_rad);
            add_circle(&mut b, bounds, 12.0, 12.0, 2.6, angle_rad);
            for i in 0..8 {
                let a = (i as f32) * (PI / 4.0);
                let (s, c) = a.sin_cos();
                b.move_to(p(12.0 + 6.4 * c, 12.0 + 6.4 * s));
                b.line_to(p(12.0 + 9.0 * c, 12.0 + 9.0 * s));
            }
        }
        IconKind::Pin => {
            // Clean minimal diagonal pushpin silhouette (open negative space, zero clumping at 13.5px)
            b.move_to(p(14.5, 4.5));
            b.line_to(p(19.5, 9.5));
            b.move_to(p(15.5, 5.5));
            b.line_to(p(10.5, 10.5));
            b.move_to(p(18.5, 8.5));
            b.line_to(p(13.5, 13.5));
            b.move_to(p(8.0, 9.0));
            b.line_to(p(15.0, 16.0));
            b.move_to(p(11.0, 13.0));
            b.line_to(p(5.2, 18.8));
        }
        IconKind::Sun => {
            add_circle(&mut b, bounds, 12.0, 12.0, 4.0, angle_rad);
            for i in 0..8 {
                let a = (i as f32) * (PI / 4.0);
                let (s, c) = a.sin_cos();
                b.move_to(p(12.0 + 6.8 * c, 12.0 + 6.8 * s));
                b.line_to(p(12.0 + 9.2 * c, 12.0 + 9.2 * s));
            }
        }
        IconKind::Moon => {
            b.move_to(p(19.5, 14.2));
            b.curve_to(p(12.0, 19.6), p(18.0, 19.6));
            b.curve_to(p(4.8, 12.0), p(5.0, 19.6));
            b.curve_to(p(10.8, 4.6), p(4.8, 6.0));
            b.curve_to(p(12.6, 11.8), p(8.8, 9.2));
            b.curve_to(p(19.5, 14.2), p(15.2, 15.0));
        }
        IconKind::Close => {
            b.move_to(p(6.5, 6.5));
            b.line_to(p(17.5, 17.5));
            b.move_to(p(17.5, 6.5));
            b.line_to(p(6.5, 17.5));
        }
        IconKind::Image => {
            add_rounded_rect(&mut b, bounds, 3.8, 4.5, 16.4, 15.0, 2.6, angle_rad);
            add_circle(&mut b, bounds, 9.0, 9.5, 1.5, angle_rad);
            b.move_to(p(4.5, 17.2));
            b.line_to(p(9.8, 12.6));
            b.line_to(p(13.0, 15.4));
            b.line_to(p(15.8, 12.8));
            b.line_to(p(19.6, 16.8));
        }
        IconKind::MergeLines => {
            b.move_to(p(4.0, 7.0));
            b.line_to(p(14.5, 7.0));
            b.move_to(p(4.0, 12.0));
            b.line_to(p(20.0, 12.0));
            b.move_to(p(4.0, 17.0));
            b.line_to(p(16.5, 17.0));
            b.move_to(p(17.5, 5.0));
            b.line_to(p(20.0, 7.0));
            b.line_to(p(17.5, 9.0));
        }
        IconKind::Volume => {
            b.move_to(p(4.5, 9.5));
            b.line_to(p(8.2, 9.5));
            b.line_to(p(12.5, 5.8));
            b.line_to(p(12.5, 18.2));
            b.line_to(p(8.2, 14.5));
            b.line_to(p(4.5, 14.5));
            b.line_to(p(4.5, 9.5));

            b.move_to(p(16.0, 9.2));
            b.curve_to(p(16.0, 14.8), p(18.4, 12.0));
            b.move_to(p(18.5, 6.8));
            b.curve_to(p(18.5, 17.2), p(21.6, 12.0));
        }
        IconKind::Trash => {
            b.move_to(p(4.5, 6.8));
            b.line_to(p(19.5, 6.8));
            b.move_to(p(9.2, 6.8));
            b.line_to(p(9.8, 4.4));
            b.line_to(p(14.2, 4.4));
            b.line_to(p(14.8, 6.8));
            b.move_to(p(6.8, 6.8));
            b.line_to(p(7.6, 19.2));
            b.curve_to(p(9.2, 20.2), p(7.8, 20.2));
            b.line_to(p(14.8, 20.2));
            b.curve_to(p(16.4, 19.2), p(16.2, 20.2));
            b.line_to(p(17.2, 6.8));
            b.move_to(p(10.2, 10.5));
            b.line_to(p(10.2, 16.5));
            b.move_to(p(13.8, 10.5));
            b.line_to(p(13.8, 16.5));
        }
        IconKind::Copy => {
            add_rounded_rect(&mut b, bounds, 9.0, 9.0, 10.8, 10.8, 2.2, angle_rad);
            b.move_to(p(6.5, 15.0));
            b.line_to(p(5.8, 15.0));
            b.curve_to(p(4.2, 13.4), p(4.2, 15.0));
            b.line_to(p(4.2, 5.8));
            b.curve_to(p(5.8, 4.2), p(4.2, 4.2));
            b.line_to(p(13.4, 4.2));
            b.curve_to(p(15.0, 5.8), p(15.0, 4.2));
            b.line_to(p(15.0, 6.5));
        }
        IconKind::Check => {
            b.move_to(p(5.2, 12.6));
            b.line_to(p(9.8, 17.2));
            b.line_to(p(18.8, 7.2));
        }
        IconKind::Swap => {
            // Top right-pointing arrow
            b.move_to(p(4.8, 8.6));
            b.line_to(p(19.2, 8.6));
            b.move_to(p(15.6, 5.2));
            b.line_to(p(19.2, 8.6));
            b.line_to(p(15.6, 12.0));
            // Bottom left-pointing arrow
            b.move_to(p(19.2, 15.4));
            b.line_to(p(4.8, 15.4));
            b.move_to(p(8.4, 12.0));
            b.line_to(p(4.8, 15.4));
            b.line_to(p(8.4, 18.8));
        }
        IconKind::ChevronDown => {
            b.move_to(p(6.2, 9.2));
            b.line_to(p(12.0, 15.0));
            b.line_to(p(17.8, 9.2));
        }
        IconKind::Translate => {
            // Purposeful tactile Enter/Return arrow (replaces generic AI sparkle + misaligned '↵')
            b.move_to(p(18.5, 6.0));
            b.line_to(p(18.5, 12.2));
            b.curve_to(p(16.5, 14.2), p(18.5, 14.2));
            b.line_to(p(6.0, 14.2));
            b.move_to(p(9.8, 10.4));
            b.line_to(p(6.0, 14.2));
            b.line_to(p(9.8, 18.0));
        }
        IconKind::Refresh => {
            // Crisp 270° clockwise arc ending at top-right with mathematically aligned tangent chevron
            const N: usize = 20;
            let start = 0.65_f32;
            let end = 5.65_f32; // ~324° (top-right quadrant)
            let r = 7.4_f32;
            for i in 0..=N {
                let a = start + (end - start) * (i as f32 / N as f32);
                let x = 12.0 + r * a.cos();
                let y = 12.0 + r * a.sin();
                if i == 0 {
                    b.move_to(p(x, y));
                } else {
                    b.line_to(p(x, y));
                }
            }
            // True clockwise tangent at `end`: (-sin(end), cos(end))
            let tip_x = 12.0 + r * end.cos();
            let tip_y = 12.0 + r * end.sin();
            let tx = -end.sin();
            let ty = end.cos();
            // Two arrowhead wings swept back at ±38° from (-tx, -ty)
            let wing = 4.2_f32;
            let (s38, c38) = (0.66_f32).sin_cos();
            let bx = -tx;
            let by = -ty;
            let w1x = tip_x + wing * (bx * c38 - by * s38);
            let w1y = tip_y + wing * (bx * s38 + by * c38);
            let w2x = tip_x + wing * (bx * c38 + by * s38);
            let w2y = tip_y + wing * (-bx * s38 + by * c38);
            b.move_to(p(w1x, w1y));
            b.line_to(p(tip_x, tip_y));
            b.line_to(p(w2x, w2y));
        }
        IconKind::Keyboard => {
            add_rounded_rect(&mut b, bounds, 3.2, 6.0, 17.6, 12.0, 2.4, angle_rad);
            b.move_to(p(6.6, 10.0));
            b.line_to(p(7.8, 10.0));
            b.move_to(p(11.2, 10.0));
            b.line_to(p(12.8, 10.0));
            b.move_to(p(16.2, 10.0));
            b.line_to(p(17.4, 10.0));
            b.move_to(p(8.0, 14.5));
            b.line_to(p(16.0, 14.5));
        }
        IconKind::Scan => {
            b.move_to(p(4.0, 8.5));
            b.line_to(p(4.0, 5.5));
            b.curve_to(p(5.5, 4.0), p(4.0, 4.0));
            b.line_to(p(8.5, 4.0));

            b.move_to(p(15.5, 4.0));
            b.line_to(p(18.5, 4.0));
            b.curve_to(p(20.0, 5.5), p(20.0, 4.0));
            b.line_to(p(20.0, 8.5));

            b.move_to(p(20.0, 15.5));
            b.line_to(p(20.0, 18.5));
            b.curve_to(p(18.5, 20.0), p(20.0, 20.0));
            b.line_to(p(15.5, 20.0));

            b.move_to(p(8.5, 20.0));
            b.line_to(p(5.5, 20.0));
            b.curve_to(p(4.0, 18.5), p(4.0, 20.0));
            b.line_to(p(4.0, 15.5));

            // Horizontal scan laser beam
            b.move_to(p(6.5, 12.0));
            b.line_to(p(17.5, 12.0));
        }
        IconKind::Globe => {
            // Clean globe ring + equator + subtle vertical meridian arc (crisp at 14px)
            add_circle(&mut b, bounds, 12.0, 12.0, 8.2, angle_rad);
            b.move_to(p(4.0, 12.0));
            b.line_to(p(20.0, 12.0));
            b.move_to(p(12.0, 3.8));
            b.curve_to(p(12.0, 20.2), p(17.2, 12.0));
            b.move_to(p(12.0, 3.8));
            b.curve_to(p(12.0, 20.2), p(6.8, 12.0));
        }
        IconKind::Sliders => {
            // Clean 2-bar horizontal tuning sliders (more breathing room at 14px)
            b.move_to(p(4.0, 8.5));
            b.line_to(p(9.2, 8.5));
            b.move_to(p(14.8, 8.5));
            b.line_to(p(20.0, 8.5));
            add_circle(&mut b, bounds, 12.0, 8.5, 2.6, angle_rad);

            b.move_to(p(4.0, 15.5));
            b.line_to(p(13.2, 15.5));
            b.move_to(p(18.8, 15.5));
            b.line_to(p(20.0, 15.5));
            add_circle(&mut b, bounds, 16.0, 15.5, 2.6, angle_rad);
        }
        IconKind::Download => {
            b.move_to(p(12.0, 4.5));
            b.line_to(p(12.0, 15.0));
            b.move_to(p(7.8, 11.2));
            b.line_to(p(12.0, 15.4));
            b.line_to(p(16.2, 11.2));
            b.move_to(p(5.0, 18.8));
            b.line_to(p(19.0, 18.8));
        }
        IconKind::ShieldCheck => {
            b.move_to(p(12.0, 3.8));
            b.line_to(p(18.8, 6.4));
            b.line_to(p(18.8, 12.0));
            b.curve_to(p(12.0, 20.2), p(18.8, 17.5));
            b.curve_to(p(5.2, 12.0), p(5.2, 17.5));
            b.line_to(p(5.2, 6.4));
            b.line_to(p(12.0, 3.8));
            b.move_to(p(8.8, 12.2));
            b.line_to(p(11.1, 14.5));
            b.line_to(p(15.6, 9.8));
        }
        IconKind::AlertTriangle => {
            b.move_to(p(12.0, 4.4));
            b.line_to(p(20.0, 18.6));
            b.line_to(p(4.0, 18.6));
            b.line_to(p(12.0, 4.4));
            b.move_to(p(12.0, 9.5));
            b.line_to(p(12.0, 13.4));
            b.move_to(p(12.0, 16.0));
            b.line_to(p(12.0, 16.4));
        }
        IconKind::ArrowUp => {
            b.move_to(p(12.0, 18.5));
            b.line_to(p(12.0, 5.5));
            b.move_to(p(7.2, 10.2));
            b.line_to(p(12.0, 5.5));
            b.line_to(p(16.8, 10.2));
        }
        IconKind::ArrowDown => {
            b.move_to(p(12.0, 5.5));
            b.line_to(p(12.0, 18.5));
            b.move_to(p(7.2, 13.8));
            b.line_to(p(12.0, 18.5));
            b.line_to(p(16.8, 13.8));
        }
        IconKind::Plus => {
            b.move_to(p(12.0, 5.5));
            b.line_to(p(12.0, 18.5));
            b.move_to(p(5.5, 12.0));
            b.line_to(p(18.5, 12.0));
        }
        IconKind::Eye => {
            b.move_to(p(3.5, 12.0));
            b.curve_to(p(20.5, 12.0), p(12.0, 5.0));
            b.curve_to(p(3.5, 12.0), p(12.0, 19.0));
            add_circle(&mut b, bounds, 12.0, 12.0, 2.6, angle_rad);
        }
        IconKind::EyeOff => {
            b.move_to(p(4.2, 4.2));
            b.line_to(p(19.8, 19.8));
            b.move_to(p(4.0, 12.0));
            b.curve_to(p(16.5, 7.6), p(10.0, 6.2));
            b.move_to(p(20.0, 12.0));
            b.curve_to(p(7.5, 16.4), p(14.0, 17.8));
        }
    }

    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// Crisp DPR-aware GPU-drawn vector icon.
pub fn icon(kind: IconKind, size_px: f32, color: Hsla) -> AnyElement {
    icon_rotated(kind, size_px, color, 0.0)
}

/// Crisp GPU-drawn vector icon with arbitrary continuous rotation angle (in radians),
/// ideal for driving directly from a GPUI `with_spring` animation.
pub fn icon_rotated(kind: IconKind, size_px: f32, color: Hsla, angle_rad: f32) -> AnyElement {
    let stroke_w = if size_px <= 12.5 { 1.45 } else { 1.6 };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            paint_icon(kind, bounds, color, stroke_w, angle_rad, window);
        },
    )
    .w(px(size_px))
    .h(px(size_px))
    .flex_none()
    .into_any_element()
}
