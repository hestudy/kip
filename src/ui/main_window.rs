use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnimationExt, App, Bounds, BoxShadow, ClipboardItem, Context, CursorStyle, Entity,
    ExternalPaths, FocusHandle, Focusable, FontWeight, Hsla, KeyBinding, MouseButton, ObjectFit,
    RenderImage, SharedString, SpringAnimation, Task, Window, WindowBackgroundAppearance,
    WindowBounds, WindowControlArea, WindowDecorations, WindowHandle, WindowKind, WindowOptions,
    actions, div, img, point, prelude::*, px, rgba, size, transparent_black,
};

use crate::config::{HotkeyAction, KipConfig, TranslationHistory};
use crate::hotkeys::GlobalHotkeyManager;
use crate::ocr::OcrManager;
use crate::platform::{self, CapturedScreen, OcrResult, SystemTrayRuntime, TrayEvent};
use crate::theme::{KipPalette, ThemeMode, render_liquid_backdrop};
use crate::translator::{
    self, EngineResult, Language, ServiceOutput, build_initial_cards, contains_cjk,
    smart_join_broken_lines,
};
use crate::ui::capture_overlay::{CaptureOverlay, CapturePayload};
use crate::ui::icons::{IconKind, icon, icon_rotated};
use crate::ui::motion::{
    SPRING_COLLAPSE, SPRING_GENTLE, SPRING_SMOOTH, SPRING_SNAPPY, kip_tooltip, pulse_animation,
};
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
        DismissWindow,
        QuitApp,
    ]
);

pub fn bind_main_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("ctrl-shift-t", ToggleTheme, None),
        KeyBinding::new("escape", DismissWindow, Some("KipMainWindow")),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("cmd-q", QuitApp, None),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainEscapeOutcome {
    IgnoreForIme,
    CloseHistory,
    CloseOrHideWindow,
}

fn resolve_main_escape(ime_composing: bool, show_history: bool) -> MainEscapeOutcome {
    if ime_composing {
        MainEscapeOutcome::IgnoreForIme
    } else if show_history {
        MainEscapeOutcome::CloseHistory
    } else {
        MainEscapeOutcome::CloseOrHideWindow
    }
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
    live_backdrop: bool,
    pinned: bool,
    main_hwnd: isize,
    source_lang: Language,
    target_lang: Language,
    input: Entity<KipTextInput>,
    results: Vec<EngineResult>,
    copied_engine_id: Option<String>,
    history: TranslationHistory,
    show_history: bool,
    capture_preview: Option<CapturePreview>,
    capture_error: Option<String>,
    toast_message: Option<String>,
    startup_ms: f64,
    settings_window: Option<WindowHandle<SettingsWindow>>,
    ocr_task: Option<Task<()>>,
    translate_tasks: Vec<Task<()>>,
    copy_reset_task: Option<Task<()>>,
    toast_reset_task: Option<Task<()>>,
    toast_seq: u64,
    capture_seq: u64,
    swap_turns: f32,
    theme_turns: f32,
}

impl KipMainWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        startup_elapsed: Duration,
        config: KipConfig,
        config_warning: Option<String>,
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
            config_warning,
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
    pub fn new_for_acceptance_with_states(
        startup_elapsed: Duration,
        config: KipConfig,
        hotkeys: GlobalHotkeyManager,
        ocr_manager: OcrManager,
        updater: UpdateManager,
        tray: SystemTrayRuntime,
        initial_text: String,
        fixture_results: Vec<EngineResult>,
        show_history: bool,
        history_entries: Vec<crate::config::HistoryEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::new_inner(
            startup_elapsed,
            config,
            None,
            hotkeys,
            ocr_manager,
            updater,
            tray,
            false,
            Some((initial_text, fixture_results)),
            window,
            cx,
        );
        view.show_history = show_history;
        view.history.entries = history_entries;
        view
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
            None,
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
        config_warning: Option<String>,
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
            .unwrap_or_default();
        let input = cx.new(|cx| {
            KipTextInput::new(
                "输入或粘贴文字/图片（Enter 翻译 · Shift+Enter 换行），或拖入图片 / 按截图热键识别…",
                initial_text.clone(),
                theme_mode,
                cx,
            )
            .with_multiline(78.0, 160.0)
        });

        cx.subscribe_in(
            &input,
            window,
            |this, _input, event, window, cx| match event {
                TextInputEvent::Submit(text) => {
                    this.run_translation(text.clone(), cx);
                }
                TextInputEvent::Changed => {
                    cx.notify();
                }
                TextInputEvent::PasteImage => {
                    this.ocr_from_clipboard_image(window, cx);
                }
            },
        )
        .detach();

        let focus_handle = cx.focus_handle();

        let is_acceptance = acceptance_fixture.is_some();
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
                        if let UpdateState::UpToDate { checked_at, .. } = &next_state {
                            view.config.update.last_checked_epoch = *checked_at;
                        } else if matches!(&next_state, UpdateState::Available(_)) {
                            view.config.update.last_checked_epoch = updater::now_epoch_secs();
                        }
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
                let notice = cx
                    .background_executor()
                    .spawn(async { updater::cleanup_previous_update_artifacts() })
                    .await;
                if let Some(notice) = notice {
                    let _ = this.update(cx, |view, cx| {
                        match notice {
                            updater::PostUpdateNotice::Updated(ver) => {
                                view.show_toast(format!("Kip 已成功更新至 v{ver}"), cx);
                            }
                            updater::PostUpdateNotice::RolledBack(err) => {
                                view.capture_error =
                                    Some(format!("上次内置更新失败并已自动回滚：{err}"));
                            }
                        }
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

        // Intercept Alt+F4 / taskbar close so `minimize_to_tray` and bounds persistence are honored.
        if !is_acceptance {
            let self_weak = cx.entity().downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                let mut should_close = true;
                let _ = self_weak.update(cx, |view, cx| {
                    view.save_current_window_bounds(window, cx);
                    platform::stop_speaking();
                    if view.config.minimize_to_tray && view.main_hwnd != 0 {
                        platform::hide_window_immediately(view.main_hwnd);
                        should_close = false;
                    } else {
                        view.tray.shutdown();
                        cx.quit();
                    }
                });
                should_close
            });
        }

        let history = if is_acceptance {
            TranslationHistory::default()
        } else {
            TranslationHistory::load()
        };

        let mut this = Self {
            focus_handle,
            config,
            hotkeys,
            ocr_manager,
            updater,
            update_state: initial_update_state,
            tray,
            live_backdrop: enable_background_update && platform::supports_smooth_glass_backdrop(),
            pinned: false,
            main_hwnd: 0,
            source_lang: Language::Auto,
            target_lang: Language::Chinese,
            input,
            results: preset_results,
            copied_engine_id: None,
            history,
            show_history: false,
            capture_preview: None,
            capture_error: config_warning,
            toast_message: None,
            startup_ms: startup_elapsed.as_secs_f64() * 1000.0,
            settings_window: None,
            ocr_task: None,
            translate_tasks: vec![],
            copy_reset_task: None,
            toast_reset_task: None,
            toast_seq: 0,
            capture_seq: 0,
            swap_turns: 0.0,
            theme_turns: 0.0,
        };
        if should_live_translate {
            this.run_translation(initial_text, cx);
        }
        this
    }

    fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        self.toast_message = Some(msg.into());
        self.toast_reset_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2800))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.toast_seq == seq {
                    view.toast_message = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_hwnd_if_needed();
        window.focus(&self.input.focus_handle(cx), cx);
    }

    pub fn capture_hwnd_if_needed(&mut self) {
        if self.main_hwnd == 0 {
            let h = platform::own_window_handle();
            if h != 0 {
                self.main_hwnd = h;
                platform::apply_app_window_icon(h);
                platform::apply_glass_window_chrome(h, self.config.dark_mode);
            }
        }
    }

    fn sync_settings_window_config(&mut self, cx: &mut Context<Self>) {
        if let Some(existing) = self.settings_window {
            let cfg_clone = self.config.clone();
            if existing
                .update(cx, |view, _, cx| {
                    view.sync_external_config(cfg_clone, cx);
                })
                .is_err()
            {
                self.settings_window = None;
            }
        }
    }

    fn save_current_window_bounds(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.capture_hwnd_if_needed();
        let scale = window.scale_factor().max(1.0);
        if let Some(bounds) = platform::get_window_bounds_logical(self.main_hwnd, scale) {
            self.config.window_bounds = Some(bounds);
            let _ = KipConfig::update_on_disk(|c| {
                c.window_bounds = Some(bounds);
            });
            self.sync_settings_window_config(cx);
        }
    }

    pub fn apply_updated_config(&mut self, new_config: KipConfig, cx: &mut Context<Self>) {
        let mode = new_config.theme_mode();
        self.tray.update_hotkeys(new_config.hotkeys.clone());
        self.config = new_config;
        if self.live_backdrop {
            platform::apply_glass_chrome_to_all_own_windows(self.config.dark_mode);
        }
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
            TrayEvent::ShowWindow => {
                if self.main_hwnd != 0 {
                    platform::show_window(self.main_hwnd);
                }
                window.activate_window();
                self.focus_input(window, cx);
            }
            TrayEvent::ScreenshotOcr => {
                self.handle_global_hotkey(HotkeyAction::ScreenshotOcr, window, cx);
            }
            TrayEvent::SelectionTranslate => {
                self.handle_global_hotkey(HotkeyAction::SelectionTranslate, window, cx);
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
            HotkeyAction::SelectionTranslate => {
                self.trigger_selection_translate(window, cx);
            }
            HotkeyAction::ToggleWindow => {
                if self.main_hwnd != 0 && platform::is_window_visible(self.main_hwnd) {
                    self.save_current_window_bounds(window, cx);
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
                if let Some(clip) = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .filter(|s| !s.trim().is_empty())
                {
                    let trimmed = self.prepare_incoming_text(&clip);
                    if !trimmed.is_empty() {
                        self.input
                            .update(cx, |i, cx| i.set_text(trimmed.clone(), window, cx));
                        self.run_translation(trimmed, cx);
                    }
                } else {
                    // Clipboard may hold a screenshot or copied image file — fall back to image OCR!
                    self.ocr_from_clipboard_image(window, cx);
                }
                self.focus_input(window, cx);
            }
            HotkeyAction::TogglePin => {
                self.toggle_pin(&TogglePin, window, cx);
            }
        }
    }

    fn prepare_incoming_text(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if self.config.smart_join_lines {
            smart_join_broken_lines(trimmed)
        } else {
            trimmed.to_string()
        }
    }

    fn trigger_selection_translate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let win_handle = window.window_handle();
        let main_hwnd = self.main_hwnd;
        cx.spawn(async move |this, cx| {
            let captured = cx
                .background_executor()
                .spawn(async move { platform::capture_selected_text() })
                .await;

            let Some((text, prev_clip)) = captured else {
                cx.update(|cx| {
                    let _ = win_handle.update(cx, |_, win, cx| {
                        if main_hwnd != 0 {
                            platform::show_window(main_hwnd);
                        }
                        win.activate_window();
                        let _ = this.update(cx, |view, cx| {
                            view.show_toast("未抓取到选中文本，可直接粘贴或截图识别", cx);
                        });
                    });
                });
                return;
            };

            cx.update(|cx| {
                let _ = win_handle.update(cx, |_, win, cx| {
                    if main_hwnd != 0 {
                        platform::show_window(main_hwnd);
                    }
                    win.activate_window();
                    let _ = this.update(cx, |view, cx| {
                        let prepared = view.prepare_incoming_text(&text);
                        view.input
                            .update(cx, |i, cx| i.set_text(prepared.clone(), win, cx));
                        view.run_translation(prepared, cx);
                        view.focus_input(win, cx);
                    });
                });
            });

            // Restore user's original clipboard shortly after reading so we stay polite.
            if let Some(prev) = prev_clip {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                cx.background_executor()
                    .spawn(async move {
                        platform::restore_clipboard_text(&prev);
                    })
                    .await;
            }
        })
        .detach();
    }

    fn ocr_from_clipboard_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let win_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let img_opt = cx
                .background_executor()
                .spawn(async { platform::read_clipboard_image() })
                .await;
            cx.update(|cx| {
                let _ = win_handle.update(cx, |_, win, cx| {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(screen) = img_opt {
                            view.run_ocr_on_screen(screen, win, cx);
                        } else {
                            view.show_toast("剪贴板中未检测到图片", cx);
                        }
                    });
                });
            });
        })
        .detach();
    }

    fn on_drop_external_paths(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let image_path = paths.paths().iter().find(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .is_some_and(|ext| matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp"))
        });

        let Some(path) = image_path.cloned() else {
            self.capture_error = Some("仅支持拖入 PNG / JPG / BMP / WebP 图片进行 OCR 识别".into());
            cx.notify();
            return;
        };

        let win_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { platform::load_image_file_as_screen(&path) })
                .await;
            cx.update(|cx| {
                let _ = win_handle.update(cx, |_, win, cx| {
                    let _ = this.update(cx, |view, cx| match loaded {
                        Ok(screen) => view.run_ocr_on_screen(screen, win, cx),
                        Err(err) => {
                            view.capture_error = Some(format!("加载拖入图片失败：{err:#}"));
                            cx.notify();
                        }
                    });
                });
            });
        })
        .detach();
    }

    fn run_ocr_on_screen(
        &mut self,
        screen: CapturedScreen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_error = None;
        self.toast_message = None;
        let payload = CapturePayload {
            screen_capture_elapsed: screen.capture_elapsed,
            cropped: screen,
        };
        self.apply_capture_result(payload, window, cx);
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
                    view.focus_tab(tab, check_updates_now, win, cx);
                    win.activate_window();
                    win.focus(&view.focus_handle(cx), cx);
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
                window_background: platform::interactive_window_background(),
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
                        platform::supports_smooth_glass_backdrop(),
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

        let dark_for_settings = self.config.dark_mode;
        cx.spawn(async move |this, cx| {
            if let Ok(settings_handle) = opening.await {
                let _ = this.update(cx, |view, cx| {
                    view.settings_window = Some(settings_handle);
                    cx.notify();
                });
                cx.update(|cx| {
                    let _ = settings_handle.update(cx, |view, win, cx| {
                        win.activate_window();
                        win.focus(&view.focus_handle(cx), cx);
                    });
                });
                platform::apply_glass_chrome_to_all_own_windows(dark_for_settings);
            }
        })
        .detach();
    }

    fn toggle_theme(&mut self, _: &ToggleTheme, _window: &mut Window, cx: &mut Context<Self>) {
        let dark = !self.config.dark_mode;
        self.config.dark_mode = dark;
        self.theme_turns += 1.0;
        if self.live_backdrop {
            platform::apply_glass_chrome_to_all_own_windows(dark);
        }
        let _ = KipConfig::update_on_disk(|c| {
            c.dark_mode = dark;
        });
        let mode = self.config.theme_mode();
        self.input
            .update(cx, |input, cx| input.set_theme_mode(mode, cx));
        self.sync_settings_window_config(cx);
        cx.notify();
    }

    fn toggle_pin(&mut self, _: &TogglePin, _window: &mut Window, cx: &mut Context<Self>) {
        self.capture_hwnd_if_needed();
        self.pinned = !self.pinned;
        platform::set_window_topmost(self.main_hwnd, self.pinned);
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

    fn dismiss_window(&mut self, _: &DismissWindow, window: &mut Window, cx: &mut Context<Self>) {
        let ime_composing = self.input.read(cx).is_composing_ime();
        match resolve_main_escape(ime_composing, self.show_history) {
            MainEscapeOutcome::IgnoreForIme => {}
            MainEscapeOutcome::CloseHistory => {
                self.show_history = false;
                cx.notify();
            }
            MainEscapeOutcome::CloseOrHideWindow => {
                self.handle_close_button(window, cx);
            }
        }
    }

    fn handle_close_button(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_current_window_bounds(window, cx);
        platform::stop_speaking();
        if self.config.minimize_to_tray && self.main_hwnd != 0 {
            platform::hide_window_immediately(self.main_hwnd);
        } else {
            self.quit_app(&QuitApp, window, cx);
        }
    }

    fn quit_app(&mut self, _: &QuitApp, window: &mut Window, cx: &mut Context<Self>) {
        self.save_current_window_bounds(window, cx);
        platform::stop_speaking();
        self.tray.shutdown();
        cx.quit();
    }

    fn swap_languages(&mut self, cx: &mut Context<Self>) {
        self.swap_turns += 1.0;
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

            let target_lang_label = target.label().to_string();
            let source_for_history = trimmed.clone();
            let task = cx.spawn(async move |this, cx| {
                let mut stream_buf = String::new();
                while let Ok(msg) = rx.recv().await {
                    let elapsed = start.elapsed().as_millis() as u64;
                    let keep = this
                        .update(cx, |view, cx| {
                            let mut finished_summary: Option<String> = None;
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

                                        let summary = if !target_card.body.is_empty() {
                                            target_card.body.clone()
                                        } else {
                                            target_card
                                                .dict_entries
                                                .iter()
                                                .map(|e| format!("{} {}", e.pos, e.meaning))
                                                .collect::<Vec<_>>()
                                                .join("；")
                                        };
                                        if !summary.trim().is_empty() {
                                            finished_summary = Some(summary);
                                        }
                                    }
                                    Err(Err(err)) => {
                                        target_card.is_loading = false;
                                        target_card.latency_ms = elapsed;
                                        target_card.error = Some(err);
                                    }
                                }
                            }
                            if let Some(sum) = finished_summary {
                                view.record_history_entry(
                                    &source_for_history,
                                    &sum,
                                    &target_lang_label,
                                );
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

    fn retry_single_engine(&mut self, svc_id: String, cx: &mut Context<Self>) {
        let trimmed = self.input.read(cx).text().trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let Some(svc) = self
            .config
            .translation
            .services
            .iter()
            .find(|s| s.id == svc_id)
            .cloned()
        else {
            return;
        };

        if let Some(card) = self.results.iter_mut().find(|c| c.id == svc_id) {
            card.is_loading = true;
            card.error = None;
            card.body.clear();
            card.phonetic = None;
            card.dict_entries.clear();
            card.example = None;
        }
        cx.notify();

        let source = self.source_lang;
        let target = self.target_lang;
        let (tx, rx) =
            async_channel::unbounded::<Result<Option<String>, Result<ServiceOutput, String>>>();
        let start = Instant::now();
        let input_text = trimmed.clone();

        cx.background_executor()
            .spawn(async move {
                let res = translator::execute_service(&svc, &input_text, source, target, |delta| {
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

        let target_lang_label = target.label().to_string();
        let task = cx.spawn(async move |this, cx| {
            let mut stream_buf = String::new();
            while let Ok(msg) = rx.recv().await {
                let elapsed = start.elapsed().as_millis() as u64;
                let keep = this
                    .update(cx, |view, cx| {
                        let mut finished_summary: Option<String> = None;
                        if let Some(target_card) = view.results.iter_mut().find(|c| c.id == svc_id)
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
                                    if !target_card.body.is_empty() {
                                        finished_summary = Some(target_card.body.clone());
                                    }
                                }
                                Err(Err(err)) => {
                                    target_card.is_loading = false;
                                    target_card.latency_ms = elapsed;
                                    target_card.error = Some(err);
                                }
                            }
                        }
                        if let Some(sum) = finished_summary {
                            view.record_history_entry(&trimmed, &sum, &target_lang_label);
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

    fn record_history_entry(&mut self, source: &str, summary: &str, target_lang_label: &str) {
        self.history.record(source, summary, target_lang_label);
        let src = source.to_string();
        let sum = summary.to_string();
        let lang = target_lang_label.to_string();
        std::thread::spawn(move || {
            let _ = TranslationHistory::record_and_save_on_disk(&src, &sum, &lang);
        });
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
        let main_entity = cx.entity();
        let main_window_handle = window.window_handle();
        let ocr_mgr_for_silent = self.ocr_manager.clone();
        let cfg_for_silent = self.config.clone();
        let tray_for_silent = self.tray.clone();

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

            let screen = match platform::capture_active_monitor() {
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

            let mon_scale = screen.scale_factor.max(1.0);
            let logical_x = (screen.origin_x as f32) / mon_scale;
            let logical_y = (screen.origin_y as f32) / mon_scale;
            let logical_w = (screen.width as f32) / mon_scale;
            let logical_h = (screen.height as f32) / mon_scale;
            let overlay_bounds = Bounds::new(
                point(px(logical_x), px(logical_y)),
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
                    move |overlay_win, cx| {
                        cx.new(move |cx| {
                            CaptureOverlay::new(
                                screen,
                                render_image,
                                Box::new(move |payload: Option<CapturePayload>, cx: &mut App| {
                                    if silent_copy_only {
                                        if let Some(payload) = payload {
                                            // Run silent OCR asynchronously off the UI thread!
                                            let ocr_mgr = ocr_mgr_for_silent.clone();
                                            let cfg = cfg_for_silent.clone();
                                            let tray = tray_for_silent.clone();
                                            let main_ent = main_entity.clone();
                                            cx.spawn(async move |cx| {
                                                let smart_join = cfg.smart_join_lines;
                                                let cropped = payload.cropped.clone();
                                                let ocr = cx
                                                    .background_executor()
                                                    .spawn(async move {
                                                        ocr_mgr.recognize(&cropped, &cfg)
                                                    })
                                                    .await;

                                                let recognized = if smart_join {
                                                    smart_join_broken_lines(&ocr.text)
                                                } else {
                                                    ocr.text.clone()
                                                };

                                                cx.update(|cx| {
                                                    if !recognized.is_empty() {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                recognized.clone(),
                                                            ),
                                                        );
                                                    }
                                                    if !was_visible {
                                                        if recognized.is_empty() {
                                                            tray.show_notification(
                                                                "Kip 静默 OCR",
                                                                "选区中未检测到文字",
                                                            );
                                                        } else {
                                                            let preview: String = recognized
                                                                .replace('\n', " ")
                                                                .chars()
                                                                .take(60)
                                                                .collect();
                                                            tray.show_notification(
                                                                &format!(
                                                                    "Kip 已复制 {} 字 ({:.0}ms)",
                                                                    recognized.chars().count(),
                                                                    ocr.elapsed.as_secs_f64()
                                                                        * 1000.0
                                                                ),
                                                                &preview,
                                                            );
                                                        }
                                                    } else {
                                                        platform::show_window(main_hwnd);
                                                        let _ = main_window_handle.update(
                                                            cx,
                                                            |_, main_win, cx| {
                                                                main_ent.update(cx, |view, cx| {
                                                                    view.toast_message = Some(
                                                                        if recognized.is_empty() {
                                                                            "静默 OCR 未检测到文字"
                                                                                .into()
                                                                        } else {
                                                                            format!(
                                                                                "✓ 静默 OCR 完成并已复制（{} 字 · {:.0}ms）",
                                                                                recognized.chars().count(),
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
                                                });
                                            })
                                            .detach();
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
                                overlay_win,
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
            self.capture_seq = self.capture_seq.wrapping_add(1);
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
            self.capture_seq = self.capture_seq.wrapping_add(1);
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
            let recognized = self.prepare_incoming_text(&ocr.text);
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
        let mode = self.config.theme_mode();
        let is_dark = mode == ThemeMode::Dark;
        let capture_shortcut = self
            .config
            .hotkeys
            .get(HotkeyAction::ScreenshotOcr)
            .map(|b| b.compact())
            .unwrap_or_default();
        let pin_shortcut = self
            .config
            .hotkeys
            .get(HotkeyAction::TogglePin)
            .map(|b| format!(" ({})", b.compact()))
            .unwrap_or_default();
        let has_update_dot = self
            .update_state
            .has_actionable_update(self.config.update.skipped_version.as_deref());
        let pin_active = self.pinned;
        let hist_active = self.show_history;
        let pin_color = if pin_active {
            p.accent_text
        } else {
            p.text_secondary
        };
        let theme_icon_color = p.text_secondary;
        let theme_turns = self.theme_turns;

        div()
            .id("kip-titlebar")
            .h(px(50.0))
            .w_full()
            .px(px(13.0))
            .bg(p.header_gradient())
            .border_b_1()
            .border_color(p.divider)
            .shadow(p.header_shadows())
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
                    .gap(px(9.0))
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_e, window, _| {
                        window.start_window_move();
                    })
                    .child(
                        div()
                            .w(px(25.0))
                            .h(px(25.0))
                            .flex_none()
                            .rounded(px(9.0))
                            .bg(p.brand_mark_bg())
                            .border_1()
                            .border_color(rgba(0xffffff5c))
                            .shadow(vec![
                                BoxShadow::new(px(0.0), px(1.5), rgba(0xffffff75).into()).inset(),
                                BoxShadow::new(px(0.0), px(-1.0), rgba(0xbae6fd40).into()).inset(),
                                BoxShadow::new(px(0.0), px(3.0), p.accent_glow)
                                    .blur_radius(px(10.0)),
                            ])
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.0))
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
                    .gap(px(6.5))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    // Primary focal action: Screenshot OCR liquid glass capsule
                    .child(
                        div()
                            .id("btn-capture")
                            .h(px(29.0))
                            .flex()
                            .items_center()
                            .gap(px(5.5))
                            .pl(px(10.0))
                            .pr(px(6.0))
                            .rounded(px(999.0))
                            .bg(p.accent_soft)
                            .border_1()
                            .border_color(p.accent_border)
                            .shadow(vec![
                                BoxShadow::new(px(0.0), px(1.0), p.specular_top).inset(),
                                BoxShadow::new(px(0.0), px(2.0), p.accent_glow)
                                    .blur_radius(px(10.0))
                                    .spread_radius(px(-3.0)),
                            ])
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent_text)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.9))
                            .active(|s| s.opacity(0.78))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_screenshot(&TriggerScreenshot, window, cx);
                            }))
                            .child(icon(IconKind::Crop, 13.5, p.accent_text))
                            .child("截图")
                            .when(!capture_shortcut.is_empty(), |el| {
                                el.child(
                                    div()
                                        .h(px(18.0))
                                        .px(px(6.5))
                                        .rounded(px(999.0))
                                        .bg(p.keycap_bg)
                                        .border_1()
                                        .border_color(p.keycap_border)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .font_family("Consolas")
                                        .text_size(px(9.5))
                                        .text_color(p.text_secondary)
                                        .child(capture_shortcut),
                                )
                            }),
                    )
                    // Recessed liquid glass utility capsule: History, Pin, Theme, Settings
                    .child(
                        div()
                            .h(px(30.0))
                            .px(px(3.5))
                            .rounded(px(999.0))
                            .bg(p.surface_recessed)
                            .border_1()
                            .border_color(p.divider)
                            .shadow(p.recessed_shadows())
                            .flex()
                            .items_center()
                            .gap(px(2.5))
                            .child(
                                div()
                                    .id("btn-history")
                                    .w(px(23.0))
                                    .h(px(23.0))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(if hist_active {
                                        p.accent_soft
                                    } else {
                                        transparent_black()
                                    })
                                    .border_1()
                                    .border_color(if hist_active {
                                        p.accent_border
                                    } else {
                                        transparent_black()
                                    })
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.surface_hover))
                                    .active(|s| s.bg(p.surface_active))
                                    .tooltip(kip_tooltip("翻译历史", mode))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_history = !this.show_history;
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        IconKind::History,
                                        13.5,
                                        if hist_active {
                                            p.accent_text
                                        } else {
                                            p.text_secondary
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("btn-pin")
                                    .w(px(23.0))
                                    .h(px(23.0))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(if pin_active {
                                        p.accent_soft
                                    } else {
                                        transparent_black()
                                    })
                                    .border_1()
                                    .border_color(if pin_active {
                                        p.accent_border
                                    } else {
                                        transparent_black()
                                    })
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.surface_hover))
                                    .active(|s| s.bg(p.surface_active))
                                    .tooltip(kip_tooltip(
                                        if pin_active {
                                            format!("取消置顶{pin_shortcut}")
                                        } else {
                                            format!("置顶窗口{pin_shortcut}")
                                        },
                                        mode,
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_pin(&TogglePin, window, cx);
                                    }))
                                    .child(div().with_spring(
                                        "pin-tilt-spring",
                                        SpringAnimation::new(SPRING_SNAPPY).to(pin_active),
                                        move |el, phase| {
                                            let angle = phase.0 * -0.58;
                                            el.child(icon_rotated(
                                                IconKind::Pin,
                                                13.5,
                                                pin_color,
                                                angle,
                                            ))
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("btn-theme")
                                    .w(px(23.0))
                                    .h(px(23.0))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.surface_hover))
                                    .active(|s| s.bg(p.surface_active))
                                    .tooltip(kip_tooltip(
                                        if is_dark {
                                            "切换浅色主题 (Ctrl+Shift+T)"
                                        } else {
                                            "切换深色主题 (Ctrl+Shift+T)"
                                        },
                                        mode,
                                    ))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_theme(&ToggleTheme, window, cx);
                                    }))
                                    .child(div().with_spring(
                                        "theme-spin-spring",
                                        SpringAnimation::new(SPRING_SNAPPY).to(theme_turns),
                                        move |el, turns| {
                                            // Full 360° turn per toggle so Moon and Sun ALWAYS settle upright!
                                            el.child(icon_rotated(
                                                if is_dark {
                                                    IconKind::Sun
                                                } else {
                                                    IconKind::Moon
                                                },
                                                13.5,
                                                theme_icon_color,
                                                turns * 2.0 * PI,
                                            ))
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("btn-settings")
                                    .relative()
                                    .w(px(23.0))
                                    .h(px(23.0))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.surface_hover))
                                    .active(|s| s.bg(p.surface_active))
                                    .tooltip(kip_tooltip("偏好设置 (Ctrl+,)", mode))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_settings(&OpenSettings, window, cx);
                                    }))
                                    .child(icon(IconKind::Settings, 13.5, p.text_secondary))
                                    .when(has_update_dot, |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .top(px(2.5))
                                                .right(px(2.5))
                                                .w(px(5.5))
                                                .h(px(5.5))
                                                .rounded(px(999.0))
                                                .bg(p.accent)
                                                .with_animation(
                                                    "update-dot-pulse",
                                                    pulse_animation(1400),
                                                    |d, v| d.opacity(v),
                                                ),
                                        )
                                    }),
                            ),
                    )
                    // Circular glass close / hide-to-tray icon button
                    .child(
                        div()
                            .id("btn-close")
                            .w(px(27.0))
                            .h(px(27.0))
                            .rounded(px(999.0))
                            .bg(p.glass_pill_bg())
                            .border_1()
                            .border_color(p.pill_border)
                            .shadow(p.glass_pill_shadows())
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.danger_soft).border_color(p.danger_border))
                            .active(|s| s.opacity(0.75))
                            .tooltip(kip_tooltip(
                                if self.config.minimize_to_tray {
                                    "最小化到托盘 (Esc)"
                                } else {
                                    "关闭窗口 (Esc)"
                                },
                                mode,
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.handle_close_button(window, cx);
                            }))
                            .child(icon(IconKind::Close, 13.0, p.text_muted)),
                    ),
            )
    }

    fn render_source_card(
        &self,
        p: &KipPalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let current_text = self.input.read(cx).text().to_string();
        let char_count = current_text.chars().count();
        let speak_source_text = current_text.clone();
        let join_active = self.config.smart_join_lines;
        let is_focused = self.input.focus_handle(cx).is_focused(window);

        let mut card = div()
            .w_full()
            .flex_none()
            .rounded(px(16.0))
            .bg(p.card_bg())
            .border_1()
            .border_color(if is_focused {
                p.accent_border
            } else {
                p.surface_border
            })
            .shadow(if is_focused {
                p.focus_ring_shadows()
            } else {
                p.card_shadows()
            })
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(9.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.5))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if is_focused {
                                        p.accent_text
                                    } else {
                                        p.text_muted
                                    })
                                    .child("原文"),
                            )
                            .child(
                                div()
                                    .id("btn-paste-image-ocr")
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .px(px(8.5))
                                    .py(px(2.5))
                                    .rounded(px(999.0))
                                    .bg(p.glass_pill_bg())
                                    .border_1()
                                    .border_color(p.pill_border)
                                    .shadow(p.glass_pill_shadows())
                                    .text_size(px(10.5))
                                    .text_color(p.text_secondary)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| {
                                        s.bg(p.surface_hover)
                                            .border_color(p.surface_border_strong)
                                            .text_color(p.text_primary)
                                    })
                                    .active(|s| s.bg(p.surface_active))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.ocr_from_clipboard_image(window, cx);
                                    }))
                                    .child(icon(IconKind::Image, 11.5, p.text_secondary))
                                    .child("贴图"),
                            )
                            .child(
                                div()
                                    .id("btn-toggle-join-lines")
                                    .flex()
                                    .items_center()
                                    .gap(px(3.5))
                                    .px(px(8.5))
                                    .py(px(2.5))
                                    .rounded(px(999.0))
                                    .bg(if join_active {
                                        p.accent_soft.into()
                                    } else {
                                        p.glass_pill_bg()
                                    })
                                    .border_1()
                                    .border_color(if join_active {
                                        p.accent_border
                                    } else {
                                        p.pill_border
                                    })
                                    .shadow(p.glass_pill_shadows())
                                    .text_size(px(10.5))
                                    .text_color(if join_active {
                                        p.accent_text
                                    } else {
                                        p.text_secondary
                                    })
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.surface_hover))
                                    .active(|s| s.bg(p.surface_active))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let next = !this.config.smart_join_lines;
                                        this.config.smart_join_lines = next;
                                        let _ = KipConfig::update_on_disk(|c| {
                                            c.smart_join_lines = next;
                                        });
                                        this.sync_settings_window_config(cx);
                                        if next {
                                            let raw = this.input.read(cx).text().to_string();
                                            let joined = smart_join_broken_lines(&raw);
                                            if joined != raw && !joined.trim().is_empty() {
                                                this.input.update(cx, |i, cx| {
                                                    i.set_text(joined.clone(), window, cx)
                                                });
                                                this.run_translation(joined, cx);
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        IconKind::MergeLines,
                                        11.5,
                                        if join_active {
                                            p.accent_text
                                        } else {
                                            p.text_secondary
                                        },
                                    ))
                                    .child(if join_active { "合行开" } else { "合行" }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when(char_count > 0, |el| {
                                el.child(
                                    div()
                                        .id("btn-speak-source")
                                        .flex()
                                        .items_center()
                                        .gap(px(3.5))
                                        .px(px(8.0))
                                        .py(px(2.5))
                                        .rounded(px(999.0))
                                        .bg(p.glass_pill_bg())
                                        .border_1()
                                        .border_color(p.pill_border)
                                        .shadow(p.glass_pill_shadows())
                                        .text_size(px(10.5))
                                        .text_color(p.text_secondary)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.bg(p.surface_hover).text_color(p.text_primary))
                                        .active(|s| s.bg(p.surface_active))
                                        .on_click(move |_, _, _| {
                                            platform::speak_text(&speak_source_text);
                                        })
                                        .child(icon(IconKind::Volume, 11.5, p.text_secondary))
                                        .child("朗读"),
                                )
                            })
                            .child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(999.0))
                                    .bg(p.surface_recessed)
                                    .border_1()
                                    .border_color(p.divider)
                                    .font_family("Consolas")
                                    .text_size(px(10.5))
                                    .text_color(p.text_muted)
                                    .child(format!("{char_count} 字")),
                            )
                            .when(char_count > 0 || self.capture_preview.is_some(), |el| {
                                el.child(
                                    div()
                                        .id("btn-clear-input")
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(999.0))
                                        .bg(p.glass_pill_bg())
                                        .border_1()
                                        .border_color(p.pill_border)
                                        .shadow(p.glass_pill_shadows())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| {
                                            s.bg(p.danger_soft).border_color(p.danger_border)
                                        })
                                        .active(|s| s.opacity(0.75))
                                        .tooltip(kip_tooltip("清空原文", p.mode))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_input(&ClearInput, window, cx);
                                        }))
                                        .child(icon(IconKind::Trash, 11.5, p.text_muted)),
                                )
                            }),
                    ),
            )
            // Carved concave crystal input well (vertical padding lives inside KipTextInput's scroll child)
            .child(
                div()
                    .w_full()
                    .rounded(px(12.0))
                    .bg(p.surface_recessed)
                    .border_1()
                    .border_color(if is_focused {
                        p.accent_border
                    } else {
                        p.divider
                    })
                    .shadow(p.recessed_shadows())
                    .px(px(10.5))
                    .child(self.input.clone()),
            );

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
                    .mt(px(1.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(p.divider)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(90.0))
                            .h(px(52.0))
                            .flex_none()
                            .rounded(px(7.5))
                            .overflow_hidden()
                            .border_1()
                            .border_color(p.surface_border_strong)
                            .bg(rgba(0x00000044))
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
                                            p.accent_text
                                        } else {
                                            p.warning
                                        },
                                    ))
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(px(10.0))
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
                    )
                    .with_spring(
                        SharedString::from(format!("capture-preview-reveal-{}", self.capture_seq)),
                        SpringAnimation::new(SPRING_GENTLE)
                            .to(1.0_f32)
                            .from(0.0_f32),
                        |el, phase| el.opacity(phase.clamp(0.0, 1.0)),
                    ),
            );
        }

        if let Some(toast) = self.toast_message.as_ref() {
            card = card.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(10.0))
                    .bg(p.success_soft)
                    .border_1()
                    .border_color(p.success_border)
                    .text_size(px(11.5))
                    .text_color(p.success)
                    .child(toast.clone())
                    .with_spring(
                        SharedString::from(format!("toast-reveal-{}", self.toast_seq)),
                        SpringAnimation::new(SPRING_GENTLE)
                            .to(1.0_f32)
                            .from(0.0_f32),
                        |el, phase| el.opacity(phase.clamp(0.0, 1.0)),
                    ),
            );
        }

        if let Some(err) = self.capture_error.as_ref() {
            card = card.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(10.0))
                    .bg(p.danger_soft)
                    .border_1()
                    .border_color(p.danger_border)
                    .text_size(px(11.5))
                    .text_color(p.danger)
                    .child(err.clone()),
            );
        }

        card
    }

    fn render_metric_pill(&self, text: String, bg: Hsla, fg: Hsla) -> impl IntoElement + use<> {
        div()
            .px(px(7.5))
            .py(px(1.5))
            .rounded(px(999.0))
            .bg(bg)
            .font_family("Consolas")
            .text_size(px(10.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .child(text)
    }

    fn render_language_bar(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let swap_turns = self.swap_turns;
        let swap_color = p.text_secondary;

        div()
            .w_full()
            .flex_none()
            .px(px(8.5))
            .py(px(6.5))
            .rounded(px(16.0))
            .bg(p.card_bg())
            .border_1()
            .border_color(p.surface_border)
            .shadow(p.card_shadows())
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .p(px(3.0))
                    .rounded(px(999.0))
                    .bg(p.surface_recessed)
                    .border_1()
                    .border_color(p.divider)
                    .shadow(p.recessed_shadows())
                    .child(
                        div()
                            .id("lang-source")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(10.5))
                            .py(px(4.5))
                            .rounded(px(999.0))
                            .bg(p.glass_pill_bg())
                            .border_1()
                            .border_color(p.pill_border)
                            .shadow(p.glass_pill_shadows())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover).border_color(p.surface_border_strong))
                            .active(|s| s.bg(p.surface_active))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.source_lang = this.source_lang.next_source();
                                cx.notify();
                            }))
                            .child(self.source_lang.label())
                            .child(icon(IconKind::ChevronDown, 10.5, p.text_muted)),
                    )
                    .child(
                        div()
                            .id("lang-swap")
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(999.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .active(|s| s.bg(p.surface_active))
                            .tooltip(kip_tooltip("交换源语言与目标语言", p.mode))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.swap_languages(cx);
                            }))
                            .child(div().with_spring(
                                "lang-swap-spin",
                                SpringAnimation::new(SPRING_SNAPPY).to(swap_turns),
                                move |el, turns| {
                                    el.child(icon_rotated(
                                        IconKind::Swap,
                                        13.0,
                                        swap_color,
                                        turns * PI,
                                    ))
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("lang-target")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(10.5))
                            .py(px(4.5))
                            .rounded(px(999.0))
                            .bg(p.glass_pill_bg())
                            .border_1()
                            .border_color(p.pill_border)
                            .shadow(p.glass_pill_shadows())
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover).border_color(p.surface_border_strong))
                            .active(|s| s.bg(p.surface_active))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.target_lang = this.target_lang.next_target();
                                let text = this.input.read(cx).text().to_string();
                                this.run_translation(text, cx);
                            }))
                            .child(self.target_lang.label())
                            .child(icon(IconKind::ChevronDown, 10.5, p.text_muted)),
                    ),
            )
            .child(
                div()
                    .id("btn-translate")
                    .flex()
                    .items_center()
                    .gap(px(5.5))
                    .px(px(15.0))
                    .py(px(6.5))
                    .rounded(px(999.0))
                    .bg(p.accent_button_bg())
                    .border_1()
                    .border_color(rgba(0xffffff4c))
                    .shadow(p.accent_button_shadows())
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgba(0xffffffff))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.opacity(0.92))
                    .active(|s| s.opacity(0.8))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let text = this.input.read(cx).text().to_string();
                        this.run_translation(text, cx);
                    }))
                    .child("翻译")
                    .child(icon(IconKind::Translate, 12.5, rgba(0xffffffff).into())),
            )
    }

    /// Estimate natural card body height so expand/collapse springs track real content height
    /// with zero empty-box dead zone.
    fn estimate_engine_body_height(engine: &EngineResult) -> f32 {
        let mut h = 24.0_f32; // top + bottom padding
        if engine.error.is_some() {
            h += 44.0;
        }
        if engine.phonetic.is_some() {
            h += 32.0;
        }
        if engine.is_loading && engine.body.is_empty() && engine.dict_entries.is_empty() {
            h += 34.0;
        }
        if !engine.body.is_empty() {
            let approx_lines: usize = engine
                .body
                .lines()
                .map(|l| (l.chars().count() / 28).max(1))
                .sum();
            h += (approx_lines as f32) * 22.0;
        }
        if !engine.dict_entries.is_empty() {
            h += (engine.dict_entries.len() as f32) * 28.0;
        }
        if engine.example.is_some() {
            h += 56.0;
        }
        h.clamp(48.0, 224.0)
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
        let engine_id_for_retry = engine_id.clone();
        let is_copied = self.copied_engine_id.as_deref() == Some(engine_id.as_str());
        let is_expanded = !engine.collapsed;
        let badge_bg = p.badge_bg(engine.accent_hue);
        let badge_border = p.badge_border(engine.accent_hue);
        let badge_fg = p.badge_fg(engine.accent_hue, self.config.theme_mode());
        let stripe_color = p.accent_stripe(engine.accent_hue);
        let chevron_color = p.text_muted;
        let divider_color = p.divider;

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
        let speak_text_body = copy_text.clone();
        let can_copy = !copy_text.trim().is_empty() && !engine.is_loading;
        let has_speakable = can_copy;
        let estimated_body_h = Self::estimate_engine_body_height(engine);

        let mut body_inner = div()
            .w_full()
            .px(px(14.0))
            .pb(px(13.0))
            .pt(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0));

        if let Some(err) = engine.error.as_ref() {
            body_inner = body_inner.child(
                div()
                    .w_full()
                    .px(px(9.0))
                    .py(px(7.0))
                    .rounded(px(7.5))
                    .bg(p.danger_soft)
                    .border_1()
                    .border_color(p.danger_border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(p.danger)
                            .child(format!("请求出错：{err}")),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("retry-{engine_id}")))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(9.0))
                            .py(px(3.0))
                            .rounded(px(999.0))
                            .bg(p.glass_pill_bg())
                            .border_1()
                            .border_color(p.pill_border)
                            .shadow(p.glass_pill_shadows())
                            .text_size(px(11.0))
                            .text_color(p.text_primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(p.surface_hover))
                            .active(|s| s.bg(p.surface_active))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.retry_single_engine(engine_id_for_retry.clone(), cx);
                            }))
                            .child(icon(IconKind::Refresh, 11.0, p.text_secondary))
                            .child("重试"),
                    ),
            );
        }

        if let Some(phonetic) = engine.phonetic.as_ref() {
            body_inner = body_inner.child(
                div()
                    .px(px(9.5))
                    .py(px(4.5))
                    .rounded(px(10.0))
                    .bg(p.surface_recessed)
                    .border_1()
                    .border_color(p.divider)
                    .shadow(p.recessed_shadows())
                    .text_size(px(12.0))
                    .text_color(p.text_secondary)
                    .child(phonetic.clone()),
            );
        }

        if engine.is_loading && engine.body.is_empty() && engine.dict_entries.is_empty() {
            // High-contrast tactile shimmer skeleton bars while waiting for first token
            body_inner = body_inner.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(gpui::relative(0.88))
                            .h(px(11.0))
                            .rounded(px(5.5))
                            .bg(p.skeleton_bg),
                    )
                    .child(
                        div()
                            .w(gpui::relative(0.64))
                            .h(px(11.0))
                            .rounded(px(5.5))
                            .bg(p.skeleton_bg),
                    )
                    .with_animation(
                        SharedString::from(format!("skel-pulse-{engine_id}")),
                        gpui::Animation::new(Duration::from_millis(1200))
                            .repeat_synced()
                            .with_easing(gpui::pulsating_between(0.55, 1.0)),
                        |el, v| el.opacity(v),
                    ),
            );
        }

        if !engine.body.is_empty() {
            body_inner = body_inner.child(
                div()
                    .w_full()
                    .text_size(px(13.5))
                    .line_height(px(22.0))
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
                            .mt(px(1.5))
                            .px(px(7.0))
                            .py(px(1.0))
                            .rounded(px(999.0))
                            .bg(badge_bg)
                            .border_1()
                            .border_color(badge_border)
                            .font_family("Consolas")
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(badge_fg)
                            .flex_none()
                            .child(entry.pos.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.0))
                            .line_height(px(20.5))
                            .text_color(p.text_primary)
                            .child(entry.meaning.clone()),
                    ),
            );
        }

        if let Some(example) = engine.example.as_ref() {
            body_inner = body_inner.child(
                div()
                    .mt(px(2.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(11.0))
                    .bg(p.surface_recessed)
                    .border_1()
                    .border_color(p.divider)
                    .shadow(p.recessed_shadows())
                    .flex()
                    .items_stretch()
                    .gap(px(8.5))
                    .child(
                        div()
                            .w(px(2.5))
                            .flex_none()
                            .rounded(px(999.0))
                            .bg(stripe_color),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .line_height(px(18.5))
                            .text_color(p.text_secondary)
                            .child(example.clone()),
                    ),
            );
        }

        let scroll_viewport = div().w_full().py(px(4.0)).child(
            div()
                .id(SharedString::from(format!("engine-scroll-{engine_id}")))
                .w_full()
                .max_h(px(216.0))
                .overflow_y_scroll()
                .child(body_inner),
        );

        let chevron_spring_id = SharedString::from(format!("chevron-spring-{engine_id}"));
        let body_spring_id = SharedString::from(format!("body-spring-{engine_id}"));

        div()
            .w_full()
            .flex_none()
            .rounded(px(16.0))
            .bg(p.card_bg())
            .border_1()
            .border_color(p.surface_border)
            .shadow(p.card_shadows())
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("engine-hdr-{engine_id}")))
                    .px(px(13.0))
                    .py(px(9.5))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(p.surface_hover))
                    .active(|s| s.bg(p.surface_active))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(item) = this.results.get_mut(index) {
                            item.collapsed = !item.collapsed;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.5))
                            // Engine identity liquid bar
                            .child(
                                div()
                                    .w(px(3.0))
                                    .h(px(16.0))
                                    .flex_none()
                                    .rounded(px(999.0))
                                    .bg(stripe_color),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(6.5))
                                    .py(px(1.5))
                                    .rounded(px(999.0))
                                    .bg(badge_bg)
                                    .border_1()
                                    .border_color(badge_border)
                                    .font_family("Consolas")
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(badge_fg)
                                    .child(engine.tag),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(engine.name.clone()),
                            )
                            .child(if engine.is_loading {
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.5))
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(999.0))
                                    .bg(p.accent_soft)
                                    .child(
                                        div()
                                            .w(px(5.5))
                                            .h(px(5.5))
                                            .rounded(px(999.0))
                                            .bg(p.accent)
                                            .with_animation(
                                                SharedString::from(format!("ld-dot-{engine_id}")),
                                                pulse_animation(950),
                                                |d, v| d.opacity(v),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(p.accent_text)
                                            .child("翻译中"),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_none()
                                    .font_family("Consolas")
                                    .text_size(px(10.5))
                                    .text_color(p.text_muted)
                                    .child(format!("{} ms", engine.latency_ms))
                                    .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .when(has_speakable, |el| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("speak-{engine_id}")))
                                        .w(px(24.0))
                                        .h(px(23.0))
                                        .rounded(px(999.0))
                                        .bg(p.glass_pill_bg())
                                        .border_1()
                                        .border_color(p.pill_border)
                                        .shadow(p.glass_pill_shadows())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.bg(p.surface_hover))
                                        .active(|s| s.bg(p.surface_active))
                                        .tooltip(kip_tooltip("朗读译文", p.mode))
                                        .on_click(move |_, _, _| {
                                            platform::speak_text(&speak_text_body);
                                        })
                                        .child(icon(IconKind::Volume, 12.0, p.text_secondary)),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("copy-{engine_id}")))
                                    .h(px(23.0))
                                    .px(px(8.5))
                                    .rounded(px(999.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .bg(if is_copied {
                                        p.success_soft.into()
                                    } else {
                                        p.glass_pill_bg()
                                    })
                                    .border_1()
                                    .border_color(if is_copied {
                                        p.success_border
                                    } else {
                                        p.pill_border
                                    })
                                    .shadow(p.glass_pill_shadows())
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_copied {
                                        p.success
                                    } else {
                                        p.text_secondary
                                    })
                                    .opacity(if can_copy { 1.0 } else { 0.4 })
                                    .cursor(if can_copy {
                                        CursorStyle::PointingHand
                                    } else {
                                        CursorStyle::Arrow
                                    })
                                    .when(can_copy, |el| {
                                        el.hover(|s| s.bg(p.surface_hover))
                                            .active(|s| s.opacity(0.78))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_engine_text(
                                                    engine_id_for_copy.clone(),
                                                    copy_text.clone(),
                                                    cx,
                                                );
                                            }))
                                    })
                                    .child(icon(
                                        if is_copied {
                                            IconKind::Check
                                        } else {
                                            IconKind::Copy
                                        },
                                        11.5,
                                        if is_copied {
                                            p.success
                                        } else {
                                            p.text_secondary
                                        },
                                    ))
                                    .child(if is_copied { "已复制" } else { "复制" }),
                            )
                            // Continuously rotating chevron synchronized with collapse spring
                            .child(
                                div()
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .with_spring(
                                        chevron_spring_id,
                                        SpringAnimation::new(SPRING_SNAPPY).to(is_expanded),
                                        move |el, phase| {
                                            let angle =
                                                (1.0 - phase.0.clamp(0.0, 1.0)) * -FRAC_PI_2;
                                            el.child(icon_rotated(
                                                IconKind::ChevronDown,
                                                12.5,
                                                chevron_color,
                                                angle,
                                            ))
                                        },
                                    ),
                            ),
                    ),
            )
            // Content-aware asymmetric spring collapse/expand with pre-shrink opacity fade veil
            .child(
                div().w_full().with_spring(
                    body_spring_id,
                    SpringAnimation::new(if is_expanded {
                        SPRING_SMOOTH
                    } else {
                        SPRING_COLLAPSE
                    })
                    .to(is_expanded),
                    move |wrapper, phase| {
                        let t = phase.0.clamp(0.0, 1.0);
                        if t <= 0.01 && !is_expanded {
                            return wrapper.h(px(0.0)).overflow_hidden();
                        }
                        // Asymmetric fade: fast pre-shrink veil on collapse; smooth reveal on expand
                        let content_opacity = if is_expanded {
                            phase.interpolate_between_clamped(0.15..=0.85, 0.0, 1.0)
                        } else {
                            phase.interpolate_between_clamped(0.45..=1.0, 0.0, 1.0)
                        };
                        if t >= 0.995 && is_expanded {
                            wrapper
                                .border_t_1()
                                .border_color(divider_color)
                                .child(scroll_viewport)
                        } else {
                            wrapper
                                .max_h(px(estimated_body_h * t))
                                .overflow_hidden()
                                .border_t_1()
                                .border_color(divider_color.opacity(t))
                                .opacity(content_opacity)
                                .child(scroll_viewport)
                        }
                    },
                ),
            )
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
                        .px(px(11.0))
                        .py(px(8.0))
                        .rounded(px(11.0))
                        .bg(p.accent_soft)
                        .border_1()
                        .border_color(p.accent_border)
                        .shadow(p.card_shadows())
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
                                .gap(px(6.5))
                                .child(
                                    div()
                                        .w(px(6.5))
                                        .h(px(6.5))
                                        .flex_none()
                                        .rounded(px(999.0))
                                        .bg(p.accent)
                                        .with_animation(
                                            "upd-banner-dot",
                                            pulse_animation(1400),
                                            |d, v| d.opacity(v),
                                        ),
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
                                        .px(px(8.5))
                                        .py(px(3.5))
                                        .rounded(px(6.5))
                                        .bg(p.accent_button_bg())
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgba(0xffffffff))
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.opacity(0.9))
                                        .active(|s| s.opacity(0.78))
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
                                        .py(px(3.5))
                                        .rounded(px(6.5))
                                        .bg(p.surface_bg)
                                        .border_1()
                                        .border_color(p.surface_border)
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
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.bg(p.surface_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let ver = ver_skip.clone();
                                            this.config.update.skipped_version = Some(ver.clone());
                                            let _ = KipConfig::update_on_disk(|c| {
                                                c.update.skipped_version = Some(ver);
                                            });
                                            this.sync_settings_window_config(cx);
                                            cx.notify();
                                        }))
                                        .child(icon(IconKind::Close, 11.0, p.text_muted)),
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
                        .px(px(11.0))
                        .py(px(8.0))
                        .rounded(px(11.0))
                        .bg(p.card_bg())
                        .border_1()
                        .border_color(p.accent_border)
                        .shadow(p.card_shadows())
                        .flex()
                        .flex_col()
                        .gap(px(5.5))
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
                                        .hover(|s| s.text_color(p.danger))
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
                                .h(px(5.0))
                                .rounded(px(999.0))
                                .bg(p.surface_recessed)
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(bar_w))
                                        .rounded(px(999.0))
                                        .bg(p.accent_button_bg()),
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
                    .px(px(11.0))
                    .py(px(7.5))
                    .rounded(px(11.0))
                    .bg(p.accent_soft)
                    .border_1()
                    .border_color(p.accent_border)
                    .text_size(px(11.5))
                    .text_color(p.accent_text)
                    .child(format!("v{} · {stage_label}", release.version))
                    .into_any_element(),
            ),
            UpdateState::ReadyToInstall(prepared) => Some(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(11.0))
                    .py(px(8.0))
                    .rounded(px(11.0))
                    .bg(p.success_soft)
                    .border_1()
                    .border_color(p.success_border)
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
                            .px(px(9.5))
                            .py(px(4.0))
                            .rounded(px(6.5))
                            .bg(p.success)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(0xffffffff))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.9))
                            .active(|s| s.opacity(0.78))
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
                    .px(px(11.0))
                    .py(px(7.5))
                    .rounded(px(11.0))
                    .bg(p.success_soft)
                    .border_1()
                    .border_color(p.success_border)
                    .text_size(px(11.5))
                    .text_color(p.success)
                    .child(format!("正在安装 v{version} 并自动重启 Kip…"))
                    .into_any_element(),
            ),
            _ => None,
        }
    }

    fn render_history_card(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let show = self.show_history;

        let mut list = div().w_full().flex().flex_col().gap(px(5.0));
        if self.history.entries.is_empty() {
            list = list.child(
                div()
                    .py(px(10.0))
                    .text_size(px(11.5))
                    .text_color(p.text_muted)
                    .child("暂无翻译历史记录，翻译成功后会自动保存在本地。"),
            );
        } else {
            for (idx, item) in self.history.entries.iter().take(20).enumerate() {
                let src_full = item.source_text.clone();
                let src_preview: String = item
                    .source_text
                    .replace('\n', " ")
                    .chars()
                    .take(48)
                    .collect();
                let sum_preview: String = item
                    .summary_translation
                    .replace('\n', " ")
                    .chars()
                    .take(54)
                    .collect();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("hist-row-{idx}")))
                        .w_full()
                        .flex_none()
                        .px(px(10.5))
                        .py(px(7.5))
                        .rounded(px(11.0))
                        .bg(p.surface_recessed)
                        .border_1()
                        .border_color(p.divider)
                        .shadow(p.recessed_shadows())
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(p.surface_hover).border_color(p.accent_border))
                        .active(|s| s.bg(p.surface_active))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_history = false;
                            this.input
                                .update(cx, |i, cx| i.set_text(src_full.clone(), window, cx));
                            this.run_translation(src_full.clone(), cx);
                        }))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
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
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .child(src_preview),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .px(px(7.0))
                                        .py(px(1.5))
                                        .rounded(px(999.0))
                                        .bg(p.glass_pill_bg())
                                        .border_1()
                                        .border_color(p.pill_border)
                                        .text_size(px(9.5))
                                        .text_color(p.text_secondary)
                                        .child(item.target_lang_label.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(p.text_secondary)
                                .child(sum_preview),
                        ),
                );
            }
        }

        let card_inner = div()
            .w_full()
            .rounded(px(16.0))
            .bg(p.card_bg())
            .border_1()
            .border_color(p.surface_border_strong)
            .shadow(p.card_shadows())
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.5))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon(IconKind::History, 13.0, p.accent_text))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(format!(
                                        "翻译历史（{} 条）",
                                        self.history.entries.len()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when(!self.history.entries.is_empty(), |el| {
                                el.child(
                                    div()
                                        .id("btn-clear-history")
                                        .px(px(9.0))
                                        .py(px(2.5))
                                        .rounded(px(999.0))
                                        .bg(p.glass_pill_bg())
                                        .border_1()
                                        .border_color(p.pill_border)
                                        .shadow(p.glass_pill_shadows())
                                        .text_size(px(10.5))
                                        .text_color(p.danger)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| {
                                            s.bg(p.danger_soft).border_color(p.danger_border)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.history.clear();
                                            std::thread::spawn(move || {
                                                let _ = TranslationHistory::clear_on_disk();
                                            });
                                            cx.notify();
                                        }))
                                        .child("清空"),
                                )
                            })
                            .child(
                                div()
                                    .id("btn-close-history")
                                    .px(px(9.0))
                                    .py(px(2.5))
                                    .rounded(px(999.0))
                                    .bg(p.glass_pill_bg())
                                    .border_1()
                                    .border_color(p.pill_border)
                                    .shadow(p.glass_pill_shadows())
                                    .text_size(px(10.5))
                                    .text_color(p.text_secondary)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.surface_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_history = false;
                                        cx.notify();
                                    }))
                                    .child("收起"),
                            ),
                    ),
            )
            .child(
                div()
                    .id("history-scroll-viewport")
                    .w_full()
                    .max_h(px(195.0))
                    .overflow_y_scroll()
                    .child(list),
            );

        // Tight content-aware drawer height + asymmetric spring so short history never dead-zones
        let history_h = if self.history.entries.is_empty() {
            92.0_f32
        } else {
            (62.0 + (self.history.entries.len().min(20) as f32) * 56.0).min(258.0)
        };
        div().w_full().flex_none().with_spring(
            "history-drawer-spring",
            SpringAnimation::new(if show { SPRING_SMOOTH } else { SPRING_COLLAPSE }).to(show),
            move |wrapper, phase| {
                let t = phase.0.clamp(0.0, 1.0);
                if t <= 0.01 && !show {
                    return wrapper.h(px(0.0)).overflow_hidden();
                }
                let content_opacity = if show {
                    phase.interpolate_between_clamped(0.15..=0.85, 0.0, 1.0)
                } else {
                    phase.interpolate_between_clamped(0.45..=1.0, 0.0, 1.0)
                };
                let bottom_gap = t * 10.0;
                if t >= 0.995 && show {
                    wrapper.pb(px(10.0)).child(card_inner)
                } else {
                    wrapper
                        .max_h(px(history_h * t))
                        .pb(px(bottom_gap))
                        .overflow_hidden()
                        .opacity(content_opacity)
                        .child(card_inner)
                }
            },
        )
    }

    fn render_footer(&self, p: &KipPalette) -> impl IntoElement + use<> {
        let toggle_key = self
            .config
            .hotkeys
            .get(HotkeyAction::ToggleWindow)
            .map(|b| b.compact())
            .unwrap_or_else(|| "未设".into());

        div()
            .id("kip-footer-drag")
            .h(px(31.0))
            .w_full()
            .px(px(13.0))
            .bg(p.footer_gradient())
            .border_t_1()
            .border_color(p.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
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
                    .gap(px(6.5))
                    .child(
                        div()
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded(px(999.0))
                            .bg(p.success)
                            .shadow(vec![
                                BoxShadow::new(px(0.0), px(0.0), p.success_soft)
                                    .spread_radius(px(2.5)),
                            ]),
                    )
                    .child(self.config.ocr.engine.short_label())
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(10.0))
                            .text_color(p.text_muted)
                            .child(format!("{:.0} ms", self.startup_ms)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.5))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.0))
                                    .text_color(p.text_secondary)
                                    .child("Enter"),
                            )
                            .child("翻译"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.5))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.0))
                                    .text_color(p.text_secondary)
                                    .child(toggle_key),
                            )
                            .child("呼出"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.5))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(10.0))
                                    .text_color(p.text_secondary)
                                    .child("Ctrl+,"),
                            )
                            .child("设置"),
                    ),
            )
    }
}

impl Focusable for KipMainWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for KipMainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = KipPalette::for_mode(self.config.theme_mode());

        let header = self.render_header(&p, cx);
        let update_banner = self.render_update_banner(&p, cx);
        let history_drawer = self.render_history_card(&p, cx);
        let source_card = self.render_source_card(&p, window, cx);
        let lang_bar = self.render_language_bar(&p, cx);
        let footer = self.render_footer(&p);

        let mut engine_cards = Vec::with_capacity(self.results.len());
        for (i, eng) in self.results.iter().enumerate() {
            engine_cards.push(self.render_engine_card(i, eng, &p, cx));
        }

        div()
            .id("kip-root")
            .relative()
            .size_full()
            .bg(p.window_gradient(self.live_backdrop))
            .border_1()
            .border_color(p.window_border)
            .overflow_hidden()
            .font_family("Microsoft YaHei UI")
            .key_context("KipMainWindow")
            .track_focus(&self.focus_handle)
            .on_drop(cx.listener(Self::on_drop_external_paths))
            .on_action(cx.listener(Self::start_screenshot))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::toggle_theme))
            .on_action(cx.listener(Self::toggle_pin))
            .on_action(cx.listener(Self::clear_input))
            .on_action(cx.listener(Self::dismiss_window))
            .on_action(cx.listener(Self::quit_app))
            .flex()
            .flex_col()
            .child(render_liquid_backdrop(&p))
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
                            .pb(px(16.0))
                            .flex()
                            .flex_col()
                            .child(history_drawer)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .when_some(update_banner, |el, banner| el.child(banner))
                                    .child(source_card)
                                    .child(lang_bar)
                                    .children(engine_cards),
                            ),
                    ),
            )
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::{MainEscapeOutcome, resolve_main_escape};

    #[test]
    fn main_escape_ignores_during_ime_composition() {
        assert_eq!(
            resolve_main_escape(true, false),
            MainEscapeOutcome::IgnoreForIme
        );
        assert_eq!(
            resolve_main_escape(true, true),
            MainEscapeOutcome::IgnoreForIme
        );
    }

    #[test]
    fn main_escape_closes_history_before_dismissing_window() {
        assert_eq!(
            resolve_main_escape(false, true),
            MainEscapeOutcome::CloseHistory
        );
        assert_eq!(
            resolve_main_escape(false, false),
            MainEscapeOutcome::CloseOrHideWindow
        );
    }
}
