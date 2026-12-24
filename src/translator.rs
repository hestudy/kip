use std::io::{BufRead, BufReader};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use ureq::ResponseExt;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::config::{ServiceKind, TranslationConfig, TranslationServiceConfig};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Auto,
    Chinese,
    TraditionalChinese,
    English,
    Japanese,
    Korean,
    French,
    German,
    Spanish,
    Russian,
}

impl Language {
    pub fn label(self) -> &'static str {
        match self {
            Language::Auto => "自动检测",
            Language::Chinese => "简体中文",
            Language::TraditionalChinese => "繁體中文",
            Language::English => "English",
            Language::Japanese => "日本語",
            Language::Korean => "한국어",
            Language::French => "Français",
            Language::German => "Deutsch",
            Language::Spanish => "Español",
            Language::Russian => "Русский",
        }
    }

    pub fn google_code(self) -> &'static str {
        match self {
            Language::Auto => "auto",
            Language::Chinese => "zh-CN",
            Language::TraditionalChinese => "zh-TW",
            Language::English => "en",
            Language::Japanese => "ja",
            Language::Korean => "ko",
            Language::French => "fr",
            Language::German => "de",
            Language::Spanish => "es",
            Language::Russian => "ru",
        }
    }

    pub fn bing_code(self) -> &'static str {
        match self {
            Language::Auto => "auto-detect",
            Language::Chinese => "zh-Hans",
            Language::TraditionalChinese => "zh-Hant",
            Language::English => "en",
            Language::Japanese => "ja",
            Language::Korean => "ko",
            Language::French => "fr",
            Language::German => "de",
            Language::Spanish => "es",
            Language::Russian => "ru",
        }
    }

    pub fn deepl_code(self) -> &'static str {
        match self {
            Language::Chinese | Language::Auto => "ZH",
            Language::TraditionalChinese => "ZH-HANT",
            Language::English => "EN",
            Language::Japanese => "JA",
            Language::Korean => "KO",
            Language::French => "FR",
            Language::German => "DE",
            Language::Spanish => "ES",
            Language::Russian => "RU",
        }
    }

    pub fn prompt_name(self) -> &'static str {
        match self {
            Language::Chinese | Language::Auto => "简体中文",
            Language::TraditionalChinese => "繁體中文",
            Language::English => "English",
            Language::Japanese => "日本語",
            Language::Korean => "한국어",
            Language::French => "法语 (Français)",
            Language::German => "德语 (Deutsch)",
            Language::Spanish => "西班牙语 (Español)",
            Language::Russian => "俄语 (Русский)",
        }
    }

    pub fn next_source(self) -> Self {
        match self {
            Language::Auto => Language::English,
            Language::English => Language::Chinese,
            Language::Chinese => Language::TraditionalChinese,
            Language::TraditionalChinese => Language::Japanese,
            Language::Japanese => Language::Korean,
            Language::Korean => Language::French,
            Language::French => Language::German,
            Language::German => Language::Spanish,
            Language::Spanish => Language::Russian,
            Language::Russian => Language::Auto,
        }
    }

    pub fn next_target(self) -> Self {
        match self {
            Language::Chinese => Language::English,
            Language::English => Language::TraditionalChinese,
            Language::TraditionalChinese => Language::Japanese,
            Language::Japanese => Language::Korean,
            Language::Korean => Language::French,
            Language::French => Language::German,
            Language::German => Language::Spanish,
            Language::Spanish => Language::Russian,
            Language::Russian | Language::Auto => Language::Chinese,
        }
    }
}

/// Intelligently unwrap PDF / OCR hard line breaks while preserving paragraph blank lines,
/// hyphenated English word wraps (`exam-\nple` -> `example`), and bullet/list items.
pub fn smart_join_broken_lines(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    if lines.len() <= 1 {
        return normalized;
    }

    let mut out = String::with_capacity(normalized.len());
    for (idx, raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !out.ends_with("\n\n") && !out.is_empty() {
                out.push_str("\n\n");
            }
            continue;
        }

        let is_list_item = trimmed.starts_with("- ")
            || trimmed.starts_with("• ")
            || trimmed.starts_with("* ")
            || trimmed
                .split_once(". ")
                .is_some_and(|(num, _)| !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()));

        if out.is_empty() || out.ends_with("\n\n") {
            out.push_str(trimmed);
        } else if is_list_item {
            out.push('\n');
            out.push_str(trimmed);
        } else if out.ends_with('-')
            && !out.ends_with("--")
            && trimmed
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
        {
            // Unwrap English hyphenated line break (`inter-\nnational` -> `international`)
            out.pop();
            out.push_str(trimmed);
        } else {
            let prev_cjk = out.chars().last().is_some_and(is_cjk_char);
            let next_cjk = trimmed.chars().next().is_some_and(is_cjk_char);
            if !(prev_cjk && next_cjk) {
                out.push(' ');
            }
            out.push_str(trimmed);
        }

        let _ = idx;
    }

    out
}

fn is_cjk_char(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
        || ('\u{3040}'..='\u{30FF}').contains(&c)
        || ('\u{AC00}'..='\u{D7AF}').contains(&c)
        || ('\u{3000}'..='\u{303F}').contains(&c)
        || ('\u{FF00}'..='\u{FFEF}').contains(&c)
}

#[derive(Clone, Debug)]
pub struct DictEntry {
    pub pos: String,
    pub meaning: String,
}

#[derive(Clone, Debug)]
pub struct EngineResult {
    pub id: String,
    pub name: String,
    pub tag: &'static str,
    pub accent_hue: f32,
    pub collapsed: bool,
    pub is_loading: bool,
    pub latency_ms: u64,
    pub body: String,
    pub error: Option<String>,
    pub phonetic: Option<String>,
    pub dict_entries: Vec<DictEntry>,
    pub example: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ServiceOutput {
    pub body: String,
    pub phonetic: Option<String>,
    pub dict_entries: Vec<DictEntry>,
    pub example: Option<String>,
    pub latency_ms: u64,
}

/// Detect whether text is primarily CJK so Auto target feels smart like Bob.
pub fn contains_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        ('\u{4E00}'..='\u{9FFF}').contains(&c)
            || ('\u{3040}'..='\u{30FF}').contains(&c)
            || ('\u{AC00}'..='\u{D7AF}').contains(&c)
    })
}

pub fn build_http_agent(timeout_secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

/// Percent-encode a string for URL query parameters (UTF-8 safe).
fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{b:02X}"));
            }
        }
    }
    out
}

/// Build the ordered placeholder cards for all enabled services that match `input`.
pub fn build_initial_cards(
    input: &str,
    cfg: &TranslationConfig,
) -> Vec<(TranslationServiceConfig, EngineResult)> {
    let trimmed = input.trim();
    let mut out = Vec::new();

    for svc in &cfg.services {
        if !svc.enabled {
            continue;
        }
        if !trimmed.is_empty() && !svc.scope.matches_input(trimmed) {
            continue;
        }

        let display_name = match &svc.kind {
            ServiceKind::OpenAiCompat { model, .. } if !model.trim().is_empty() => {
                format!("{} ({})", svc.name, model.trim())
            }
            _ => svc.name.clone(),
        };

        let (is_loading, body, error) = if trimmed.is_empty() {
            (
                false,
                "输入文本按 Enter，或用截图热键识别并自动翻译。".into(),
                None,
            )
        } else if !svc.is_ready() {
            (
                false,
                String::new(),
                Some("该服务尚未配置 API Key 或接口地址，请在「设置 → 翻译引擎」中补全".into()),
            )
        } else {
            (true, String::new(), None)
        };

        out.push((
            svc.clone(),
            EngineResult {
                id: svc.id.clone(),
                name: display_name,
                tag: svc.kind.tag(),
                accent_hue: svc.kind.accent_hue(),
                collapsed: svc.collapsed_by_default,
                is_loading,
                latency_ms: 0,
                body,
                error,
                phonetic: None,
                dict_entries: vec![],
                example: None,
            },
        ));
    }

    out
}

/// Execute any configured translation service, emitting streaming text deltas when supported.
pub fn execute_service(
    svc: &TranslationServiceConfig,
    input: &str,
    source: Language,
    target: Language,
    mut on_delta: impl FnMut(&str),
) -> Result<ServiceOutput> {
    match &svc.kind {
        ServiceKind::YoudaoDict => translate_youdao_dict(input),
        ServiceKind::BingFree => translate_bing_free(input, source, target),
        ServiceKind::GoogleFree => translate_google_free(input, source, target),
        ServiceKind::OpenAiCompat {
            base_url,
            api_key,
            model,
            system_prompt,
            ..
        } => stream_openai_compat(
            base_url,
            api_key,
            model,
            system_prompt,
            input,
            target,
            &mut on_delta,
        ),
        ServiceKind::DeepL {
            api_key,
            use_free_api,
        } => translate_deepl(api_key, *use_free_api, input, target),
        ServiceKind::CustomHttp {
            method,
            url,
            headers,
            body_template,
            result_json_path,
        } => translate_custom_http(
            method,
            url,
            headers,
            body_template,
            result_json_path,
            input,
            source,
            target,
        ),
    }
}

/// Run a real live connectivity & translation test for any service in Settings.
pub fn test_service(svc: &TranslationServiceConfig) -> Result<String> {
    if !svc.is_ready() {
        anyhow::bail!("请先填写必要的 API Key 或接口地址（本地 Ollama 可留空 Key）");
    }
    let sample = match svc.kind {
        ServiceKind::YoudaoDict => "serendipity",
        _ => "Instant native screenshot translation",
    };
    let out = execute_service(svc, sample, Language::English, Language::Chinese, |_| {})?;
    let preview = if !out.body.trim().is_empty() {
        out.body.trim().to_string()
    } else if let Some(first) = out.dict_entries.first() {
        format!("{} {}", first.pos, first.meaning)
    } else {
        "OK".into()
    };
    let short: String = preview.chars().take(48).collect();
    Ok(format!(
        "连接成功 · {} ms · 返回「{short}」",
        out.latency_ms
    ))
}

// ============================================================================
// 1. Youdao Free Dictionary & Translation (Domestic Direct, Zero Key)
// ============================================================================

fn parse_youdao_response(val: &Value, latency_ms: u64) -> Result<ServiceOutput> {
    let mut phonetic_parts = Vec::new();
    let mut dict_entries = Vec::new();
    let mut body = String::new();
    let mut example = None;

    // English -> Chinese dictionary (`ec.word`)
    if let Some(word) = val.pointer("/ec/word") {
        if let Some(us) = word.get("usphone").and_then(|v| v.as_str())
            && !us.is_empty()
        {
            phonetic_parts.push(format!("美 /{us}/"));
        }
        if let Some(uk) = word.get("ukphone").and_then(|v| v.as_str())
            && !uk.is_empty()
        {
            phonetic_parts.push(format!("英 /{uk}/"));
        }
        if let Some(trs) = word.get("trs").and_then(|v| v.as_array()) {
            for item in trs.iter().take(6) {
                let pos = item
                    .get("pos")
                    .and_then(|v| v.as_str())
                    .unwrap_or("释义")
                    .to_string();
                if let Some(tran) = item.get("tran").and_then(|v| v.as_str())
                    && !tran.is_empty()
                {
                    dict_entries.push(DictEntry {
                        pos,
                        meaning: tran.to_string(),
                    });
                }
            }
        }
    }

    // Chinese -> English dictionary (`ce.word`)
    if dict_entries.is_empty()
        && let Some(trs) = val.pointer("/ce/word/trs").and_then(|v| v.as_array())
    {
        for item in trs.iter().take(6) {
            if let Some(text) = item.get("#text").and_then(|v| v.as_str())
                && !text.is_empty()
            {
                dict_entries.push(DictEntry {
                    pos: "英译".into(),
                    meaning: text.to_string(),
                });
            }
        }
    }

    // Bilingual example sentence (`blng_sents_part.sentence-pair[0]`)
    if let Some(pair) = val
        .pointer("/blng_sents_part/sentence-pair/0")
        .and_then(|v| v.as_object())
    {
        let eng = pair
            .get("sentence")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let chn = pair
            .get("sentence-translation")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !eng.is_empty() {
            example = Some(if chn.is_empty() {
                eng.to_string()
            } else {
                format!("{eng}\n{chn}")
            });
        }
    }

    // Sentence translation fallback (`fanyi.tran`) or web translation
    if dict_entries.is_empty() {
        if let Some(tran) = val.pointer("/fanyi/tran").and_then(|v| v.as_str())
            && !tran.is_empty()
        {
            body = tran.to_string();
        } else if let Some(web_arr) = val
            .pointer("/web_trans/web-translation/0/trans")
            .and_then(|v| v.as_array())
        {
            let vals: Vec<&str> = web_arr
                .iter()
                .filter_map(|t| t.get("value").and_then(|v| v.as_str()))
                .take(4)
                .collect();
            if !vals.is_empty() {
                body = vals.join("；");
            }
        }
    }

    if body.is_empty() && dict_entries.is_empty() {
        anyhow::bail!("未查到对应词条或释义");
    }

    Ok(ServiceOutput {
        body,
        phonetic: (!phonetic_parts.is_empty()).then(|| phonetic_parts.join("  ·  ")),
        dict_entries,
        example,
        latency_ms,
    })
}

fn translate_youdao_dict(input: &str) -> Result<ServiceOutput> {
    let start = Instant::now();
    let encoded = url_encode(input);
    let url =
        format!("https://dict.youdao.com/jsonapi_s?doctype=json&jsonversion=4&q={encoded}&le=en");
    let agent = build_http_agent(12);
    let mut resp = agent
        .get(&url)
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
        .call()
        .context("请求有道词典接口失败")?;

    let val: Value = resp
        .body_mut()
        .read_json()
        .context("解析有道词典 JSON 失败")?;

    parse_youdao_response(&val, start.elapsed().as_millis() as u64)
}

// ============================================================================
// 2. Google Free Translate (`clients5.google.com/translate_a/t`)
// ============================================================================

fn parse_google_response(val: &Value, latency_ms: u64) -> Result<ServiceOutput> {
    let mut pieces = Vec::new();
    if let Some(arr) = val.as_array() {
        for item in arr {
            if let Some(s) = item.as_str() {
                pieces.push(s.to_string());
            } else if let Some(inner) = item.as_array()
                && let Some(s) = inner.first().and_then(|v| v.as_str())
            {
                pieces.push(s.to_string());
            }
        }
    }

    let body = pieces.join("\n").trim().to_string();
    if body.is_empty() {
        anyhow::bail!("Google 返回了空译文");
    }

    Ok(ServiceOutput {
        body,
        latency_ms,
        ..Default::default()
    })
}

fn translate_google_free(input: &str, source: Language, target: Language) -> Result<ServiceOutput> {
    let start = Instant::now();
    let sl = source.google_code();
    let tl = target.google_code();
    let q = url_encode(input);
    let url = format!(
        "https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl={sl}&tl={tl}&q={q}"
    );

    let agent = build_http_agent(15);
    let mut resp = agent
        .get(&url)
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0",
        )
        .call()
        .context("请求 Google 免费翻译失败（如在国内请确认系统代理已开启）")?;

    let val: Value = resp
        .body_mut()
        .read_json()
        .context("解析 Google 翻译响应失败")?;

    parse_google_response(&val, start.elapsed().as_millis() as u64)
}

// ============================================================================
// 3. Microsoft Bing Free Translate (Domestic Direct + Cached Session Token)
// ============================================================================

const BING_BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0";
const BING_PRIMARY_ORIGIN: &str = "https://www.bing.com";
const BING_FALLBACK_ORIGIN: &str = "https://cn.bing.com";

#[derive(Clone)]
struct BingToken {
    requested_origin: String,
    origin: String,
    ig: String,
    iid: String,
    key: String,
    token: String,
    cookie_header: String,
    fetched_at: Instant,
}

static BING_TOKEN_CACHE: OnceLock<Mutex<Option<BingToken>>> = OnceLock::new();

fn collect_cookie_header<'a>(set_cookie_values: impl IntoIterator<Item = &'a str>) -> String {
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for raw in set_cookie_values {
        let first = raw.split(';').next().unwrap_or("").trim();
        let Some((name, value)) = first.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() {
            continue;
        }
        if let Some(existing) = pairs.iter_mut().find(|(k, _)| *k == name) {
            existing.1 = value;
        } else {
            pairs.push((name, value));
        }
    }
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

fn fetch_bing_token_from(origin: &str) -> Result<BingToken> {
    let agent = build_http_agent(12);
    let page_url = format!("{origin}/translator");
    let mut resp = agent
        .get(&page_url)
        .header("User-Agent", BING_BROWSER_UA)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .call()
        .context("获取必应翻译会话令牌失败")?;

    let final_origin = {
        let uri = resp.get_uri();
        match (uri.scheme_str(), uri.authority()) {
            (Some(scheme), Some(auth)) => format!("{scheme}://{auth}"),
            _ => origin.to_string(),
        }
    };
    let cookie_header = collect_cookie_header(
        resp.headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok()),
    );
    let html = resp
        .body_mut()
        .read_to_string()
        .context("读取必应页面失败")?;

    let ig = extract_between(&html, "IG:\"", "\"")
        .unwrap_or("KIP00000000000000000000000000000")
        .to_string();
    let iid = extract_between(&html, "data-iid=\"", "\"")
        .unwrap_or("translator.5028")
        .to_string();

    // Parse: var params_AbusePreventionHelper = [17349..., "TOKEN_STRING", 3600000];
    let marker = "params_AbusePreventionHelper";
    let pos = html
        .find(marker)
        .context("必应页面未找到令牌字段 params_AbusePreventionHelper")?;
    let slice = &html[pos..html.len().min(pos + 256)];
    let open = slice.find('[').context("解析必应令牌数组失败")?;
    let close = slice[open..]
        .find(']')
        .context("解析必应令牌数组结尾失败")?;
    let inside = &slice[open + 1..open + close];
    let parts: Vec<&str> = inside.split(',').collect();
    if parts.len() < 2 {
        anyhow::bail!("必应令牌字段格式变更");
    }
    let key = parts[0].trim().to_string();
    let token = parts[1].trim().trim_matches('"').to_string();

    Ok(BingToken {
        requested_origin: origin.to_string(),
        origin: final_origin,
        ig,
        iid,
        key,
        token,
        cookie_header,
        fetched_at: Instant::now(),
    })
}

fn extract_between<'a>(haystack: &'a str, start_pat: &str, end_pat: &str) -> Option<&'a str> {
    let s = haystack.find(start_pat)? + start_pat.len();
    let rest = &haystack[s..];
    let e = rest.find(end_pat)?;
    Some(&rest[..e])
}

fn get_or_refresh_bing_token(origin: &str, force_refresh: bool) -> Result<BingToken> {
    let lock = BING_TOKEN_CACHE.get_or_init(|| Mutex::new(None));
    if !force_refresh
        && let Ok(guard) = lock.lock()
        && let Some(tok) = guard.as_ref()
        && tok.requested_origin == origin
        && tok.fetched_at.elapsed() < Duration::from_secs(12 * 60)
    {
        return Ok(tok.clone());
    }
    let fresh = fetch_bing_token_from(origin)?;
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(fresh.clone());
    }
    Ok(fresh)
}

fn translate_bing_with_token(
    tok: &BingToken,
    input: &str,
    source: Language,
    target: Language,
    start: Instant,
) -> Result<ServiceOutput> {
    let url = format!(
        "{}/ttranslatev3?isVertical=1&&IG={}&IID={}.1",
        tok.origin,
        url_encode(&tok.ig),
        url_encode(&tok.iid)
    );
    let form_body = format!(
        "&fromLang={}&text={}&to={}&token={}&key={}",
        url_encode(source.bing_code()),
        url_encode(input),
        url_encode(target.bing_code()),
        url_encode(&tok.token),
        url_encode(&tok.key),
    );
    let referer = format!("{}/translator", tok.origin);

    let agent = build_http_agent(15);
    let mut req = agent
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("User-Agent", BING_BROWSER_UA)
        .header("Accept", "*/*")
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .header("Origin", &tok.origin)
        .header("Referer", &referer);
    if !tok.cookie_header.is_empty() {
        req = req.header("Cookie", &tok.cookie_header);
    }

    let mut resp = req.send(form_body.as_bytes()).context("请求必应翻译失败")?;
    let text = resp.body_mut().read_to_string()?;
    if let Ok(val) = serde_json::from_str::<Value>(&text)
        && let Some(translated) = val
            .pointer("/0/translations/0/text")
            .and_then(|v| v.as_str())
    {
        return Ok(ServiceOutput {
            body: translated.trim().to_string(),
            latency_ms: start.elapsed().as_millis() as u64,
            ..Default::default()
        });
    }
    anyhow::bail!("必应翻译响应解析失败或触发限流")
}

fn translate_bing_free(input: &str, source: Language, target: Language) -> Result<ServiceOutput> {
    let start = Instant::now();
    // 1) Try cached primary token, 2) refresh primary token on 401/stale session,
    // 3) fall back to cn.bing.com if primary host rejects datacenter/regional IPs.
    let attempts = [
        (BING_PRIMARY_ORIGIN, false),
        (BING_PRIMARY_ORIGIN, true),
        (BING_FALLBACK_ORIGIN, true),
    ];
    let mut last_err = None;
    for (origin, force_refresh) in attempts {
        match get_or_refresh_bing_token(origin, force_refresh)
            .and_then(|tok| translate_bing_with_token(&tok, input, source, target, start))
        {
            Ok(out) => return Ok(out),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("必应翻译调用失败")))
}

// ============================================================================
// 4. OpenAI-Compatible SSE Streaming (Supports Multi-Instance + Local Ollama)
// ============================================================================

fn stream_openai_compat(
    base_url: &str,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    input: &str,
    target: Language,
    on_delta: &mut impl FnMut(&str),
) -> Result<ServiceOutput> {
    let start = Instant::now();
    let base = base_url.trim().trim_end_matches('/');
    let url = format!("{base}/chat/completions");

    let payload = json!({
        "model": model.trim(),
        "stream": true,
        "temperature": 0.2,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": format!("请将下面内容翻译为{}：\n\n{}", target.prompt_name(), input) }
        ]
    });

    let agent = build_http_agent(35);
    let mut req = agent.post(&url).header("Content-Type", "application/json");
    if !api_key.trim().is_empty() {
        req = req.header("Authorization", &format!("Bearer {}", api_key.trim()));
    }

    let response = req
        .send_json(payload)
        .with_context(|| format!("请求 {url} 失败"))?;

    let mut full = String::new();
    let reader = BufReader::new(response.into_body().into_reader());
    for line in reader.lines() {
        let line = line.context("读取流式响应失败")?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            break;
        }
        if let Ok(val) = serde_json::from_str::<Value>(data)
            && let Some(delta) = val["choices"][0]["delta"]["content"].as_str()
            && !delta.is_empty()
        {
            full.push_str(delta);
            on_delta(delta);
        }
    }

    Ok(ServiceOutput {
        body: full.trim().to_string(),
        latency_ms: start.elapsed().as_millis() as u64,
        ..Default::default()
    })
}

// ============================================================================
// 5. DeepL Free / Pro API
// ============================================================================

fn translate_deepl(
    api_key: &str,
    use_free_api: bool,
    input: &str,
    target: Language,
) -> Result<ServiceOutput> {
    let start = Instant::now();
    let url = if use_free_api {
        "https://api-free.deepl.com/v2/translate"
    } else {
        "https://api.deepl.com/v2/translate"
    };

    let payload = json!({
        "text": [input],
        "target_lang": target.deepl_code(),
    });

    let agent = build_http_agent(20);
    let mut response = agent
        .post(url)
        .header(
            "Authorization",
            &format!("DeepL-Auth-Key {}", api_key.trim()),
        )
        .header("Content-Type", "application/json")
        .send_json(payload)
        .with_context(|| format!("DeepL 请求失败 ({url})"))?;

    let json: Value = response
        .body_mut()
        .read_json()
        .context("解析 DeepL JSON 失败")?;
    let translated = json["translations"][0]["text"]
        .as_str()
        .context("DeepL 响应缺少 translations[0].text")?
        .to_string();

    Ok(ServiceOutput {
        body: translated,
        latency_ms: start.elapsed().as_millis() as u64,
        ..Default::default()
    })
}

// ============================================================================
// 6. Declarative Custom HTTP Template (Zero-Code Extensibility for DeepLX, etc.)
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn translate_custom_http(
    method: &str,
    url_tpl: &str,
    headers_raw: &str,
    body_tpl: &str,
    result_json_path: &str,
    input: &str,
    source: Language,
    target: Language,
) -> Result<ServiceOutput> {
    let start = Instant::now();
    let url = url_tpl
        .replace("{{text}}", &url_encode(input))
        .replace("{{from}}", source.google_code())
        .replace("{{to}}", target.deepl_code());

    let json_text = serde_json::to_string(input).unwrap_or_else(|_| format!("\"{input}\""));
    let body = body_tpl
        .replace("{{text}}", &json_text)
        .replace("{{raw_text}}", input)
        .replace("{{from}}", source.deepl_code())
        .replace("{{to}}", target.deepl_code());

    let parsed_headers: Vec<(&str, &str)> = headers_raw
        .lines()
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            let (k, v) = (k.trim(), v.trim());
            (!k.is_empty()).then_some((k, v))
        })
        .collect();

    let agent = build_http_agent(20);
    let mut response = if method.trim().eq_ignore_ascii_case("GET") {
        let mut req = agent.get(&url);
        for (k, v) in &parsed_headers {
            req = req.header(*k, *v);
        }
        req.call().with_context(|| format!("GET {url} 失败"))?
    } else {
        let mut req = agent.post(&url);
        for (k, v) in &parsed_headers {
            req = req.header(*k, *v);
        }
        req.send(body.as_bytes())
            .with_context(|| format!("POST {url} 失败"))?
    };

    let raw_resp = response.body_mut().read_to_string()?;
    let extracted = if result_json_path.trim().is_empty() {
        raw_resp.trim().to_string()
    } else {
        let val: Value = serde_json::from_str(&raw_resp).context("响应不是合法 JSON")?;
        extract_dot_path(&val, result_json_path.trim())
            .with_context(|| format!("JSON 中未找到路径「{}」", result_json_path.trim()))?
    };

    Ok(ServiceOutput {
        body: extracted,
        latency_ms: start.elapsed().as_millis() as u64,
        ..Default::default()
    })
}

fn extract_dot_path(val: &Value, path: &str) -> Option<String> {
    let mut cur = val;
    for seg in path.split('.').filter(|s| !s.is_empty()) {
        if let Ok(idx) = seg.parse::<usize>() {
            cur = cur.get(idx)?;
        } else {
            cur = cur.get(seg)?;
        }
    }
    match cur {
        Value::String(s) => Some(s.clone()),
        Value::Array(arr) => {
            let joined: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            (!joined.is_empty()).then(|| joined.join("\n"))
        }
        other => Some(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_agent_uses_native_tls_and_platform_roots() {
        let agent = build_http_agent(10);
        assert_eq!(
            agent.config().tls_config().provider(),
            TlsProvider::NativeTls
        );
        assert!(matches!(
            agent.config().tls_config().root_certs(),
            RootCerts::PlatformVerifier
        ));
    }

    #[test]
    fn url_encode_handles_ascii_spaces_and_cjk() {
        assert_eq!(url_encode("hello world!"), "hello%20world%21");
        assert_eq!(url_encode("你好"), "%E4%BD%A0%E5%A5%BD");
        assert_eq!(url_encode("a-b_c.d~1"), "a-b_c.d~1");
    }

    #[test]
    fn extract_dot_path_traverses_objects_and_arrays() {
        let fixture = json!({
            "translations": [{ "text": "机缘巧合" }],
            "choices": [{ "message": { "content": "意外之喜" } }],
            "lines": ["第一行", "第二行"]
        });
        assert_eq!(
            extract_dot_path(&fixture, "translations.0.text").as_deref(),
            Some("机缘巧合")
        );
        assert_eq!(
            extract_dot_path(&fixture, "choices.0.message.content").as_deref(),
            Some("意外之喜")
        );
        assert_eq!(
            extract_dot_path(&fixture, "lines").as_deref(),
            Some("第一行\n第二行")
        );
        assert_eq!(extract_dot_path(&fixture, "missing.0.field"), None);
    }

    #[test]
    fn parse_youdao_ec_and_bilingual_example_fixture() {
        let fixture = json!({
            "ec": {
                "word": {
                    "usphone": "ˌserənˈdɪpəti",
                    "ukphone": "ˌserənˈdɪpəti",
                    "trs": [{ "pos": "n.", "tran": "意外发现美好事物的运气" }]
                }
            },
            "blng_sents_part": {
                "sentence-pair": [{
                    "sentence": "It was pure serendipity.",
                    "sentence-translation": "这纯属机缘巧合。"
                }]
            }
        });
        let out = parse_youdao_response(&fixture, 120).expect("valid fixture");
        assert_eq!(out.latency_ms, 120);
        assert_eq!(
            out.phonetic.as_deref(),
            Some("美 /ˌserənˈdɪpəti/  ·  英 /ˌserənˈdɪpəti/")
        );
        assert_eq!(out.dict_entries.len(), 1);
        assert_eq!(out.dict_entries[0].pos, "n.");
        assert_eq!(
            out.example.as_deref(),
            Some("It was pure serendipity.\n这纯属机缘巧合。")
        );
    }

    #[test]
    fn parse_google_auto_and_explicit_source_fixtures() {
        let auto_resp = json!([["即时本机 GPU 屏幕截图", "en"]]);
        let out1 = parse_google_response(&auto_resp, 95).unwrap();
        assert_eq!(out1.body, "即时本机 GPU 屏幕截图");

        let explicit_resp = json!(["偶然性"]);
        let out2 = parse_google_response(&explicit_resp, 80).unwrap();
        assert_eq!(out2.body, "偶然性");

        assert!(parse_google_response(&json!([]), 10).is_err());
    }

    #[test]
    fn build_initial_cards_respects_scope_and_order() {
        let cfg = TranslationConfig::default();
        // Short word triggers Youdao (WordOnly) + Bing + Google (LLM disabled by default)
        let word_cards = build_initial_cards("serendipity", &cfg);
        assert_eq!(word_cards.len(), 3);
        assert_eq!(word_cards[0].1.tag, "DICT");
        assert_eq!(word_cards[1].1.tag, "BING");
        assert_eq!(word_cards[2].1.tag, "GOOG");

        // Multi-line paragraph skips WordOnly Youdao dict
        let long_cards = build_initial_cards("Line one\nLine two with many words", &cfg);
        assert_eq!(long_cards.len(), 2);
        assert_eq!(long_cards[0].1.tag, "BING");
        assert_eq!(long_cards[1].1.tag, "GOOG");
    }

    #[test]
    fn smart_join_broken_lines_unwraps_pdf_paragraphs_and_hyphens() {
        let pdf = "This is a para-\ngraph broken across\nmultiple lines.\n\nSecond 中文\n段落。\n- item 1\n- item 2";
        let joined = smart_join_broken_lines(pdf);
        assert_eq!(
            joined,
            "This is a paragraph broken across multiple lines.\n\nSecond 中文段落。\n- item 1\n- item 2"
        );
    }

    #[test]
    fn language_cycle_covers_all_supported_languages() {
        let mut lang = Language::Auto;
        let mut seen = Vec::new();
        for _ in 0..10 {
            seen.push(lang);
            lang = lang.next_source();
        }
        assert_eq!(lang, Language::Auto);
        assert!(seen.contains(&Language::French));
        assert!(seen.contains(&Language::German));
        assert!(seen.contains(&Language::Spanish));
        assert!(seen.contains(&Language::Russian));
        assert!(seen.contains(&Language::TraditionalChinese));
    }

    #[test]
    fn collect_cookie_header_deduplicates_and_strips_attributes() {
        let header = collect_cookie_header([
            "MUID=old123; domain=.bing.com; path=/; Secure",
            "_EDGE_S=F=1&SID=abc; path=/; HttpOnly",
            "MUID=new456; path=/",
            "malformed_no_equals",
            "=empty_name; path=/",
        ]);
        assert_eq!(header, "MUID=new456; _EDGE_S=F=1&SID=abc");
    }

    #[test]
    #[ignore = "live network check"]
    fn live_probe_free_providers() {
        let y = translate_youdao_dict("serendipity").expect("youdao should succeed");
        println!(
            "[OK] youdao ({}ms): phonetic={:?} dict_entries={}",
            y.latency_ms,
            y.phonetic,
            y.dict_entries.len(),
        );
        let g = translate_google_free("serendipity", Language::Auto, Language::Chinese)
            .expect("google should succeed");
        println!("[OK] google ({}ms): body={:?}", g.latency_ms, g.body);
        let b = translate_bing_free("serendipity", Language::Auto, Language::Chinese)
            .expect("bing should succeed");
        println!("[OK] bing ({}ms): body={:?}", b.latency_ms, b.body);
    }
}
