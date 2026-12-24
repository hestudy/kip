use std::cmp::Ordering;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
use serde::Deserialize;

use crate::config::{KipConfig, UpdateConfig};
use crate::translator;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const JUST_UPDATED_MARKER: &str = "just-updated.txt";
const UPDATE_ERROR_MARKER: &str = "update-error.txt";

// ============================================================================
// Lightweight SemVer parser & comparator (zero external dependencies)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreIdent {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreIdent::Numeric(a), PreIdent::Numeric(b)) => a.cmp(b),
            (PreIdent::Numeric(_), PreIdent::AlphaNum(_)) => Ordering::Less,
            (PreIdent::AlphaNum(_), PreIdent::Numeric(_)) => Ordering::Greater,
            (PreIdent::AlphaNum(a), PreIdent::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let stripped = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        // Strip build metadata (+...)
        let without_build = stripped.split('+').next()?;
        let (core, pre_str) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };

        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let major = parts[0].parse::<u64>().ok()?;
        let minor = parts.get(1).copied().unwrap_or("0").parse::<u64>().ok()?;
        let patch = parts.get(2).copied().unwrap_or("0").parse::<u64>().ok()?;

        let pre = match pre_str {
            Some(p) if !p.is_empty() => p
                .split('.')
                .map(|seg| {
                    if let Ok(num) = seg.parse::<u64>() {
                        PreIdent::Numeric(num)
                    } else {
                        PreIdent::AlphaNum(seg.to_ascii_lowercase())
                    }
                })
                .collect(),
            _ => Vec::new(),
        };

        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn normalized(&self) -> String {
        let mut s = format!("{}.{}.{}", self.major, self.minor, self.patch);
        if !self.pre.is_empty() {
            s.push('-');
            let joined = self
                .pre
                .iter()
                .map(|id| match id {
                    PreIdent::Numeric(n) => n.to_string(),
                    PreIdent::AlphaNum(a) => a.clone(),
                })
                .collect::<Vec<_>>()
                .join(".");
            s.push_str(&joined);
        }
        s
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // Stable release has higher precedence than a pre-release of the same version
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

// ============================================================================
// Pure-Rust FIPS 180-4 SHA-256 (zero external dependencies)
// ============================================================================

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Sha256 {
    const INIT: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: Self::INIT,
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (slot, chunk) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (k_i, wi) in Self::K.iter().copied().zip(w.iter().copied()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k_i)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.update(&[0x80]);
        let pad_zero = if self.buf_len <= 56 {
            56 - self.buf_len
        } else {
            120 - self.buf_len
        };
        let zeros = [0u8; 64];
        let mut remaining = pad_zero;
        while remaining > 0 {
            let n = remaining.min(64);
            self.update(&zeros[..n]);
            remaining -= n;
        }
        self.update(&bit_len.to_be_bytes());

        let mut out = String::with_capacity(64);
        for word in self.state {
            out.push_str(&format!("{word:08x}"));
        }
        out
    }
}

pub fn sha256_file_hex(path: &Path) -> Result<String> {
    let mut file =
        fs::File::open(path).with_context(|| format!("无法读取待校验文件: {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

// ============================================================================
// Release metadata, asset selection, checksum parsing
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageKind {
    WindowsExe,
    ZipArchive,
    TarGzArchive,
    UnixBinary,
}

#[derive(Clone, Debug)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub kind: PackageKind,
}

#[derive(Clone, Debug)]
pub struct ReleaseInfo {
    pub version: String,
    pub title: String,
    pub notes: String,
    pub published_at: String,
    pub html_url: String,
    pub prerelease: bool,
    pub asset: Option<ReleaseAsset>,
    pub checksum_asset_url: Option<String>,
}

#[derive(Clone, Debug)]
pub struct UpdateDownloadProgress {
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub speed_bps: u64,
}

impl UpdateDownloadProgress {
    pub fn fraction(&self) -> f32 {
        match self.bytes_total {
            Some(total) if total > 0 => {
                ((self.bytes_done as f64) / (total as f64)).clamp(0.0, 1.0) as f32
            }
            _ => 0.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PreparedUpdate {
    pub release: ReleaseInfo,
    pub staging_dir: PathBuf,
    pub staged_exe: PathBuf,
    pub verified_sha256: Option<String>,
}

#[derive(Clone, Debug)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        checked_at: u64,
        note: Option<String>,
    },
    Available(ReleaseInfo),
    Downloading {
        release: ReleaseInfo,
        progress: UpdateDownloadProgress,
    },
    Preparing {
        release: ReleaseInfo,
        stage_label: String,
    },
    ReadyToInstall(PreparedUpdate),
    Installing {
        version: String,
    },
    Error {
        message: String,
        release_url: Option<String>,
    },
}

impl UpdateState {
    pub fn has_actionable_update(&self, skipped_version: Option<&str>) -> bool {
        match self {
            UpdateState::Available(r) => skipped_version != Some(r.version.as_str()),
            UpdateState::Downloading { .. }
            | UpdateState::Preparing { .. }
            | UpdateState::ReadyToInstall(_)
            | UpdateState::Installing { .. } => true,
            _ => false,
        }
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub fn releases_page_url(cfg: &UpdateConfig) -> String {
    format!("https://github.com/{}/releases", cfg.effective_repo())
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_relative_checked(epoch_secs: u64) -> String {
    if epoch_secs == 0 {
        return "尚未检查".into();
    }
    let now = now_epoch_secs();
    let diff = now.saturating_sub(epoch_secs);
    if diff < 60 {
        "刚刚".into()
    } else if diff < 3600 {
        format!("{} 分钟前", diff / 60)
    } else if diff < 86_400 {
        format!("{} 小时前", diff / 3600)
    } else {
        format!("{} 天前", diff / 86_400)
    }
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn select_best_asset_for(
    assets: &[GhAsset],
    target_os: &str,
    target_arch: &str,
) -> (Option<ReleaseAsset>, Option<String>) {
    let arch_aliases: &[&str] = match target_arch {
        "x86_64" => &["x86_64", "x64", "amd64", "win64"],
        "aarch64" => &["aarch64", "arm64"],
        _ => &[target_arch],
    };
    let other_arch_markers: &[&str] = match target_arch {
        "x86_64" => &["arm64", "aarch64", "x86.", "i686", "win32"],
        "aarch64" => &["x86_64", "x64", "amd64", "win64", "i686"],
        _ => &[],
    };

    let mut best: Option<(i32, ReleaseAsset)> = None;

    for a in assets {
        let lower = a.name.to_ascii_lowercase();
        if lower.ends_with(".sha256")
            || lower.ends_with(".sha512")
            || lower.ends_with(".sig")
            || lower.ends_with(".asc")
            || lower.ends_with(".txt")
            || lower.ends_with(".json")
            || lower.contains("checksum")
            || lower.contains("sha256sums")
        {
            continue;
        }

        // Skip assets explicitly built for a different architecture.
        if other_arch_markers.iter().any(|m| lower.contains(m)) {
            continue;
        }

        let pkg_kind = match target_os {
            "windows" => {
                if lower.contains("macos")
                    || lower.contains("darwin")
                    || lower.contains("linux")
                    || lower.ends_with(".dmg")
                    || lower.ends_with(".appimage")
                    || lower.ends_with(".deb")
                    || lower.ends_with(".rpm")
                    || lower.ends_with(".tar.gz")
                {
                    continue;
                }
                if lower.ends_with(".zip") {
                    PackageKind::ZipArchive
                } else if lower.ends_with(".exe") {
                    // Exclude traditional installers when direct portable exe/zip is expected
                    if lower.contains("setup") || lower.contains("installer") {
                        continue;
                    }
                    PackageKind::WindowsExe
                } else {
                    continue;
                }
            }
            "macos" => {
                if lower.contains("win") || lower.contains("linux") {
                    continue;
                }
                if lower.ends_with(".zip") {
                    PackageKind::ZipArchive
                } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
                    PackageKind::TarGzArchive
                } else {
                    continue;
                }
            }
            "linux" => {
                if lower.contains("win") || lower.contains("macos") || lower.contains("darwin") {
                    continue;
                }
                if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
                    PackageKind::TarGzArchive
                } else if lower.ends_with(".zip") {
                    PackageKind::ZipArchive
                } else if lower.contains("kip") && !lower.contains('.') {
                    PackageKind::UnixBinary
                } else {
                    continue;
                }
            }
            _ => continue,
        };

        let mut score = 0i32;
        if lower.contains("kip") {
            score += 20;
        }
        let os_match = match target_os {
            "windows" => lower.contains("windows") || lower.contains("win"),
            "macos" => {
                lower.contains("macos") || lower.contains("darwin") || lower.contains("apple")
            }
            "linux" => lower.contains("linux"),
            _ => false,
        };
        if os_match {
            score += 40;
        }
        if arch_aliases.iter().any(|alias| lower.contains(alias)) {
            score += 30;
        }
        // Prefer `.zip` on Windows (bundles kip.exe + onnxruntime.dll cleanly), fallback to `.exe`
        match pkg_kind {
            PackageKind::ZipArchive if target_os == "windows" => score += 15,
            PackageKind::WindowsExe => score += 10,
            PackageKind::TarGzArchive => score += 15,
            PackageKind::ZipArchive => score += 12,
            PackageKind::UnixBinary => score += 8,
        }

        let candidate = ReleaseAsset {
            name: a.name.clone(),
            download_url: a.browser_download_url.clone(),
            size: a.size,
            kind: pkg_kind,
        };

        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, candidate));
        }
    }

    let chosen = best.map(|(_, asset)| asset);

    // Find matching checksum file (exact `<asset>.sha256` first, then general `SHA256SUMS`)
    let checksum_url = chosen.as_ref().and_then(|chosen_asset| {
        let exact = format!("{}.sha256", chosen_asset.name.to_ascii_lowercase());
        if let Some(a) = assets.iter().find(|a| a.name.to_ascii_lowercase() == exact) {
            return Some(a.browser_download_url.clone());
        }
        assets
            .iter()
            .find(|a| {
                let l = a.name.to_ascii_lowercase();
                l.contains("sha256sums") || l.contains("checksums") || l == "sha256.txt"
            })
            .map(|a| a.browser_download_url.clone())
    });

    (chosen, checksum_url)
}

fn convert_gh_release(gh: GhRelease, target_os: &str, target_arch: &str) -> Result<ReleaseInfo> {
    let parsed = SemVer::parse(&gh.tag_name)
        .with_context(|| format!("无法解析发布版本号: {}", gh.tag_name))?;
    let (asset, checksum_asset_url) = select_best_asset_for(&gh.assets, target_os, target_arch);
    let title = gh
        .name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| gh.tag_name.clone());
    let notes = gh.body.unwrap_or_default().trim().replace("\r\n", "\n");
    let published_at = gh
        .published_at
        .as_deref()
        .and_then(|s| s.split('T').next())
        .unwrap_or("")
        .to_string();

    Ok(ReleaseInfo {
        version: parsed.normalized(),
        title,
        notes,
        published_at,
        html_url: gh.html_url,
        prerelease: gh.prerelease,
        asset,
        checksum_asset_url,
    })
}

pub fn parse_sha256_from_checksums(content: &str, asset_name: &str) -> Option<String> {
    let target_lower = asset_name.to_ascii_lowercase();
    let mut single_line_hash: Option<String> = None;
    let mut non_empty_lines = 0usize;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        non_empty_lines += 1;

        let mut parts = line.split_whitespace();
        let first = parts.next()?;
        if first.len() == 64 && first.chars().all(|c| c.is_ascii_hexdigit()) {
            let hash_lower = first.to_ascii_lowercase();
            if let Some(rest) = parts.next() {
                let fname = rest.trim_start_matches('*').trim_start_matches("./");
                let base = Path::new(fname)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(fname)
                    .to_ascii_lowercase();
                if base == target_lower {
                    return Some(hash_lower);
                }
            } else {
                single_line_hash = Some(hash_lower);
            }
        }
    }

    if non_empty_lines == 1 {
        single_line_hash
    } else {
        None
    }
}

// ============================================================================
// Network check & streaming download with cancellation + SHA-256 verification
// ============================================================================

pub enum CheckOutcome {
    UpToDate { note: Option<String> },
    UpdateAvailable(Box<ReleaseInfo>),
}

pub fn check_for_updates(cfg: &UpdateConfig) -> Result<CheckOutcome> {
    let repo = cfg.effective_repo();
    let agent = translator::build_http_agent(15);
    let user_agent = format!("Kip/{CURRENT_VERSION}");

    let release: Option<GhRelease> = if cfg.include_prerelease {
        let url = format!("https://api.github.com/repos/{repo}/releases?per_page=10");
        match agent
            .get(&url)
            .header("User-Agent", &user_agent)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .call()
        {
            Ok(resp) => {
                let list: Vec<GhRelease> = resp
                    .into_body()
                    .read_json()
                    .context("解析 GitHub Releases 列表失败")?;
                // Pick the highest valid SemVer among non-draft releases (not merely newest date).
                list.into_iter()
                    .filter(|r| !r.draft)
                    .filter_map(|r| SemVer::parse(&r.tag_name).map(|v| (v, r)))
                    .max_by(|(va, _), (vb, _)| va.cmp(vb))
                    .map(|(_, r)| r)
            }
            Err(ureq::Error::StatusCode(404)) => None,
            Err(ureq::Error::StatusCode(403)) => {
                anyhow::bail!("GitHub API 请求频率受限 (403)，请稍后再试或直接访问发布页");
            }
            Err(err) => {
                return Err(err).context("无法连接 GitHub 检查更新，请检查网络或代理设置");
            }
        }
    } else {
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        match agent
            .get(&url)
            .header("User-Agent", &user_agent)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .call()
        {
            Ok(resp) => {
                let rel: GhRelease = resp
                    .into_body()
                    .read_json()
                    .context("解析 GitHub Release 信息失败")?;
                if rel.draft { None } else { Some(rel) }
            }
            Err(ureq::Error::StatusCode(404)) => None,
            Err(ureq::Error::StatusCode(403)) => {
                anyhow::bail!("GitHub API 请求频率受限 (403)，请稍后再试或直接访问发布页");
            }
            Err(err) => {
                return Err(err).context("无法连接 GitHub 检查更新，请检查网络或代理设置");
            }
        }
    };

    let Some(gh) = release else {
        return Ok(CheckOutcome::UpToDate {
            note: Some(format!("仓库 {repo} 暂无已发布版本，当前已是最新")),
        });
    };

    let info = convert_gh_release(gh, std::env::consts::OS, std::env::consts::ARCH)?;
    if is_newer_version(CURRENT_VERSION, &info.version) {
        Ok(CheckOutcome::UpdateAvailable(Box::new(info)))
    } else {
        Ok(CheckOutcome::UpToDate { note: None })
    }
}

pub fn download_and_prepare_update(
    release: &ReleaseInfo,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(UpdateDownloadProgress),
    mut on_stage: impl FnMut(&str),
) -> Result<PreparedUpdate> {
    let asset = release
        .asset
        .as_ref()
        .context("该版本未提供当前平台可内置更新的安装包，请点击「查看发布页」手动下载")?;

    // Check target install directory writability early before downloading MBs of data.
    let current_exe = std::env::current_exe().context("无法定位当前程序可执行文件路径")?;
    let install_dir = current_exe.parent().context("无法获取当前程序所在目录")?;
    ensure_dir_writable(install_dir)?;

    let updates_dir = KipConfig::updates_dir();
    fs::create_dir_all(&updates_dir)
        .with_context(|| format!("创建更新缓存目录失败: {}", updates_dir.display()))?;

    let safe_name = sanitize_filename(&asset.name);
    let download_path = updates_dir.join(format!("v{}-{safe_name}", release.version));
    let part_path = download_path.with_extension("part");

    let agent = translator::build_http_agent(300);
    let user_agent = format!("Kip/{CURRENT_VERSION}");

    let resp = agent
        .get(&asset.download_url)
        .header("User-Agent", &user_agent)
        .call()
        .with_context(|| format!("下载更新包 {} 失败", asset.name))?;

    let content_len = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| (asset.size > 0).then_some(asset.size));

    let mut file = fs::File::create(&part_path)
        .with_context(|| format!("创建临时下载文件失败: {}", part_path.display()))?;

    let started = Instant::now();
    let stream_res: Result<u64> = (|| {
        let mut reader = resp.into_body().into_reader();
        let mut buf = [0u8; 64 * 1024];
        let mut written: u64 = 0;
        let mut last_report = Instant::now();

        on_progress(UpdateDownloadProgress {
            bytes_done: 0,
            bytes_total: content_len,
            speed_bps: 0,
        });

        loop {
            if cancel.load(AtomicOrdering::Relaxed) {
                anyhow::bail!("已取消更新下载");
            }
            let n = reader.read(&mut buf).context("读取更新包数据流中断")?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            written += n as u64;
            if last_report.elapsed() >= Duration::from_millis(100) {
                last_report = Instant::now();
                let secs = started.elapsed().as_secs_f64().max(0.05);
                on_progress(UpdateDownloadProgress {
                    bytes_done: written,
                    bytes_total: content_len,
                    speed_bps: (written as f64 / secs) as u64,
                });
            }
        }
        file.flush()?;
        Ok(written)
    })();
    drop(file);

    let written = match stream_res {
        Ok(n) => n,
        Err(err) => {
            let _ = fs::remove_file(&part_path);
            return Err(err);
        }
    };

    if written == 0 {
        let _ = fs::remove_file(&part_path);
        anyhow::bail!("下载的更新包为空文件");
    }

    let total_secs = started.elapsed().as_secs_f64().max(0.05);
    on_progress(UpdateDownloadProgress {
        bytes_done: written,
        bytes_total: content_len.or(Some(written)),
        speed_bps: (written as f64 / total_secs) as u64,
    });

    // Verify file magic signature matches expected package format.
    on_stage("正在校验安装包完整性…");
    validate_package_magic(&part_path, &asset.kind).inspect_err(|_| {
        let _ = fs::remove_file(&part_path);
    })?;

    // Strict SHA-256 verification whenever the release publishes a checksum asset.
    let mut verified_sha256 = None;
    if let Some(checksum_url) = release.checksum_asset_url.as_deref() {
        let resp = agent
            .get(checksum_url)
            .header("User-Agent", &user_agent)
            .call()
            .inspect_err(|_| {
                let _ = fs::remove_file(&part_path);
            })
            .context("下载 SHA-256 校验文件失败，为保障安全已中止内置更新")?;
        let checksum_text = resp
            .into_body()
            .read_to_string()
            .inspect_err(|_| {
                let _ = fs::remove_file(&part_path);
            })
            .context("读取 SHA-256 校验文件失败")?;
        let Some(expected) = parse_sha256_from_checksums(&checksum_text, &asset.name) else {
            let _ = fs::remove_file(&part_path);
            anyhow::bail!(
                "校验文件中未找到 {} 对应的 SHA-256 摘要，已中止更新",
                asset.name
            );
        };
        let actual = sha256_file_hex(&part_path)?;
        if actual != expected {
            let _ = fs::remove_file(&part_path);
            anyhow::bail!(
                "安装包 SHA-256 校验失败（期望 {}…，实际 {}…），已丢弃损坏文件",
                &expected[..12.min(expected.len())],
                &actual[..12.min(actual.len())]
            );
        }
        verified_sha256 = Some(actual);
    }

    if download_path.exists() {
        let _ = fs::remove_file(&download_path);
    }
    fs::rename(&part_path, &download_path)
        .with_context(|| format!("保存更新包失败: {}", download_path.display()))?;

    // Unpack / stage update payload.
    on_stage("正在准备安装文件…");
    let staging_dir = updates_dir.join(format!("staging-{}", release.version));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir)?;

    let staged_exe = stage_package_payload(&download_path, &asset.kind, &staging_dir)?;

    Ok(PreparedUpdate {
        release: release.clone(),
        staging_dir,
        staged_exe,
        verified_sha256,
    })
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn ensure_dir_writable(dir: &Path) -> Result<()> {
    let probe = dir.join(format!(".kip-write-probe-{}", std::process::id()));
    match fs::File::create(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => {
            anyhow::bail!(
                "当前程序目录 ({}) 没有写入权限，无法执行内置替换。请移动 Kip 到用户目录，或点击「查看发布页」手动更新。",
                dir.display()
            );
        }
    }
}

fn validate_package_magic(path: &Path, kind: &PackageKind) -> Result<()> {
    let mut f = fs::File::open(path)?;
    let mut magic = [0u8; 4];
    let n = f.read(&mut magic)?;
    if n < 2 {
        anyhow::bail!("下载的文件不完整");
    }
    match kind {
        PackageKind::WindowsExe => {
            if &magic[..2] != b"MZ" {
                anyhow::bail!("下载的文件不是有效的 Windows 可执行程序");
            }
        }
        PackageKind::ZipArchive => {
            if n < 4 || &magic[..4] != b"PK\x03\x04" {
                anyhow::bail!("下载的文件不是有效的 ZIP 压缩包");
            }
        }
        PackageKind::TarGzArchive => {
            if &magic[..2] != b"\x1f\x8b" {
                anyhow::bail!("下载的文件不是有效的 tar.gz 压缩包");
            }
        }
        PackageKind::UnixBinary => {}
    }
    Ok(())
}

fn stage_package_payload(
    downloaded: &Path,
    kind: &PackageKind,
    staging_dir: &Path,
) -> Result<PathBuf> {
    let expected_exe_name = current_exe_filename();

    match kind {
        PackageKind::WindowsExe | PackageKind::UnixBinary => {
            let dst = staging_dir.join(&expected_exe_name);
            fs::copy(downloaded, &dst)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = fs::metadata(&dst)?.permissions();
                perms.set_mode(0o755);
                fs::set_permissions(&dst, perms)?;
            }
            Ok(dst)
        }
        PackageKind::ZipArchive => {
            extract_zip_archive(downloaded, staging_dir)?;
            let found = find_staged_executable(staging_dir, &expected_exe_name)
                .context("更新压缩包中未找到 kip 可执行文件")?;
            Ok(found)
        }
        PackageKind::TarGzArchive => {
            extract_tar_gz_archive(downloaded, staging_dir)?;
            let found = find_staged_executable(staging_dir, &expected_exe_name)
                .context("更新压缩包中未找到 kip 可执行文件")?;
            Ok(found)
        }
    }
}

fn current_exe_filename() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| {
            if cfg!(target_os = "windows") {
                "kip.exe".into()
            } else {
                "kip".into()
            }
        })
}

fn extract_zip_archive(zip_path: &Path, dest_dir: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        // Windows 10/11 ships native bsdtar (`tar.exe`) which extracts `.zip` in milliseconds
        // with zero console window. Fall back to PowerShell Expand-Archive if unavailable.
        let tar_status = Command::new("tar.exe")
            .arg("-xf")
            .arg(zip_path)
            .arg("-C")
            .arg(dest_dir)
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        if tar_status.is_ok_and(|s| s.success()) {
            return Ok(());
        }

        // Pass paths via environment variables (immune to quoting and command injection).
        let ps_status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "Expand-Archive -LiteralPath $env:KIP_ZIP_SRC -DestinationPath $env:KIP_ZIP_DST -Force",
            ])
            .env("KIP_ZIP_SRC", zip_path)
            .env("KIP_ZIP_DST", dest_dir)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .context("调用 PowerShell 解压更新包失败")?;

        if !ps_status.success() {
            anyhow::bail!("解压 ZIP 更新包失败 (exit={ps_status})");
        }
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    {
        let status = Command::new("unzip")
            .arg("-o")
            .arg(zip_path)
            .arg("-d")
            .arg(dest_dir)
            .status()
            .context("调用 unzip 解压更新包失败")?;
        if !status.success() {
            anyhow::bail!("解压 ZIP 更新包失败 (exit={status})");
        }
        Ok(())
    }
}

fn extract_tar_gz_archive(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(archive_path)
        .arg("-C")
        .arg(dest_dir)
        .status()
        .context("调用 tar 解压更新包失败")?;
    if !status.success() {
        anyhow::bail!("解压 tar.gz 更新包失败 (exit={status})");
    }
    Ok(())
}

fn find_staged_executable(root: &Path, preferred_name: &str) -> Option<PathBuf> {
    let preferred_lower = preferred_name.to_ascii_lowercase();
    let fallback_lower = if cfg!(target_os = "windows") {
        "kip.exe"
    } else {
        "kip"
    };

    let mut stack = vec![root.to_path_buf()];
    let mut fallback_hit = None;

    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let lower = name.to_ascii_lowercase();
                if lower == preferred_lower {
                    return Some(path);
                }
                if lower == fallback_lower && fallback_hit.is_none() {
                    fallback_hit = Some(path);
                }
            }
        }
    }
    fallback_hit
}

// ============================================================================
// Built-in Self-Update Apply & Restart
// ============================================================================

/// Hand off replacement + relaunch to a detached helper (Windows) or atomic swap (Unix).
/// Callers should quit the current Kip process immediately after `Ok(())` returns.
pub fn apply_prepared_update_and_restart(prepared: &PreparedUpdate) -> Result<()> {
    let current_exe = std::env::current_exe().context("无法获取当前可执行文件路径")?;
    let target_dir = current_exe
        .parent()
        .context("无法定位当前程序目录")?
        .to_path_buf();
    let exe_name = current_exe
        .file_name()
        .context("无法解析当前可执行文件名")?
        .to_string_lossy()
        .into_owned();

    let payload_dir = prepared
        .staged_exe
        .parent()
        .unwrap_or(&prepared.staging_dir)
        .to_path_buf();

    let updates_dir = KipConfig::updates_dir();
    let _ = fs::create_dir_all(&updates_dir);
    let marker_path = updates_dir.join(JUST_UPDATED_MARKER);
    let error_path = updates_dir.join(UPDATE_ERROR_MARKER);
    let _ = fs::remove_file(&marker_path);
    let _ = fs::remove_file(&error_path);

    #[cfg(target_os = "windows")]
    {
        launch_windows_self_updater(
            std::process::id(),
            &payload_dir,
            &prepared.staged_exe,
            &target_dir,
            &exe_name,
            &prepared.staging_dir,
            &prepared.release.version,
            &marker_path,
            &error_path,
        )
    }

    #[cfg(not(target_os = "windows"))]
    {
        apply_unix_self_update(
            &payload_dir,
            &prepared.staged_exe,
            &target_dir,
            &exe_name,
            &prepared.release.version,
            &marker_path,
        )
    }
}

#[cfg(target_os = "windows")]
const WINDOWS_UPDATER_CREATION_FLAGS: u32 = {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    // NOTE: Never combine CREATE_NO_WINDOW with DETACHED_PROCESS — on Windows the two flags
    // are mutually exclusive and cause powershell.exe to silently exit with code 0 without
    // executing the script!
    CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
};

#[cfg(target_os = "windows")]
const WINDOWS_APPLY_SCRIPT: &str = r#"param(
    [Parameter(Mandatory=$true)][int]$OldPid,
    [Parameter(Mandatory=$true)][string]$PayloadDir,
    [Parameter(Mandatory=$true)][string]$StagedExe,
    [Parameter(Mandatory=$true)][string]$TargetDir,
    [Parameter(Mandatory=$true)][string]$ExeName,
    [Parameter(Mandatory=$true)][string]$StagingRoot,
    [Parameter(Mandatory=$true)][string]$NewVersion,
    [Parameter(Mandatory=$true)][string]$SuccessMarker,
    [Parameter(Mandatory=$true)][string]$ErrorMarker,
    [switch]$SkipRelaunch
)

$ErrorActionPreference = 'Stop'

function Invoke-WithRetry {
    param([scriptblock]$Action, [int]$Attempts = 20, [int]$DelayMs = 150)
    for ($n = 1; $n -le $Attempts; $n++) {
        try {
            & $Action
            return
        } catch {
            if ($n -eq $Attempts) { throw }
            Start-Sleep -Milliseconds $DelayMs
        }
    }
}

# Wait up to 20s for the previous Kip process to exit and release file locks.
for ($i = 0; $i -lt 130; $i++) {
    if (-not (Get-Process -Id $OldPid -ErrorAction SilentlyContinue)) {
        break
    }
    Start-Sleep -Milliseconds 150
}
# Brief settle delay so Windows finishes tearing down mapped exe/DLL handles.
Start-Sleep -Milliseconds 250

$stagedExeName = [System.IO.Path]::GetFileName($StagedExe)
$backups = @()
$created = @()
$succeeded = $false

try {
    $files = Get-ChildItem -LiteralPath $PayloadDir -File
    foreach ($f in $files) {
        $dstName = if ($f.Name -ieq $stagedExeName) { $ExeName } else { $f.Name }
        $dstPath = Join-Path $TargetDir $dstName
        $bakPath = "$dstPath.kip.bak"

        if (Test-Path -LiteralPath $bakPath) {
            Remove-Item -LiteralPath $bakPath -Force -ErrorAction SilentlyContinue
        }
        if (Test-Path -LiteralPath $dstPath) {
            Invoke-WithRetry { Move-Item -LiteralPath $dstPath -Destination $bakPath -Force }
            $backups += ,@($dstPath, $bakPath)
        } else {
            $created += $dstPath
        }
        Invoke-WithRetry { Copy-Item -LiteralPath $f.FullName -Destination $dstPath -Force }
    }
    [System.IO.File]::WriteAllText($SuccessMarker, $NewVersion, [System.Text.Encoding]::UTF8)
    $succeeded = $true
} catch {
    $errMsg = $_.Exception.Message
    # Roll back overwritten files and remove any newly introduced orphan files.
    foreach ($orphan in $created) {
        if (Test-Path -LiteralPath $orphan) {
            Remove-Item -LiteralPath $orphan -Force -ErrorAction SilentlyContinue
        }
    }
    foreach ($pair in $backups) {
        $orig = $pair[0]
        $bak = $pair[1]
        if (Test-Path -LiteralPath $bak) {
            Move-Item -LiteralPath $bak -Destination $orig -Force -ErrorAction SilentlyContinue
        }
    }
    try {
        [System.IO.File]::WriteAllText($ErrorMarker, $errMsg, [System.Text.Encoding]::UTF8)
    } catch {}
}

# Always relaunch Kip (either the updated version or the rolled-back previous version).
if (-not $SkipRelaunch) {
    $targetExe = Join-Path $TargetDir $ExeName
    if (Test-Path -LiteralPath $targetExe) {
        Start-Process -FilePath $targetExe -WorkingDirectory $TargetDir
    }
}

if ($succeeded -and (Test-Path -LiteralPath $StagingRoot)) {
    Remove-Item -LiteralPath $StagingRoot -Recurse -Force -ErrorAction SilentlyContinue
}
"#;

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn launch_windows_self_updater(
    old_pid: u32,
    payload_dir: &Path,
    staged_exe: &Path,
    target_dir: &Path,
    exe_name: &str,
    staging_root: &Path,
    new_version: &str,
    success_marker: &Path,
    error_marker: &Path,
) -> Result<()> {
    let script_path = KipConfig::updates_dir().join("apply-update.ps1");
    fs::write(&script_path, WINDOWS_APPLY_SCRIPT)
        .with_context(|| format!("写入更新脚本失败: {}", script_path.display()))?;

    spawn_windows_apply_script(
        &script_path,
        old_pid,
        payload_dir,
        staged_exe,
        target_dir,
        exe_name,
        staging_root,
        new_version,
        success_marker,
        error_marker,
        false,
    )?;

    Ok(())
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn spawn_windows_apply_script(
    script_path: &Path,
    old_pid: u32,
    payload_dir: &Path,
    staged_exe: &Path,
    target_dir: &Path,
    exe_name: &str,
    staging_root: &Path,
    new_version: &str,
    success_marker: &Path,
    error_marker: &Path,
    skip_relaunch: bool,
) -> Result<std::process::Child> {
    use std::os::windows::process::CommandExt;

    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-File",
    ])
    .arg(script_path)
    .arg("-OldPid")
    .arg(old_pid.to_string())
    .arg("-PayloadDir")
    .arg(payload_dir)
    .arg("-StagedExe")
    .arg(staged_exe)
    .arg("-TargetDir")
    .arg(target_dir)
    .arg("-ExeName")
    .arg(exe_name)
    .arg("-StagingRoot")
    .arg(staging_root)
    .arg("-NewVersion")
    .arg(new_version)
    .arg("-SuccessMarker")
    .arg(success_marker)
    .arg("-ErrorMarker")
    .arg(error_marker);
    if skip_relaunch {
        cmd.arg("-SkipRelaunch");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(WINDOWS_UPDATER_CREATION_FLAGS)
        .spawn()
        .context("启动后台自更新脚本失败")
}

#[cfg(not(target_os = "windows"))]
fn apply_unix_self_update(
    payload_dir: &Path,
    staged_exe: &Path,
    target_dir: &Path,
    exe_name: &str,
    new_version: &str,
    success_marker: &Path,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let staged_name = staged_exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| exe_name.to_string());

    let mut backups: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut created: Vec<PathBuf> = Vec::new();
    let result: Result<()> = (|| {
        for entry in fs::read_dir(payload_dir)? {
            let entry = entry?;
            let src = entry.path();
            if !src.is_file() {
                continue;
            }
            let src_name = entry.file_name().to_string_lossy().into_owned();
            let dst_name = if src_name == staged_name {
                exe_name.to_string()
            } else {
                src_name
            };
            let dst = target_dir.join(&dst_name);
            let bak = target_dir.join(format!("{dst_name}.kip.bak"));
            if bak.exists() {
                let _ = fs::remove_file(&bak);
            }
            if dst.exists() {
                fs::rename(&dst, &bak)?;
                backups.push((dst.clone(), bak));
            } else {
                created.push(dst.clone());
            }
            fs::copy(&src, &dst)?;
            if dst_name == exe_name {
                let mut perms = fs::metadata(&dst)?.permissions();
                perms.set_mode(0o755);
                fs::set_permissions(&dst, perms)?;
            }
        }
        Ok(())
    })();

    if let Err(err) = result {
        for orphan in created {
            let _ = fs::remove_file(&orphan);
        }
        for (orig, bak) in backups {
            let _ = fs::rename(&bak, &orig);
        }
        return Err(err);
    }

    let _ = fs::write(success_marker, new_version);
    let target_exe = target_dir.join(exe_name);
    Command::new(&target_exe)
        .current_dir(target_dir)
        .spawn()
        .context("重启更新后的 Kip 失败")?;
    Ok(())
}

/// Startup outcome after cleaning up leftovers from an in-app update attempt.
pub enum PostUpdateNotice {
    Updated(String),
    RolledBack(String),
}

/// Remove leftover `.kip.bak` backups and staging folders from a completed update.
pub fn cleanup_previous_update_artifacts() -> Option<PostUpdateNotice> {
    if let Ok(current_exe) = std::env::current_exe()
        && let Some(dir) = current_exe.parent()
        && let Ok(entries) = fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".kip.bak"))
            {
                let _ = fs::remove_file(&path);
            }
        }
    }

    let updates_dir = KipConfig::updates_dir();
    if let Ok(entries) = fs::read_dir(&updates_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("staging-") && path.is_dir() {
                let _ = fs::remove_dir_all(&path);
            } else if name == "apply-update.ps1" || name.ends_with(".part") {
                let _ = fs::remove_file(&path);
            }
        }
    }

    let err_marker = updates_dir.join(UPDATE_ERROR_MARKER);
    if let Ok(err) = fs::read_to_string(&err_marker) {
        let _ = fs::remove_file(&err_marker);
        let trimmed = err.trim().to_string();
        if !trimmed.is_empty() {
            return Some(PostUpdateNotice::RolledBack(trimmed));
        }
    }

    let marker = updates_dir.join(JUST_UPDATED_MARKER);
    if let Ok(ver) = fs::read_to_string(&marker) {
        let _ = fs::remove_file(&marker);
        let trimmed = ver.trim().trim_start_matches('\u{feff}').to_string();
        if !trimmed.is_empty() {
            return Some(PostUpdateNotice::Updated(trimmed));
        }
    }
    None
}

// ============================================================================
// Thread-safe shared UpdateManager (synchronized across Main & Settings windows)
// ============================================================================

struct UpdateInner {
    state: UpdateState,
    cancel_flag: Option<Arc<AtomicBool>>,
    listeners: Vec<Sender<UpdateState>>,
}

#[derive(Clone)]
pub struct UpdateManager {
    inner: Arc<Mutex<UpdateInner>>,
}

impl Default for UpdateManager {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(UpdateInner {
                state: UpdateState::Idle,
                cancel_flag: None,
                listeners: Vec::new(),
            })),
        }
    }

    pub fn state(&self) -> UpdateState {
        self.inner
            .lock()
            .map(|g| g.state.clone())
            .unwrap_or(UpdateState::Idle)
    }

    pub fn subscribe(&self) -> Receiver<UpdateState> {
        let (tx, rx) = async_channel::unbounded();
        if let Ok(mut g) = self.inner.lock() {
            g.listeners.push(tx);
        }
        rx
    }

    fn publish(&self, next: UpdateState) {
        if let Ok(mut g) = self.inner.lock() {
            g.state = next.clone();
            g.listeners
                .retain(|tx| tx.send_blocking(next.clone()).is_ok());
        }
    }

    /// Start an asynchronous update check in a background thread.
    /// Returns `false` if a check or download is already in progress.
    pub fn start_check(&self, cfg: UpdateConfig, silent_errors: bool) -> bool {
        {
            let Ok(mut g) = self.inner.lock() else {
                return false;
            };
            if matches!(
                g.state,
                UpdateState::Checking
                    | UpdateState::Downloading { .. }
                    | UpdateState::Preparing { .. }
                    | UpdateState::Installing { .. }
            ) {
                return false;
            }
            if !silent_errors {
                g.state = UpdateState::Checking;
                g.listeners
                    .retain(|tx| tx.send_blocking(UpdateState::Checking).is_ok());
            }
        }

        let this = self.clone();
        std::thread::spawn(move || {
            let release_url = Some(releases_page_url(&cfg));
            match check_for_updates(&cfg) {
                Ok(CheckOutcome::UpdateAvailable(info)) => {
                    persist_last_checked();
                    this.publish(UpdateState::Available(*info));
                }
                Ok(CheckOutcome::UpToDate { note }) => {
                    let ts = persist_last_checked();
                    if !silent_errors {
                        this.publish(UpdateState::UpToDate {
                            checked_at: ts,
                            note,
                        });
                    }
                }
                Err(err) => {
                    if !silent_errors {
                        this.publish(UpdateState::Error {
                            message: format!("{err:#}"),
                            release_url,
                        });
                    }
                }
            }
        });

        true
    }

    /// Begin downloading and staging the given release in a background thread.
    pub fn start_download(&self, release: ReleaseInfo) -> bool {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let Ok(mut g) = self.inner.lock() else {
                return false;
            };
            if matches!(
                g.state,
                UpdateState::Downloading { .. }
                    | UpdateState::Preparing { .. }
                    | UpdateState::Installing { .. }
            ) {
                return false;
            }
            g.cancel_flag = Some(cancel.clone());
            let initial = UpdateState::Downloading {
                release: release.clone(),
                progress: UpdateDownloadProgress {
                    bytes_done: 0,
                    bytes_total: release
                        .asset
                        .as_ref()
                        .and_then(|a| (a.size > 0).then_some(a.size)),
                    speed_bps: 0,
                },
            };
            g.state = initial.clone();
            g.listeners
                .retain(|tx| tx.send_blocking(initial.clone()).is_ok());
        }

        let this = self.clone();
        std::thread::spawn(move || {
            let release_for_err = release.clone();
            let this_prog = this.clone();
            let rel_prog = release.clone();
            let this_stage = this.clone();
            let rel_stage = release.clone();

            let res = download_and_prepare_update(
                &release,
                &cancel,
                move |progress| {
                    this_prog.publish(UpdateState::Downloading {
                        release: rel_prog.clone(),
                        progress,
                    });
                },
                move |label| {
                    this_stage.publish(UpdateState::Preparing {
                        release: rel_stage.clone(),
                        stage_label: label.to_string(),
                    });
                },
            );

            if let Ok(mut g) = this.inner.lock() {
                g.cancel_flag = None;
            }

            match res {
                Ok(prepared) => {
                    this.publish(UpdateState::ReadyToInstall(prepared));
                }
                Err(err) => {
                    if cancel.load(AtomicOrdering::Relaxed) {
                        this.publish(UpdateState::Available(release_for_err));
                    } else {
                        this.publish(UpdateState::Error {
                            message: format!("{err:#}"),
                            release_url: Some(release_for_err.html_url),
                        });
                    }
                }
            }
        });

        true
    }

    pub fn cancel_download(&self) {
        if let Ok(g) = self.inner.lock()
            && let Some(flag) = g.cancel_flag.as_ref()
        {
            flag.store(true, AtomicOrdering::Relaxed);
        }
    }

    pub fn apply_ready_update(&self) -> Result<()> {
        let prepared = match self.state() {
            UpdateState::ReadyToInstall(p) => p,
            _ => anyhow::bail!("没有已就绪的更新包"),
        };
        self.publish(UpdateState::Installing {
            version: prepared.release.version.clone(),
        });
        if let Err(err) = apply_prepared_update_and_restart(&prepared) {
            self.publish(UpdateState::Error {
                message: format!("{err:#}"),
                release_url: Some(prepared.release.html_url),
            });
            return Err(err);
        }
        Ok(())
    }
}

fn persist_last_checked() -> u64 {
    let ts = now_epoch_secs();
    let _ = KipConfig::update_on_disk(|cfg| {
        cfg.update.last_checked_epoch = ts;
    });
    ts
}

// ============================================================================
// Unit tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_ordering() {
        assert_eq!(SemVer::parse("v0.2.0").unwrap().normalized(), "0.2.0");
        assert_eq!(
            SemVer::parse("V1.4.2-beta.1+build.99")
                .unwrap()
                .normalized(),
            "1.4.2-beta.1"
        );
        assert!(SemVer::parse("not-a-version").is_none());

        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.2.0-beta.1", "0.2.0-beta.2"));
        assert!(is_newer_version("0.2.0-beta.2", "0.2.0-rc.1"));
        assert!(is_newer_version("0.2.0-rc.1", "0.2.0"));

        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0-rc.1"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        let h_empty = Sha256::new();
        assert_eq!(
            h_empty.finalize_hex(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        let mut h_abc = Sha256::new();
        h_abc.update(b"abc");
        assert_eq!(
            h_abc.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn github_release_json_parses_into_release_info() {
        let raw = r#"{
            "tag_name": "v0.3.0",
            "name": "Kip 0.3.0 — 内置更新",
            "body": "- 新增内置更新\r\n- 优化 OCR",
            "html_url": "https://github.com/hestudy/kip/releases/tag/v0.3.0",
            "published_at": "2026-12-23T08:30:00Z",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "kip-windows-x86_64.zip",
                    "browser_download_url": "https://github.com/hestudy/kip/releases/download/v0.3.0/kip-windows-x86_64.zip",
                    "size": 12345678
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/hestudy/kip/releases/download/v0.3.0/SHA256SUMS.txt",
                    "size": 128
                }
            ]
        }"#;

        let gh: GhRelease = serde_json::from_str(raw).expect("valid gh release json");
        let info = convert_gh_release(gh, "windows", "x86_64").expect("converts release");
        assert_eq!(info.version, "0.3.0");
        assert_eq!(info.title, "Kip 0.3.0 — 内置更新");
        assert_eq!(info.published_at, "2026-12-23");
        assert_eq!(info.notes, "- 新增内置更新\n- 优化 OCR");
        assert!(info.asset.is_some());
        assert!(info.checksum_asset_url.is_some());
    }

    #[test]
    fn find_staged_executable_discovers_nested_binary() {
        let tmp_dir =
            std::env::temp_dir().join(format!("kip-stage-find-test-{}", std::process::id()));
        let nested = tmp_dir.join("kip-windows-x86_64");
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&nested).unwrap();

        let exe_name = if cfg!(target_os = "windows") {
            "kip.exe"
        } else {
            "kip"
        };
        let exe_path = nested.join(exe_name);
        fs::write(&exe_path, b"MZdummy").unwrap();

        let found = find_staged_executable(&tmp_dir, exe_name);
        assert_eq!(found, Some(exe_path));

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn checksum_file_parsing_handles_multi_and_single_line() {
        let multi = "\
a3c2f1b4e5d67890a3c2f1b4e5d67890a3c2f1b4e5d67890a3c2f1b4e5d67890  kip-linux-x86_64.tar.gz
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *dist/kip-windows-x86_64.zip
";
        assert_eq!(
            parse_sha256_from_checksums(multi, "kip-windows-x86_64.zip").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert!(parse_sha256_from_checksums(multi, "missing.zip").is_none());

        let single = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD\n";
        assert_eq!(
            parse_sha256_from_checksums(single, "kip.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    #[test]
    fn asset_selector_prefers_matching_os_arch_and_checksum() {
        let assets = vec![
            GhAsset {
                name: "kip-macos-aarch64.zip".into(),
                browser_download_url: "https://example.com/mac.zip".into(),
                size: 100,
            },
            GhAsset {
                name: "kip-windows-arm64.zip".into(),
                browser_download_url: "https://example.com/win-arm.zip".into(),
                size: 100,
            },
            GhAsset {
                name: "kip-windows-x86_64-setup.exe".into(),
                browser_download_url: "https://example.com/setup.exe".into(),
                size: 100,
            },
            GhAsset {
                name: "kip-windows-x86_64.exe".into(),
                browser_download_url: "https://example.com/win.exe".into(),
                size: 100,
            },
            GhAsset {
                name: "kip-windows-x86_64.zip".into(),
                browser_download_url: "https://example.com/win.zip".into(),
                size: 200,
            },
            GhAsset {
                name: "SHA256SUMS.txt".into(),
                browser_download_url: "https://example.com/SHA256SUMS.txt".into(),
                size: 50,
            },
        ];

        let (win_asset, win_sum) = select_best_asset_for(&assets, "windows", "x86_64");
        let win_asset = win_asset.expect("windows x86_64 asset selected");
        assert_eq!(win_asset.name, "kip-windows-x86_64.zip");
        assert_eq!(win_asset.kind, PackageKind::ZipArchive);
        assert_eq!(
            win_sum.as_deref(),
            Some("https://example.com/SHA256SUMS.txt")
        );

        let (mac_asset, _) = select_best_asset_for(&assets, "macos", "aarch64");
        assert_eq!(mac_asset.unwrap().name, "kip-macos-aarch64.zip");

        let (linux_asset, _) = select_best_asset_for(&assets, "linux", "x86_64");
        assert!(linux_asset.is_none());
    }

    #[test]
    fn format_bytes_human_readable() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(12 * 1024 * 1024 + 512 * 1024), "12.5 MB");
    }

    #[test]
    fn package_magic_validation_rejects_corrupt_files() {
        let tmp_dir = std::env::temp_dir().join(format!("kip-updater-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp_dir);

        let html_file = tmp_dir.join("bad.zip");
        fs::write(&html_file, b"<html>404</html>").unwrap();
        assert!(validate_package_magic(&html_file, &PackageKind::ZipArchive).is_err());

        let zip_file = tmp_dir.join("good.zip");
        fs::write(&zip_file, b"PK\x03\x04dummy").unwrap();
        assert!(validate_package_magic(&zip_file, &PackageKind::ZipArchive).is_ok());

        let exe_file = tmp_dir.join("good.exe");
        fs::write(&exe_file, b"MZ\x90\x00dummy").unwrap();
        assert!(validate_package_magic(&exe_file, &PackageKind::WindowsExe).is_ok());
        assert!(validate_package_magic(&html_file, &PackageKind::WindowsExe).is_err());

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_self_updater_script_executes_replaces_files_and_writes_marker() {
        let root = std::env::temp_dir().join(format!(
            "kip-win-updater-e2e-{}-{}",
            std::process::id(),
            now_epoch_secs()
        ));
        let target_dir = root.join("install");
        let staging_dir = root.join("staging-0.3.2");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&target_dir).unwrap();
        fs::create_dir_all(&staging_dir).unwrap();

        let target_exe = target_dir.join("kip.exe");
        let target_dll = target_dir.join("DirectML.dll");
        fs::write(&target_exe, b"OLD_EXE_BYTES").unwrap();
        fs::write(&target_dll, b"OLD_DLL_BYTES").unwrap();

        let staged_exe = staging_dir.join("kip.exe");
        let staged_dll = staging_dir.join("DirectML.dll");
        fs::write(&staged_exe, b"NEW_EXE_BYTES_0_3_2").unwrap();
        fs::write(&staged_dll, b"NEW_DLL_BYTES_0_3_2").unwrap();

        let script_path = root.join("apply-update.ps1");
        fs::write(&script_path, WINDOWS_APPLY_SCRIPT).unwrap();
        let success_marker = root.join("just-updated.txt");
        let error_marker = root.join("update-error.txt");

        // Use an unused high PID so the script proceeds immediately past the exit-wait loop.
        let mut child = spawn_windows_apply_script(
            &script_path,
            999_999,
            &staging_dir,
            &staged_exe,
            &target_dir,
            "kip.exe",
            &staging_dir,
            "0.3.2",
            &success_marker,
            &error_marker,
            true,
        )
        .expect("spawn_windows_apply_script should succeed");

        let status = child.wait().expect("updater script should exit");
        assert!(status.success(), "updater script failed: {status:?}");
        assert!(
            !error_marker.exists(),
            "unexpected error marker: {:?}",
            fs::read_to_string(&error_marker)
        );
        assert_eq!(fs::read(&target_exe).unwrap(), b"NEW_EXE_BYTES_0_3_2");
        assert_eq!(fs::read(&target_dll).unwrap(), b"NEW_DLL_BYTES_0_3_2");
        assert_eq!(
            fs::read_to_string(&success_marker)
                .unwrap()
                .trim()
                .trim_start_matches('\u{feff}'),
            "0.3.2"
        );
        assert!(
            !staging_dir.exists(),
            "staging directory should be removed after successful update"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
