use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnimationExt, App, BoxShadow, Context, CursorStyle, FocusHandle, Focusable, FontWeight,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels,
    Point, RenderImage, Window, actions, div, img, linear_color_stop, linear_gradient, prelude::*,
    px, rgba,
};

use crate::platform::CapturedScreen;
use crate::ui::motion::pulse_animation;

actions!(kip_capture, [CancelCapture]);

pub fn bind_capture_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        CancelCapture,
        Some("KipCaptureOverlay"),
    )]);
}

pub struct CapturePayload {
    pub cropped: CapturedScreen,
    pub screen_capture_elapsed: Duration,
}

type CaptureCallback = Box<dyn FnOnce(Option<CapturePayload>, &mut App) + 'static>;

/// Full-screen native GPU screenshot overlay with 4-region dim mask, crisp selection cutout,
/// and 6x pixel-accurate magnifier loupe.
pub struct CaptureOverlay {
    focus_handle: FocusHandle,
    screen: CapturedScreen,
    render_image: Arc<RenderImage>,
    cursor_pos: Option<Point<Pixels>>,
    drag_start: Option<Point<Pixels>>,
    drag_current: Option<Point<Pixels>>,
    is_dragging: bool,
    last_loupe_phys: Option<(i32, i32)>,
    last_loupe_image: Option<Arc<RenderImage>>,
    on_complete: Option<CaptureCallback>,
}

impl CaptureOverlay {
    pub fn new(
        screen: CapturedScreen,
        render_image: Arc<RenderImage>,
        on_complete: CaptureCallback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Ensure closing the overlay via Alt+F4 or taskbar always restores the main window and frees GPU textures.
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = entity.update(cx, |this, cx| {
                if let Some(prev) = this.last_loupe_image.take() {
                    let _ = window.drop_image(prev);
                }
                let _ = window.drop_image(this.render_image.clone());
                if let Some(cb) = this.on_complete.take() {
                    cb(None, cx);
                }
            });
            true
        });

        Self {
            focus_handle: cx.focus_handle(),
            screen,
            render_image,
            cursor_pos: None,
            drag_start: None,
            drag_current: None,
            is_dragging: false,
            last_loupe_phys: None,
            last_loupe_image: None,
            on_complete: Some(on_complete),
        }
    }

    fn selection_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let (a, b) = (self.drag_start?, self.drag_current?);
        let ax: f32 = a.x.into();
        let ay: f32 = a.y.into();
        let bx: f32 = b.x.into();
        let by: f32 = b.y.into();
        let left = ax.min(bx);
        let top = ay.min(by);
        let right = ax.max(bx);
        let bottom = ay.max(by);
        Some((left, top, right, bottom))
    }

    fn finish(
        &mut self,
        payload: Option<CapturePayload>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self.last_loupe_image.take() {
            let _ = window.drop_image(prev);
        }
        let _ = window.drop_image(self.render_image.clone());
        if let Some(cb) = self.on_complete.take() {
            cb(payload, cx);
        }
        window.remove_window();
    }

    fn on_cancel(&mut self, _: &CancelCapture, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(None, window, cx);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Right {
            self.finish(None, window, cx);
            return;
        }
        self.is_dragging = true;
        self.drag_start = Some(event.position);
        self.drag_current = Some(event.position);
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cursor_pos = Some(event.position);
        if self.is_dragging {
            self.drag_current = Some(event.position);
        }
        cx.notify();
    }

    /// Map a logical viewport coordinate proportionally into physical captured-screen pixels,
    /// matching `ObjectFit::Fill` accurately even across mixed-DPI multi-monitor setups.
    fn logical_to_phys(&self, x: f32, y: f32, vw: f32, vh: f32) -> (f32, f32) {
        let sx = if vw > 0.0 {
            (self.screen.width as f32) / vw
        } else {
            self.screen.scale_factor.max(1.0)
        };
        let sy = if vh > 0.0 {
            (self.screen.height as f32) / vh
        } else {
            self.screen.scale_factor.max(1.0)
        };
        (x * sx, y * sy)
    }

    fn build_loupe_image(&self, px_x: i32, px_y: i32) -> Option<Arc<RenderImage>> {
        const HALF: i32 = 10; // 21x21 sample patch
        const PATCH: usize = (HALF * 2 + 1) as usize;
        const ZOOM: usize = 6;
        const OUT: usize = PATCH * ZOOM; // 126x126

        let sw = self.screen.width as i32;
        let sh = self.screen.height as i32;
        let src = &self.screen.bgra;
        let mut bgra = vec![0u8; OUT * OUT * 4];

        for py in 0..PATCH {
            let sy = (px_y + (py as i32) - HALF).clamp(0, sh - 1) as usize;
            for px_i in 0..PATCH {
                let sx = (px_x + (px_i as i32) - HALF).clamp(0, sw - 1) as usize;
                let s_idx = (sy * (sw as usize) + sx) * 4;
                let (b, g, r) = (src[s_idx], src[s_idx + 1], src[s_idx + 2]);
                let is_center_cell = py == (HALF as usize) && px_i == (HALF as usize);

                for zy in 0..ZOOM {
                    let oy = py * ZOOM + zy;
                    for zx in 0..ZOOM {
                        let ox = px_i * ZOOM + zx;
                        let o_idx = (oy * OUT + ox) * 4;
                        let is_center_box_edge = is_center_cell
                            && (zy == 0 || zy == ZOOM - 1 || zx == 0 || zx == ZOOM - 1);
                        let is_hairline_guide = !is_center_cell && (ox == OUT / 2 || oy == OUT / 2);

                        if is_center_box_edge {
                            // Crisp crystal-sky reticle around the exact center pixel (#7dd3fc in BGRA)
                            bgra[o_idx] = 0xFC;
                            bgra[o_idx + 1] = 0xD3;
                            bgra[o_idx + 2] = 0x7D;
                            bgra[o_idx + 3] = 0xFF;
                        } else if is_hairline_guide {
                            // Subtle 1px translucent crosshair guide blended with underlying pixel
                            bgra[o_idx] = ((b as u16 * 3 + 0xFC) / 4) as u8;
                            bgra[o_idx + 1] = ((g as u16 * 3 + 0xD3) / 4) as u8;
                            bgra[o_idx + 2] = ((r as u16 * 3 + 0x7D) / 4) as u8;
                            bgra[o_idx + 3] = 0xFF;
                        } else {
                            bgra[o_idx] = b;
                            bgra[o_idx + 1] = g;
                            bgra[o_idx + 2] = r;
                            bgra[o_idx + 3] = 0xFF;
                        }
                    }
                }
            }
        }

        let img_buf = image::RgbaImage::from_raw(OUT as u32, OUT as u32, bgra)?;
        Some(Arc::new(RenderImage::new(smallvec::smallvec![
            image::Frame::new(img_buf)
        ])))
    }

    fn get_or_update_loupe(
        &mut self,
        phys_cx: i32,
        phys_cy: i32,
        window: &mut Window,
    ) -> Option<Arc<RenderImage>> {
        if self.last_loupe_phys == Some((phys_cx, phys_cy))
            && let Some(existing) = self.last_loupe_image.as_ref()
        {
            return Some(existing.clone());
        }
        let next = self.build_loupe_image(phys_cx, phys_cy)?;
        if let Some(prev) = self.last_loupe_image.replace(next.clone()) {
            let _ = window.drop_image(prev);
        }
        self.last_loupe_phys = Some((phys_cx, phys_cy));
        Some(next)
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_dragging {
            return;
        }
        self.is_dragging = false;
        self.drag_current = Some(event.position);

        if let Some((left, top, right, bottom)) = self.selection_rect() {
            let viewport = window.viewport_size();
            let vw: f32 = viewport.width.into();
            let vh: f32 = viewport.height.into();
            let (p_left, p_top) = self.logical_to_phys(left, top, vw, vh);
            let (p_right, p_bottom) = self.logical_to_phys(right, bottom, vw, vh);

            let px_x = p_left.round().max(0.0) as u32;
            let px_y = p_top.round().max(0.0) as u32;
            let px_w = (p_right - p_left).round().max(0.0) as u32;
            let px_h = (p_bottom - p_top).round().max(0.0) as u32;

            if px_w >= 8
                && px_h >= 8
                && let Some(cropped) = self.screen.crop(px_x, px_y, px_w, px_h)
            {
                let payload = CapturePayload {
                    cropped,
                    screen_capture_elapsed: self.screen.capture_elapsed,
                };
                self.finish(Some(payload), window, cx);
                return;
            }
        }

        // Tiny click without drag resets selection so user can re-drag immediately.
        self.drag_start = None;
        self.drag_current = None;
        cx.notify();
    }
}

impl Focusable for CaptureOverlay {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CaptureOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let vw: f32 = viewport.width.into();
        let vh: f32 = viewport.height.into();
        let capture_ms = self.screen.capture_elapsed.as_secs_f64() * 1000.0;
        let dim = rgba(0x06080f88);

        let mut root = div()
            .id("kip-capture-overlay")
            .relative()
            .size_full()
            .key_context("KipCaptureOverlay")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::Crosshair)
            .on_action(cx.listener(Self::on_cancel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(
                img(self.render_image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            );

        if let Some((left, top, right, bottom)) = self.selection_rect() {
            let sel_w = (right - left).max(1.0);
            let sel_h = (bottom - top).max(1.0);
            let (p_left, p_top) = self.logical_to_phys(left, top, vw, vh);
            let (p_right, p_bottom) = self.logical_to_phys(right, bottom, vw, vh);
            let phys_w = (p_right - p_left).round().max(1.0) as u32;
            let phys_h = (p_bottom - p_top).round().max(1.0) as u32;
            let bracket_len = 14.0_f32.min(sel_w * 0.45).min(sel_h * 0.45).max(4.0);
            let bracket_thick = 2.5_f32;
            let bracket_color = rgba(0xbae6fdff);

            // Four-piece dim mask so the selected region stays 100% crisp and un-dimmed.
            root = root
                .child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .w(px(vw))
                        .h(px(top.max(0.0)))
                        .bg(dim),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(bottom))
                        .w(px(vw))
                        .h(px((vh - bottom).max(0.0)))
                        .bg(dim),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(top))
                        .w(px(left.max(0.0)))
                        .h(px(sel_h))
                        .bg(dim),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(right))
                        .top(px(top))
                        .w(px((vw - right).max(0.0)))
                        .h(px(sel_h))
                        .bg(dim),
                )
                // Crisp luminous viewfinder frame + corner optical L-brackets
                .child(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(sel_w))
                        .h(px(sel_h))
                        .border_1()
                        .border_color(rgba(0x7dd3fcee))
                        .shadow(vec![
                            BoxShadow::new(px(0.0), px(0.0), rgba(0x38bdf866).into())
                                .blur_radius(px(14.0)),
                        ])
                        // Top-left L bracket
                        .child(
                            div()
                                .absolute()
                                .top(px(-1.5))
                                .left(px(-1.5))
                                .w(px(bracket_len))
                                .h(px(bracket_thick))
                                .rounded(px(1.0))
                                .bg(bracket_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(-1.5))
                                .left(px(-1.5))
                                .w(px(bracket_thick))
                                .h(px(bracket_len))
                                .rounded(px(1.0))
                                .bg(bracket_color),
                        )
                        // Top-right L bracket
                        .child(
                            div()
                                .absolute()
                                .top(px(-1.5))
                                .right(px(-1.5))
                                .w(px(bracket_len))
                                .h(px(bracket_thick))
                                .rounded(px(1.0))
                                .bg(bracket_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(-1.5))
                                .right(px(-1.5))
                                .w(px(bracket_thick))
                                .h(px(bracket_len))
                                .rounded(px(1.0))
                                .bg(bracket_color),
                        )
                        // Bottom-left L bracket
                        .child(
                            div()
                                .absolute()
                                .bottom(px(-1.5))
                                .left(px(-1.5))
                                .w(px(bracket_len))
                                .h(px(bracket_thick))
                                .rounded(px(1.0))
                                .bg(bracket_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom(px(-1.5))
                                .left(px(-1.5))
                                .w(px(bracket_thick))
                                .h(px(bracket_len))
                                .rounded(px(1.0))
                                .bg(bracket_color),
                        )
                        // Bottom-right L bracket
                        .child(
                            div()
                                .absolute()
                                .bottom(px(-1.5))
                                .right(px(-1.5))
                                .w(px(bracket_len))
                                .h(px(bracket_thick))
                                .rounded(px(1.0))
                                .bg(bracket_color),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom(px(-1.5))
                                .right(px(-1.5))
                                .w(px(bracket_thick))
                                .h(px(bracket_len))
                                .rounded(px(1.0))
                                .bg(bracket_color),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(left.min((vw - 144.0).max(0.0))))
                        .top(px(if top > 36.0 { top - 34.0 } else { top + 8.0 }))
                        .px(px(10.5))
                        .py(px(4.0))
                        .rounded(px(999.0))
                        .bg(linear_gradient(
                            155.0,
                            linear_color_stop(rgba(0x1f3150d4), 0.0),
                            linear_color_stop(rgba(0x0b1324d8), 1.0),
                        ))
                        .border_1()
                        .border_color(rgba(0xe0f2fe48))
                        .shadow(vec![
                            BoxShadow::new(px(0.0), px(1.0), rgba(0xffffff42).into()).inset(),
                            BoxShadow::new(px(0.0), px(6.0), rgba(0x02061270).into())
                                .blur_radius(px(16.0)),
                        ])
                        .font_family("Consolas")
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(0xf8fafcff))
                        .child(format!("{phys_w} × {phys_h} px")),
                );
        } else {
            // Initial full dim + precision crosshair guides + floating Liquid Glass HUD pill
            root = root.child(div().absolute().inset_0().bg(dim));

            if let Some(cpos) = self.cursor_pos {
                let cx_f: f32 = cpos.x.into();
                let cy_f: f32 = cpos.y.into();
                root = root
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(cy_f))
                            .w(px(vw))
                            .h(px(1.0))
                            .bg(rgba(0x7dd3fc48)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(cx_f))
                            .top(px(0.0))
                            .w(px(1.0))
                            .h(px(vh))
                            .bg(rgba(0x7dd3fc48)),
                    );
            }

            root = root.child(
                div()
                    .absolute()
                    .top(px(28.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .px(px(18.0))
                            .py(px(9.0))
                            .rounded(px(999.0))
                            .bg(linear_gradient(
                                155.0,
                                linear_color_stop(rgba(0x223656d6), 0.0),
                                linear_color_stop(rgba(0x0b1324dc), 1.0),
                            ))
                            .border_1()
                            .border_color(rgba(0xe0f2fe48))
                            .shadow(vec![
                                BoxShadow::new(px(0.0), px(1.5), rgba(0xffffff42).into()).inset(),
                                BoxShadow::new(px(0.0), px(-1.0), rgba(0x7dd3fc24).into()).inset(),
                                BoxShadow::new(px(0.0), px(10.0), rgba(0x0206127c).into())
                                    .blur_radius(px(28.0)),
                            ])
                            .text_size(px(12.5))
                            .text_color(rgba(0xf4f8ffff))
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .rounded(px(999.0))
                                    .bg(rgba(0x3ee6a8ff))
                                    .with_animation(
                                        "capture-hud-dot",
                                        pulse_animation(1100),
                                        |d, v| d.opacity(v),
                                    ),
                            )
                            .child(format!(
                                "Kip 光学取景 · 抓屏 {capture_ms:.1} ms · 拖拽框选文字区域 · 右键 / ESC 取消"
                            )),
                    ),
            );
        }

        // Single 6x magnifier loupe rendered 1:1 (126x126 px) with zero GPU texture leak
        if let Some(cpos) = self.cursor_pos {
            let cx_f: f32 = cpos.x.into();
            let cy_f: f32 = cpos.y.into();
            let (p_cx, p_cy) = self.logical_to_phys(cx_f, cy_f, vw, vh);
            let phys_cx = p_cx.round() as i32;
            let phys_cy = p_cy.round() as i32;
            if let Some(loupe) = self.get_or_update_loupe(phys_cx, phys_cy, window) {
                let loupe_w = 128.0_f32;
                let loupe_h = 158.0_f32;
                let lx = if cx_f + 24.0 + loupe_w < vw {
                    cx_f + 24.0
                } else {
                    (cx_f - 24.0 - loupe_w).max(8.0)
                };
                let ly = if cy_f + 24.0 + loupe_h < vh {
                    cy_f + 24.0
                } else {
                    (cy_f - 24.0 - loupe_h).max(8.0)
                };
                root = root.child(
                    div()
                        .absolute()
                        .left(px(lx))
                        .top(px(ly))
                        .w(px(loupe_w))
                        .rounded(px(14.0))
                        .overflow_hidden()
                        .bg(linear_gradient(
                            155.0,
                            linear_color_stop(rgba(0x213454e0), 0.0),
                            linear_color_stop(rgba(0x0b1324e8), 1.0),
                        ))
                        .border_1()
                        .border_color(rgba(0xe0f2fe4d))
                        .shadow(vec![
                            BoxShadow::new(px(0.0), px(1.5), rgba(0xffffff42).into()).inset(),
                            BoxShadow::new(px(0.0), px(12.0), rgba(0x0206128c).into())
                                .blur_radius(px(28.0)),
                        ])
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .w(px(126.0))
                                .h(px(126.0))
                                .overflow_hidden()
                                .border_b_1()
                                .border_color(rgba(0xe0f2fe24))
                                .child(img(loupe).size_full().object_fit(ObjectFit::Fill)),
                        )
                        .child(
                            div()
                                .px(px(8.5))
                                .py(px(5.5))
                                .flex()
                                .items_center()
                                .justify_between()
                                .font_family("Consolas")
                                .text_size(px(10.5))
                                .text_color(rgba(0xe2edf8ff))
                                .child(format!(
                                    "{}, {}",
                                    phys_cx + self.screen.origin_x,
                                    phys_cy + self.screen.origin_y
                                ))
                                .child(
                                    div()
                                        .px(px(5.5))
                                        .py(px(0.5))
                                        .rounded(px(999.0))
                                        .bg(rgba(0x38bdf833))
                                        .border_1()
                                        .border_color(rgba(0x7dd3fc55))
                                        .text_size(px(9.5))
                                        .text_color(rgba(0xbae6fdff))
                                        .child("6×"),
                                ),
                        ),
                );
            }
        }

        root
    }
}
