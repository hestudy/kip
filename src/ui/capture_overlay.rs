use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Context, CursorStyle, FocusHandle, Focusable, KeyBinding, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point, RenderImage, Window, actions, div, img,
    prelude::*, px, rgba,
};

use crate::platform::CapturedScreen;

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

/// Full-screen native GPU screenshot overlay with 4-region dim mask and crisp selection cutout.
pub struct CaptureOverlay {
    focus_handle: FocusHandle,
    screen: CapturedScreen,
    render_image: Arc<RenderImage>,
    drag_start: Option<Point<Pixels>>,
    drag_current: Option<Point<Pixels>>,
    is_dragging: bool,
    on_complete: Option<CaptureCallback>,
}

impl CaptureOverlay {
    pub fn new(
        screen: CapturedScreen,
        render_image: Arc<RenderImage>,
        on_complete: CaptureCallback,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            screen,
            render_image,
            drag_start: None,
            drag_current: None,
            is_dragging: false,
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
        if self.is_dragging {
            self.drag_current = Some(event.position);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_dragging {
            return;
        }
        self.is_dragging = false;
        self.drag_current = Some(event.position);

        if let Some((left, top, right, bottom)) = self.selection_rect() {
            let scale = window.scale_factor();
            let px_x = (left * scale).round().max(0.0) as u32;
            let px_y = (top * scale).round().max(0.0) as u32;
            let px_w = ((right - left) * scale).round().max(0.0) as u32;
            let px_h = ((bottom - top) * scale).round().max(0.0) as u32;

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
        let scale = window.scale_factor();
        let capture_ms = self.screen.capture_elapsed.as_secs_f64() * 1000.0;
        let dim = rgba(0x07090f7a);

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
            let phys_w = (sel_w * scale).round() as u32;
            let phys_h = (sel_h * scale).round() as u32;

            // Four-piece dim mask so the selected region stays 100% crisp and un-dimmed.
            root = root
                // Top mask
                .child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .w(px(vw))
                        .h(px(top.max(0.0)))
                        .bg(dim),
                )
                // Bottom mask
                .child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(bottom))
                        .w(px(vw))
                        .h(px((vh - bottom).max(0.0)))
                        .bg(dim),
                )
                // Left mask
                .child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(top))
                        .w(px(left.max(0.0)))
                        .h(px(sel_h))
                        .bg(dim),
                )
                // Right mask
                .child(
                    div()
                        .absolute()
                        .left(px(right))
                        .top(px(top))
                        .w(px((vw - right).max(0.0)))
                        .h(px(sel_h))
                        .bg(dim),
                )
                // Selection luminous frame
                .child(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(sel_w))
                        .h(px(sel_h))
                        .border_2()
                        .border_color(rgba(0x818cf8ff)),
                )
                // Live physical pixel size pill
                .child(
                    div()
                        .absolute()
                        .left(px(left.min((vw - 132.0).max(0.0))))
                        .top(px(if top > 34.0 { top - 30.0 } else { top + 8.0 }))
                        .px(px(9.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(rgba(0x11131ae6))
                        .border_1()
                        .border_color(rgba(0xffffff24))
                        .text_size(px(11.5))
                        .text_color(rgba(0xf8fafcff))
                        .child(format!("{phys_w} × {phys_h} px")),
                );
        } else {
            // Initial full dim + floating guidance HUD pill
            root = root.child(div().absolute().inset_0().bg(dim)).child(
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
                            .px(px(16.0))
                            .py(px(8.0))
                            .rounded(px(999.0))
                            .bg(rgba(0x11131aeb))
                            .border_1()
                            .border_color(rgba(0xffffff22))
                            .text_size(px(13.0))
                            .text_color(rgba(0xf3f4f6ff))
                            .child(
                                div()
                                    .w(px(8.0))
                                    .h(px(8.0))
                                    .rounded(px(999.0))
                                    .bg(rgba(0x34d399ff)),
                            )
                            .child(format!(
                                "Kip 极速截图 · 抓屏 {capture_ms:.1} ms · 拖拽框选文字区域 · 右键 / ESC 取消"
                            )),
                    ),
            );
        }

        root
    }
}
