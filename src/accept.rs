use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::config::{KipConfig, OcrEngineKind};
use crate::ocr::OcrManager;
use crate::platform::CapturedScreen;
use crate::translator::{DictEntry, EngineResult};
use crate::ui::settings_window::SettingsTab;

#[derive(Clone, Debug)]
pub enum CliMode {
    Normal,
    HeadlessSmoke,
    PrintInfo(String),
    UsageError(String),
    AcceptScene {
        scene: AcceptScene,
        out_dir: PathBuf,
        auto_close_ms: u64,
    },
    VerifyOcr {
        image_path: PathBuf,
        engine: Option<OcrEngineKind>,
        out_json: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptScene {
    MainLongText,
    MainLight,
    MainStates,
    SettingsTranslation,
    SettingsOcr,
    SettingsHotkeys,
    SettingsGeneral,
    SettingsLight,
}

impl AcceptScene {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "main_long_text" => Some(Self::MainLongText),
            "main_light" => Some(Self::MainLight),
            "main_states" => Some(Self::MainStates),
            "settings_translation" => Some(Self::SettingsTranslation),
            "settings_ocr" => Some(Self::SettingsOcr),
            "settings_hotkeys" => Some(Self::SettingsHotkeys),
            "settings_general" => Some(Self::SettingsGeneral),
            "settings_light" => Some(Self::SettingsLight),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::MainLongText => "main_long_text",
            Self::MainLight => "main_light",
            Self::MainStates => "main_states",
            Self::SettingsTranslation => "settings_translation",
            Self::SettingsOcr => "settings_ocr",
            Self::SettingsHotkeys => "settings_hotkeys",
            Self::SettingsGeneral => "settings_general",
            Self::SettingsLight => "settings_light",
        }
    }

    pub fn settings_tab(self) -> Option<SettingsTab> {
        match self {
            Self::SettingsTranslation => Some(SettingsTab::Translation),
            Self::SettingsOcr => Some(SettingsTab::Ocr),
            Self::SettingsHotkeys => Some(SettingsTab::Hotkeys),
            Self::SettingsGeneral | Self::SettingsLight => Some(SettingsTab::General),
            _ => None,
        }
    }

    pub fn settings_dark_mode(self) -> bool {
        !matches!(self, Self::SettingsLight)
    }
}

pub fn parse_cli_args() -> CliMode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return CliMode::Normal;
    }

    match args[0].as_str() {
        "-h" | "--help" => CliMode::PrintInfo(format!(
            "Kip {} — 极速原生 OCR 与多引擎翻译工具\n\n用法:\n  kip.exe                                   启动桌面应用\n  kip.exe --version                         显示版本号\n  kip.exe --verify-ocr <图片路径> [--engine system|rapidocr|vlm] [--out <json>]\n  kip.exe --accept-scene <场景名> [--out <目录>] [--auto-close-ms <ms>]\n  kip.exe --headless-smoke                  启动无头冒烟检查\n",
            env!("CARGO_PKG_VERSION")
        )),
        "-V" | "--version" => CliMode::PrintInfo(format!("kip {}", env!("CARGO_PKG_VERSION"))),
        "--headless-smoke" => {
            if args.len() > 1 {
                return CliMode::UsageError(format!("未知参数: {}", args[1]));
            }
            CliMode::HeadlessSmoke
        }
        "--accept-scene" => {
            let Some(scene_name) = args.get(1) else {
                return CliMode::UsageError(
                    "缺少场景名，例如: --accept-scene main_long_text".into(),
                );
            };
            let Some(scene) = AcceptScene::parse(scene_name) else {
                return CliMode::UsageError(format!(
                    "未知的验收场景 '{scene_name}'（可选: main_long_text, main_light, settings_translation, settings_ocr, settings_hotkeys, settings_general）"
                ));
            };
            let mut out_dir = PathBuf::from(".accept-artifacts");
            let mut auto_close_ms = 9000u64;
            let mut j = 2;
            while j < args.len() {
                match args[j].as_str() {
                    "--out" => {
                        let Some(v) = args.get(j + 1) else {
                            return CliMode::UsageError("--out 缺少输出目录参数".into());
                        };
                        out_dir = PathBuf::from(v);
                        j += 2;
                    }
                    "--auto-close-ms" => {
                        let Some(v) = args.get(j + 1) else {
                            return CliMode::UsageError("--auto-close-ms 缺少毫秒数".into());
                        };
                        let Ok(ms) = v.parse::<u64>() else {
                            return CliMode::UsageError(format!("无效的 --auto-close-ms 值: {v}"));
                        };
                        auto_close_ms = ms;
                        j += 2;
                    }
                    other => {
                        return CliMode::UsageError(format!("未知参数: {other}"));
                    }
                }
            }
            CliMode::AcceptScene {
                scene,
                out_dir,
                auto_close_ms,
            }
        }
        "--verify-ocr" => {
            let Some(img_arg) = args.get(1).filter(|s| !s.starts_with('-')) else {
                return CliMode::UsageError(
                    "用法错误: --verify-ocr 需要提供待识别的图片文件路径".into(),
                );
            };
            let image_path = PathBuf::from(img_arg);
            let mut engine = None;
            let mut out_json = None;
            let mut j = 2;
            while j < args.len() {
                match args[j].as_str() {
                    "--engine" => {
                        let Some(v) = args.get(j + 1) else {
                            return CliMode::UsageError(
                                "--engine 缺少引擎名（可选: system | rapidocr | vlm）".into(),
                            );
                        };
                        engine = match v.to_lowercase().as_str() {
                            "system" => Some(OcrEngineKind::System),
                            "rapidocr" => Some(OcrEngineKind::RapidOcr),
                            "vlm" => Some(OcrEngineKind::VisionLlm),
                            _ => {
                                return CliMode::UsageError(format!(
                                    "不支持的 OCR 引擎 '{v}'（可选: system | rapidocr | vlm）"
                                ));
                            }
                        };
                        j += 2;
                    }
                    "--out" => {
                        let Some(v) = args.get(j + 1) else {
                            return CliMode::UsageError("--out 缺少输出 JSON 路径".into());
                        };
                        out_json = Some(PathBuf::from(v));
                        j += 2;
                    }
                    other => {
                        return CliMode::UsageError(format!("未知参数: {other}"));
                    }
                }
            }
            CliMode::VerifyOcr {
                image_path,
                engine,
                out_json,
            }
        }
        other => CliMode::UsageError(format!(
            "未知命令行参数: {other}（使用 --help 查看可用选项）"
        )),
    }
}

#[derive(Serialize)]
pub struct SceneReadyInfo {
    pub pid: u32,
    pub hwnd: isize,
    pub scene: String,
    pub startup_ms: f64,
}

pub fn write_scene_ready(out_dir: &PathBuf, scene: AcceptScene, hwnd: isize, startup_ms: f64) {
    let _ = fs::create_dir_all(out_dir);
    let info = SceneReadyInfo {
        pid: std::process::id(),
        hwnd,
        scene: scene.name().to_string(),
        startup_ms,
    };
    if let Ok(json) = serde_json::to_string_pretty(&info) {
        let _ = fs::write(out_dir.join(format!("{}.ready.json", scene.name())), json);
    }
}

#[derive(Serialize)]
struct VerifyOcrReport {
    image_path: String,
    width: u32,
    height: u32,
    engine_name: String,
    elapsed_ms: f64,
    text: String,
    note: Option<String>,
}

pub fn run_verify_ocr_cli(
    image_path: PathBuf,
    engine_override: Option<OcrEngineKind>,
    out_json: Option<PathBuf>,
) -> Result<()> {
    let dyn_img = image::open(&image_path)
        .with_context(|| format!("无法打开待测图片: {}", image_path.display()))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for px in rgba.pixels() {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(255);
    }

    let screen = CapturedScreen {
        width: w,
        height: h,
        origin_x: 0,
        origin_y: 0,
        scale_factor: 1.0,
        bgra: Arc::new(bgra),
        capture_elapsed: Duration::ZERO,
    };

    let mut cfg = KipConfig::load();
    if let Some(eng) = engine_override {
        cfg.ocr.engine = eng;
    }

    let mgr = OcrManager::new();
    let res = mgr.recognize(&screen, &cfg);

    let report = VerifyOcrReport {
        image_path: image_path.to_string_lossy().into_owned(),
        width: w,
        height: h,
        engine_name: res.engine_name,
        elapsed_ms: res.elapsed.as_secs_f64() * 1000.0,
        text: res.text,
        note: res.note,
    };

    let json = serde_json::to_string_pretty(&report)?;
    if let Some(path) = out_json {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(&path, &json)?;
    } else {
        println!("{json}");
    }
    Ok(())
}

/// Deterministic rich offline fixtures so UI acceptance never flakes on network latency.
pub fn scene_main_fixtures(scene: AcceptScene) -> (String, Vec<EngineResult>, bool) {
    match scene {
        AcceptScene::MainStates => (
            "Continuous spring physics keep UI motion crisp and interruptible.".into(),
            vec![
                EngineResult {
                    id: "fixture-llm".into(),
                    name: "AI 大模型翻译".into(),
                    tag: "LLM",
                    accent_hue: 0.72,
                    collapsed: false,
                    is_loading: true,
                    latency_ms: 0,
                    body: String::new(),
                    error: None,
                    phonetic: None,
                    dict_entries: vec![],
                    example: None,
                },
                EngineResult {
                    id: "fixture-bing-collapsed".into(),
                    name: "微软必应翻译（免费）".into(),
                    tag: "BING",
                    accent_hue: 0.56,
                    collapsed: true,
                    is_loading: false,
                    latency_ms: 162,
                    body: "连续弹簧物理让界面动效保持利落且随时可打断。".into(),
                    error: None,
                    phonetic: None,
                    dict_entries: vec![],
                    example: None,
                },
            ],
            true,
        ),
        AcceptScene::MainLight => (
            "serendipity".into(),
            vec![
                EngineResult {
                    id: "fixture-dict".into(),
                    name: "有道简洁词典".into(),
                    tag: "DICT",
                    accent_hue: 0.44,
                    collapsed: false,
                    is_loading: false,
                    latency_ms: 112,
                    body: String::new(),
                    error: None,
                    phonetic: Some("美 /ˌserənˈdɪpəti/  ·  英 /ˌserənˈdɪpəti/".into()),
                    dict_entries: vec![DictEntry {
                        pos: "n.".into(),
                        meaning: "意外发现美好事物的运气；机缘巧合".into(),
                    }],
                    example: Some(
                        "Finding that quiet coffee shop was pure serendipity.\n在巷子里偶遇那家安静的咖啡馆纯属意外之喜。"
                            .into(),
                    ),
                },
                EngineResult {
                    id: "fixture-bing".into(),
                    name: "微软必应翻译（免费）".into(),
                    tag: "BING",
                    accent_hue: 0.56,
                    collapsed: false,
                    is_loading: false,
                    latency_ms: 194,
                    body: "意外的好运；机缘巧合".into(),
                    error: None,
                    phonetic: None,
                    dict_entries: vec![],
                    example: None,
                },
            ],
            false,
        ),
        _ => (
            [
                "第 1 行：Kip 原生 GPUI 多行可滚动输入框自动化验收测试文本。",
                "第 2 行：保留 OCR 识别出来的段落换行，支持自动软换行与独立滚轮滚动。",
                "第 3 行：The quick brown fox jumps over the lazy dog 0123456789.",
                "第 4 行：验证长文本输入超过 7 行高度时，原文输入区可以独立上下滚动浏览。",
                "第 5 行：验证多张长译文卡片不会互相压扁，每张卡片内部与整页都能顺畅滚动。",
                "第 6 行：PP-OCRv5 Mobile 离线高精度识别支持中英日混排与深色代码截图。",
                "第 7 行：三层智能快捷键冲突检测自动探测 Win32 占用并一键推荐空闲键。",
                "第 8 行：状态栏常驻、关闭最小化到托盘、无控制台黑窗、零 WebView 内存负担。",
                "第 9 行：SCROLL_SENTINEL_BOTTOM_INPUT_LINE_9 — 如果滚到底部就能看到这一行。",
                "第 10 行：END_OF_LONG_INPUT_ACCEPTANCE_FIXTURE.",
            ]
            .join("\n"),
            vec![
                EngineResult {
                    id: "fixture-google".into(),
                    name: "Google 翻译（免费）".into(),
                    tag: "GOOG",
                    accent_hue: 0.59,
                    collapsed: false,
                    is_loading: false,
                    latency_ms: 184,
                    body: [
                        "Line 1: Kip native GPUI multiline scrollable text input acceptance test.",
                        "Line 2: Preserves real OCR paragraph newlines and wraps smoothly inside the viewport.",
                        "Line 3: The quick brown fox jumps over the lazy dog 0123456789.",
                        "Line 4: Verifies independent vertical scrolling when content exceeds 160px.",
                        "Line 5: Verifies cards never squish each other inside the outer scroll viewport.",
                        "Line 6: PP-OCRv5 Mobile offline engine supports CJK, English, and dark code UI.",
                        "Line 7: Three-layer smart hotkey conflict detector probes Win32 RegisterHotKey.",
                        "Line 8: Native Windows system tray residency with zero WebView overhead.",
                        "Line 9: SCROLL_SENTINEL_CARD_LINE_9 — visible after scrolling card body.",
                        "Line 10: SCROLL_SENTINEL_CARD_LINE_10 — verifies full long output scroll.",
                        "Line 11: SCROLL_SENTINEL_CARD_LINE_11 — end of first card fixture.",
                    ]
                    .join("\n"),
                    error: None,
                    phonetic: None,
                    dict_entries: vec![],
                    example: None,
                },
                EngineResult {
                    id: "fixture-bing".into(),
                    name: "微软必应翻译（免费）".into(),
                    tag: "BING",
                    accent_hue: 0.56,
                    collapsed: false,
                    is_loading: false,
                    latency_ms: 236,
                    body: [
                        "Second Engine Card (Bing): Verifies outer list scroll reveals lower cards cleanly.",
                        "Line 2: Both dark and light themes maintain crisp contrast and hairline borders.",
                        "Line 3: Zero clipping on right-side buttons, copy chips, and footer hints.",
                        "Line 4: SCROLL_SENTINEL_SECOND_CARD_BOTTOM.",
                    ]
                    .join("\n"),
                    error: None,
                    phonetic: None,
                    dict_entries: vec![],
                    example: None,
                },
            ],
            true,
        ),
    }
}
