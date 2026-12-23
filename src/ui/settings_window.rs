use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, CursorStyle, Entity, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, MouseButton, SharedString, Window, WindowControlArea, div, prelude::*, px, rgba,
    transparent_black,
};

use crate::config::{
    HotkeyAction, HotkeyBinding, HotkeyConfig, KipConfig, LLM_PRESETS, OcrEngineKind, ServiceKind,
    ServiceScope, TranslationServiceConfig, normalize_key_name,
};
use crate::hotkeys::{ConflictReport, GlobalHotkeyManager};
use crate::ocr::{DownloadProgress, OCR_MODEL_OPTIONS, OcrManager};
use crate::platform;
use crate::theme::{KipPalette, ThemeMode};
use crate::translator;
use crate::ui::text_input::{KipTextInput, TextInputEvent};
use crate::updater::{
    CURRENT_VERSION, UpdateManager, UpdateState, format_bytes, format_relative_checked,
    releases_page_url,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    Translation,
    Ocr,
    Hotkeys,
    General,
}

#[derive(Clone, Debug)]
enum ModelDownloadState {
    Idle,
    Downloading { progress: String },
    Done(String),
    Error(String),
}

#[derive(Clone, Debug)]
enum TestStatus {
    Idle,
    Testing,
    Ok(String),
    Err(String),
}

struct PendingConflict {
    action: HotkeyAction,
    candidate: HotkeyBinding,
    report: ConflictReport,
}

type OnConfigChanged = Box<dyn Fn(KipConfig, &mut App) + 'static>;
type OnRequestQuit = Box<dyn Fn(&mut App) + 'static>;

pub struct SettingsWindow {
    focus_handle: FocusHandle,
    tab: SettingsTab,
    config: KipConfig,
    hotkeys: GlobalHotkeyManager,
    ocr_manager: OcrManager,
    updater: UpdateManager,
    update_state: UpdateState,
    on_config_changed: OnConfigChanged,
    on_request_quit: OnRequestQuit,

    // Extensible translation service manager state
    selected_service_idx: usize,
    svc_name_input: Entity<KipTextInput>,
    svc_url_input: Entity<KipTextInput>,
    svc_key_input: Entity<KipTextInput>,
    svc_model_input: Entity<KipTextInput>,
    svc_prompt_input: Entity<KipTextInput>,
    svc_headers_input: Entity<KipTextInput>,
    svc_body_input: Entity<KipTextInput>,
    svc_json_path_input: Entity<KipTextInput>,
    show_secret_key: bool,
    service_test: TestStatus,
    syncing_form: bool,

    // OCR model download status
    ocr_download: ModelDownloadState,

    // Hotkey recorder & live 3-layer conflict reports
    recording_action: Option<HotkeyAction>,
    conflict_reports: HashMap<HotkeyAction, ConflictReport>,
    pending_conflict: Option<PendingConflict>,
    save_notice: String,
}

impl SettingsWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_tab(
        initial: KipConfig,
        initial_tab: SettingsTab,
        hotkeys: GlobalHotkeyManager,
        ocr_manager: OcrManager,
        updater: UpdateManager,
        auto_check_now: bool,
        on_config_changed: OnConfigChanged,
        on_request_quit: OnRequestQuit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = initial.theme_mode();

        let svc_name_input =
            cx.new(|cx| KipTextInput::new("服务显示名称", "", mode, cx).with_compact());
        let svc_url_input = cx
            .new(|cx| KipTextInput::new("https://api.openai.com/v1", "", mode, cx).with_compact());
        let svc_key_input = cx.new(|cx| {
            KipTextInput::new("API Key（本地服务可留空）", "", mode, cx)
                .with_compact()
                .with_masked(true)
        });
        let svc_model_input = cx.new(|cx| {
            KipTextInput::new("gpt-4o-mini / deepseek-chat", "", mode, cx).with_compact()
        });
        let svc_prompt_input =
            cx.new(|cx| KipTextInput::new("系统提示词…", "", mode, cx).with_compact());
        let svc_headers_input = cx.new(|cx| {
            KipTextInput::new("Content-Type: application/json", "", mode, cx).with_compact()
        });
        let svc_body_input = cx.new(|cx| {
            KipTextInput::new(
                r#"{"text": {{text}}, "target_lang": "{{to}}"}"#,
                "",
                mode,
                cx,
            )
            .with_compact()
        });
        let svc_json_path_input = cx.new(|cx| {
            KipTextInput::new("data 或 translations.0.text（留空返回原文）", "", mode, cx)
                .with_compact()
        });

        for field in [
            &svc_name_input,
            &svc_url_input,
            &svc_key_input,
            &svc_model_input,
            &svc_prompt_input,
            &svc_headers_input,
            &svc_body_input,
            &svc_json_path_input,
        ] {
            cx.subscribe_in(field, window, |this, _, event, _, cx| {
                if !this.syncing_form
                    && matches!(event, TextInputEvent::Changed | TextInputEvent::Submit(_))
                {
                    this.sync_selected_service_from_inputs(cx);
                }
            })
            .detach();
        }

        let conflict_reports = hotkeys.analyze_all(&initial.hotkeys);
        let initial_update_state = updater.state();
        let update_rx = updater.subscribe();

        cx.spawn(async move |this, cx| {
            while let Ok(next_state) = update_rx.recv().await {
                let alive = this
                    .update(cx, |view, cx| {
                        view.update_state = next_state;
                        if let UpdateState::UpToDate { checked_at, .. } = &view.update_state {
                            view.config.update.last_checked_epoch = *checked_at;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();

        let mut this = Self {
            focus_handle: cx.focus_handle(),
            tab: initial_tab,
            config: initial,
            hotkeys,
            ocr_manager,
            updater,
            update_state: initial_update_state,
            on_config_changed,
            on_request_quit,
            selected_service_idx: 0,
            svc_name_input,
            svc_url_input,
            svc_key_input,
            svc_model_input,
            svc_prompt_input,
            svc_headers_input,
            svc_body_input,
            svc_json_path_input,
            show_secret_key: false,
            service_test: TestStatus::Idle,
            syncing_form: false,
            ocr_download: ModelDownloadState::Idle,
            recording_action: None,
            conflict_reports,
            pending_conflict: None,
            save_notice: "配置自动保存".into(),
        };
        this.load_selected_service_into_inputs(window, cx);
        if auto_check_now {
            this.trigger_update_check(cx);
        }
        this
    }

    pub fn focus_tab(
        &mut self,
        tab: SettingsTab,
        trigger_update_check: bool,
        cx: &mut Context<Self>,
    ) {
        self.tab = tab;
        self.recording_action = None;
        if trigger_update_check {
            self.trigger_update_check(cx);
        } else {
            cx.notify();
        }
    }

    fn trigger_update_check(&mut self, cx: &mut Context<Self>) {
        let mut cfg = self.config.update.clone();
        cfg.skipped_version = None;
        if self.config.update.skipped_version.is_some() {
            self.config.update.skipped_version = None;
            self.persist_and_broadcast(cx);
        }
        self.updater.start_check(cfg, false);
        self.update_state = self.updater.state();
        cx.notify();
    }

    fn trigger_apply_update(&mut self, cx: &mut Context<Self>) {
        if self.updater.apply_ready_update().is_ok() {
            self.update_state = self.updater.state();
            cx.notify();
            (self.on_request_quit)(cx);
        } else {
            self.update_state = self.updater.state();
            cx.notify();
        }
    }

    fn all_service_inputs(&self) -> [&Entity<KipTextInput>; 8] {
        [
            &self.svc_name_input,
            &self.svc_url_input,
            &self.svc_key_input,
            &self.svc_model_input,
            &self.svc_prompt_input,
            &self.svc_headers_input,
            &self.svc_body_input,
            &self.svc_json_path_input,
        ]
    }

    fn load_selected_service_into_inputs(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.config.translation.services.is_empty() {
            return;
        }
        if self.selected_service_idx >= self.config.translation.services.len() {
            self.selected_service_idx = self.config.translation.services.len() - 1;
        }
        let svc = self.config.translation.services[self.selected_service_idx].clone();
        self.syncing_form = true;
        self.svc_name_input
            .update(cx, |i, cx| i.set_text(svc.name.clone(), window, cx));

        match svc.kind {
            ServiceKind::OpenAiCompat {
                base_url,
                api_key,
                model,
                system_prompt,
                ..
            } => {
                self.svc_url_input
                    .update(cx, |i, cx| i.set_text(base_url, window, cx));
                self.svc_key_input
                    .update(cx, |i, cx| i.set_text(api_key, window, cx));
                self.svc_model_input
                    .update(cx, |i, cx| i.set_text(model, window, cx));
                self.svc_prompt_input
                    .update(cx, |i, cx| i.set_text(system_prompt, window, cx));
            }
            ServiceKind::DeepL { api_key, .. } => {
                self.svc_key_input
                    .update(cx, |i, cx| i.set_text(api_key, window, cx));
            }
            ServiceKind::CustomHttp {
                url,
                headers,
                body_template,
                result_json_path,
                ..
            } => {
                self.svc_url_input
                    .update(cx, |i, cx| i.set_text(url, window, cx));
                self.svc_headers_input
                    .update(cx, |i, cx| i.set_text(headers, window, cx));
                self.svc_body_input
                    .update(cx, |i, cx| i.set_text(body_template, window, cx));
                self.svc_json_path_input
                    .update(cx, |i, cx| i.set_text(result_json_path, window, cx));
            }
            _ => {}
        }
        self.syncing_form = false;
        self.service_test = TestStatus::Idle;
    }

    fn sync_selected_service_from_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(svc) = self
            .config
            .translation
            .services
            .get_mut(self.selected_service_idx)
        else {
            return;
        };

        let name = self.svc_name_input.read(cx).text().trim().to_string();
        if !name.is_empty() {
            svc.name = name;
        }

        match &mut svc.kind {
            ServiceKind::OpenAiCompat {
                base_url,
                api_key,
                model,
                system_prompt,
                ..
            } => {
                *base_url = self.svc_url_input.read(cx).text().trim().to_string();
                *api_key = self.svc_key_input.read(cx).text().trim().to_string();
                *model = self.svc_model_input.read(cx).text().trim().to_string();
                *system_prompt = self.svc_prompt_input.read(cx).text().trim().to_string();
            }
            ServiceKind::DeepL { api_key, .. } => {
                *api_key = self.svc_key_input.read(cx).text().trim().to_string();
            }
            ServiceKind::CustomHttp {
                url,
                headers,
                body_template,
                result_json_path,
                ..
            } => {
                *url = self.svc_url_input.read(cx).text().trim().to_string();
                *headers = self.svc_headers_input.read(cx).text().trim().to_string();
                *body_template = self.svc_body_input.read(cx).text().trim().to_string();
                *result_json_path = self.svc_json_path_input.read(cx).text().trim().to_string();
            }
            _ => {}
        }

        self.persist_and_broadcast(cx);
    }

    fn select_service(&mut self, idx: usize, window: &Window, cx: &mut Context<Self>) {
        if idx < self.config.translation.services.len() {
            self.selected_service_idx = idx;
            self.load_selected_service_into_inputs(window, cx);
            cx.notify();
        }
    }

    fn add_service(
        &mut self,
        svc: TranslationServiceConfig,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.config.translation.services.push(svc);
        self.selected_service_idx = self.config.translation.services.len() - 1;
        self.load_selected_service_into_inputs(window, cx);
        self.persist_and_broadcast(cx);
    }

    fn move_service(&mut self, idx: usize, delta: isize, window: &Window, cx: &mut Context<Self>) {
        let len = self.config.translation.services.len();
        let target = idx as isize + delta;
        if target < 0 || target >= len as isize {
            return;
        }
        let target = target as usize;
        self.config.translation.services.swap(idx, target);
        if self.selected_service_idx == idx {
            self.selected_service_idx = target;
        } else if self.selected_service_idx == target {
            self.selected_service_idx = idx;
        }
        self.load_selected_service_into_inputs(window, cx);
        self.persist_and_broadcast(cx);
    }

    fn delete_service(&mut self, idx: usize, window: &Window, cx: &mut Context<Self>) {
        if idx >= self.config.translation.services.len() {
            return;
        }
        self.config.translation.services.remove(idx);
        if self.selected_service_idx >= self.config.translation.services.len() {
            self.selected_service_idx = self.config.translation.services.len().saturating_sub(1);
        }
        self.load_selected_service_into_inputs(window, cx);
        self.persist_and_broadcast(cx);
    }

    fn apply_llm_preset_to_selected(
        &mut self,
        label: &'static str,
        url: &'static str,
        model_name: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(svc) = self
            .config
            .translation
            .services
            .get_mut(self.selected_service_idx)
            && let ServiceKind::OpenAiCompat {
                preset,
                base_url,
                model,
                ..
            } = &mut svc.kind
        {
            *preset = label.into();
            *base_url = url.into();
            *model = model_name.into();
            self.syncing_form = true;
            self.svc_url_input
                .update(cx, |i, cx| i.set_text(url, window, cx));
            self.svc_model_input
                .update(cx, |i, cx| i.set_text(model_name, window, cx));
            self.syncing_form = false;
            self.service_test = TestStatus::Idle;
            self.persist_and_broadcast(cx);
        }
    }

    fn run_selected_service_test(&mut self, cx: &mut Context<Self>) {
        self.sync_selected_service_from_inputs(cx);
        let Some(svc) = self
            .config
            .translation
            .services
            .get(self.selected_service_idx)
            .cloned()
        else {
            return;
        };

        self.service_test = TestStatus::Testing;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { translator::test_service(&svc) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.service_test = match res {
                    Ok(msg) => TestStatus::Ok(msg),
                    Err(err) => TestStatus::Err(format!("{err:#}")),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn start_model_download(&mut self, model_id: &'static str, cx: &mut Context<Self>) {
        if matches!(self.ocr_download, ModelDownloadState::Downloading { .. }) {
            return;
        }
        self.ocr_download = ModelDownloadState::Downloading {
            progress: format!("正在连接 ModelScope 镜像准备下载 {model_id}…"),
        };
        cx.notify();

        let (tx, rx) = async_channel::unbounded::<Result<DownloadProgress, String>>();
        let id_owned = model_id.to_string();

        cx.background_executor()
            .spawn(async move {
                let res = OcrManager::download_model_set(&id_owned, |prog| {
                    let _ = tx.send_blocking(Ok(prog));
                });
                if let Err(err) = res {
                    let _ = tx.send_blocking(Err(format!("{err}")));
                }
            })
            .detach();

        cx.spawn(async move |this, cx| {
            let mut failed: Option<String> = None;
            while let Ok(msg) = rx.recv().await {
                let keep = this
                    .update(cx, |view, cx| {
                        match msg {
                            Ok(prog) => {
                                let mb_done = prog.bytes_done as f64 / (1024.0 * 1024.0);
                                let text = if let Some(total) = prog.bytes_total
                                    && total > 0
                                {
                                    let mb_total = total as f64 / (1024.0 * 1024.0);
                                    let pct = ((prog.bytes_done as f64 / total as f64) * 100.0)
                                        .min(100.0);
                                    format!(
                                        "正在下载 ({}/{}) {} · {:.1} / {:.1} MB ({:.0}%)",
                                        prog.file_index,
                                        prog.total_files,
                                        prog.filename,
                                        mb_done,
                                        mb_total,
                                        pct
                                    )
                                } else {
                                    format!(
                                        "正在下载 ({}/{}) {} · {:.1} MB",
                                        prog.file_index, prog.total_files, prog.filename, mb_done
                                    )
                                };
                                view.ocr_download =
                                    ModelDownloadState::Downloading { progress: text };
                            }
                            Err(err) => {
                                failed = Some(err.clone());
                                view.ocr_download = ModelDownloadState::Error(err);
                            }
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !keep {
                    return;
                }
            }

            if failed.is_none() {
                let _ = this.update(cx, |view, cx| {
                    view.config.ocr.model_set = model_id.to_string();
                    view.config.ocr.engine = OcrEngineKind::RapidOcr;
                    view.ocr_download = ModelDownloadState::Done(format!(
                        "{model_id} 下载完成并已自动切换为默认离线高精度 OCR 引擎！"
                    ));
                    view.persist_and_broadcast(cx);
                });
            }
        })
        .detach();
    }

    fn persist_and_broadcast(&mut self, cx: &mut Context<Self>) {
        match self.config.save() {
            Ok(_) => self.save_notice = "✓ 已自动保存".into(),
            Err(err) => self.save_notice = format!("保存失败: {err}"),
        }
        (self.on_config_changed)(self.config.clone(), cx);
        cx.notify();
    }

    fn apply_hotkeys_and_rescan(&mut self, cx: &mut Context<Self>) {
        self.hotkeys.apply_config(&self.config.hotkeys);
        self.conflict_reports = self.hotkeys.analyze_all(&self.config.hotkeys);
        self.persist_and_broadcast(cx);
    }

    fn set_theme_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        self.config.dark_mode = dark;
        let mode = self.config.theme_mode();
        for field in self.all_service_inputs() {
            field.update(cx, |input, cx| input.set_theme_mode(mode, cx));
        }
        self.persist_and_broadcast(cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.recording_action else {
            return;
        };

        let ks = &event.keystroke;
        let key_lower = ks.key.to_lowercase();

        // Ignore lone modifier keys while the user is holding them down.
        if matches!(
            key_lower.as_str(),
            "control" | "ctrl" | "alt" | "shift" | "super" | "meta" | "win" | "platform"
        ) {
            return;
        }

        cx.stop_propagation();

        // Escape cancels recording cleanly.
        if key_lower == "escape"
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.shift
        {
            self.recording_action = None;
            cx.notify();
            return;
        }

        // Plain Backspace / Delete unbinds the shortcut.
        if (key_lower == "backspace" || key_lower == "delete")
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && !ks.modifiers.shift
            && !ks.modifiers.platform
        {
            self.recording_action = None;
            self.pending_conflict = None;
            self.config.hotkeys.set(action, None);
            self.apply_hotkeys_and_rescan(cx);
            return;
        }

        let key_name = normalize_key_name(&ks.key);
        let candidate = HotkeyBinding::new(
            ks.modifiers.control,
            ks.modifiers.alt,
            ks.modifiers.shift,
            ks.modifiers.platform,
            key_name,
        );

        let report = self
            .hotkeys
            .analyze_candidate(action, Some(&candidate), &self.config.hotkeys);
        self.recording_action = None;

        if report.is_blocking_conflict() {
            // Keep current working binding intact and surface the smart conflict banner + suggestions!
            self.pending_conflict = Some(PendingConflict {
                action,
                candidate,
                report,
            });
            cx.notify();
        } else {
            self.pending_conflict = None;
            self.config.hotkeys.set(action, Some(candidate));
            self.apply_hotkeys_and_rescan(cx);
        }
    }

    fn force_override_internal_conflict(
        &mut self,
        target_action: HotkeyAction,
        other_action: HotkeyAction,
        binding: HotkeyBinding,
        cx: &mut Context<Self>,
    ) {
        self.config.hotkeys.set(other_action, None);
        self.config.hotkeys.set(target_action, Some(binding));
        self.pending_conflict = None;
        self.apply_hotkeys_and_rescan(cx);
    }

    fn adopt_suggested_hotkey(
        &mut self,
        action: HotkeyAction,
        binding: HotkeyBinding,
        cx: &mut Context<Self>,
    ) {
        self.config.hotkeys.set(action, Some(binding));
        self.pending_conflict = None;
        self.recording_action = None;
        self.apply_hotkeys_and_rescan(cx);
    }

    fn conflict_count(&self) -> usize {
        let mut count = self
            .conflict_reports
            .values()
            .filter(|r| r.is_blocking_conflict())
            .count();
        if self.pending_conflict.is_some() {
            count += 1;
        }
        count
    }

    fn render_sidebar(&self, p: &KipPalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let conflicts = self.conflict_count();
        let tab_item = |id: &'static str,
                        label: &'static str,
                        target: SettingsTab,
                        badge: Option<String>,
                        cx: &mut Context<Self>| {
            let active = self.tab == target;
            div()
                .id(id)
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(if active {
                    p.accent_soft
                } else {
                    transparent_black()
                })
                .border_1()
                .border_color(if active {
                    p.accent_border
                } else {
                    transparent_black()
                })
                .flex()
                .items_center()
                .justify_between()
                .cursor(CursorStyle::PointingHand)
                .hover(|s| if active { s } else { s.bg(p.surface_hover) })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = target;
                    this.recording_action = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { p.accent } else { p.text_primary })
                        .child(label),
                )
                .when_some(badge, |el, b| {
                    el.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(999.0))
                            .bg(rgba(0xef444428))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgba(0xf87171ff))
                            .child(b),
                    )
                })
        };

        let t1 = tab_item(
            "tab-translation",
            "翻译引擎",
            SettingsTab::Translation,
            None,
            cx,
        );
        let t_ocr = tab_item("tab-ocr", "OCR 引擎", SettingsTab::Ocr, None, cx);
        let t2 = tab_item(
            "tab-hotkeys",
            "快捷键",
            SettingsTab::Hotkeys,
            (conflicts > 0).then(|| format!("{conflicts}")),
            cx,
        );
        let has_update_badge = self
            .update_state
            .has_actionable_update(self.config.update.skipped_version.as_deref());
        let t3 = tab_item(
            "tab-general",
            "通用与外观",
            SettingsTab::General,
            has_update_badge.then(|| "新".into()),
            cx,
        );

        div()
            .w(px(156.0))
            .flex_none()
            .h_full()
            .bg(p.header_bg)
            .border_r_1()
            .border_color(p.divider)
            .p(px(12.0))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .px(px(8.0))
                            .pb(px(8.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_muted)
                            .child("偏好设置"),
                    )
                    .child(t1)
                    .child(t_ocr)
                    .child(t2)
                    .child(t3),
            )
            .child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(p.pill_bg)
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .child(self.save_notice.clone()),
            )
    }

    fn render_field_box(
        &self,
        label: &'static str,
        input: Entity<KipTextInput>,
        p: &KipPalette,
    ) -> impl IntoElement + use<> {
        div()
            .flex()
            .flex_col()
            .gap(px(4.5))
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .child(label),
            )
            .child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(3.0))
                    .rounded(px(8.0))
                    .bg(p.window_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .child(input),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_toggle_pill(
        &self,
        id: &'static str,
        enabled: bool,
        on_label: &'static str,
        off_label: &'static str,
        p: &KipPalette,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(999.0))
            .bg(if enabled { p.success_soft } else { p.pill_bg })
            .border_1()
            .border_color(if enabled { p.success } else { p.surface_border })
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if enabled { p.success } else { p.text_muted })
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.opacity(0.88))
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(if enabled { on_label } else { off_label })
            .into_any_element()
    }

    fn render_test_banner(
        &self,
        status: &TestStatus,
        p: &KipPalette,
    ) -> Option<impl IntoElement + use<>> {
        match status {
            TestStatus::Idle => None,
            TestStatus::Testing => Some(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(p.accent_soft)
                    .text_size(px(11.5))
                    .text_color(p.accent)
                    .child("正在请求接口测试连通性…"),
            ),
            TestStatus::Ok(msg) => Some(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(p.success_soft)
                    .text_size(px(11.5))
                    .text_color(p.success)
                    .child(format!("✓ {msg}")),
            ),
            TestStatus::Err(msg) => Some(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(rgba(0xef444422))
                    .text_size(px(11.5))
                    .text_color(rgba(0xf87171ff))
                    .child(format!("✕ {msg}")),
            ),
        }
    }

    fn render_translation_tab(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mode = self.config.theme_mode();
        let services = &self.config.translation.services;
        let total = services.len();

        // Quick "+ 添加服务" chips
        let add_chip = |id: &'static str,
                        label: &'static str,
                        maker: fn() -> TranslationServiceConfig,
                        cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(8.5))
                .py(px(4.0))
                .rounded(px(7.0))
                .bg(p.pill_bg)
                .border_1()
                .border_color(p.surface_border)
                .text_size(px(11.5))
                .text_color(p.text_primary)
                .cursor(CursorStyle::PointingHand)
                .hover(|s| {
                    s.bg(p.accent_soft)
                        .border_color(p.accent_border)
                        .text_color(p.accent)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.add_service(maker(), window, cx);
                }))
                .child(label)
        };

        let a1 = add_chip(
            "add-youdao",
            "+ 有道词典(免Key)",
            TranslationServiceConfig::new_youdao_dict,
            cx,
        );
        let a2 = add_chip(
            "add-bing",
            "+ 必应翻译(免Key)",
            TranslationServiceConfig::new_bing_free,
            cx,
        );
        let a3 = add_chip(
            "add-google",
            "+ Google(免Key)",
            TranslationServiceConfig::new_google_free,
            cx,
        );
        let a4 = add_chip(
            "add-llm",
            "+ AI 大模型",
            TranslationServiceConfig::new_openai_compat,
            cx,
        );
        let a5 = add_chip(
            "add-deepl",
            "+ DeepL",
            TranslationServiceConfig::new_deepl,
            cx,
        );
        let a6 = add_chip(
            "add-http",
            "+ 自定义 HTTP",
            TranslationServiceConfig::new_custom_http,
            cx,
        );

        // Ordered service rows
        let mut service_rows = Vec::new();
        for (idx, svc) in services.iter().enumerate() {
            let selected = idx == self.selected_service_idx;
            let badge_bg = p.badge_bg(svc.kind.accent_hue());
            let badge_fg = p.badge_fg(svc.kind.accent_hue(), mode);
            let enabled = svc.enabled;
            let ready = svc.is_ready();
            let free = svc.kind.is_free_builtin();
            let status_txt = if free {
                "免 Key 直连"
            } else if ready {
                "已就绪"
            } else {
                "待填 Key"
            };

            service_rows.push(
                div()
                    .w_full()
                    .min_w_0()
                    .px(px(10.0))
                    .py(px(7.5))
                    .rounded(px(8.5))
                    .bg(if selected { p.accent_soft } else { p.window_bg })
                    .border_1()
                    .border_color(if selected { p.accent } else { p.surface_border })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("svc-row-{idx}")))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .cursor(CursorStyle::PointingHand)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_service(idx, window, cx);
                            }))
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(5.5))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(badge_bg)
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(badge_fg)
                                    .child(svc.kind.tag()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if enabled {
                                        p.text_primary
                                    } else {
                                        p.text_muted
                                    })
                                    .child(svc.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(5.5))
                                    .py(px(1.0))
                                    .rounded(px(4.5))
                                    .bg(p.pill_bg)
                                    .text_size(px(10.0))
                                    .text_color(p.text_muted)
                                    .child(svc.scope.label()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(10.5))
                                    .text_color(if ready { p.success } else { p.warning })
                                    .child(status_txt),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!("svc-en-{idx}")))
                                    .px(px(7.5))
                                    .py(px(2.5))
                                    .rounded(px(999.0))
                                    .bg(if enabled { p.success_soft } else { p.pill_bg })
                                    .text_size(px(10.5))
                                    .text_color(if enabled { p.success } else { p.text_muted })
                                    .cursor(CursorStyle::PointingHand)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(s) =
                                            this.config.translation.services.get_mut(idx)
                                        {
                                            s.enabled = !s.enabled;
                                            this.persist_and_broadcast(cx);
                                        }
                                    }))
                                    .child(if enabled { "开" } else { "关" }),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("svc-up-{idx}")))
                                    .px(px(5.5))
                                    .py(px(2.5))
                                    .rounded(px(5.0))
                                    .bg(p.pill_bg)
                                    .text_size(px(11.0))
                                    .text_color(if idx > 0 {
                                        p.text_secondary
                                    } else {
                                        p.text_muted
                                    })
                                    .opacity(if idx > 0 { 1.0 } else { 0.4 })
                                    .cursor(CursorStyle::PointingHand)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.move_service(idx, -1, window, cx);
                                    }))
                                    .child("↑"),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("svc-dn-{idx}")))
                                    .px(px(5.5))
                                    .py(px(2.5))
                                    .rounded(px(5.0))
                                    .bg(p.pill_bg)
                                    .text_size(px(11.0))
                                    .text_color(if idx + 1 < total {
                                        p.text_secondary
                                    } else {
                                        p.text_muted
                                    })
                                    .opacity(if idx + 1 < total { 1.0 } else { 0.4 })
                                    .cursor(CursorStyle::PointingHand)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.move_service(idx, 1, window, cx);
                                    }))
                                    .child("↓"),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("svc-del-{idx}")))
                                    .px(px(6.0))
                                    .py(px(2.5))
                                    .rounded(px(5.0))
                                    .bg(p.pill_bg)
                                    .text_size(px(10.5))
                                    .text_color(p.text_muted)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(rgba(0xef444424)).text_color(rgba(0xf87171ff)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.delete_service(idx, window, cx);
                                    }))
                                    .child("删"),
                            ),
                    ),
            );
        }

        // Inspector panel for the currently selected service
        let inspector = self.config.translation.services.get(self.selected_service_idx).cloned().map(|svc| {
            let sel_idx = self.selected_service_idx;
            let show_secret = self.show_secret_key;

            let mut scope_chips = Vec::new();
            for sc in [ServiceScope::All, ServiceScope::WordOnly, ServiceScope::SentenceOnly] {
                let active = svc.scope == sc;
                scope_chips.push(
                    div()
                        .id(SharedString::from(format!("scope-{}-{:?}", sel_idx, sc)))
                        .px(px(8.5))
                        .py(px(3.5))
                        .rounded(px(7.0))
                        .bg(if active { p.accent_soft } else { p.pill_bg })
                        .border_1()
                        .border_color(if active {
                            p.accent_border
                        } else {
                            transparent_black()
                        })
                        .text_size(px(11.5))
                        .text_color(if active { p.accent } else { p.text_secondary })
                        .cursor(CursorStyle::PointingHand)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.config.translation.services.get_mut(sel_idx) {
                                s.scope = sc;
                                this.persist_and_broadcast(cx);
                            }
                        }))
                        .child(sc.label()),
                );
            }

            let collapse_toggle = self.render_toggle_pill(
                "toggle-svc-collapse",
                svc.collapsed_by_default,
                "默认折叠",
                "默认展开",
                p,
                move |this, _, cx| {
                    if let Some(s) = this.config.translation.services.get_mut(sel_idx) {
                        s.collapsed_by_default = !s.collapsed_by_default;
                        this.persist_and_broadcast(cx);
                    }
                },
                cx,
            );

            let mut panel = div()
                .w_full()
                .min_w_0()
                .rounded(px(11.0))
                .bg(p.surface_bg)
                .border_1()
                .border_color(p.surface_border)
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(11.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(format!("服务配置 · {}", svc.kind.type_label())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(p.text_muted)
                                        .child("修改自动保存并同步到主窗卡片"),
                                ),
                        )
                        .child(collapse_toggle),
                )
                .child(self.render_field_box("显示名称", self.svc_name_input.clone(), p))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.text_secondary)
                                .child("触发范围："),
                        )
                        .children(scope_chips),
                );

            match &svc.kind {
                ServiceKind::YoudaoDict => {
                    panel = panel.child(
                        div()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(p.window_bg)
                            .border_1()
                            .border_color(p.surface_border)
                            .text_size(px(11.5))
                            .text_color(p.text_secondary)
                            .child("内置免 Key 免费查词（国内直连）：输入单词或短语时自动展示美/英音标、词性释义与双语例句；建议范围保持「仅单词/短语」。"),
                    );
                }
                ServiceKind::BingFree => {
                    panel = panel.child(
                        div()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(p.window_bg)
                            .border_1()
                            .border_color(p.surface_border)
                            .text_size(px(11.5))
                            .text_color(p.text_secondary)
                            .child("内置免 Key 微软必应翻译（国内直连、无需代理）：自动缓存会话令牌，中英日韩互译速度快且稳定。"),
                    );
                }
                ServiceKind::GoogleFree => {
                    panel = panel.child(
                        div()
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(8.0))
                            .bg(p.window_bg)
                            .border_1()
                            .border_color(p.surface_border)
                            .text_size(px(11.5))
                            .text_color(p.text_secondary)
                            .child("内置免 Key Google 翻译（支持 100+ 语种）：自动继承 Windows 系统代理（如 Clash/V2Ray），开代理即可秒连。"),
                    );
                }
                ServiceKind::OpenAiCompat { base_url, .. } => {
                    let mut preset_chips = Vec::new();
                    for preset in LLM_PRESETS {
                        let is_p = base_url.trim_end_matches('/') == preset.base_url;
                        let pl = preset.label;
                        let pu = preset.base_url;
                        let pm = preset.model;
                        preset_chips.push(
                            div()
                                .id(SharedString::from(format!("llm-pre-{sel_idx}-{pl}")))
                                .px(px(8.5))
                                .py(px(3.5))
                                .rounded(px(7.0))
                                .bg(if is_p { p.accent_soft } else { p.pill_bg })
                                .border_1()
                                .border_color(if is_p {
                                    p.accent_border
                                } else {
                                    transparent_black()
                                })
                                .text_size(px(11.5))
                                .text_color(if is_p { p.accent } else { p.text_secondary })
                                .cursor(CursorStyle::PointingHand)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.apply_llm_preset_to_selected(pl, pu, pm, window, cx);
                                }))
                                .child(pl),
                        );
                    }

                    panel = panel
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(p.text_muted)
                                        .child("一键预设："),
                                )
                                .children(preset_chips),
                        )
                        .child(self.render_field_box("Base URL", self.svc_url_input.clone(), p))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.5))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.text_secondary)
                                                .child("API Key"),
                                        )
                                        .child(
                                            div()
                                                .id("toggle-secret-llm")
                                                .text_size(px(11.0))
                                                .text_color(p.accent)
                                                .cursor(CursorStyle::PointingHand)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.show_secret_key = !this.show_secret_key;
                                                    let masked = !this.show_secret_key;
                                                    this.svc_key_input.update(cx, |i, cx| {
                                                        i.set_masked(masked, cx);
                                                    });
                                                    cx.notify();
                                                }))
                                                .child(if show_secret {
                                                    "隐藏 Key"
                                                } else {
                                                    "显示 Key"
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(10.0))
                                        .py(px(3.0))
                                        .rounded(px(8.0))
                                        .bg(p.window_bg)
                                        .border_1()
                                        .border_color(p.surface_border)
                                        .child(self.svc_key_input.clone()),
                                ),
                        )
                        .child(self.render_field_box("模型名称 (Model)", self.svc_model_input.clone(), p))
                        .child(self.render_field_box(
                            "系统提示词 (System Prompt)",
                            self.svc_prompt_input.clone(),
                            p,
                        ));
                }
                ServiceKind::DeepL { use_free_api, .. } => {
                    let is_free = *use_free_api;
                    panel = panel
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .id("svc-deepl-free")
                                        .px(px(9.0))
                                        .py(px(3.5))
                                        .rounded(px(7.0))
                                        .bg(if is_free { p.accent_soft } else { p.pill_bg })
                                        .border_1()
                                        .border_color(if is_free {
                                            p.accent_border
                                        } else {
                                            transparent_black()
                                        })
                                        .text_size(px(11.5))
                                        .text_color(if is_free { p.accent } else { p.text_secondary })
                                        .cursor(CursorStyle::PointingHand)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) =
                                                this.config.translation.services.get_mut(sel_idx)
                                                && let ServiceKind::DeepL { use_free_api, .. } =
                                                    &mut s.kind
                                            {
                                                *use_free_api = true;
                                                this.persist_and_broadcast(cx);
                                            }
                                        }))
                                        .child("Free API (api-free.deepl.com)"),
                                )
                                .child(
                                    div()
                                        .id("svc-deepl-pro")
                                        .px(px(9.0))
                                        .py(px(3.5))
                                        .rounded(px(7.0))
                                        .bg(if !is_free { p.accent_soft } else { p.pill_bg })
                                        .border_1()
                                        .border_color(if !is_free {
                                            p.accent_border
                                        } else {
                                            transparent_black()
                                        })
                                        .text_size(px(11.5))
                                        .text_color(if !is_free { p.accent } else { p.text_secondary })
                                        .cursor(CursorStyle::PointingHand)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) =
                                                this.config.translation.services.get_mut(sel_idx)
                                                && let ServiceKind::DeepL { use_free_api, .. } =
                                                    &mut s.kind
                                            {
                                                *use_free_api = false;
                                                this.persist_and_broadcast(cx);
                                            }
                                        }))
                                        .child("Pro API (api.deepl.com)"),
                                ),
                        )
                        .child(self.render_field_box("DeepL Auth Key", self.svc_key_input.clone(), p));
                }
                ServiceKind::CustomHttp { method, .. } => {
                    let is_post = !method.eq_ignore_ascii_case("GET");
                    panel = panel
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(p.text_secondary)
                                        .child("请求方式："),
                                )
                                .child(
                                    div()
                                        .id("http-post")
                                        .px(px(9.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(if is_post { p.accent_soft } else { p.pill_bg })
                                        .text_size(px(11.5))
                                        .text_color(if is_post { p.accent } else { p.text_secondary })
                                        .cursor(CursorStyle::PointingHand)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) =
                                                this.config.translation.services.get_mut(sel_idx)
                                                && let ServiceKind::CustomHttp { method, .. } =
                                                    &mut s.kind
                                            {
                                                *method = "POST".into();
                                                this.persist_and_broadcast(cx);
                                            }
                                        }))
                                        .child("POST"),
                                )
                                .child(
                                    div()
                                        .id("http-get")
                                        .px(px(9.0))
                                        .py(px(3.0))
                                        .rounded(px(6.0))
                                        .bg(if !is_post { p.accent_soft } else { p.pill_bg })
                                        .text_size(px(11.5))
                                        .text_color(if !is_post { p.accent } else { p.text_secondary })
                                        .cursor(CursorStyle::PointingHand)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) =
                                                this.config.translation.services.get_mut(sel_idx)
                                                && let ServiceKind::CustomHttp { method, .. } =
                                                    &mut s.kind
                                            {
                                                *method = "GET".into();
                                                this.persist_and_broadcast(cx);
                                            }
                                        }))
                                        .child("GET"),
                                ),
                        )
                        .child(self.render_field_box(
                            "URL（支持 {{text}} / {{from}} / {{to}}）",
                            self.svc_url_input.clone(),
                            p,
                        ))
                        .child(self.render_field_box(
                            "Headers（Key: Value，多行或单行）",
                            self.svc_headers_input.clone(),
                            p,
                        ))
                        .child(self.render_field_box(
                            "Body 模板（{{text}} 自动 JSON 转义）",
                            self.svc_body_input.clone(),
                            p,
                        ))
                        .child(self.render_field_box(
                            "响应 JSON 提取路径（如 data 或 translations.0.text）",
                            self.svc_json_path_input.clone(),
                            p,
                        ));
                }
            }

            panel
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pt(px(2.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(p.text_muted)
                                .child("点击右侧按钮可直接发真实请求验证该服务"),
                        )
                        .child(
                            div()
                                .id("btn-test-selected-svc")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(7.0))
                                .bg(p.accent)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xffffffff))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|s| s.opacity(0.9))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.run_selected_service_test(cx);
                                }))
                                .child("测试翻译"),
                        ),
                )
                .children(self.render_test_banner(&self.service_test, p))
        });

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Service List Card
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .p(px(13.0))
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child("已配置翻译服务（按顺序并发展示）"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child("支持同时挂载多个免费服务、多个大模型实例或自定义 HTTP 接口，点击条目编辑详情"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(a1)
                            .child(a2)
                            .child(a3)
                            .child(a4)
                            .child(a5)
                            .child(a6),
                    )
                    .children(service_rows),
            )
            .children(inspector)
    }

    fn render_conflict_banner(
        &self,
        action: HotkeyAction,
        attempted_binding: Option<&HotkeyBinding>,
        report: &ConflictReport,
        is_pending: bool,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let attempted_str = attempted_binding.map(|b| b.display()).unwrap_or_default();

        match report {
            ConflictReport::Unbound => None,
            ConflictReport::Ok { is_registered } => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(9.0))
                    .py(px(5.0))
                    .rounded(px(7.0))
                    .bg(p.success_soft)
                    .text_size(px(11.5))
                    .text_color(p.success)
                    .child(if *is_registered {
                        "✓ Win32 全局热键已生效 · 无冲突"
                    } else {
                        "✓ 已验证可用 · 无冲突"
                    }),
            ),
            ConflictReport::CommonAppWarning {
                app_hint,
                is_registered,
                suggestions,
            } => {
                let mut chips = Vec::new();
                for (i, sug) in suggestions.iter().enumerate() {
                    let s = sug.clone();
                    chips.push(
                        div()
                            .id(SharedString::from(format!("warn-sug-{}-{i}", action.id())))
                            .px(px(7.5))
                            .py(px(2.5))
                            .rounded(px(6.0))
                            .bg(p.window_bg)
                            .border_1()
                            .border_color(p.surface_border)
                            .text_size(px(11.0))
                            .text_color(p.text_primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|st| st.bg(p.surface_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.adopt_suggested_hotkey(action, s.clone(), cx);
                            }))
                            .child(format!("改用 {}", sug.compact())),
                    );
                }
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(8.0))
                        .bg(p.warning_soft)
                        .border_1()
                        .border_color(p.warning)
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.warning)
                                .child(format!(
                                    "⚠ 常见软件冲突提醒：{app_hint}（{}）",
                                    if *is_registered {
                                        "当前本机未占用，已生效"
                                    } else {
                                        "当前未占用"
                                    }
                                )),
                        )
                        .when(!chips.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(p.text_secondary)
                                            .child("实测空闲推荐："),
                                    )
                                    .children(chips),
                            )
                        }),
                )
            }
            ConflictReport::InternalConflict {
                conflicting_action,
                suggestions,
            } => {
                let other = *conflicting_action;
                let mut chips = Vec::new();
                for (i, sug) in suggestions.iter().enumerate() {
                    let s = sug.clone();
                    chips.push(
                        div()
                            .id(SharedString::from(format!("int-sug-{}-{i}", action.id())))
                            .px(px(7.5))
                            .py(px(2.5))
                            .rounded(px(6.0))
                            .bg(p.window_bg)
                            .border_1()
                            .border_color(p.surface_border)
                            .text_size(px(11.0))
                            .text_color(p.text_primary)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|st| st.bg(p.surface_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.adopt_suggested_hotkey(action, s.clone(), cx);
                            }))
                            .child(format!("采用 {}", sug.compact())),
                    );
                }

                let override_binding = attempted_binding.cloned();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(rgba(0xef44441f))
                        .border_1()
                        .border_color(rgba(0xf8717166))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf87171ff))
                                .child(format!(
                                    "✕ 应用内冲突：{attempted_str} 已分配给「{}」",
                                    other.title()
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .when_some(override_binding, |el, b| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "override-{}",
                                                action.id()
                                            )))
                                            .px(px(8.5))
                                            .py(px(3.0))
                                            .rounded(px(6.0))
                                            .bg(rgba(0xef444438))
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgba(0xfca5a5ff))
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(|s| s.opacity(0.88))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.force_override_internal_conflict(
                                                    action,
                                                    other,
                                                    b.clone(),
                                                    cx,
                                                );
                                            }))
                                            .child("覆盖并解绑原功能"),
                                    )
                                })
                                .children(chips)
                                .when(is_pending, |el| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "dismiss-{}",
                                                action.id()
                                            )))
                                            .px(px(7.0))
                                            .py(px(3.0))
                                            .rounded(px(6.0))
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(|s| s.text_color(p.text_primary))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pending_conflict = None;
                                                cx.notify();
                                            }))
                                            .child("放弃"),
                                    )
                                }),
                        ),
                )
            }
            ConflictReport::OccupiedByExternal {
                known_app_hint,
                suggestions,
            } => {
                let mut chips = Vec::new();
                for (i, sug) in suggestions.iter().enumerate() {
                    let s = sug.clone();
                    chips.push(
                        div()
                            .id(SharedString::from(format!("ext-sug-{}-{i}", action.id())))
                            .px(px(7.5))
                            .py(px(2.5))
                            .rounded(px(6.0))
                            .bg(p.accent_soft)
                            .border_1()
                            .border_color(p.accent_border)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.accent)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|st| st.opacity(0.88))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.adopt_suggested_hotkey(action, s.clone(), cx);
                            }))
                            .child(format!("一键改用 {}", sug.compact())),
                    );
                }
                let hint_extra = known_app_hint
                    .as_ref()
                    .map(|h| format!(" · 极可能是：{h}"))
                    .unwrap_or_default();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(rgba(0xef44441f))
                        .border_1()
                        .border_color(rgba(0xf8717166))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf87171ff))
                                .child(format!(
                                    "✕ 系统热键占用：{attempted_str} 已被当前运行的其他程序注册 (Win32 1409){hint_extra}"
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(p.text_secondary)
                                        .child("本机实测空闲推荐："),
                                )
                                .children(chips)
                                .when(is_pending, |el| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "dismiss-ext-{}",
                                                action.id()
                                            )))
                                            .px(px(7.0))
                                            .py(px(3.0))
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .cursor(CursorStyle::PointingHand)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pending_conflict = None;
                                                cx.notify();
                                            }))
                                            .child("保持原键"),
                                    )
                                }),
                        ),
                )
            }
            ConflictReport::SystemReserved {
                reason,
                suggestions,
            }
            | ConflictReport::Invalid {
                reason,
                suggestions,
            } => {
                let mut chips = Vec::new();
                for (i, sug) in suggestions.iter().enumerate() {
                    let s = sug.clone();
                    chips.push(
                        div()
                            .id(SharedString::from(format!("res-sug-{}-{i}", action.id())))
                            .px(px(7.5))
                            .py(px(2.5))
                            .rounded(px(6.0))
                            .bg(p.accent_soft)
                            .border_1()
                            .border_color(p.accent_border)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.accent)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|st| st.opacity(0.88))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.adopt_suggested_hotkey(action, s.clone(), cx);
                            }))
                            .child(format!("采用 {}", sug.compact())),
                    );
                }
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(rgba(0xef44441f))
                        .border_1()
                        .border_color(rgba(0xf8717166))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgba(0xf87171ff))
                                .child(format!("✕ 不可用 ({attempted_str})：{reason}")),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(p.text_secondary)
                                        .child("本机实测空闲推荐："),
                                )
                                .children(chips)
                                .when(is_pending, |el| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "dismiss-res-{}",
                                                action.id()
                                            )))
                                            .px(px(7.0))
                                            .py(px(3.0))
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .cursor(CursorStyle::PointingHand)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pending_conflict = None;
                                                cx.notify();
                                            }))
                                            .child("取消"),
                                    )
                                }),
                        ),
                )
            }
        }
    }

    fn render_hotkeys_tab(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let total_conflicts = self.conflict_count();
        let total_warnings = self
            .conflict_reports
            .values()
            .filter(|r| r.is_warning())
            .count();

        let mut rows = Vec::new();
        for action in HotkeyAction::ALL {
            let is_recording = self.recording_action == Some(action);
            let current_binding = self.config.hotkeys.get(action).cloned();
            let pending_for_action = self
                .pending_conflict
                .as_ref()
                .filter(|pc| pc.action == action);

            let (banner_binding, banner_report, is_pending) = if let Some(pc) = pending_for_action {
                (Some(pc.candidate.clone()), pc.report.clone(), true)
            } else {
                let rep = self
                    .conflict_reports
                    .get(&action)
                    .cloned()
                    .unwrap_or(ConflictReport::Unbound);
                (current_binding.clone(), rep, false)
            };

            let keycap_text = if is_recording {
                "请按下组合键… (Esc 取消)".to_string()
            } else if let Some(b) = current_binding.as_ref() {
                b.display()
            } else {
                "点击录制快捷键".to_string()
            };

            let has_binding = current_binding.is_some();
            let banner = self.render_conflict_banner(
                action,
                banner_binding.as_ref(),
                &banner_report,
                is_pending,
                p,
                cx,
            );

            rows.push(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(if is_recording {
                        p.accent
                    } else if banner_report.is_blocking_conflict() {
                        rgba(0xf8717166).into()
                    } else {
                        p.surface_border
                    })
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text_primary)
                                            .child(action.title()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.text_muted)
                                            .child(action.description()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("rec-{}", action.id())))
                                            .px(px(11.0))
                                            .py(px(5.5))
                                            .rounded(px(8.0))
                                            .bg(if is_recording {
                                                p.accent_soft
                                            } else {
                                                p.window_bg
                                            })
                                            .border_1()
                                            .border_color(if is_recording {
                                                p.accent
                                            } else {
                                                p.surface_border
                                            })
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if is_recording {
                                                p.accent
                                            } else if has_binding {
                                                p.text_primary
                                            } else {
                                                p.text_muted
                                            })
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(|s| s.border_color(p.accent_border))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.pending_conflict = None;
                                                if this.recording_action == Some(action) {
                                                    this.recording_action = None;
                                                } else {
                                                    this.recording_action = Some(action);
                                                    window.focus(&this.focus_handle, cx);
                                                }
                                                cx.notify();
                                            }))
                                            .child(keycap_text),
                                    )
                                    .when(has_binding && !is_recording, |el| {
                                        el.child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "clr-{}",
                                                    action.id()
                                                )))
                                                .px(px(7.0))
                                                .py(px(5.5))
                                                .rounded(px(7.0))
                                                .bg(p.pill_bg)
                                                .text_size(px(11.0))
                                                .text_color(p.text_muted)
                                                .cursor(CursorStyle::PointingHand)
                                                .hover(|s| {
                                                    s.bg(p.surface_hover).text_color(p.text_primary)
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.pending_conflict = None;
                                                    this.config.hotkeys.set(action, None);
                                                    this.apply_hotkeys_and_rescan(cx);
                                                }))
                                                .child("清除"),
                                        )
                                    }),
                            ),
                    )
                    .children(banner),
            );
        }

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Summary HUD bar
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .p(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.5))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if total_conflicts > 0 {
                                        rgba(0xf87171ff).into()
                                    } else if total_warnings > 0 {
                                        p.warning
                                    } else {
                                        p.success
                                    })
                                    .child(if total_conflicts > 0 {
                                        format!("检测到 {total_conflicts} 处快捷键冲突，可点击下方推荐键一键解决")
                                    } else if total_warnings > 0 {
                                        format!("全部全局热键已生效 · 有 {total_warnings} 项常见软件冲突提醒")
                                    } else {
                                        "全部全局热键已实时探测通过 · 零冲突".into()
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child("三层智能检测：应用内重复 · 微信/QQ/Snipaste/系统保留库 · Win32 实时占用探测"),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("btn-rescan-hotkeys")
                                    .px(px(9.0))
                                    .py(px(5.0))
                                    .rounded(px(7.0))
                                    .bg(p.accent_soft)
                                    .border_1()
                                    .border_color(p.accent_border)
                                    .text_size(px(11.5))
                                    .text_color(p.accent)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.opacity(0.88))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pending_conflict = None;
                                        this.apply_hotkeys_and_rescan(cx);
                                    }))
                                    .child("重新扫描"),
                            )
                            .child(
                                div()
                                    .id("btn-reset-hotkeys")
                                    .px(px(9.0))
                                    .py(px(5.0))
                                    .rounded(px(7.0))
                                    .bg(p.pill_bg)
                                    .text_size(px(11.5))
                                    .text_color(p.text_secondary)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|s| s.bg(p.surface_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pending_conflict = None;
                                        this.recording_action = None;
                                        this.config.hotkeys = HotkeyConfig::default();
                                        this.apply_hotkeys_and_rescan(cx);
                                    }))
                                    .child("恢复默认"),
                            ),
                    ),
            )
            .children(rows)
    }

    fn render_ocr_tab(&self, p: &KipPalette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active_engine = self.config.ocr.engine;
        let active_model = self.config.ocr.model_set.clone();
        let idle_mins = self.config.ocr.idle_unload_minutes;
        let loaded_model = self.ocr_manager.is_loaded_in_memory();
        let is_downloading = matches!(self.ocr_download, ModelDownloadState::Downloading { .. });

        let engine_card = |id: &'static str,
                           kind: OcrEngineKind,
                           title: &'static str,
                           desc: &'static str,
                           cx: &mut Context<Self>| {
            let selected = active_engine == kind;
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .p(px(10.0))
                .rounded(px(9.0))
                .bg(if selected { p.accent_soft } else { p.window_bg })
                .border_1()
                .border_color(if selected { p.accent } else { p.surface_border })
                .cursor(CursorStyle::PointingHand)
                .hover(|s| if selected { s } else { s.bg(p.surface_hover) })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.config.ocr.engine = kind;
                    this.persist_and_broadcast(cx);
                }))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if selected { p.accent } else { p.text_primary })
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child(desc),
                )
        };

        let e1 = engine_card(
            "ocr-eng-system",
            OcrEngineKind::System,
            "系统原生 OCR",
            "零下载，已带小图放大与深色反相增强；依赖系统语言包",
            cx,
        );
        let e2 = engine_card(
            "ocr-eng-rapid",
            OcrEngineKind::RapidOcr,
            "PP-OCR 离线高精度",
            "纯 CPU 30–60ms，中英日代码小字极准，不依赖系统包",
            cx,
        );
        let e3 = engine_card(
            "ocr-eng-vlm",
            OcrEngineKind::VisionLlm,
            "视觉大模型 VLM",
            "复用已配置大模型（Gemini / GPT-4o），全语种与公式通吃",
            cx,
        );

        let mut model_rows = Vec::new();
        for opt in OCR_MODEL_OPTIONS {
            let st = OcrManager::local_status(opt.id);
            let selected = active_model == opt.id;
            let opt_id = opt.id;
            let size_label = if st.ready {
                format!("{:.1} MB", st.downloaded_bytes as f64 / (1024.0 * 1024.0))
            } else {
                opt.approx_size.to_string()
            };

            model_rows.push(
                div()
                    .w_full()
                    .min_w_0()
                    .p(px(10.0))
                    .rounded(px(9.0))
                    .bg(if selected { p.accent_soft } else { p.window_bg })
                    .border_1()
                    .border_color(if selected {
                        p.accent_border
                    } else {
                        p.surface_border
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("sel-model-{opt_id}")))
                            .flex_1()
                            .min_w_0()
                            .cursor(CursorStyle::PointingHand)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.config.ocr.model_set = opt_id.to_string();
                                if OcrManager::local_status(opt_id).ready {
                                    this.config.ocr.engine = OcrEngineKind::RapidOcr;
                                }
                                this.persist_and_broadcast(cx);
                            }))
                            .flex()
                            .flex_col()
                            .gap(px(2.5))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if selected {
                                                p.accent
                                            } else {
                                                p.text_primary
                                            })
                                            .child(opt.title),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .rounded(px(5.0))
                                            .bg(if st.ready { p.success_soft } else { p.pill_bg })
                                            .text_size(px(10.5))
                                            .text_color(if st.ready {
                                                p.success
                                            } else {
                                                p.text_muted
                                            })
                                            .child(if st.ready {
                                                format!("✓ 已就绪 · {size_label}")
                                            } else {
                                                format!("未下载 · {size_label}")
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child(opt.subtitle),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(!st.ready, |el| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("dl-{opt_id}")))
                                        .px(px(10.0))
                                        .py(px(5.0))
                                        .rounded(px(7.0))
                                        .bg(p.accent)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgba(0xffffffff))
                                        .cursor(if is_downloading {
                                            CursorStyle::Arrow
                                        } else {
                                            CursorStyle::PointingHand
                                        })
                                        .opacity(if is_downloading { 0.55 } else { 1.0 })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.start_model_download(opt_id, cx);
                                        }))
                                        .child("一键下载"),
                                )
                            })
                            .when(st.ready, |el| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("use-{opt_id}")))
                                        .px(px(9.0))
                                        .py(px(4.5))
                                        .rounded(px(7.0))
                                        .bg(
                                            if selected && active_engine == OcrEngineKind::RapidOcr
                                            {
                                                p.success_soft
                                            } else {
                                                p.pill_bg
                                            },
                                        )
                                        .text_size(px(11.5))
                                        .text_color(
                                            if selected && active_engine == OcrEngineKind::RapidOcr
                                            {
                                                p.success
                                            } else {
                                                p.text_primary
                                            },
                                        )
                                        .cursor(CursorStyle::PointingHand)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.config.ocr.model_set = opt_id.to_string();
                                            this.config.ocr.engine = OcrEngineKind::RapidOcr;
                                            this.persist_and_broadcast(cx);
                                        }))
                                        .child(
                                            if selected && active_engine == OcrEngineKind::RapidOcr
                                            {
                                                "使用中"
                                            } else {
                                                "启用"
                                            },
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("del-{opt_id}")))
                                        .px(px(8.0))
                                        .py(px(4.5))
                                        .rounded(px(7.0))
                                        .bg(p.pill_bg)
                                        .text_size(px(11.0))
                                        .text_color(p.text_muted)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| {
                                            s.bg(rgba(0xef444424)).text_color(rgba(0xf87171ff))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let _ = this.ocr_manager.delete_local_model(opt_id);
                                            this.ocr_download = ModelDownloadState::Idle;
                                            cx.notify();
                                        }))
                                        .child("删除"),
                                )
                            }),
                    ),
            );
        }

        let download_banner = match &self.ocr_download {
            ModelDownloadState::Idle => None,
            ModelDownloadState::Downloading { progress, .. } => Some(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(p.accent_soft)
                    .border_1()
                    .border_color(p.accent_border)
                    .text_size(px(11.5))
                    .text_color(p.accent)
                    .child(progress.clone()),
            ),
            ModelDownloadState::Done(msg) => Some(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(p.success_soft)
                    .text_size(px(11.5))
                    .text_color(p.success)
                    .child(format!("✓ {msg}")),
            ),
            ModelDownloadState::Error(err) => Some(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(rgba(0xef444422))
                    .text_size(px(11.5))
                    .text_color(rgba(0xf87171ff))
                    .child(format!("✕ 下载失败：{err}")),
            ),
        };

        let mut idle_chips = Vec::new();
        for (mins, label) in [
            (3u32, "3 分钟"),
            (5, "5 分钟"),
            (15, "15 分钟"),
            (0, "常驻不卸载"),
        ] {
            let active = idle_mins == mins;
            idle_chips.push(
                div()
                    .id(SharedString::from(format!("idle-{mins}")))
                    .px(px(8.5))
                    .py(px(3.5))
                    .rounded(px(7.0))
                    .bg(if active { p.accent_soft } else { p.pill_bg })
                    .border_1()
                    .border_color(if active {
                        p.accent_border
                    } else {
                        transparent_black()
                    })
                    .text_size(px(11.5))
                    .text_color(if active { p.accent } else { p.text_secondary })
                    .cursor(CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.config.ocr.idle_unload_minutes = mins;
                        this.persist_and_broadcast(cx);
                    }))
                    .child(label),
            );
        }

        let fallback_toggle = self.render_toggle_pill(
            "toggle-ocr-fallback",
            self.config.ocr.fallback_to_system,
            "开启",
            "关闭",
            p,
            |this, _, cx| {
                this.config.ocr.fallback_to_system = !this.config.ocr.fallback_to_system;
                this.persist_and_broadcast(cx);
            },
            cx,
        );

        let models_dir = KipConfig::models_dir().to_string_lossy().into_owned();

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Engine selector
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("截图 OCR 引擎选择"),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .gap(px(8.0))
                            .child(e1)
                            .child(e2)
                            .child(e3),
                    ),
            )
            // Offline ONNX models card
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child("离线高精度模型包（ModelScope 国内高速源）"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(p.text_muted)
                                    .child("纯 CPU 即可毫秒级推理，无需独立显卡；首次截图时懒加载进内存"),
                            ),
                    )
                    .children(download_banner)
                    .children(model_rows),
            )
            // Memory & fallback card
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(11.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_primary)
                                            .child("内存驻留与空闲自动卸载"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .child(match loaded_model.as_deref() {
                                                Some(name) => {
                                                    format!("当前内存已加载模型：{name}（空闲到期将自动释放）")
                                                }
                                                None => {
                                                    "当前未占用模型内存（下次使用离线 OCR 时懒加载）".into()
                                                }
                                            }),
                                    ),
                            )
                            .when(loaded_model.is_some(), |el| {
                                el.child(
                                    div()
                                        .id("btn-unload-ocr")
                                        .flex_none()
                                        .px(px(9.0))
                                        .py(px(4.5))
                                        .rounded(px(7.0))
                                        .bg(p.pill_bg)
                                        .text_size(px(11.5))
                                        .text_color(p.text_primary)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.bg(p.surface_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.ocr_manager.unload_now();
                                            cx.notify();
                                        }))
                                        .child("立即释放内存"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(p.text_secondary)
                                    .child("空闲自动释放："),
                            )
                            .children(idle_chips),
                    )
                    .child(div().h(px(1.0)).w_full().bg(p.divider))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_primary)
                                            .child("未下载模型时自动回退至系统 OCR"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .child(format!("模型目录：{models_dir}")),
                                    ),
                            )
                            .child(fallback_toggle),
                    ),
            )
    }

    fn render_general_tab(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dark = self.config.dark_mode;
        let hide_toggle = self.render_toggle_pill(
            "toggle-hide-capture",
            self.config.hide_on_capture,
            "开启",
            "关闭",
            p,
            |this, _, cx| {
                this.config.hide_on_capture = !this.config.hide_on_capture;
                this.persist_and_broadcast(cx);
            },
            cx,
        );
        let auto_copy_toggle = self.render_toggle_pill(
            "toggle-auto-copy",
            self.config.auto_copy_ocr,
            "开启",
            "关闭",
            p,
            |this, _, cx| {
                this.config.auto_copy_ocr = !this.config.auto_copy_ocr;
                this.persist_and_broadcast(cx);
            },
            cx,
        );
        let minimize_tray_toggle = self.render_toggle_pill(
            "toggle-minimize-tray",
            self.config.minimize_to_tray,
            "开启",
            "关闭",
            p,
            |this, _, cx| {
                this.config.minimize_to_tray = !this.config.minimize_to_tray;
                this.persist_and_broadcast(cx);
            },
            cx,
        );
        let start_minimized_toggle = self.render_toggle_pill(
            "toggle-start-minimized",
            self.config.start_minimized,
            "开启",
            "关闭",
            p,
            |this, _, cx| {
                this.config.start_minimized = !this.config.start_minimized;
                this.persist_and_broadcast(cx);
            },
            cx,
        );

        let cfg_path = KipConfig::config_path().to_string_lossy().into_owned();
        let update_card = self.render_update_card(p, cx);

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(update_card)
            .child(
                div()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("外观主题"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("theme-dark-card")
                                    .flex_1()
                                    .p(px(11.0))
                                    .rounded(px(9.0))
                                    .bg(if dark { p.accent_soft } else { p.window_bg })
                                    .border_1()
                                    .border_color(if dark {
                                        p.accent
                                    } else {
                                        p.surface_border
                                    })
                                    .cursor(CursorStyle::PointingHand)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_theme_dark(true, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text_primary)
                                            .child("深色 · Obsidian"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .child("高对比微光描边，夜间阅读更柔和"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("theme-light-card")
                                    .flex_1()
                                    .p(px(11.0))
                                    .rounded(px(9.0))
                                    .bg(if !dark { p.accent_soft } else { p.window_bg })
                                    .border_1()
                                    .border_color(if !dark {
                                        p.accent
                                    } else {
                                        p.surface_border
                                    })
                                    .cursor(CursorStyle::PointingHand)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_theme_dark(false, cx);
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text_primary)
                                            .child("浅色 · Porcelain"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .child("经典 macOS Bob 清爽明亮风格"),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_primary)
                                            .child("截图识别时自动隐藏 Kip 主窗"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.text_muted)
                                            .child("关闭 DWM 淡出动画瞬时隐藏，避免遮挡目标文字"),
                                    ),
                            )
                            .child(hide_toggle),
                    )
                    .child(div().h(px(1.0)).w_full().bg(p.divider))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_primary)
                                            .child("OCR 识别成功后自动复制原文"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.text_muted)
                                            .child("普通截图识别后同时将提取的文本写入剪贴板"),
                                    ),
                            )
                            .child(auto_copy_toggle),
                    )
                    .child(div().h(px(1.0)).w_full().bg(p.divider))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_primary)
                                            .child("点击关闭按钮（×）时最小化到状态栏托盘"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.text_muted)
                                            .child("保持后台极低内存常驻，右键状态栏图标或按 Ctrl+Q 可彻底退出"),
                                    ),
                            )
                            .child(minimize_tray_toggle),
                    )
                    .child(div().h(px(1.0)).w_full().bg(p.divider))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_primary)
                                            .child("启动时静默驻留状态栏"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.text_muted)
                                            .child("打开 Kip 时直接隐藏到右下角状态栏，不主动弹出主窗口"),
                                    ),
                            )
                            .child(start_minimized_toggle),
                    ),
            )
            .child(
                div()
                    .rounded(px(11.0))
                    .bg(p.surface_bg)
                    .border_1()
                    .border_color(p.surface_border)
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child("本地配置文件路径"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(p.text_muted)
                            .child(cfg_path),
                    ),
            )
    }

    fn render_update_card(
        &self,
        p: &KipPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let auto_check_toggle = self.render_toggle_pill(
            "toggle-update-auto-check",
            self.config.update.auto_check,
            "开启",
            "关闭",
            p,
            |this, _, cx| {
                this.config.update.auto_check = !this.config.update.auto_check;
                this.persist_and_broadcast(cx);
            },
            cx,
        );
        let prerelease_toggle = self.render_toggle_pill(
            "toggle-update-prerelease",
            self.config.update.include_prerelease,
            "开启",
            "关闭",
            p,
            |this, _, cx| {
                this.config.update.include_prerelease = !this.config.update.include_prerelease;
                this.persist_and_broadcast(cx);
            },
            cx,
        );

        let repo_releases_url = releases_page_url(&self.config.update);
        let last_checked_text = format_relative_checked(self.config.update.last_checked_epoch);

        let is_busy = matches!(
            self.update_state,
            UpdateState::Checking
                | UpdateState::Downloading { .. }
                | UpdateState::Preparing { .. }
                | UpdateState::Installing { .. }
        );

        let mut header_actions = div().flex_none().flex().items_center().gap(px(6.0));
        match &self.update_state {
            UpdateState::Downloading { .. } => {
                header_actions = header_actions.child(
                    div()
                        .id("btn-update-cancel")
                        .flex_none()
                        .px(px(10.0))
                        .py(px(4.5))
                        .rounded(px(7.0))
                        .bg(rgba(0xef444422))
                        .border_1()
                        .border_color(rgba(0xf8717155))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(0xf87171ff))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.opacity(0.88))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.updater.cancel_download();
                            cx.notify();
                        }))
                        .child("取消下载"),
                );
            }
            UpdateState::ReadyToInstall(_) => {
                header_actions = header_actions.child(
                    div()
                        .id("btn-update-restart-apply")
                        .flex_none()
                        .px(px(11.0))
                        .py(px(4.5))
                        .rounded(px(7.0))
                        .bg(p.success)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(0xffffffff))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.opacity(0.9))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.trigger_apply_update(cx);
                        }))
                        .child("立即重启并更新"),
                );
            }
            _ => {
                header_actions = header_actions.child(
                    div()
                        .id("btn-update-check-now")
                        .flex_none()
                        .px(px(10.5))
                        .py(px(4.5))
                        .rounded(px(7.0))
                        .bg(if is_busy { p.pill_bg } else { p.accent })
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if is_busy {
                            p.text_muted
                        } else {
                            rgba(0xffffffff).into()
                        })
                        .cursor(if is_busy {
                            CursorStyle::Arrow
                        } else {
                            CursorStyle::PointingHand
                        })
                        .when(!is_busy, |el| {
                            el.hover(|s| s.opacity(0.9))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.trigger_update_check(cx);
                                }))
                        })
                        .child(match &self.update_state {
                            UpdateState::Checking => "正在检查…",
                            UpdateState::Preparing { .. } => "正在准备…",
                            UpdateState::Installing { .. } => "正在重启…",
                            _ => "检查更新",
                        }),
                );
            }
        }

        let mut card = div()
            .w_full()
            .min_w_0()
            .flex_none()
            .rounded(px(11.0))
            .bg(p.surface_bg)
            .border_1()
            .border_color(p.surface_border)
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            // Header row: title + version badge + primary button
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        div()
                                            .text_size(px(14.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text_primary)
                                            .child("应用更新"),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .px(px(6.5))
                                            .py(px(1.5))
                                            .rounded(px(999.0))
                                            .bg(p.accent_soft)
                                            .border_1()
                                            .border_color(p.accent_border)
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.accent)
                                            .child(format!("v{CURRENT_VERSION}")),
                                    ),
                            )
                            .child(div().text_size(px(11.5)).text_color(p.text_muted).child(
                                format!(
                                    "GitHub Releases ({}) · 上次检查：{last_checked_text}",
                                    self.config.update.effective_repo()
                                ),
                            )),
                    )
                    .child(header_actions),
            );

        // Dynamic status panel
        match &self.update_state {
            UpdateState::Idle => {}
            UpdateState::Checking => {
                card = card.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(p.accent_soft)
                        .text_size(px(12.0))
                        .text_color(p.accent)
                        .child("正在连接 GitHub Releases 检查最新版本…"),
                );
            }
            UpdateState::UpToDate { note, .. } => {
                let msg = note
                    .clone()
                    .unwrap_or_else(|| format!("✓ 当前 v{CURRENT_VERSION} 已是最新版本"));
                card = card.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(p.success_soft)
                        .text_size(px(12.0))
                        .text_color(p.success)
                        .child(msg),
                );
            }
            UpdateState::Available(release) => {
                let release_for_dl = release.clone();
                let release_url = release.html_url.clone();
                let version_for_skip = release.version.clone();
                let has_asset = release.asset.is_some();
                let asset_meta = release.asset.as_ref().map(|a| {
                    if a.size > 0 {
                        format!("{} ({})", a.name, format_bytes(a.size))
                    } else {
                        a.name.clone()
                    }
                });
                let notes_text = if release.notes.is_empty() {
                    "该版本未附带更新说明。".to_string()
                } else {
                    release.notes.clone()
                };

                let mut box_el = div()
                    .w_full()
                    .min_w_0()
                    .p(px(11.0))
                    .rounded(px(9.0))
                    .bg(p.window_bg)
                    .border_1()
                    .border_color(p.accent_border)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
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
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text_primary)
                                            .child(
                                                if release.title.is_empty()
                                                    || release.title.eq_ignore_ascii_case(&format!(
                                                        "v{}",
                                                        release.version
                                                    ))
                                                    || release.title == release.version
                                                {
                                                    format!("发现新版本 v{}", release.version)
                                                } else {
                                                    format!(
                                                        "发现新版本 v{} · {}",
                                                        release.version, release.title
                                                    )
                                                },
                                            ),
                                    )
                                    .when(release.prerelease, |el| {
                                        el.child(
                                            div()
                                                .flex_none()
                                                .px(px(5.5))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(p.warning_soft)
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.warning)
                                                .child("测试版"),
                                        )
                                    }),
                            )
                            .when(!release.published_at.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.0))
                                        .text_color(p.text_muted)
                                        .child(release.published_at.clone()),
                                )
                            }),
                    );

                if let Some(meta) = asset_meta {
                    box_el = box_el.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(p.text_secondary)
                            .child(format!("内置安装包：{meta}")),
                    );
                }

                // Scrollable release notes viewport (block-level overflow_y_scroll per GPUI rule)
                box_el = box_el.child(
                    div()
                        .id("update-notes-scroll")
                        .w_full()
                        .max_h(px(110.0))
                        .overflow_y_scroll()
                        .rounded(px(7.0))
                        .bg(p.surface_bg)
                        .border_1()
                        .border_color(p.divider)
                        .child(
                            div()
                                .w_full()
                                .p(px(8.0))
                                .text_size(px(11.5))
                                .line_height(px(17.5))
                                .text_color(p.text_secondary)
                                .child(notes_text),
                        ),
                );

                // Action buttons row
                let mut actions_row = div().flex().items_center().gap(px(7.0));
                if has_asset {
                    actions_row = actions_row.child(
                        div()
                            .id("btn-update-download-now")
                            .flex_none()
                            .px(px(11.0))
                            .py(px(5.0))
                            .rounded(px(7.0))
                            .bg(p.accent)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgba(0xffffffff))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.9))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.updater.start_download(release_for_dl.clone());
                                this.update_state = this.updater.state();
                                cx.notify();
                            }))
                            .child("下载并内置更新"),
                    );
                }
                if !release_url.is_empty() {
                    let open_target = release_url.clone();
                    actions_row = actions_row.child(
                        div()
                            .id("btn-update-open-release")
                            .flex_none()
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(7.0))
                            .bg(if has_asset { p.pill_bg } else { p.accent })
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if has_asset {
                                p.text_primary
                            } else {
                                rgba(0xffffffff).into()
                            })
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.opacity(0.88))
                            .on_click(move |_, _, _| {
                                let _ = platform::open_url(&open_target);
                            })
                            .child(if has_asset {
                                "查看发布页"
                            } else {
                                "前往发布页下载"
                            }),
                    );
                }
                actions_row = actions_row.child(
                    div()
                        .id("btn-update-skip-ver")
                        .flex_none()
                        .px(px(9.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(p.pill_bg)
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(p.surface_hover).text_color(p.text_primary))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.config.update.skipped_version = Some(version_for_skip.clone());
                            this.persist_and_broadcast(cx);
                        }))
                        .child("忽略此版本"),
                );

                box_el = box_el.child(actions_row);
                card = card.child(box_el);
            }
            UpdateState::Downloading { release, progress } => {
                let pct = (progress.fraction() * 100.0).round() as u32;
                let total_txt = progress
                    .bytes_total
                    .map(format_bytes)
                    .unwrap_or_else(|| "未知大小".into());
                let speed_txt = if progress.speed_bps > 0 {
                    format!(" · {}/s", format_bytes(progress.speed_bps))
                } else {
                    String::new()
                };
                let bar_w = progress.fraction().clamp(0.03, 1.0);

                card =
                    card.child(
                        div()
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(p.window_bg)
                            .border_1()
                            .border_color(p.accent_border)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(11.5))
                                    .child(
                                        div()
                                            .text_color(p.text_primary)
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(format!("正在下载 v{}…", release.version)),
                                    )
                                    .child(
                                        div()
                                            .text_color(p.accent)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!("{pct}%")),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(6.0))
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
                            .child(div().text_size(px(11.0)).text_color(p.text_muted).child(
                                format!(
                                    "{} / {total_txt}{speed_txt}",
                                    format_bytes(progress.bytes_done)
                                ),
                            )),
                    );
            }
            UpdateState::Preparing {
                release,
                stage_label,
            } => {
                card = card.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(p.accent_soft)
                        .text_size(px(12.0))
                        .text_color(p.accent)
                        .child(format!("v{} · {stage_label}", release.version)),
                );
            }
            UpdateState::ReadyToInstall(prepared) => {
                let sha_badge = prepared.verified_sha256.is_some();
                card = card.child(
                    div()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(8.0))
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
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.success)
                                        .child(format!(
                                            "✓ v{} 更新包已准备就绪{}",
                                            prepared.release.version,
                                            if sha_badge {
                                                "（SHA-256 校验通过）"
                                            } else {
                                                ""
                                            }
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(p.text_secondary)
                                        .child(
                                            "点击「立即重启并更新」将自动替换程序并重新启动 Kip",
                                        ),
                                ),
                        ),
                );
            }
            UpdateState::Installing { version } => {
                card = card.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(8.0))
                        .bg(p.success_soft)
                        .text_size(px(12.0))
                        .text_color(p.success)
                        .child(format!("正在安装 v{version} 并自动重启 Kip…")),
                );
            }
            UpdateState::Error {
                message,
                release_url,
            } => {
                let open_url = release_url
                    .clone()
                    .filter(|u| !u.is_empty())
                    .unwrap_or(repo_releases_url);
                card = card.child(
                    div()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(rgba(0xef44441c))
                        .border_1()
                        .border_color(rgba(0xf8717144))
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgba(0xf87171ff))
                                .child(format!("更新检查/下载出错：{message}")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("btn-update-retry")
                                        .flex_none()
                                        .px(px(9.0))
                                        .py(px(3.5))
                                        .rounded(px(6.0))
                                        .bg(p.pill_bg)
                                        .text_size(px(11.0))
                                        .text_color(p.text_primary)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.bg(p.surface_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.trigger_update_check(cx);
                                        }))
                                        .child("重试"),
                                )
                                .child(
                                    div()
                                        .id("btn-update-err-open-page")
                                        .flex_none()
                                        .px(px(9.0))
                                        .py(px(3.5))
                                        .rounded(px(6.0))
                                        .bg(p.pill_bg)
                                        .text_size(px(11.0))
                                        .text_color(p.text_secondary)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|s| s.bg(p.surface_hover).text_color(p.text_primary))
                                        .on_click(move |_, _, _| {
                                            let _ = platform::open_url(&open_url);
                                        })
                                        .child("打开 GitHub 发布页"),
                                ),
                        ),
                );
            }
        }

        // Preferences rows
        card.child(div().h(px(1.0)).w_full().bg(p.divider))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .child("启动时自动静默检查更新"),
                            )
                            .child(
                                div().text_size(px(11.0)).text_color(p.text_muted).child(
                                    "延迟在后台检测新版本，不阻塞启动，发现更新后在主窗轻提示",
                                ),
                            ),
                    )
                    .child(auto_check_toggle),
            )
            .child(div().h(px(1.0)).w_full().bg(p.divider))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .child("接收测试版（Pre-release）更新"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child("提前体验 beta / rc 预览版本，关闭则仅推送稳定正式版"),
                            ),
                    )
                    .child(prerelease_toggle),
            )
    }
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode: ThemeMode = self.config.theme_mode();
        let p = KipPalette::for_mode(mode);

        let sidebar = self.render_sidebar(&p, cx);
        let content = match self.tab {
            SettingsTab::Translation => self.render_translation_tab(&p, cx).into_any_element(),
            SettingsTab::Ocr => self.render_ocr_tab(&p, cx).into_any_element(),
            SettingsTab::Hotkeys => self.render_hotkeys_tab(&p, cx).into_any_element(),
            SettingsTab::General => self.render_general_tab(&p, cx).into_any_element(),
        };

        div()
            .id("kip-settings-root")
            .size_full()
            .bg(p.window_bg)
            .border_1()
            .border_color(p.window_border)
            .overflow_hidden()
            .font_family("Microsoft YaHei UI")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .flex_col()
            // Draggable top bar
            .child(
                div()
                    .id("settings-titlebar")
                    .h(px(44.0))
                    .w_full()
                    .px(px(14.0))
                    .bg(p.header_bg)
                    .border_b_1()
                    .border_color(p.divider)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("settings-titlebar-drag")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .window_control_area(WindowControlArea::Drag)
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move();
                            })
                            .child(
                                div()
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .flex_none()
                                    .rounded(px(6.0))
                                    .bg(p.accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgba(0xffffffff))
                                    .child("K"),
                            )
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child("Kip 设置"),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-close-settings")
                            .flex_none()
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(14.0))
                            .text_color(p.text_muted)
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.bg(rgba(0xef444428)).text_color(rgba(0xf87171ff)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, window, _| {
                                window.remove_window();
                            })
                            .child("×"),
                    ),
            )
            // Body: left sidebar + right scrollable content
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .flex()
                    .child(sidebar)
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .child(div().w_full().min_w_0().p(px(16.0)).child(content)),
                    ),
            )
    }
}
