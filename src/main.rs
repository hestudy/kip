#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod accept;
mod config;
mod hotkeys;
mod ocr;
mod platform;
mod theme;
mod translator;
mod ui;
mod updater;

use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind,
    WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;

use accept::{AcceptScene, CliMode};
use config::KipConfig;
use hotkeys::GlobalHotkeyManager;
use ocr::OcrManager;
use platform::SystemTrayRuntime;
use ui::capture_overlay::bind_capture_keys;
use ui::main_window::{KipMainWindow, bind_main_keys};
use ui::settings_window::SettingsWindow;
use ui::text_input::bind_input_keys;
use updater::UpdateManager;

fn main() {
    let process_start = Instant::now();

    let headless_smoke = match accept::parse_cli_args() {
        CliMode::VerifyOcr {
            image_path,
            engine,
            out_json,
        } => {
            if let Err(err) = accept::run_verify_ocr_cli(image_path, engine, out_json) {
                eprintln!("{err:#}");
                std::process::exit(1);
            }
            return;
        }
        CliMode::AcceptScene {
            scene,
            out_dir,
            auto_close_ms,
        } => {
            run_acceptance_scene(process_start, scene, out_dir, auto_close_ms);
            return;
        }
        CliMode::HeadlessSmoke => true,
        CliMode::Normal => false,
    };

    let initial_config = KipConfig::load();
    let hotkey_manager = GlobalHotkeyManager::start(&initial_config.hotkeys);
    let hotkey_rx = hotkey_manager.receiver();
    let ocr_manager = OcrManager::new();
    let ocr_manager_for_idle = ocr_manager.clone();
    let update_manager = UpdateManager::new();

    let (tray_tx, tray_rx) = async_channel::unbounded();
    let tray = SystemTrayRuntime::spawn(tray_tx, initial_config.hotkeys.clone());
    let tray_for_window = tray.clone();

    application().run(move |cx: &mut App| {
        bind_main_keys(cx);
        bind_input_keys(cx);
        bind_capture_keys(cx);

        let bounds = Bounds::centered(None, size(px(460.0), px(660.0)), cx);

        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                window_decorations: Some(WindowDecorations::Client),
                window_background: WindowBackgroundAppearance::Opaque,
                kind: if headless_smoke {
                    WindowKind::PopUp
                } else {
                    WindowKind::Normal
                },
                is_resizable: true,
                is_movable: true,
                focus: !headless_smoke,
                show: !headless_smoke,
                ..Default::default()
            },
            move |window, cx| {
                let startup_elapsed = process_start.elapsed();
                cx.new(|cx| {
                    KipMainWindow::new(
                        startup_elapsed,
                        initial_config,
                        hotkey_manager,
                        ocr_manager,
                        update_manager,
                        tray_for_window,
                        !headless_smoke,
                        window,
                        cx,
                    )
                })
            },
        );

        // Background idle-memory reclaimer for ONNX OCR sessions (checks every 30s).
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                let cfg = KipConfig::load();
                ocr_manager_for_idle.unload_if_idle(cfg.ocr.idle_unload_minutes);
            }
        })
        .detach();

        cx.spawn(async move |cx| {
            let Ok(window) = opening.await else {
                return;
            };

            cx.update(|cx| {
                let _ = window.update(cx, |view, win, cx| {
                    if !headless_smoke {
                        cx.activate(true);
                        view.focus_input(win, cx);
                        view.hide_to_tray_if_start_minimized();
                    }
                });
            });
            if headless_smoke {
                let mut scale = 1.0f32;
                cx.update(|cx| {
                    let _ = window.update(cx, |_, win, _| {
                        scale = win.scale_factor().max(1.0);
                    });
                });
                platform::show_own_gpui_window_offscreen(
                    (460.0 * scale).round() as i32,
                    (660.0 * scale).round() as i32,
                );
                cx.update(|cx| {
                    let _ = window.update(cx, |_, win, _| win.refresh());
                });
            }

            // Spawn tray event listener alongside the global hotkey listener.
            cx.spawn(async move |cx| {
                while let Ok(event) = tray_rx.recv().await {
                    let alive = cx.update(|cx| {
                        window
                            .update(cx, |view, win, cx| {
                                view.handle_tray_event(event, win, cx);
                            })
                            .is_ok()
                    });
                    if !alive {
                        break;
                    }
                }
            })
            .detach();

            // Listen for OS-wide global hotkeys (Alt+S, Alt+K, Alt+D, etc.) even when Kip is hidden.
            while let Ok(action) = hotkey_rx.recv().await {
                let alive = cx.update(|cx| {
                    window
                        .update(cx, |view, win, cx| {
                            view.handle_global_hotkey(action, win, cx);
                        })
                        .is_ok()
                });
                if !alive {
                    break;
                }
            }
        })
        .detach();
    });

    tray.shutdown();
}

fn run_acceptance_scene(
    process_start: Instant,
    scene: AcceptScene,
    out_dir: std::path::PathBuf,
    auto_close_ms: u64,
) {
    let mut cfg = KipConfig::default();
    let ocr_manager = OcrManager::new();
    let update_manager = UpdateManager::new();
    let hotkey_manager = GlobalHotkeyManager::start(&cfg.hotkeys);
    let (tray_tx, _tray_rx) = async_channel::unbounded();
    let tray = SystemTrayRuntime::spawn(tray_tx, cfg.hotkeys.clone());
    let tray_for_win = tray.clone();

    application().run(move |cx: &mut App| {
        bind_main_keys(cx);
        bind_input_keys(cx);
        bind_capture_keys(cx);

        if let Some(tab) = scene.settings_tab() {
            let bounds = Bounds::centered(None, size(px(820.0), px(620.0)), cx);
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    window_decorations: Some(WindowDecorations::Client),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: true,
                    is_movable: true,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                move |window, cx| {
                    cx.new(|cx| {
                        SettingsWindow::new_with_tab(
                            cfg,
                            tab,
                            hotkey_manager,
                            ocr_manager,
                            update_manager,
                            false,
                            Box::new(|_, _| {}),
                            Box::new(|_| {}),
                            window,
                            cx,
                        )
                    })
                },
            );
            let out_ready = out_dir.clone();
            cx.spawn(async move |cx| {
                if let Ok(win) = opening.await {
                    let startup_ms = process_start.elapsed().as_secs_f64() * 1000.0;
                    let mut scale = 1.0f32;
                    cx.update(|cx| {
                        let _ = win.update(cx, |_, w, _| {
                            scale = w.scale_factor().max(1.0);
                        });
                    });
                    // Call SetWindowPos OUTSIDE cx.update/win.update so WM_SIZE dispatches
                    // cleanly into GPUI's resize callback without RefCell re-entrancy.
                    let hwnd = platform::show_own_gpui_window_offscreen(
                        (820.0 * scale).round() as i32,
                        (620.0 * scale).round() as i32,
                    );
                    cx.update(|cx| {
                        let _ = win.update(cx, |_, w, _| {
                            w.refresh();
                        });
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(240))
                        .await;
                    accept::write_scene_ready(&out_ready, scene, hwnd, startup_ms);
                }
                cx.background_executor()
                    .timer(Duration::from_millis(auto_close_ms))
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        } else {
            let (text, fixtures, dark) = accept::scene_main_fixtures(scene);
            cfg.dark_mode = dark;
            let bounds = Bounds::centered(None, size(px(460.0), px(660.0)), cx);
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    window_decorations: Some(WindowDecorations::Client),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: true,
                    is_movable: true,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                move |window, cx| {
                    let startup_elapsed = process_start.elapsed();
                    cx.new(|cx| {
                        KipMainWindow::new_for_acceptance(
                            startup_elapsed,
                            cfg,
                            hotkey_manager,
                            ocr_manager,
                            update_manager,
                            tray_for_win,
                            text,
                            fixtures,
                            window,
                            cx,
                        )
                    })
                },
            );
            let out_ready = out_dir.clone();
            cx.spawn(async move |cx| {
                if let Ok(win) = opening.await {
                    let startup_ms = process_start.elapsed().as_secs_f64() * 1000.0;
                    let mut scale = 1.0f32;
                    cx.update(|cx| {
                        let _ = win.update(cx, |_, w, _| {
                            scale = w.scale_factor().max(1.0);
                        });
                    });
                    // Call SetWindowPos OUTSIDE cx.update/win.update so WM_SIZE dispatches
                    // cleanly into GPUI's resize callback without RefCell re-entrancy.
                    let hwnd = platform::show_own_gpui_window_offscreen(
                        (460.0 * scale).round() as i32,
                        (660.0 * scale).round() as i32,
                    );
                    cx.update(|cx| {
                        let _ = win.update(cx, |_, w, _| {
                            w.refresh();
                        });
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(240))
                        .await;
                    accept::write_scene_ready(&out_ready, scene, hwnd, startup_ms);
                }
                cx.background_executor()
                    .timer(Duration::from_millis(auto_close_ms))
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });

    tray.shutdown();
}
