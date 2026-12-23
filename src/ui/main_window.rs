use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, Focusable, FontWeight,
    Hsla, KeyBinding, MouseButton, ObjectFit, RenderImage, SharedString, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowDecorations, WindowHandle,
    WindowKind, WindowOptions, actions, div, img, point, prelude::*, px, rgba, size,
    transparent_black,
};

use crate::config::{HotkeyAction, KipConfig};
use crate::hotkeys::GlobalHotkeyManager;
use crate::ocr::OcrManager;
use crate::platform::{self, OcrResult, SystemTrayRuntime, TrayEvent};
use crate::theme::{KipPalette, ThemeMode};
use crate::translator::{
    self, EngineResult, Language, ServiceOutput, build_initial_cards, contains_cjk,
};
use crate::ui::capture_overlay::{CaptureOverlay, CapturePayload};
use crate::ui::settings_window::{SettingsTab, SettingsWindow};
use crate::ui::text_input::{KipTextInput, TextInputEvent};
use crate::updater::{self, UpdateManager, UpdateState, format_bytes};

actions!(
    kip_main,
    [
        TriggerScreenshot,
        OpenSettings,
        ToggleTheme,
        TogglePin,
        ClearInput,
        QuitApp,
    ]
);

pub fn bind_main_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("ctrl-shift-t", ToggleTheme, None),
        KeyBinding::new("escape", ClearInput, Some("KipMainWindow")),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("cmd-q", QuitApp, None),
    ]);
}

struct CapturePreview {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    screen_ms: f64,
    crop_ms: f64,
    ocr_running: bool,
    ocr: OcrResult,
}

pub struct KipMainWindow {
    focus_handle: FocusHandle,
    config: KipConfig,
    hotkeys: GlobalHotkeyManager,
    ocr_manager: OcrManager,
    updater: UpdateManager,
    update_state: UpdateState,
    tray: SystemTrayRuntime,
    pinned: bool,
    main_hwnd: isize,
    source_lang: Language,
    target_lang: Language,
    input: Entity<KipTextInput>,
    results: Vec<EngineResult>,
    copied_engine_id: Option<String>,
    capture_preview: Option<CapturePreview>,
    capture_error: Option<String>,
    toast_message: Option<String>,
    startup_ms: f64,
    settings_window: Option<WindowHandle<SettingsWindow>>,
    ocr_task: Option<Task<()>>,
    translate_tasks: Vec<Task<()>>,
    copy_reset_task: Option<Task<()>>,
}

impl KipMainWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        startup_elapsed: Duration,
        config: KipConfig,
        hotkeys: GlobalHotkeyManager,
        ocr_manager: OcrManager,
        updater: UpdateManager,
        tray: SystemTrayRuntime,
        enable_background_update: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_inner(
            startup_elapsed,
            config,
            hotkeys,
            ocr_manager,
            updater,
            tray,
            enable_background_update,
            None,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_for_acceptance(
        startup_elapsed: Duration,
        config: KipConfig,
        hotkeys: GlobalHotkeyManager,
        ocr_manager: OcrManager,
        updater: UpdateManager,
        tray: SystemTrayRuntime,
        initial_text: String,
        fixture_results: Vec<EngineResult>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_inner(
            startup_elapsed,
            config,
            hotkeys,
            ocr_manager,
            updater,
            tray,
            false,
            Some((initial_text, fixture_results)),
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_inner(
        startup_elapsed: Duration,
        config: KipConfig,
        hotkeys: GlobalHotkeyManager,
        ocr_manager: OcrManager,
        updater: UpdateManager,
        tray: SystemTrayRuntime,
        enable_background_update: bool,
        acceptance_fixture: Option<(String, Vec<EngineResult>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme_mode = config.theme_mode();
        let initial_text = acceptance_fixture
            .as_ref()
            .map(|(t, _)| t.clone())
            .unwrap_or_else(|| "serendipity".to_string());
        let input = cx.new(|cx| {
            KipTextInput::new(
                "输入或粘贴要翻译的内容（Enter 翻译 · Shift+Enter 换行），或按截图热键识别…",
                initial_text.clone(),
                theme_mode,
                cx,
            )
            .with_multiline(72.0, 160.0)
        });

        cx.subscribe_in(
            &input,
            window,
            |this, _input, event, _window, cx| match event {
                TextInputEvent::Submit(text) => {
                    this.run_translation(text.clone(), cx);
                }
                TextInputEvent::Changed => {
                    cx.notify();
                }
            },
        )
        .detach();

        let focus_handle = cx.focus_handle();

        let (preset_results, should_live_translate) = match acceptance_fixture {
            Some((_, res)) => (res, false),
            None => (vec![], true),
        };

        let initial_update_state = updater.state();
        let update_rx = updater.subscribe();
        cx.spawn(async move |this, cx| {
            while let Ok(next_state) = update_rx.recv().await {
                let alive = this
                    .update(cx, |view, cx| {
                        view.update_state = next_state;
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();

        if enable_background_update {
            let updater_bg = updater.clone();
            let auto_check = config.update.auto_check;
            let update_cfg = config.update.clone();

            cx.spawn(async move |this, cx| {
                // Clean up leftover backups/staging files from any previous in-app update.
                let just_updated = cx
                    .background_executor()
                    .spawn(async { updater::cleanup_previous_update_artifacts() })
                    .await;
                if let Some(ver) = just_updated {
                    let _ = this.update(cx, |view, cx| {
                        view.toast_message = Some(format!("Kip 已成功更新至 v{ver}"));
                        cx.notify();
                    });
                }

                // Delay silent update check so app startup & first paint stay instantaneous.
                if auto_check {
                    cx.background_executor().timer(Duration::from_secs(4)).await;
                    updater_bg.start_check(update_cfg, true);
                }
            })
            .detach();
        }

        let mut this = Self {
            focus_handle,
            config,
            hotkeys,
            ocr_manager,
            updater,
            update_state: initial_update_state,
            tray,
            pinned: false,
            main_hwnd: 0,
            source_lang: Language::Auto,
            target_lang: Language::Chinese,
            input,
            results: preset_results,
            copied_engine_id: None,
            capture_preview: None,
            capture_error: None,
            toast_message: None,
            startup_ms: startup_elapsed.as_secs_f64() * 1000.0,
            settings_window: None,
            ocr_task: None,
            translate_tasks: vec![],
            copy_reset_task: None,
        };
        if should_live_translate {
            this.run_translation(initial_text, cx);
        }
        this
    }

    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.main_hwnd == 0 {
            self.main_hwnd = platform::active_window_handle();
        }
        window.focus(&self.input.focus_handle(cx), cx);
    }

    pub fn capture_hwnd_if_needed(&mut self) {
        if self.main_hwnd == 0 {
            let h = platform::active_window_handle();
            if h != 0 {
                self.main_hwnd = h;
            }
        }
    }

    pub fn apply_updated_config(&mut self, new_config: KipConfig, cx: &mut Context<Self>) {
        let mode = new_config.theme_mode();
        self.tray.update_hotkeys(new_config.hotkeys.clone());
        self.config = new_config;
        self.input
            .update(cx, |input, cx| input.set_theme_mode(mode, cx));
        let current_text = self.input.read(cx).text().to_string();
        self.run_translation(current_text, cx);
    }

    pub fn hide_to_tray_if_start_minimized(&mut self) {
        self.capture_hwnd_if_needed();
        if self.config.start_minimized && self.main_hwnd != 0 {
            platform::hide_window_immediately(self.main_hwnd);
        }
    }

    pub fn handle_tray_event(
        &mut self,
        event: TrayEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_hwnd_if_needed();
        match event {
            TrayEvent::ToggleWindow => {
                self.handle_global_hotkey(HotkeyAction::ToggleWindow, window, cx);
            }
            TrayEvent::ScreenshotOcr => {
                self.handle_global_hotkey(HotkeyAction::ScreenshotOcr, window, cx);
            }
            TrayEvent::ClipboardTranslate => {
                self.handle_global_hotkey(HotkeyAction::ClipboardTranslate, window, cx);
            }
            TrayEvent::SilentOcrCopy => {
                self.handle_global_hotkey(HotkeyAction::SilentOcrCopy, window, cx);
            }
            TrayEvent::OpenSettings => {
                self.open_settings(&OpenSettings, window, cx);
            }
            TrayEvent::CheckForUpdates => {
                self.open_settings_at(SettingsTab::General, true, window, cx);
            }
            TrayEvent::Quit => {
                self.quit_app(&QuitApp, window, cx);
            }
        }
    }

    pub fn handle_global_hotkey(
        &mut self,
        action: HotkeyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_hwnd_if_needed();
        match action {
            HotkeyAction::ScreenshotOcr => {
                self.launch_screenshot_capture(false, window, cx);
            }
            HotkeyAction::SilentOcrCopy => {
                self.launch_screenshot_capture(true, window, cx);
            }
            HotkeyAction::ToggleWindow => {
                if self.main_hwnd != 0 && platform::is_window_visible(self.main_hwnd) {
                    platform::hide_window_immediately(self.main_hwnd);
                } else {
                    platform::show_window(self.main_hwnd);
                    window.activate_window();
                    self.focus_input(window, cx);
                }
            }
            HotkeyAction::ClipboardTranslate => {
                if self.main_hwnd != 0 {
                    platform::show_window(self.main_hwnd);
                }
                window.activate_window();
                if let Some(clip) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let trimmed = clip.trim().to_string();
                    if !trimmed.is_empty() {
                        self.input
                            .update(cx, |i, cx| i.set_text(trimmed.clone(), window, cx));
                        self.run_translation(trimmed, cx);
                    }
                }
                self.focus_input(window, cx);
            }
            HotkeyAction::TogglePin => {
                self.toggle_pin(&TogglePin, window, cx);
            }
        }
    }

    fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_at(SettingsTab::Translation, false, window, cx);
    }

    fn open_settings_at(
        &mut self,
        tab: SettingsTab,
        check_updates_now: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Focus existing settings window if still open.
        if let Some(existing) = self.settings_window {
            let alive = existing
                .update(cx, |view, win, cx| {
                    view.focus_tab(tab, check_updates_now, cx);
                    win.activate_window();
                })
                .is_ok();
            if alive {
                return;
            }
            self.settings_window = None;
        }

        let bounds = Bounds::centered(None, size(px(820.0), px(620.0)), cx);
        let initial_cfg = self.config.clone();
        let hotkeys = self.hotkeys.clone();
        let ocr_manager = self.ocr_manager.clone();
        let updater = self.updater.clone();
        let tray_for_quit = self.tray.clone();
        let main_entity = cx.entity();

        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                window_background: WindowBackgroundAppearance::Opaque,
                kind: WindowKind::Normal,
                is_resizable: true,
                is_movable: true,
                focus: true,
                show: true,
                ..Default::default()
            },
            move |win, cx| {
                cx.new(|cx| {
                    SettingsWindow::new_with_tab(
                        initial_cfg,
                        tab,
                        hotkeys,
                        ocr_manager,
                        updater,
                        check_updates_now,
                        Box::new(move |updated_cfg, cx| {
                            main_entity.update(cx, |main, cx| {
                                main.apply_updated_config(updated_cfg, cx);
                            });
                        }),
                        Box::new(move |cx| {
                            tray_for_quit.shutdown();
                            cx.quit();
                        }),
                        win,
                        cx,
                    )
                })
            },
        );

        cx.spawn(async move |this, cx| {
            if let Ok(settings_handle) = opening.await {
                let _ = this.update(cx, |view, cx| {
                    view.settings_window = Some(settings_handle);
                    cx.notify();
                });
                cx.update(|cx| {
                    let _ = settings_handle.update(cx, |_, win, _| {
                        win.activate_window();
                    });
                });
            }
        })
        .detach();
    }

    fn toggle_theme(&mut self, _: &ToggleTheme, _window: &mut Window, cx: &mut Context<Self>) {
        self.config.dark_mode = !self.config.dark_mode;
        let _ = self.config.save();
        let mode = self.config.theme_mode();
        self.input
            .update(cx, |input, cx| input.set_theme_mode(mode, cx));
        cx.notify();
    }

    fn toggle_pin(&mut self, _: &TogglePin, _window: &mut Window, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        platform::set_active_window_topmost(self.pinned);
        cx.notify();
    }

    fn clear_input(&mut self, _: &ClearInput, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_preview = None;
        self.capture_error = None;
        self.toast_message = None;
        self.translate_tasks.clear();
        self.input.update(cx, |input, cx| input.clear(window, cx));
        self.results = build_initial_cards("", &self.config.translation)
            .into_iter()
            .map(|(_, card)| card)
            .collect();
        cx.notify();
    }

    fn handle_close_button(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_hwnd_if_needed();
        if self.config.minimize_to_tray && self.main_hwnd != 0 {
            platform::hide_window_immediately(self.main_hwnd);
        } else {
            self.quit_app(&QuitApp, window, cx);
        }
    }

    fn quit_app(&mut self, _: &QuitApp, _window: &mut Window, cx: &mut Context<Self>) {
        self.tray.shutdown();
        cx.quit();
    }

    fn swap_languages(&mut self, cx: &mut Context<Self>) {
        if self.source_lang == Language::Auto {
            self.source_lang = self.target_lang;
            self.target_lang = if self.target_lang == Language::Chinese {
                Language::English
            } else {
                Language::Chinese
            };
        } else {
            std::mem::swap(&mut self.source_lang, &mut self.target_lang);
        }
        let text = self.input.read(cx).text().to_string();
        self.run_translation(text, cx);
    }

    fn run_translation(&mut self, text: String, cx: &mut Context<Self>) {
        let trimmed = text.trim().to_string();
        if self.source_lang == Language::Auto {
            if contains_cjk(&trimmed) && self.target_lang == Language::Chinese {
                self.target_lang = Language::English;
            } else if !trimmed.is_empty()
                && !contains_cjk(&trimmed)
                && self.target_lang == Language::English
            {
                self.target_lang = Language::Chinese;
            }
        }

        // Cancel any in-flight requests from the previous query.
        self.translate_tasks.clear();

        let source = self.source_lang;
        let target = self.target_lang;
        let pairs = build_initial_cards(&trimmed, &self.config.translation);
        self.results = pairs.iter().map(|(_, card)| card.clone()).collect();
        cx.notify();

        if trimmed.is_empty() {
            return;
        }

        // Dispatch every enabled, ready service concurrently so fast engines render first!
        for (svc, card) in pairs {
            if !card.is_loading {
                continue;
            }
            let svc_id = svc.id.clone();
            let input_text = trimmed.clone();
            let (tx, rx) =
                async_channel::unbounded::<Result<Option<String>, Result<ServiceOutput, String>>>();
            let start = Instant::now();

            cx.background_executor()
                .spawn(async move {
                    let res =
                        translator::execute_service(&svc, &input_text, source, target, |delta| {
                            let _ = tx.send_blocking(Ok(Some(delta.to_string())));
                        });
                    match res {
                        Ok(out) => {
                            let _ = tx.send_blocking(Err(Ok(out)));
                        }
                        Err(err) => {
                            let _ = tx.send_blocking(Err(Err(format!("{err:#}"))));
                        }
                    }
                })
                .detach();

            let task = cx.spawn(async move |this, cx| {
                let mut stream_buf = String::new();
                while let Ok(msg) = rx.recv().await {
                    let elapsed = start.elapsed().as_millis() as u64;
                    let keep = this
                        .update(cx, |view, cx| {
                            if let Some(target_card) =
                                view.results.iter_mut().find(|c| c.id == svc_id)
                            {
                                match msg {
                                    Ok(Some(delta)) => {
                                        stream_buf.push_str(&delta);
                                        target_card.body = stream_buf.clone();
                                        target_card.latency_ms = elapsed;
                                    }
                                    Ok(None) => {}
                                    Err(Ok(out)) => {
                                        target_card.is_loading = false;
                                        target_card.latency_ms = out.latency_ms;
                                        if !out.body.is_empty() {
                                            target_card.body = out.body;
                                        } else if !stream_buf.is_empty() {
                                            target_card.body = stream_buf.clone();
                                        }
                                        target_card.phonetic = out.phonetic;
                                        target_card.dict_entries = out.dict_entries;
                                        target_card.example = out.example;
                                    }
                                    Err(Err(err)) => {
                                        target_card.is_loading = false;
                                        target_card.latency_ms = elapsed;
                                        target_card.error = Some(err);
                                    }
                                }
                            }
                            cx.notify();
                        })
                        .is_ok();
                    if !keep {
                        break;
                    }
                }
            });
            self.translate_tasks.push(task);
        }
    }

    fn copy_engine_text(&mut self, engine_id: String, text: String, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_engine_id = Some(engine_id.clone());
        cx.notify();

        self.copy_reset_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.copied_engine_id.as_deref() == Some(engine_id.as_str()) {
                    view.copied_engine_id = None;
                    cx.notify();
                }
            });
        }));
    }

    fn start_screenshot(
        &mut self,
        _: &TriggerScreenshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.launch_screenshot_capture(false, window, cx);
    }

    fn launch_screenshot_capture(
        &mut self,
        silent_copy_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_error = None;
        self.toast_message = None;
        self.capture_hwnd_if_needed();

        let main_hwnd = self.main_hwnd;
        let was_visible = main_hwnd != 0 && platform::is_window_visible(main_hwnd);
        let should_hide = self.config.hide_on_capture && was_visible;
        let scale = window.scale_factor().max(1.0);
        let main_entity = cx.entity();
        let main_window_handle = window.window_handle();
        let ocr_mgr_for_silent = self.ocr_manager.clone();
        let cfg_for_silent = self.config.clone();

        if should_hide {
            platform::hide_window_immediately(main_hwnd);
        }

        cx.spawn(async move |this, cx| {
            if should_hide {
                cx.background_executor()
                    .spawn(async move {
                        platform::flush_compositor();
                    })
                    .await;
            }

            let screen = match platform::capture_primary_screen() {
                Ok(s) => s,
                Err(err) => {
                    if should_hide {
                        platform::show_window(main_hwnd);
                    }
                    let _ = this.update(cx, |view, cx| {
                        view.capture_error = Some(format!("抓屏失败: {err}"));
                        cx.notify();
                    });
                    return;
                }
            };

            let Some(render_image) = screen.to_render_image() else {
                if should_hide {
                    platform::show_window(main_hwnd);
                }
                let _ = this.update(cx, |view, cx| {
                    view.capture_error = Some("构建 GPU 纹理失败".into());
                    cx.notify();
                });
                return;
            };

            let logical_w = (screen.width as f32) / scale;
            let logical_h = (screen.height as f32) / scale;
            let overlay_bounds = Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(logical_w), px(logical_h)),
            );

            let opening = cx.update(|cx| {
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(overlay_bounds)),
                        titlebar: None,
                        window_decorations: Some(WindowDecorations::Client),
                        window_background: WindowBackgroundAppearance::Opaque,
                        kind: WindowKind::PopUp,
                        is_movable: false,
                        is_resizable: false,
                        focus: true,
                        show: true,
                        ..Default::default()
                    },
                    move |_overlay_win, cx| {
                        cx.new(move |cx| {
                            CaptureOverlay::new(
                                screen,
                                render_image,
                                Box::new(move |payload: Option<CapturePayload>, cx: &mut App| {
                                    if silent_copy_only {
                                        if let Some(payload) = payload {
                                            let ocr = ocr_mgr_for_silent
                                                .recognize(&payload.cropped, &cfg_for_silent);
                                            if !ocr.text.is_empty() {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    ocr.text.clone(),
                                                ));
                                            }
                                            if was_visible {
                                                platform::show_window(main_hwnd);
                                                let _ = main_window_handle.update(
                                                    cx,
                                                    |_, main_win, cx| {
                                                        main_entity.update(cx, |view, cx| {
                                                            view.toast_message = Some(
                                                                if ocr.text.is_empty() {
                                                                    "静默 OCR 未检测到文字".into()
                                                                } else {
                                                                    format!(
                                                                        "✓ 静默 OCR 完成并已复制（{} 字 · {:.0}ms）",
                                                                        ocr.text.chars().count(),
                                                                        ocr.elapsed.as_secs_f64() * 1000.0
                                                                    )
                                                                },
                                                            );
                                                            view.apply_finished_capture(
                                                                payload, ocr, main_win, cx,
                                                            );
                                                        });
                                                    },
                                                );
                                            }
                                        } else if was_visible {
                                            platform::show_window(main_hwnd);
                                        }
                                        return;
                                    }

                                    // Standard screenshot OCR: always restore Kip to foreground.
                                    if main_hwnd != 0 {
                                        platform::show_window(main_hwnd);
                                    }
                                    if let Some(payload) = payload {
                                        let _ = main_window_handle.update(cx, |_, main_win, cx| {
                                            main_entity.update(cx, |view, cx| {
                                                view.apply_capture_result(payload, main_win, cx);
                                            });
                                            main_win.activate_window();
                                        });
                                    } else {
                                        let _ = main_window_handle.update(cx, |_, main_win, _| {
                                            main_win.activate_window();
                                        });
                                    }
                                }),
                                cx,
                            )
                        })
                    },
                )
            });

            if let Ok(overlay_win) = opening.await {
                cx.update(|cx| {
                    let _ = overlay_win.update(cx, |overlay, win, cx| {
                        win.focus(&overlay.focus_handle(cx), cx);
                        win.activate_window();
                    });
                });
            } else if should_hide {
                platform::show_window(main_hwnd);
            }
        })
        .detach();
    }

    fn apply_capture_result(
        &mut self,
        payload: CapturePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crop_ms = payload.cropped.capture_elapsed.as_secs_f64() * 1000.0;
        let screen_ms = payload.screen_capture_elapsed.as_secs_f64() * 1000.0;
        let engine_label = self.config.ocr.engine.short_label().to_string();

        if let Some(image) = payload.cropped.to_render_image() {
            self.capture_preview = Some(CapturePreview {
                image,
                width: payload.cropped.width,
                height: payload.cropped.height,
                screen_ms,
                crop_ms,
                ocr_running: true,
                ocr: OcrResult {
                    text: String::new(),
                    engine_name: engine_label.clone(),
                    elapsed: Duration::ZERO,
                    note: Some(format!("正在使用 {engine_label} 识别文字…")),
                },
            });
            cx.notify();
        }

        let ocr_mgr = self.ocr_manager.clone();
        let cfg = self.config.clone();
        let cropped = payload.cropped.clone();
        let win_handle = window.window_handle();

        self.ocr_task = Some(cx.spawn(async move |this, cx| {
            let ocr = cx
                .background_executor()
                .spawn(async move { ocr_mgr.recognize(&cropped, &cfg) })
                .await;

            cx.update(|cx| {
                let _ = win_handle.update(cx, |_, win, cx| {
                    let _ = this.update(cx, |view, cx| {
                        view.apply_finished_capture(payload, ocr, win, cx);
                    });
                });
            });
        }));
    }

    fn apply_finished_capture(
        &mut self,
        payload: CapturePayload,
        ocr: OcrResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crop_ms = payload.cropped.capture_elapsed.as_secs_f64() * 1000.0;
        let screen_ms = payload.screen_capture_elapsed.as_secs_f64() * 1000.0;
        if let Some(image) = payload.cropped.to_render_image() {
            self.capture_preview = Some(CapturePreview {
                image,
                width: payload.cropped.width,
                height: payload.cropped.height,
                screen_ms,
                crop_ms,
                ocr_running: false,
                ocr: ocr.clone(),
            });
        }

        if !ocr.text.is_empty() {
            let recognized = ocr.text.clone();
            if self.config.auto_copy_ocr {
                cx.write_to_clipboard(ClipboardItem::new_string(recognized.clone()));
            }
            self.input.update(cx, |input, cx| {
                input.set_text(recognized.clone(), window, cx)
            });
            self.run_translation(recognized, cx);
        } else {
            cx.notify();
        }
    }

    fn render_header(&self, p: &KipPalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mode_label = match self.config.theme_mode() {
            ThemeMode::Dark => "浅色",
            ThemeMode::Light => "深色",
        };
        let capture_shortcut = self
            .config
            .hotkeys
            .get(HotkeyAction::ScreenshotOcr)
            .map(|b| b.compact())
            .unwrap_or_default();

        div()
            .id("kip-titlebar")
            .h(px(46.0))
            .w_full()
            .px(px(12.0))
            .bg(p.header_bg)
            .border_b_1()
            .border_color(p.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            // Brand + spacer drag area (Win32 HTCAPTION via WindowControlArea::Drag + Linux/macOS fallback)
            .child(
                div()
                    .id("kip-titlebar-drag")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_e, window, _| {
                        window.start_window_move();
                    })
                    .child(
                        div()
                            .w(px(23.0))
                            .h(px(23.0))
                            .flex_none()
                            .rounded(px(7.0))
                            .bg(p.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgba(0xffffffff))
                            .child("K"),
                    )
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("Kip"),
                    ),
            )
            // Right controls (outside drag area so clicks & hover always stay responsive)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .id("btn-capture")
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .px(px(9.0))
                            .py(px(4.5))
                            .rounded(px(8.0))
                            .bg(p.accent_soft)
                            .border_1()
                            .border_color(p.accent_border)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.accent)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.88))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_screenshot(&TriggerScreenshot, window, cx);
                            }))
                            .child("截图识别")
                            .when(!capture_shortcut.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_size(px(10.0))
                                        .opacity(0.75)
                                        .child(capture_shortcut),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("btn-settings")
                            .px(px(8.0))
                            .py(px(4.5))
                            .rounded(px(8.0))
                            .bg(p.pill_bg)
                            .text_size(px(11.5))
                            .text_color(p.text_secondary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover).text_color(p.text_primary))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(&OpenSettings, window, cx);
                            }))
                            .child("设置"),
                    )
                    .child(
                        div()
                            .id("btn-pin")
                            .px(px(7.5))
                            .py(px(4.5))
                            .rounded(px(8.0))
                            .bg(if self.pinned {
                                p.accent_soft
                            } else {
                                p.pill_bg
                            })
                            .border_1()
                            .border_color(if self.pinned {
                                p.accent_border
                            } else {
                                transparent_black()
                            })
                            .text_size(px(11.5))
                            .text_color(if self.pinned {
                                p.accent
                            } else {
                                p.text_secondary
                            })
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_pin(&TogglePin, window, cx);
                            }))
                            .child(if self.pinned { "已置顶" } else { "置顶" }),
                    )
                    .child(
                        div()
                            .id("btn-theme")
                            .px(px(7.5))
                            .py(px(4.5))
                            .rounded(px(8.0))
                            .bg(p.pill_bg)
                            .text_size(px(11.5))
                            .text_color(p.text_secondary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_theme(&ToggleTheme, window, cx);
                            }))
                            .child(mode_label),
                    )
                    .child(
                        div()
                            .id("btn-close")
                            .w(px(25.0))
                            .h(px(25.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(14.0))
                            .text_color(p.text_muted)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(rgba(0xef444428)).text_color(rgba(0xf87171ff)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.handle_close_button(window, cx);
                            }))
                            .child("×"),
                    ),
            )
    }

    fn render_source_card(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let char_count = self.input.read(cx).text().chars().count();
        let chip_1 = self.render_sample_chip("serendipity", "serendipity", p, cx);
        let chip_2 = self.render_sample_chip("sample-gpu", "Instant native GPU screenshot", p, cx);

        let mut card = div()
            .w_full()
            .flex_none()
            .rounded(px(11.0))
            .bg(p.surface_bg)
            .border_1()
            .border_color(p.surface_border)
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_muted)
                                    .child("原文输入"),
                            )
                            .child(chip_1)
                            .child(chip_2),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child(format!("{char_count} 字")),
                            )
                            .when(char_count > 0 || self.capture_preview.is_some(), |el| {
                                el.child(
                                    div()
                                        .id("btn-clear-input")
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(5.0))
                                        .bg(p.pill_bg)
                                        .text_size(px(11.0))
                                        .text_color(p.text_secondary)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.bg(p.surface_hover))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_input(&ClearInput, window, cx);
                                        }))
                                        .child("清空"),
                                )
                            }),
                    ),
            )
            .child(self.input.clone());

        if let Some(cap) = self.capture_preview.as_ref() {
            let ocr_ms = cap.ocr.elapsed.as_secs_f64() * 1000.0;
            let has_text = !cap.ocr.text.is_empty();
            let status_text = if let Some(note) = cap.ocr.note.as_ref() {
                note.clone()
            } else {
                format!("{} 识别成功", cap.ocr.engine_name)
            };

            card = card.child(
                div()
                    .mt(px(2.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(p.divider)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(92.0))
                            .h(px(54.0))
                            .flex_none()
                            .rounded(px(7.0))
                            .overflow_hidden()
                            .border_1()
                            .border_color(p.surface_border)
                            .bg(rgba(0x00000033))
                            .child(
                                img(cap.image.clone())
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(self.render_metric_pill(
                                        format!("抓屏 {:.1}ms", cap.screen_ms),
                                        p.success_soft,
                                        p.success,
                                    ))
                                    .child(self.render_metric_pill(
                                        format!("裁剪 {:.1}ms", cap.crop_ms),
                                        p.pill_bg,
                                        p.text_secondary,
                                    ))
                                    .child(self.render_metric_pill(
                                        if cap.ocr_running {
                                            "OCR 识别中…".into()
                                        } else {
                                            format!("OCR {:.1}ms", ocr_ms)
                                        },
                                        if cap.ocr_running || has_text {
                                            p.accent_soft
                                        } else {
                                            p.warning_soft
                                        },
                                        if cap.ocr_running || has_text {
                                            p.accent
                                        } else {
                                            p.warning
                                        },
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(p.text_muted)
                                            .child(format!("{}×{}", cap.width, cap.height)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_secondary)
                                    .child(status_text),
                            ),
                    ),
            );
        }

        if let Some(toast) = self.toast_message.as_ref() {
            card = card.child(
                div()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(p.success_soft)
                    .text_size(px(11.5))
                    .text_color(p.success)
                    .child(toast.clone()),
            );
        }

        if let Some(err) = self.capture_error.as_ref() {
            card = card.child(
                div()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(rgba(0xef444420))
                    .text_size(px(11.5))
                    .text_color(rgba(0xf87171ff))
                    .child(err.clone()),
            );
        }

        card
    }

    fn render_sample_chip(
        &self,
        id: &'static str,
        sample: &'static str,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let label = if sample.len() > 14 {
            "示例句"
        } else {
            sample
        };
        div()
            .id(id)
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(5.0))
            .bg(p.pill_bg)
            .text_size(px(10.5))
            .text_color(p.text_secondary)
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(p.surface_hover).text_color(p.text_primary))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.input
                    .update(cx, |input, cx| input.set_text(sample, window, cx));
                this.run_translation(sample.to_string(), cx);
            }))
            .child(label)
    }

    fn render_metric_pill(&self, text: String, bg: Hsla, fg: Hsla) -> impl IntoElement + use<> {
        div()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(5.0))
            .bg(bg)
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .child(text)
    }

    fn render_language_bar(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .w_full()
            .flex_none()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(10.0))
            .bg(p.surface_bg)
            .border_1()
            .border_color(p.surface_border)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("lang-source")
                            .px(px(9.0))
                            .py(px(3.5))
                            .rounded(px(7.0))
                            .bg(p.pill_bg)
                            .text_size(px(12.0))
                            .text_color(p.text_primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.source_lang = this.source_lang.next_source();
                                cx.notify();
                            }))
                            .child(self.source_lang.label()),
                    )
                    .child(
                        div()
                            .id("lang-swap")
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.0))
                            .text_color(p.text_secondary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover).text_color(p.text_primary))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.swap_languages(cx);
                            }))
                            .child("⇄"),
                    )
                    .child(
                        div()
                            .id("lang-target")
                            .px(px(9.0))
                            .py(px(3.5))
                            .rounded(px(7.0))
                            .bg(p.pill_bg)
                            .text_size(px(12.0))
                            .text_color(p.text_primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.target_lang = this.target_lang.next_target();
                                let text = this.input.read(cx).text().to_string();
                                this.run_translation(text, cx);
                            }))
                            .child(self.target_lang.label()),
                    ),
            )
            .child(
                div()
                    .id("btn-translate")
                    .px(px(12.0))
                    .py(px(4.0))
                    .rounded(px(7.0))
                    .bg(p.accent)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(0xffffffff))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.opacity(0.9))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let text = this.input.read(cx).text().to_string();
                        this.run_translation(text, cx);
                    }))
                    .child("翻译 ↵"),
            )
    }

    fn render_engine_card(
        &self,
        index: usize,
        engine: &EngineResult,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let engine_id = engine.id.clone();
        let engine_id_for_copy = engine_id.clone();
        let is_copied = self.copied_engine_id.as_deref() == Some(engine_id.as_str());
        let badge_bg = p.badge_bg(engine.accent_hue);
        let badge_fg = p.badge_fg(engine.accent_hue, self.config.theme_mode());

        let copy_text = if !engine.body.is_empty() {
            engine.body.clone()
        } else {
            engine
                .dict_entries
                .iter()
                .map(|e| format!("{} {}", e.pos, e.meaning))
                .collect::<Vec<_>>()
                .join("\n")
        };

        let mut card = div()
            .w_full()
            .flex_none()
            .rounded(px(11.0))
            .bg(p.surface_bg)
            .border_1()
            .border_color(p.surface_border)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("engine-hdr-{engine_id}")))
                    .px(px(12.0))
                    .py(px(8.5))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(p.surface_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(item) = this.results.get_mut(index) {
                            item.collapsed = !item.collapsed;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .px(px(5.5))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(badge_bg)
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(badge_fg)
                                    .child(engine.tag),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .child(engine.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(if engine.is_loading {
                                        p.accent
                                    } else {
                                        p.text_muted
                                    })
                                    .child(if engine.is_loading {
                                        "翻译中…".to_string()
                                    } else {
                                        format!("{} ms", engine.latency_ms)
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("copy-{engine_id}")))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(if is_copied { p.success_soft } else { p.pill_bg })
                                    .text_size(px(11.0))
                                    .text_color(if is_copied {
                                        p.success
                                    } else {
                                        p.text_secondary
                                    })
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.opacity(0.85))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_engine_text(
                                            engine_id_for_copy.clone(),
                                            copy_text.clone(),
                                            cx,
                                        );
                                    }))
                                    .child(if is_copied { "已复制 ✓" } else { "复制" }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child(if engine.collapsed { "▸" } else { "▾" }),
                            ),
                    ),
            );

        if !engine.collapsed {
            let mut body_inner = div()
                .w_full()
                .px(px(12.0))
                .pb(px(12.0))
                .pt(px(8.0))
                .flex()
                .flex_col()
                .gap(px(7.0));

            if let Some(err) = engine.error.as_ref() {
                body_inner = body_inner.child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(rgba(0xef444422))
                        .text_size(px(12.0))
                        .text_color(rgba(0xf87171ff))
                        .child(format!("请求出错：{err}")),
                );
            }

            if let Some(phonetic) = engine.phonetic.as_ref() {
                body_inner = body_inner.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .child(phonetic.clone()),
                );
            }

            if !engine.body.is_empty() {
                body_inner = body_inner.child(
                    div()
                        .w_full()
                        .text_size(px(13.5))
                        .line_height(px(21.5))
                        .text_color(p.text_primary)
                        .child(engine.body.clone()),
                );
            }

            for entry in &engine.dict_entries {
                body_inner = body_inner.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            div()
                                .px(px(5.5))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(badge_bg)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(badge_fg)
                                .flex_none()
                                .child(entry.pos.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(13.0))
                                .line_height(px(20.0))
                                .text_color(p.text_primary)
                                .child(entry.meaning.clone()),
                        ),
                );
            }

            if let Some(example) = engine.example.as_ref() {
                body_inner = body_inner.child(
                    div()
                        .mt(px(2.0))
                        .pl(px(9.0))
                        .border_l_2()
                        .border_color(p.accent_border)
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(p.text_secondary)
                        .child(example.clone()),
                );
            }

            card = card.child(
                div()
                    .id(SharedString::from(format!("engine-scroll-{engine_id}")))
                    .w_full()
                    .max_h(px(220.0))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(p.divider)
                    .child(body_inner),
            );
        }

        card
    }

    fn render_update_banner(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let skipped = self.config.update.skipped_version.as_deref();
        if !self.update_state.has_actionable_update(skipped) {
            return None;
        }

        match &self.update_state {
            UpdateState::Available(release) => {
                let rel_dl = release.clone();
                let ver_skip = release.version.clone();
                let has_asset = release.asset.is_some();
                let release_url = release.html_url.clone();

                Some(
                    div()
                        .w_full()
                        .flex_none()
                        .px(px(10.0))
                        .py(px(7.5))
                        .rounded(px(10.0))
                        .bg(p.accent_soft)
                        .border_1()
                        .border_color(p.accent_border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(6.5))
                                        .h(px(6.5))
                                        .flex_none()
                                        .rounded(px(999.0))
                                        .bg(p.accent),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .child(format!("发现新版本 v{}", release.version)),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .id("banner-update-now")
                                        .flex_none()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(p.accent)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgba(0xffffffff))
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.opacity(0.9))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if has_asset {
                                                this.updater.start_download(rel_dl.clone());
                                                this.update_state = this.updater.state();
                                                cx.notify();
                                            } else if !release_url.is_empty() {
                                                let _ = platform::open_url(&release_url);
                                            }
                                        }))
                                        .child(if has_asset {
                                            "立即更新"
                                        } else {
                                            "去下载"
                                        }),
                                )
                                .child(
                                    div()
                                        .id("banner-update-details")
                                        .flex_none()
                                        .px(px(7.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(p.surface_bg)
                                        .text_size(px(11.0))
                                        .text_color(p.text_secondary)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_settings_at(
                                                SettingsTab::General,
                                                false,
                                                window,
                                                cx,
                                            );
                                        }))
                                        .child("详情"),
                                )
                                .child(
                                    div()
                                        .id("banner-update-skip")
                                        .flex_none()
                                        .px(px(5.5))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .text_size(px(11.0))
                                        .text_color(p.text_muted)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.bg(p.surface_hover).text_color(p.text_primary))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.config.update.skipped_version =
                                                Some(ver_skip.clone());
                                            let _ = this.config.save();
                                            cx.notify();
                                        }))
                                        .child("×"),
                                ),
                        )
                        .into_any_element(),
                )
            }
            UpdateState::Downloading { release, progress } => {
                let pct = (progress.fraction() * 100.0).round() as u32;
                let bar_w = progress.fraction().clamp(0.03, 1.0);
                let speed = if progress.speed_bps > 0 {
                    format!(" ({}/s)", format_bytes(progress.speed_bps))
                } else {
                    String::new()
                };
                Some(
                    div()
                        .w_full()
                        .flex_none()
                        .px(px(10.0))
                        .py(px(7.5))
                        .rounded(px(10.0))
                        .bg(p.surface_bg)
                        .border_1()
                        .border_color(p.accent_border)
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.0))
                                        .text_color(p.text_primary)
                                        .child(format!(
                                            "正在下载 v{} · {pct}%{speed}",
                                            release.version
                                        )),
                                )
                                .child(
                                    div()
                                        .id("banner-update-cancel")
                                        .flex_none()
                                        .px(px(6.5))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .bg(p.pill_bg)
                                        .text_size(px(10.5))
                                        .text_color(p.text_muted)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.text_color(rgba(0xf87171ff)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.updater.cancel_download();
                                            cx.notify();
                                        }))
                                        .child("取消"),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(4.5))
                                .rounded(px(999.0))
                                .bg(p.pill_bg)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(bar_w))
                                        .rounded(px(999.0))
                                        .bg(p.accent),
                                ),
                        )
                        .into_any_element(),
                )
            }
            UpdateState::Preparing {
                release,
                stage_label,
            } => Some(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(10.0))
                    .bg(p.accent_soft)
                    .border_1()
                    .border_color(p.accent_border)
                    .text_size(px(11.5))
                    .text_color(p.accent)
                    .child(format!("v{} · {stage_label}", release.version))
                    .into_any_element(),
            ),
            UpdateState::ReadyToInstall(prepared) => Some(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(7.5))
                    .rounded(px(10.0))
                    .bg(p.success_soft)
                    .border_1()
                    .border_color(p.success)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.success)
                            .child(format!("v{} 已就绪，可一键更新", prepared.release.version)),
                    )
                    .child(
                        div()
                            .id("banner-update-restart")
                            .flex_none()
                            .px(px(9.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .bg(p.success)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(0xffffffff))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.9))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.updater.apply_ready_update().is_ok() {
                                    this.quit_app(&QuitApp, window, cx);
                                } else {
                                    this.update_state = this.updater.state();
                                    cx.notify();
                                }
                            }))
                            .child("重启并更新"),
                    )
                    .into_any_element(),
            ),
            UpdateState::Installing { version } => Some(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(10.0))
                    .bg(p.success_soft)
                    .text_size(px(11.5))
                    .text_color(p.success)
                    .child(format!("正在安装 v{version} 并自动重启 Kip…"))
                    .into_any_element(),
            ),
            _ => None,
        }
    }

    fn render_footer(&self, p: &KipPalette) -> impl IntoElement + use<> {
        let toggle_key = self
            .config
            .hotkeys
            .get(HotkeyAction::ToggleWindow)
            .map(|b| b.compact())
            .unwrap_or_else(|| "未设".into());
        let cap_key = self
            .config
            .hotkeys
            .get(HotkeyAction::ScreenshotOcr)
            .map(|b| b.compact())
            .unwrap_or_else(|| "未设".into());

        div()
            .id("kip-footer-drag")
            .h(px(30.0))
            .w_full()
            .px(px(14.0))
            .bg(p.header_bg)
            .border_t_1()
            .border_color(p.divider)
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(10.5))
            .text_color(p.text_muted)
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(6.5)).h(px(6.5)).rounded(px(999.0)).bg(p.success))
                    .child(format!(
                        "{} · 启动 {:.0} ms",
                        self.config.ocr.engine.short_label(),
                        self.startup_ms
                    )),
            )
            .child(format!("{cap_key} 截图 · {toggle_key} 呼出 · Ctrl+, 设置"))
    }
}

impl Focusable for KipMainWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for KipMainWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = KipPalette::for_mode(self.config.theme_mode());

        let header = self.render_header(&p, cx);
        let update_banner = self.render_update_banner(&p, cx);
        let source_card = self.render_source_card(&p, cx);
        let lang_bar = self.render_language_bar(&p, cx);
        let footer = self.render_footer(&p);

        let mut engine_cards = Vec::with_capacity(self.results.len());
        for (i, eng) in self.results.iter().enumerate() {
            engine_cards.push(self.render_engine_card(i, eng, &p, cx));
        }

        div()
            .id("kip-root")
            .size_full()
            .bg(p.window_bg)
            .border_1()
            .border_color(p.window_border)
            .overflow_hidden()
            .font_family("Microsoft YaHei UI")
            .key_context("KipMainWindow")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::start_screenshot))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::toggle_theme))
            .on_action(cx.listener(Self::toggle_pin))
            .on_action(cx.listener(Self::clear_input))
            .on_action(cx.listener(Self::quit_app))
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("kip-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .p(px(12.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .when_some(update_banner, |el, banner| el.child(banner))
                            .child(source_card)
                            .child(lang_bar)
                            .children(engine_cards),
                    ),
            )
            .child(footer)
    }
}
