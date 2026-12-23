use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use image::{ImageFormat, Rgb, RgbImage};
use rapidocr_core::{
    RapidOcr,
    config::PipelineConfig,
    model::{ModelCache, ModelSetSpec, model_set_by_name},
};
use serde_json::{Value, json};

use crate::config::{KipConfig, LlmEngineConfig, OcrConfig, OcrEngineKind};
use crate::platform::{self, CapturedScreen, OcrResult};
use crate::translator;

pub struct OcrModelOption {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub approx_size: &'static str,
}

pub const OCR_MODEL_OPTIONS: [OcrModelOption; 4] = [
    OcrModelOption {
        id: "ppocrv5-ch-mobile",
        title: "PP-OCRv5 Mobile（推荐 · 全能多语种）",
        subtitle: "中英混排 / 日语 / 代码 / 小字与深色界面极准，纯 CPU 30–60ms",
        approx_size: "~20 MB",
    },
    OcrModelOption {
        id: "ppocrv6-tiny",
        title: "PP-OCRv6 Tiny（极速超轻量）",
        subtitle: "体积最小、加载最快，适合低配本或追求极限响应",
        approx_size: "~12 MB",
    },
    OcrModelOption {
        id: "ppocrv6-small",
        title: "PP-OCRv6 Small（新一代均衡高精度）",
        subtitle: "兼顾高精度与速度，复杂字体排版表现优异",
        approx_size: "~24 MB",
    },
    OcrModelOption {
        id: "ppocrv4-en-mobile",
        title: "PP-OCRv4 English（纯英文专精）",
        subtitle: "专为英文文档、终端代码与技术资料优化",
        approx_size: "~14 MB",
    },
];

#[derive(Clone, Debug)]
pub struct ModelLocalStatus {
    pub ready: bool,
    pub downloaded_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct DownloadProgress {
    pub file_index: usize,
    pub total_files: usize,
    pub filename: String,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
}

struct LoadedRapidOcr {
    model_set: String,
    engine: RapidOcr,
    last_used: Instant,
}

/// Thread-safe lazy-loaded OCR manager with automatic idle memory unloading.
#[derive(Clone, Default)]
pub struct OcrManager {
    loaded: Arc<Mutex<Option<LoadedRapidOcr>>>,
}

impl OcrManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn model_dir_for(model_set_id: &str) -> PathBuf {
        KipConfig::models_dir().join(model_set_id)
    }

    pub fn spec_for(model_set_id: &str) -> &'static ModelSetSpec {
        model_set_by_name(model_set_id)
            .or_else(|| model_set_by_name("ppocrv5-ch-mobile"))
            .expect("registered rapidocr-core model set must exist")
    }

    pub fn local_status(model_set_id: &str) -> ModelLocalStatus {
        let spec = Self::spec_for(model_set_id);
        let dir = Self::model_dir_for(spec.name);
        let cache = ModelCache::new(&dir);
        let assets = spec.assets_for_pipeline(PipelineConfig::without_cls());
        let mut missing = 0usize;
        let mut bytes = 0u64;
        for asset in &assets {
            let p = cache.asset_path(*asset);
            if let Ok(meta) = fs::metadata(&p)
                && meta.len() > 0
            {
                bytes += meta.len();
            } else {
                missing += 1;
            }
        }
        ModelLocalStatus {
            ready: missing == 0,
            downloaded_bytes: bytes,
        }
    }

    pub fn is_loaded_in_memory(&self) -> Option<String> {
        self.loaded
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|l| l.model_set.clone()))
    }

    /// Immediately drop ONNX sessions to reclaim RAM.
    pub fn unload_now(&self) {
        if let Ok(mut guard) = self.loaded.lock() {
            *guard = None;
        }
    }

    /// Unload cached ONNX sessions if idle longer than `idle_minutes`.
    pub fn unload_if_idle(&self, idle_minutes: u32) -> bool {
        if idle_minutes == 0 {
            return false;
        }
        let limit = Duration::from_secs((idle_minutes as u64) * 60);
        if let Ok(mut guard) = self.loaded.lock()
            && let Some(loaded) = guard.as_ref()
            && loaded.last_used.elapsed() >= limit
        {
            *guard = None;
            return true;
        }
        false
    }

    pub fn delete_local_model(&self, model_set_id: &str) -> Result<()> {
        if self.is_loaded_in_memory().as_deref() == Some(model_set_id) {
            self.unload_now();
        }
        let dir = Self::model_dir_for(model_set_id);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        Ok(())
    }

    /// Download all required ONNX files (`det`, `rec`, `dict`) for a model set from ModelScope CDN.
    pub fn download_model_set(
        model_set_id: &str,
        mut on_progress: impl FnMut(DownloadProgress),
    ) -> Result<ModelLocalStatus> {
        let spec = Self::spec_for(model_set_id);
        let dir = Self::model_dir_for(spec.name);
        fs::create_dir_all(&dir).with_context(|| format!("创建模型目录失败: {}", dir.display()))?;

        let cache = ModelCache::new(&dir);
        let assets = spec.assets_for_pipeline(PipelineConfig::without_cls());
        let total_files = assets.len();

        let agent = translator::build_http_agent(180);

        for (idx, asset) in assets.iter().enumerate() {
            let target = cache.asset_path(*asset);
            if fs::metadata(&target).is_ok_and(|m| m.len() > 0) {
                on_progress(DownloadProgress {
                    file_index: idx + 1,
                    total_files,
                    filename: asset.filename.to_string(),
                    bytes_done: fs::metadata(&target).map(|m| m.len()).unwrap_or(0),
                    bytes_total: fs::metadata(&target).ok().map(|m| m.len()),
                });
                continue;
            }

            let resp = agent
                .get(asset.url)
                .call()
                .with_context(|| format!("下载 {} 失败 ({})", asset.filename, asset.url))?;

            let content_len = resp
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());

            let tmp_path = target.with_extension("part");
            let mut file = fs::File::create(&tmp_path)
                .with_context(|| format!("无法创建临时文件 {}", tmp_path.display()))?;

            let mut written: u64 = 0;
            let stream_res: Result<()> = (|| {
                let mut reader = resp.into_body().into_reader();
                let mut buf = [0u8; 32 * 1024];
                let mut last_report = Instant::now();

                on_progress(DownloadProgress {
                    file_index: idx + 1,
                    total_files,
                    filename: asset.filename.to_string(),
                    bytes_done: 0,
                    bytes_total: content_len,
                });

                loop {
                    let n = reader
                        .read(&mut buf)
                        .with_context(|| format!("读取 {} 数据流失败", asset.filename))?;
                    if n == 0 {
                        break;
                    }
                    file.write_all(&buf[..n])?;
                    written += n as u64;
                    if last_report.elapsed() >= Duration::from_millis(120) {
                        last_report = Instant::now();
                        on_progress(DownloadProgress {
                            file_index: idx + 1,
                            total_files,
                            filename: asset.filename.to_string(),
                            bytes_done: written,
                            bytes_total: content_len,
                        });
                    }
                }
                file.flush()?;
                Ok(())
            })();
            drop(file);
            if let Err(err) = stream_res {
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }

            if target.exists() {
                let _ = fs::remove_file(&target);
            }
            fs::rename(&tmp_path, &target)
                .inspect_err(|_| {
                    let _ = fs::remove_file(&tmp_path);
                })
                .with_context(|| format!("保存模型文件失败 {}", target.display()))?;

            on_progress(DownloadProgress {
                file_index: idx + 1,
                total_files,
                filename: asset.filename.to_string(),
                bytes_done: written,
                bytes_total: content_len.or(Some(written)),
            });
        }

        Ok(Self::local_status(spec.name))
    }

    /// Run OCR according to the user's active `OcrConfig`.
    pub fn recognize(&self, image: &CapturedScreen, cfg: &KipConfig) -> OcrResult {
        match cfg.ocr.engine {
            OcrEngineKind::System => platform::run_local_ocr(image),
            OcrEngineKind::RapidOcr => self.recognize_rapidocr(image, &cfg.ocr),
            OcrEngineKind::VisionLlm => {
                let llm = cfg.translation.first_ready_llm();
                self.recognize_vision_llm(image, llm.as_ref(), &cfg.ocr)
            }
        }
    }

    fn recognize_rapidocr(&self, image: &CapturedScreen, ocr_cfg: &OcrConfig) -> OcrResult {
        let start = Instant::now();
        let spec = Self::spec_for(&ocr_cfg.model_set);
        let status = Self::local_status(spec.name);

        if !status.ready {
            if ocr_cfg.fallback_to_system {
                let mut fb = platform::run_local_ocr(image);
                fb.note = Some(format!(
                    "离线模型 {} 尚未下载，已自动回退至系统 OCR（可在「设置 → OCR 引擎」一键下载）",
                    spec.name
                ));
                return fb;
            }
            return OcrResult {
                text: String::new(),
                engine_name: format!("{} (未下载)", spec.family),
                elapsed: start.elapsed(),
                note: Some(format!(
                    "请先在「设置 → OCR 引擎」中一键下载离线模型 {}",
                    spec.name
                )),
            };
        }

        let mut guard = match self.loaded.lock() {
            Ok(g) => g,
            Err(_) => {
                return OcrResult {
                    text: String::new(),
                    engine_name: spec.family.into(),
                    elapsed: start.elapsed(),
                    note: Some("OCR 引擎锁异常".into()),
                };
            }
        };

        let mut cold_load_ms: Option<f64> = None;
        let need_load = guard
            .as_ref()
            .is_none_or(|loaded| loaded.model_set != spec.name);

        if need_load {
            let load_start = Instant::now();
            let cache = ModelCache::new(Self::model_dir_for(spec.name));
            let rapid_cfg = cache
                .config_for(spec)
                .with_pipeline(PipelineConfig::without_cls());
            match RapidOcr::from_config(rapid_cfg) {
                Ok(engine) => {
                    cold_load_ms = Some(load_start.elapsed().as_secs_f64() * 1000.0);
                    *guard = Some(LoadedRapidOcr {
                        model_set: spec.name.to_string(),
                        engine,
                        last_used: Instant::now(),
                    });
                }
                Err(err) => {
                    return OcrResult {
                        text: String::new(),
                        engine_name: format!("{} ({})", spec.family, spec.name),
                        elapsed: start.elapsed(),
                        note: Some(format!("加载 ONNX 模型失败: {err}")),
                    };
                }
            }
        }

        let loaded = guard.as_mut().unwrap();
        loaded.last_used = Instant::now();

        let rgb = bgra_to_padded_rgb(image);
        match loaded.engine.run_image_timed(&rgb) {
            Ok(timed) => {
                let text = timed
                    .output
                    .lines
                    .iter()
                    .map(|l| l.text.trim())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");

                let note = if text.is_empty() {
                    Some(format!("{} ({}) 未检测到文字", spec.family, spec.name))
                } else if let Some(load_ms) = cold_load_ms {
                    Some(format!(
                        "{} 离线识别成功（首次懒加载 {:.0}ms，后续将秒出）",
                        spec.name, load_ms
                    ))
                } else {
                    Some(format!(
                        "{} 离线识别成功 · 检测 {:.0}ms · 识别 {:.0}ms",
                        spec.name, timed.timings.det_inference_ms, timed.timings.rec_inference_ms
                    ))
                };

                OcrResult {
                    text,
                    engine_name: format!("{} ({})", spec.family, spec.name),
                    elapsed: start.elapsed(),
                    note,
                }
            }
            Err(err) => OcrResult {
                text: String::new(),
                engine_name: format!("{} ({})", spec.family, spec.name),
                elapsed: start.elapsed(),
                note: Some(format!("ONNX 推理失败: {err}")),
            },
        }
    }

    fn recognize_vision_llm(
        &self,
        image: &CapturedScreen,
        llm: Option<&LlmEngineConfig>,
        ocr_cfg: &OcrConfig,
    ) -> OcrResult {
        let start = Instant::now();
        let Some(llm) = llm else {
            if ocr_cfg.fallback_to_system {
                let mut fb = platform::run_local_ocr(image);
                fb.note = Some(
                    "尚未在「设置 → 翻译引擎」配置支持视觉的模型 Key，已自动回退至系统 OCR".into(),
                );
                return fb;
            }
            return OcrResult {
                text: String::new(),
                engine_name: "视觉大模型 VLM".into(),
                elapsed: start.elapsed(),
                note: Some("请先在「设置 → 翻译引擎」中添加并配置支持多模态的大模型（如 Gemini / GPT-4o / Qwen-VL）".into()),
            };
        };

        match call_vision_llm(image, llm) {
            Ok(text) => {
                let trimmed = text.trim().to_string();
                OcrResult {
                    text: trimmed.clone(),
                    engine_name: format!("VLM ({})", llm.model),
                    elapsed: start.elapsed(),
                    note: if trimmed.is_empty() {
                        Some("视觉大模型未返回文字".into())
                    } else {
                        Some(format!("视觉大模型 ({}) 识图成功", llm.model))
                    },
                }
            }
            Err(err) => OcrResult {
                text: String::new(),
                engine_name: format!("VLM ({})", llm.model),
                elapsed: start.elapsed(),
                note: Some(format!("视觉大模型识图失败: {err}")),
            },
        }
    }
}

/// Convert raw BGRA8 `CapturedScreen` to `RgbImage`, adding a subtle edge-color quiet border
/// for small crops so DBNet text detection catches tight/tiny UI text reliably.
fn bgra_to_padded_rgb(image: &CapturedScreen) -> RgbImage {
    let sw = image.width.max(1);
    let sh = image.height.max(1);
    let src = &image.bgra;

    let pad: u32 = if sh < 80 || sw < 180 { 20 } else { 10 };
    let out_w = sw + pad * 2;
    let out_h = sh + pad * 2;

    // Sample top-left / border average RGB for natural quiet-zone padding.
    let (mut sr, mut sg, mut sb, mut cnt) = (0u64, 0u64, 0u64, 0u64);
    let mut add = |x: u32, y: u32| {
        let idx = ((y as usize) * (sw as usize) + (x as usize)) * 4;
        if idx + 2 < src.len() {
            sb += src[idx] as u64;
            sg += src[idx + 1] as u64;
            sr += src[idx + 2] as u64;
            cnt += 1;
        }
    };
    for x in (0..sw).step_by((sw as usize / 24).max(1)) {
        add(x, 0);
        add(x, sh - 1);
    }
    for y in (0..sh).step_by((sh as usize / 24).max(1)) {
        add(0, y);
        add(sw - 1, y);
    }
    let bg = Rgb([
        (sr / cnt.max(1)) as u8,
        (sg / cnt.max(1)) as u8,
        (sb / cnt.max(1)) as u8,
    ]);

    let mut out = RgbImage::from_pixel(out_w, out_h, bg);
    for y in 0..sh {
        for x in 0..sw {
            let idx = ((y as usize) * (sw as usize) + (x as usize)) * 4;
            if idx + 2 < src.len() {
                out.put_pixel(
                    x + pad,
                    y + pad,
                    Rgb([src[idx + 2], src[idx + 1], src[idx]]),
                );
            }
        }
    }
    out
}

fn call_vision_llm(image: &CapturedScreen, llm: &LlmEngineConfig) -> Result<String> {
    let rgb = bgra_to_padded_rgb(image);
    let mut png_bytes = Vec::new();
    rgb.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .context("编码 PNG 失败")?;
    let b64 = encode_base64(&png_bytes);
    let data_url = format!("data:image/png;base64,{b64}");

    let base = llm.base_url.trim().trim_end_matches('/');
    let url = format!("{base}/chat/completions");

    let payload = json!({
        "model": llm.model.trim(),
        "temperature": 0.0,
        "messages": [{
            "role": "user",
            "content": [
                {
                    "type": "text",
                    "text": "请准确识别并提取图片中的所有文字，保持原有换行与语种，仅输出识别到的纯文本，不要添加任何解释或 Markdown 代码块。"
                },
                {
                    "type": "image_url",
                    "image_url": { "url": data_url }
                }
            ]
        }]
    });

    let agent = translator::build_http_agent(30);

    let mut req = agent.post(&url).header("Content-Type", "application/json");
    if !llm.api_key.trim().is_empty() {
        req = req.header("Authorization", &format!("Bearer {}", llm.api_key.trim()));
    }

    let mut resp = req.send_json(payload)?;
    let val: Value = resp.body_mut().read_json()?;
    let text = val["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    Ok(text)
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
