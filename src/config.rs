use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::theme::ThemeMode;

static CONFIG_IO_LOCK: Mutex<()> = Mutex::new(());
static HISTORY_IO_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HotkeyAction {
    ScreenshotOcr,
    ToggleWindow,
    SelectionTranslate,
    ClipboardTranslate,
    SilentOcrCopy,
    TogglePin,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 6] = [
        HotkeyAction::ScreenshotOcr,
        HotkeyAction::ToggleWindow,
        HotkeyAction::SelectionTranslate,
        HotkeyAction::ClipboardTranslate,
        HotkeyAction::SilentOcrCopy,
        HotkeyAction::TogglePin,
    ];

    pub fn id(self) -> i32 {
        match self {
            HotkeyAction::ScreenshotOcr => 101,
            HotkeyAction::ToggleWindow => 102,
            HotkeyAction::ClipboardTranslate => 103,
            HotkeyAction::SilentOcrCopy => 104,
            HotkeyAction::TogglePin => 105,
            HotkeyAction::SelectionTranslate => 106,
        }
    }

    pub fn from_id(id: i32) -> Option<Self> {
        match id {
            101 => Some(HotkeyAction::ScreenshotOcr),
            102 => Some(HotkeyAction::ToggleWindow),
            103 => Some(HotkeyAction::ClipboardTranslate),
            104 => Some(HotkeyAction::SilentOcrCopy),
            105 => Some(HotkeyAction::TogglePin),
            106 => Some(HotkeyAction::SelectionTranslate),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            HotkeyAction::ScreenshotOcr => "截图识别并翻译",
            HotkeyAction::ToggleWindow => "呼出 / 隐藏主窗",
            HotkeyAction::SelectionTranslate => "划词翻译（选中即译）",
            HotkeyAction::ClipboardTranslate => "剪贴板快捷翻译",
            HotkeyAction::SilentOcrCopy => "静默截图 OCR 并复制",
            HotkeyAction::TogglePin => "切换窗口置顶",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            HotkeyAction::ScreenshotOcr => "全局隐藏主窗并进入全屏截图框选，识别后自动翻译",
            HotkeyAction::ToggleWindow => "随时唤起或收起 Kip 悬浮窗",
            HotkeyAction::SelectionTranslate => {
                "在任意软件选中文字后按下，自动抓取内容并弹出翻译（尽量还原原剪贴板）"
            }
            HotkeyAction::ClipboardTranslate => "读取当前剪贴板内容并立即翻译",
            HotkeyAction::SilentOcrCopy => "框选识别文字后直接写入剪贴板并气泡通知，不打断工作",
            HotkeyAction::TogglePin => "切换 Kip 主窗是否始终置顶显示",
        }
    }

    pub fn default_binding(self) -> HotkeyBinding {
        match self {
            HotkeyAction::ScreenshotOcr => HotkeyBinding::new(false, true, false, false, "S"),
            HotkeyAction::ToggleWindow => HotkeyBinding::new(false, true, false, false, "K"),
            HotkeyAction::SelectionTranslate => HotkeyBinding::new(false, true, false, false, "Q"),
            HotkeyAction::ClipboardTranslate => HotkeyBinding::new(false, true, false, false, "D"),
            HotkeyAction::SilentOcrCopy => HotkeyBinding::new(false, true, true, false, "S"),
            HotkeyAction::TogglePin => HotkeyBinding::new(true, false, true, false, "P"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HotkeyBinding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: String,
}

impl HotkeyBinding {
    pub fn new(ctrl: bool, alt: bool, shift: bool, win: bool, key: impl Into<String>) -> Self {
        Self {
            ctrl,
            alt,
            shift,
            win,
            key: normalize_key_name(&key.into()),
        }
    }

    pub fn has_modifier(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.win
    }

    pub fn is_function_key(&self) -> bool {
        let k = self.key.as_str();
        k.starts_with('F')
            && k.len() >= 2
            && k[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))
    }

    pub fn display(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.win {
            parts.push("Win");
        }
        parts.push(self.key.as_str());
        parts.join(" + ")
    }

    pub fn compact(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.win {
            parts.push("Win");
        }
        parts.push(self.key.as_str());
        parts.join("+")
    }
}

pub fn normalize_key_name(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.to_lowercase().as_str() {
        " " | "space" => "SPACE".into(),
        "return" | "enter" => "ENTER".into(),
        "tab" => "TAB".into(),
        "backspace" => "BACKSPACE".into(),
        "delete" => "DELETE".into(),
        "insert" => "INSERT".into(),
        "home" => "HOME".into(),
        "end" => "END".into(),
        "pageup" => "PAGEUP".into(),
        "pagedown" => "PAGEDOWN".into(),
        "up" => "UP".into(),
        "down" => "DOWN".into(),
        "left" => "LEFT".into(),
        "right" => "RIGHT".into(),
        "`" | "backquote" => "`".into(),
        "-" | "minus" => "-".into(),
        "=" | "equal" => "=".into(),
        "[" | "bracketleft" => "[".into(),
        "]" | "bracketright" => "]".into(),
        ";" | "semicolon" => ";".into(),
        "'" | "quote" => "'".into(),
        "," | "comma" => ",".into(),
        "." | "period" => ".".into(),
        "/" | "slash" => "/".into(),
        "\\" | "backslash" => "\\".into(),
        other => other.to_uppercase(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub screenshot_ocr: Option<HotkeyBinding>,
    pub toggle_window: Option<HotkeyBinding>,
    pub selection_translate: Option<HotkeyBinding>,
    pub clipboard_translate: Option<HotkeyBinding>,
    pub silent_ocr_copy: Option<HotkeyBinding>,
    pub toggle_pin: Option<HotkeyBinding>,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            screenshot_ocr: Some(HotkeyAction::ScreenshotOcr.default_binding()),
            toggle_window: Some(HotkeyAction::ToggleWindow.default_binding()),
            selection_translate: Some(HotkeyAction::SelectionTranslate.default_binding()),
            clipboard_translate: Some(HotkeyAction::ClipboardTranslate.default_binding()),
            silent_ocr_copy: Some(HotkeyAction::SilentOcrCopy.default_binding()),
            toggle_pin: Some(HotkeyAction::TogglePin.default_binding()),
        }
    }
}

impl HotkeyConfig {
    pub fn get(&self, action: HotkeyAction) -> Option<&HotkeyBinding> {
        match action {
            HotkeyAction::ScreenshotOcr => self.screenshot_ocr.as_ref(),
            HotkeyAction::ToggleWindow => self.toggle_window.as_ref(),
            HotkeyAction::SelectionTranslate => self.selection_translate.as_ref(),
            HotkeyAction::ClipboardTranslate => self.clipboard_translate.as_ref(),
            HotkeyAction::SilentOcrCopy => self.silent_ocr_copy.as_ref(),
            HotkeyAction::TogglePin => self.toggle_pin.as_ref(),
        }
    }

    pub fn set(&mut self, action: HotkeyAction, binding: Option<HotkeyBinding>) {
        match action {
            HotkeyAction::ScreenshotOcr => self.screenshot_ocr = binding,
            HotkeyAction::ToggleWindow => self.toggle_window = binding,
            HotkeyAction::SelectionTranslate => self.selection_translate = binding,
            HotkeyAction::ClipboardTranslate => self.clipboard_translate = binding,
            HotkeyAction::SilentOcrCopy => self.silent_ocr_copy = binding,
            HotkeyAction::TogglePin => self.toggle_pin = binding,
        }
    }
}

// ============================================================================
// Extensible, Bob-style Configurable Translation Services
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceScope {
    All,
    WordOnly,
    SentenceOnly,
}

impl ServiceScope {
    pub fn label(self) -> &'static str {
        match self {
            ServiceScope::All => "全部文本",
            ServiceScope::WordOnly => "仅单词/短语",
            ServiceScope::SentenceOnly => "仅句子/段落",
        }
    }

    pub fn matches_input(self, input: &str) -> bool {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return true;
        }
        let is_short_word = !trimmed.contains('\n')
            && trimmed.split_whitespace().count() <= 3
            && trimmed.chars().count() <= 32;
        match self {
            ServiceScope::All => true,
            ServiceScope::WordOnly => is_short_word,
            ServiceScope::SentenceOnly => !is_short_word,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServiceKind {
    YoudaoDict,
    BingFree,
    GoogleFree,
    OpenAiCompat {
        preset: String,
        base_url: String,
        api_key: String,
        model: String,
        system_prompt: String,
    },
    DeepL {
        api_key: String,
        use_free_api: bool,
    },
    CustomHttp {
        method: String,
        url: String,
        headers: String,
        body_template: String,
        result_json_path: String,
    },
}

impl ServiceKind {
    pub fn tag(&self) -> &'static str {
        match self {
            ServiceKind::YoudaoDict => "DICT",
            ServiceKind::BingFree => "BING",
            ServiceKind::GoogleFree => "GOOG",
            ServiceKind::OpenAiCompat { .. } => "LLM",
            ServiceKind::DeepL { .. } => "DEEPL",
            ServiceKind::CustomHttp { .. } => "HTTP",
        }
    }

    pub fn accent_hue(&self) -> f32 {
        match self {
            ServiceKind::YoudaoDict => 0.44,
            ServiceKind::BingFree => 0.56,
            ServiceKind::GoogleFree => 0.59,
            ServiceKind::OpenAiCompat { .. } => 0.67,
            ServiceKind::DeepL { .. } => 0.53,
            ServiceKind::CustomHttp { .. } => 0.08,
        }
    }

    pub fn type_label(&self) -> &'static str {
        match self {
            ServiceKind::YoudaoDict => "有道词典（免费直连）",
            ServiceKind::BingFree => "必应翻译（免费直连）",
            ServiceKind::GoogleFree => "Google 翻译（免费）",
            ServiceKind::OpenAiCompat { .. } => "OpenAI 兼容大模型",
            ServiceKind::DeepL { .. } => "DeepL 官方 API",
            ServiceKind::CustomHttp { .. } => "自定义 HTTP 模板",
        }
    }

    pub fn is_free_builtin(&self) -> bool {
        matches!(
            self,
            ServiceKind::YoudaoDict | ServiceKind::BingFree | ServiceKind::GoogleFree
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TranslationServiceConfig {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default = "default_scope_all")]
    pub scope: ServiceScope,
    #[serde(default)]
    pub collapsed_by_default: bool,
    pub kind: ServiceKind,
}

fn default_scope_all() -> ServiceScope {
    ServiceScope::All
}

fn unique_service_id(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{}", nanos % 1_000_000_000)
}

impl TranslationServiceConfig {
    pub fn new_youdao_dict() -> Self {
        Self {
            id: unique_service_id("youdao"),
            name: "有道简洁词典".into(),
            enabled: true,
            scope: ServiceScope::WordOnly,
            collapsed_by_default: false,
            kind: ServiceKind::YoudaoDict,
        }
    }

    pub fn new_bing_free() -> Self {
        Self {
            id: unique_service_id("bing"),
            name: "微软必应翻译（免费）".into(),
            enabled: true,
            scope: ServiceScope::All,
            collapsed_by_default: false,
            kind: ServiceKind::BingFree,
        }
    }

    pub fn new_google_free() -> Self {
        Self {
            id: unique_service_id("google"),
            name: "Google 翻译（免费）".into(),
            enabled: true,
            scope: ServiceScope::All,
            collapsed_by_default: false,
            kind: ServiceKind::GoogleFree,
        }
    }

    pub fn new_openai_compat() -> Self {
        Self {
            id: unique_service_id("llm"),
            name: "AI 大模型翻译".into(),
            enabled: true,
            scope: ServiceScope::All,
            collapsed_by_default: false,
            kind: ServiceKind::OpenAiCompat {
                preset: "OpenAI".into(),
                base_url: "https://api.openai.com/v1".into(),
                api_key: String::new(),
                model: "gpt-4o-mini".into(),
                system_prompt: "你是专业翻译助手。请将用户输入准确、自然地翻译为目标语言，仅输出译文，不要附加解释。".into(),
            },
        }
    }

    pub fn new_deepl() -> Self {
        Self {
            id: unique_service_id("deepl"),
            name: "DeepL 翻译".into(),
            enabled: true,
            scope: ServiceScope::All,
            collapsed_by_default: false,
            kind: ServiceKind::DeepL {
                api_key: String::new(),
                use_free_api: true,
            },
        }
    }

    pub fn new_custom_http() -> Self {
        Self {
            id: unique_service_id("http"),
            name: "自定义 HTTP（如 DeepLX）".into(),
            enabled: true,
            scope: ServiceScope::All,
            collapsed_by_default: false,
            kind: ServiceKind::CustomHttp {
                method: "POST".into(),
                url: "http://127.0.0.1:1188/translate".into(),
                headers: "Content-Type: application/json".into(),
                body_template:
                    r#"{"text": {{text}}, "source_lang": "{{from}}", "target_lang": "{{to}}"}"#
                        .into(),
                result_json_path: "data".into(),
            },
        }
    }

    pub fn is_ready(&self) -> bool {
        match &self.kind {
            ServiceKind::YoudaoDict | ServiceKind::BingFree | ServiceKind::GoogleFree => true,
            ServiceKind::OpenAiCompat {
                base_url,
                api_key,
                model,
                ..
            } => {
                let lower = base_url.to_lowercase();
                let is_local = lower.contains("127.0.0.1") || lower.contains("localhost");
                !base_url.trim().is_empty()
                    && !model.trim().is_empty()
                    && (!api_key.trim().is_empty() || is_local)
            }
            ServiceKind::DeepL { api_key, .. } => !api_key.trim().is_empty(),
            ServiceKind::CustomHttp { url, .. } => !url.trim().is_empty(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LlmEngineConfig {
    pub enabled: bool,
    pub name: String,
    pub preset: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub system_prompt: String,
}

impl Default for LlmEngineConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            name: "AI 大模型翻译".into(),
            preset: "OpenAI".into(),
            base_url: "https://api.openai.com/v1".into(),
            api_key: String::new(),
            model: "gpt-4o-mini".into(),
            system_prompt:
                "你是专业翻译助手。请将用户输入准确、自然地翻译为目标语言，仅输出译文，不要附加解释。"
                    .into(),
        }
    }
}

impl LlmEngineConfig {
    pub fn is_local_endpoint(&self) -> bool {
        let lower = self.base_url.to_lowercase();
        lower.contains("127.0.0.1") || lower.contains("localhost")
    }

    pub fn is_configured_for_live_call(&self) -> bool {
        !self.base_url.trim().is_empty()
            && !self.model.trim().is_empty()
            && (!self.api_key.trim().is_empty() || self.is_local_endpoint())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct LegacyDeepLConfig {
    pub enabled: bool,
    pub api_key: String,
    pub use_free_api: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslationConfig {
    pub services: Vec<TranslationServiceConfig>,
    // Legacy fields kept only for seamless automatic migration from older config.json files.
    #[serde(skip_serializing)]
    pub llm: Option<LlmEngineConfig>,
    #[serde(skip_serializing)]
    pub deepl: Option<LegacyDeepLConfig>,
    #[serde(skip_serializing)]
    pub dict_enabled: Option<bool>,
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            services: default_services(),
            llm: None,
            deepl: None,
            dict_enabled: None,
        }
    }
}

pub fn default_services() -> Vec<TranslationServiceConfig> {
    let mut llm = TranslationServiceConfig::new_openai_compat();
    llm.id = "svc-llm-default".into();
    llm.enabled = false; // Off until user fills API key so out-of-the-box experience is 100% live!

    let mut youdao = TranslationServiceConfig::new_youdao_dict();
    youdao.id = "svc-youdao-default".into();

    let mut bing = TranslationServiceConfig::new_bing_free();
    bing.id = "svc-bing-default".into();

    let mut google = TranslationServiceConfig::new_google_free();
    google.id = "svc-google-default".into();

    vec![youdao, bing, google, llm]
}

impl TranslationConfig {
    /// Migrate any legacy `llm` / `deepl` keys into the new `services` list on load.
    pub fn migrate_if_needed(&mut self) {
        if self.services.is_empty() {
            self.services = default_services();
        }
        if let Some(old_llm) = self.llm.take()
            && old_llm.is_configured_for_live_call()
            && let Some(slot) = self
                .services
                .iter_mut()
                .find(|s| matches!(s.kind, ServiceKind::OpenAiCompat { .. }))
        {
            slot.enabled = old_llm.enabled;
            slot.name = old_llm.name;
            slot.kind = ServiceKind::OpenAiCompat {
                preset: old_llm.preset,
                base_url: old_llm.base_url,
                api_key: old_llm.api_key,
                model: old_llm.model,
                system_prompt: old_llm.system_prompt,
            };
        }
        if let Some(old_deepl) = self.deepl.take()
            && !old_deepl.api_key.trim().is_empty()
            && !self
                .services
                .iter()
                .any(|s| matches!(s.kind, ServiceKind::DeepL { .. }))
        {
            let mut d = TranslationServiceConfig::new_deepl();
            d.enabled = old_deepl.enabled;
            d.kind = ServiceKind::DeepL {
                api_key: old_deepl.api_key,
                use_free_api: old_deepl.use_free_api,
            };
            self.services.push(d);
        }
    }

    /// Return the first ready OpenAI-compatible service config (reused by Vision LLM OCR).
    pub fn first_ready_llm(&self) -> Option<LlmEngineConfig> {
        for svc in &self.services {
            if let ServiceKind::OpenAiCompat {
                preset,
                base_url,
                api_key,
                model,
                system_prompt,
            } = &svc.kind
            {
                let cfg = LlmEngineConfig {
                    enabled: svc.enabled,
                    name: svc.name.clone(),
                    preset: preset.clone(),
                    base_url: base_url.clone(),
                    api_key: api_key.clone(),
                    model: model.clone(),
                    system_prompt: system_prompt.clone(),
                };
                if cfg.is_configured_for_live_call() {
                    return Some(cfg);
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OcrEngineKind {
    System,
    RapidOcr,
    VisionLlm,
}

impl OcrEngineKind {
    pub fn short_label(self) -> &'static str {
        match self {
            OcrEngineKind::System => "系统 OCR",
            OcrEngineKind::RapidOcr => "PP-OCR 离线",
            OcrEngineKind::VisionLlm => "视觉大模型",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OcrConfig {
    pub engine: OcrEngineKind,
    pub model_set: String,
    pub idle_unload_minutes: u32,
    pub fallback_to_system: bool,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            engine: OcrEngineKind::System,
            model_set: "ppocrv5-ch-mobile".into(),
            idle_unload_minutes: 5,
            fallback_to_system: true,
        }
    }
}

pub const DEFAULT_UPDATE_REPO: &str = "hestudy/kip";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    pub auto_check: bool,
    pub include_prerelease: bool,
    pub repo: String,
    pub skipped_version: Option<String>,
    pub last_checked_epoch: u64,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            include_prerelease: false,
            repo: DEFAULT_UPDATE_REPO.into(),
            skipped_version: None,
            last_checked_epoch: 0,
        }
    }
}

impl UpdateConfig {
    pub fn effective_repo(&self) -> &str {
        let trimmed = self.repo.trim().trim_matches('/');
        if trimmed.contains('/') {
            trimmed
        } else {
            DEFAULT_UPDATE_REPO
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindowBounds {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default = "default_saved_scale")]
    pub scale: f32,
}

fn default_saved_scale() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct KipConfig {
    pub dark_mode: bool,
    pub hide_on_capture: bool,
    pub auto_copy_ocr: bool,
    pub minimize_to_tray: bool,
    pub start_minimized: bool,
    pub launch_at_login: bool,
    pub smart_join_lines: bool,
    pub window_bounds: Option<SavedWindowBounds>,
    pub ocr: OcrConfig,
    pub translation: TranslationConfig,
    pub hotkeys: HotkeyConfig,
    pub update: UpdateConfig,
}

impl Default for KipConfig {
    fn default() -> Self {
        Self {
            dark_mode: true,
            hide_on_capture: true,
            auto_copy_ocr: false,
            minimize_to_tray: true,
            start_minimized: false,
            launch_at_login: false,
            smart_join_lines: false,
            window_bounds: None,
            ocr: OcrConfig::default(),
            translation: TranslationConfig::default(),
            hotkeys: HotkeyConfig::default(),
            update: UpdateConfig::default(),
        }
    }
}

/// Write `bytes` atomically via a sibling temp file + sync + replace so sudden termination
/// or concurrent writes never leave a half-written corrupted JSON file.
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_name = format!(
        ".{}.tmp.{}.{nanos}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("kip"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }

    #[cfg(target_os = "windows")]
    {
        if let Err(err) = windows_replace_file(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn windows_replace_file(src: &Path, dst: &Path) -> anyhow::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    let src_w: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    let mut last_err = None;
    for attempt in 0..5 {
        let res = unsafe { MoveFileExW(PCWSTR(src_w.as_ptr()), PCWSTR(dst_w.as_ptr()), flags) };
        match res {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(20 * (attempt + 1)));
                }
            }
        }
    }
    anyhow::bail!(
        "原子替换文件失败 ({} -> {}): {:?}",
        src.display(),
        dst.display(),
        last_err
    )
}

impl KipConfig {
    pub fn theme_mode(&self) -> ThemeMode {
        if self.dark_mode {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }

    pub fn config_path() -> PathBuf {
        Self::data_dir().join("config.json")
    }

    pub fn history_path() -> PathBuf {
        Self::data_dir().join("history.json")
    }

    pub fn models_dir() -> PathBuf {
        Self::data_dir().join("models")
    }

    pub fn updates_dir() -> PathBuf {
        Self::data_dir().join("updates")
    }

    pub fn data_dir() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("Kip");
        }
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return PathBuf::from(home).join(".config").join("kip");
        }
        PathBuf::from(".")
    }

    pub fn load() -> Self {
        Self::load_from_path(&Self::config_path()).0
    }

    /// Load configuration, automatically backing up corrupted JSON files instead of silently
    /// overwriting user API keys on the next save.
    pub fn load_with_recovery() -> (Self, Option<String>) {
        Self::load_from_path(&Self::config_path())
    }

    pub fn load_from_path(path: &Path) -> (Self, Option<String>) {
        let _guard = CONFIG_IO_LOCK.lock().ok();
        Self::load_from_path_unlocked(path)
    }

    fn load_from_path_unlocked(path: &Path) -> (Self, Option<String>) {
        let Ok(raw) = fs::read_to_string(path) else {
            return (Self::default(), None);
        };
        if raw.trim().is_empty() {
            return (Self::default(), None);
        }
        match serde_json::from_str::<KipConfig>(&raw) {
            Ok(mut parsed) => {
                parsed.translation.migrate_if_needed();
                (parsed, None)
            }
            Err(_) => {
                let ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = path.with_file_name(format!("config.json.corrupt.{ts}"));
                // Move (rename) the corrupt file away so subsequent periodic loads do not
                // keep creating duplicate backup files every 30 seconds.
                if fs::rename(path, &backup).is_err() {
                    let _ = fs::copy(path, &backup);
                    let _ = fs::remove_file(path);
                }
                let msg = format!(
                    "检测到本地配置文件损坏，已备份至 {} 并恢复默认设置",
                    backup
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("config.json.corrupt")
                );
                (Self::default(), Some(msg))
            }
        }
    }

    pub fn save(&self) -> anyhow::Result<PathBuf> {
        let path = Self::config_path();
        self.save_to_path(&path)?;
        Ok(path)
    }

    pub fn save_to_path(&self, path: &Path) -> anyhow::Result<()> {
        let _guard = CONFIG_IO_LOCK.lock().ok();
        let json = serde_json::to_string_pretty(self)?;
        write_file_atomic(path, json.as_bytes())
    }

    /// Perform a locked, atomic read-modify-write on `config.json` so background threads
    /// never clobber concurrent user edits.
    pub fn update_on_disk(mutator: impl FnOnce(&mut KipConfig)) -> anyhow::Result<KipConfig> {
        let path = Self::config_path();
        let _guard = CONFIG_IO_LOCK.lock().ok();
        let (mut cfg, _) = Self::load_from_path_unlocked(&path);
        mutator(&mut cfg);
        let json = serde_json::to_string_pretty(&cfg)?;
        write_file_atomic(&path, json.as_bytes())?;
        Ok(cfg)
    }
}

// ============================================================================
// Persistent Translation History (atomic JSON, deduplicated, capped)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub source_text: String,
    pub summary_translation: String,
    pub target_lang_label: String,
    pub timestamp: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TranslationHistory {
    pub entries: Vec<HistoryEntry>,
}

impl TranslationHistory {
    pub const MAX_ENTRIES: usize = 50;

    pub fn load() -> Self {
        Self::load_from_path(&KipConfig::history_path())
    }

    pub fn load_from_path(path: &Path) -> Self {
        let _guard = HISTORY_IO_LOCK.lock().ok();
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    /// Locked read-modify-write so concurrent translation engines never race to overwrite
    /// `history.json` out of order.
    pub fn record_and_save_on_disk(
        source: &str,
        summary: &str,
        target_lang_label: &str,
    ) -> anyhow::Result<()> {
        let path = KipConfig::history_path();
        let _guard = HISTORY_IO_LOCK.lock().ok();
        let mut hist = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default();
        hist.record(source, summary, target_lang_label);
        let json = serde_json::to_string_pretty(&hist)?;
        write_file_atomic(&path, json.as_bytes())
    }

    pub fn clear_on_disk() -> anyhow::Result<()> {
        let path = KipConfig::history_path();
        let _guard = HISTORY_IO_LOCK.lock().ok();
        let json = serde_json::to_string_pretty(&Self::default())?;
        write_file_atomic(&path, json.as_bytes())
    }

    pub fn record(&mut self, source: &str, summary: &str, target_lang_label: &str) {
        let src = source.trim();
        if src.is_empty() {
            return;
        }
        let sum = summary.trim();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        self.entries.retain(|e| e.source_text != src);
        self.entries.insert(
            0,
            HistoryEntry {
                source_text: src.to_string(),
                summary_translation: sum.chars().take(240).collect(),
                target_lang_label: target_lang_label.to_string(),
                timestamp,
            },
        );
        self.entries.truncate(Self::MAX_ENTRIES);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

pub struct LlmPreset {
    pub label: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
}

pub const LLM_PRESETS: [LlmPreset; 5] = [
    LlmPreset {
        label: "OpenAI",
        base_url: "https://api.openai.com/v1",
        model: "gpt-4o-mini",
    },
    LlmPreset {
        label: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        model: "deepseek-chat",
    },
    LlmPreset {
        label: "Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        model: "gemini-2.5-flash",
    },
    LlmPreset {
        label: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        model: "openai/gpt-4o-mini",
    },
    LlmPreset {
        label: "Ollama 本地",
        base_url: "http://127.0.0.1:11434/v1",
        model: "qwen2.5:7b",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_binding_normalization_and_display() {
        let b = HotkeyBinding::new(true, false, true, false, "space");
        assert_eq!(b.key, "SPACE");
        assert_eq!(b.display(), "Ctrl + Shift + SPACE");
        assert_eq!(b.compact(), "Ctrl+Shift+SPACE");
        assert!(b.has_modifier());
        assert!(!b.is_function_key());

        let f2 = HotkeyBinding::new(false, false, false, false, "f2");
        assert_eq!(f2.key, "F2");
        assert!(f2.is_function_key());
        assert!(!f2.has_modifier());
    }

    #[test]
    fn service_scope_word_vs_sentence_detection() {
        assert!(ServiceScope::WordOnly.matches_input("serendipity"));
        assert!(ServiceScope::WordOnly.matches_input("machine learning"));
        assert!(
            !ServiceScope::WordOnly.matches_input("This is a longer sentence with many words.")
        );
        assert!(!ServiceScope::WordOnly.matches_input("line1\nline2"));

        assert!(!ServiceScope::SentenceOnly.matches_input("serendipity"));
        assert!(ServiceScope::SentenceOnly.matches_input("line1\nline2"));
        assert!(ServiceScope::All.matches_input("serendipity"));
        assert!(ServiceScope::All.matches_input("line1\nline2"));
    }

    #[test]
    fn legacy_config_migrates_keys_without_data_loss() {
        let legacy_json = r#"{
            "dark_mode": false,
            "translation": {
                "llm": {
                    "enabled": true,
                    "name": "My DeepSeek",
                    "preset": "DeepSeek",
                    "base_url": "https://api.deepseek.com/v1",
                    "api_key": "sk-test-key",
                    "model": "deepseek-chat",
                    "system_prompt": "translate"
                },
                "deepl": {
                    "enabled": true,
                    "api_key": "deepl-key:fx",
                    "use_free_api": true
                }
            }
        }"#;

        let mut cfg: KipConfig = serde_json::from_str(legacy_json).expect("legacy json parses");
        cfg.translation.migrate_if_needed();

        assert!(!cfg.dark_mode);
        // Built-in free engines + migrated LLM + migrated DeepL
        assert!(cfg.translation.services.len() >= 5);
        let llm = cfg
            .translation
            .first_ready_llm()
            .expect("migrated llm should be ready");
        assert_eq!(llm.model, "deepseek-chat");
        assert_eq!(llm.api_key, "sk-test-key");

        assert!(cfg.translation.services.iter().any(|s| matches!(
            &s.kind,
            ServiceKind::DeepL { api_key, use_free_api: true } if api_key == "deepl-key:fx"
        )));
        // Missing `update` section defaults cleanly for legacy configs.
        assert!(cfg.update.auto_check);
        assert!(!cfg.update.include_prerelease);
        assert_eq!(cfg.update.effective_repo(), DEFAULT_UPDATE_REPO);
    }

    #[test]
    fn update_config_effective_repo_sanitizes_invalid_values() {
        let mut u = UpdateConfig {
            repo: "  /custom/kip/ ".into(),
            ..Default::default()
        };
        assert_eq!(u.effective_repo(), "custom/kip");

        u.repo = "invalid_without_slash".into();
        assert_eq!(u.effective_repo(), DEFAULT_UPDATE_REPO);
    }

    #[test]
    fn atomic_config_save_and_corrupt_recovery_backup() {
        let tmp = std::env::temp_dir().join(format!("kip-cfg-atomic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let path = tmp.join("config.json");
        let cfg = KipConfig {
            dark_mode: false,
            smart_join_lines: true,
            ..Default::default()
        };
        cfg.save_to_path(&path).unwrap();

        let (loaded, warn) = KipConfig::load_from_path(&path);
        assert!(warn.is_none());
        assert!(!loaded.dark_mode);
        assert!(loaded.smart_join_lines);
        assert!(loaded.hotkeys.selection_translate.is_some());

        // Corrupt JSON should move to config.json.corrupt.* once (not duplicate on reload)
        fs::write(&path, "{broken json").unwrap();
        let (_recovered, warn) = KipConfig::load_from_path(&path);
        assert!(warn.is_some());
        assert!(!path.exists());
        let (_second, warn2) = KipConfig::load_from_path(&path);
        assert!(warn2.is_none());
        let backup_count = fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.json.corrupt.")
            })
            .count();
        assert_eq!(backup_count, 1);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn translation_history_deduplicates_and_caps_entries() {
        let mut h = TranslationHistory::default();
        for i in 0..60 {
            h.record(&format!("word-{i}"), &format!("译文-{i}"), "简体中文");
        }
        assert_eq!(h.entries.len(), TranslationHistory::MAX_ENTRIES);
        assert_eq!(h.entries[0].source_text, "word-59");

        // Recording an existing entry moves it to front without duplicating
        h.record("word-20", "更新译文-20", "简体中文");
        assert_eq!(h.entries.len(), TranslationHistory::MAX_ENTRIES);
        assert_eq!(h.entries[0].source_text, "word-20");
        assert_eq!(h.entries[0].summary_translation, "更新译文-20");
    }
}
