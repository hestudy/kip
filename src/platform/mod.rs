use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_channel::Sender;
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use smallvec::smallvec;

use crate::config::{HotkeyAction, HotkeyBinding, HotkeyConfig, SavedWindowBounds};
use crate::hotkeys::{ProbeResult, RegistrationStatus};

#[cfg(target_os = "windows")]
mod windows;

/// Ensures only one interactive Kip instance runs at a time; subsequent launches wake
/// the existing instance's main window and exit cleanly.
pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    _inner: windows::WinSingleInstance,
}

impl SingleInstanceGuard {
    pub fn acquire_or_activate_existing() -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            windows::WinSingleInstance::acquire_or_activate_existing().map(|_inner| Self { _inner })
        }
        #[cfg(not(target_os = "windows"))]
        {
            Some(Self {})
        }
    }
}

/// A captured desktop frame in raw BGRA8 layout (zero-copy friendly for GPUI RenderImage).
#[derive(Clone)]
pub struct CapturedScreen {
    pub width: u32,
    pub height: u32,
    /// Origin in physical screen pixels (for multi-monitor support).
    pub origin_x: i32,
    pub origin_y: i32,
    /// Effective DPI scale factor of the captured monitor (`dpi / 96.0`).
    pub scale_factor: f32,
    /// Raw top-down BGRA8 pixels (4 bytes per pixel, alpha forced to 255).
    pub bgra: Arc<Vec<u8>>,
    pub capture_elapsed: Duration,
}

impl CapturedScreen {
    /// Convert directly into a GPUI `RenderImage` with zero color-channel swizzle.
    pub fn to_render_image(&self) -> Option<Arc<RenderImage>> {
        let img = RgbaImage::from_raw(self.width, self.height, (*self.bgra).clone())?;
        Some(Arc::new(RenderImage::new(smallvec![Frame::new(img)])))
    }

    /// Crop a physical-pixel rectangle `(x, y, w, h)` into a new `CapturedScreen`.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Option<CapturedScreen> {
        let start = std::time::Instant::now();
        let x0 = x.min(self.width.saturating_sub(1));
        let y0 = y.min(self.height.saturating_sub(1));
        let cw = w.min(self.width.saturating_sub(x0));
        let ch = h.min(self.height.saturating_sub(y0));
        if cw == 0 || ch == 0 {
            return None;
        }

        let stride = (self.width as usize) * 4;
        let row_bytes = (cw as usize) * 4;
        let mut out = vec![0u8; row_bytes * (ch as usize)];
        for row in 0..(ch as usize) {
            let src_start = ((y0 as usize) + row) * stride + (x0 as usize) * 4;
            let dst_start = row * row_bytes;
            out[dst_start..dst_start + row_bytes]
                .copy_from_slice(&self.bgra[src_start..src_start + row_bytes]);
        }

        Some(CapturedScreen {
            width: cw,
            height: ch,
            origin_x: self.origin_x + x0 as i32,
            origin_y: self.origin_y + y0 as i32,
            scale_factor: self.scale_factor,
            bgra: Arc::new(out),
            capture_elapsed: start.elapsed(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct OcrResult {
    pub text: String,
    pub engine_name: String,
    pub elapsed: Duration,
    pub note: Option<String>,
}

/// Capture the display currently containing the mouse cursor (supports multi-monitor setups).
pub fn capture_active_monitor() -> Result<CapturedScreen> {
    #[cfg(target_os = "windows")]
    {
        windows::capture_active_monitor()
    }
    #[cfg(not(target_os = "windows"))]
    {
        anyhow::bail!("Native screen capture not implemented on this platform yet")
    }
}

/// Load a local image file (PNG/JPEG/BMP/WebP) into a `CapturedScreen` for OCR.
pub fn load_image_file_as_screen(path: &Path) -> Result<CapturedScreen> {
    let start = Instant::now();
    let dyn_img =
        image::open(path).with_context(|| format!("无法读取图片文件: {}", path.display()))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        anyhow::bail!("图片尺寸为空");
    }
    let mut bgra = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for px in rgba.pixels() {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(255);
    }
    Ok(CapturedScreen {
        width: w,
        height: h,
        origin_x: 0,
        origin_y: 0,
        scale_factor: 1.0,
        bgra: Arc::new(bgra),
        capture_elapsed: start.elapsed(),
    })
}

/// Read an image from the OS clipboard (screenshots or copied image files) if available.
pub fn read_clipboard_image() -> Option<CapturedScreen> {
    #[cfg(target_os = "windows")]
    {
        windows::read_clipboard_image()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Grab the currently highlighted text in the active foreground application by simulating
/// Ctrl+C safely and waiting for clipboard sequence change. Returns `(captured_text, previous_clipboard)`.
pub fn capture_selected_text() -> Option<(String, Option<String>)> {
    #[cfg(target_os = "windows")]
    {
        windows::capture_selected_text()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Restore previous clipboard text after selection capture so we don't clobber the user's clipboard.
pub fn restore_clipboard_text(previous: &str) {
    #[cfg(target_os = "windows")]
    {
        windows::set_clipboard_text(previous);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = previous;
    }
}

/// Apply Kip's synthesized 'K' icon to a native window (taskbar & Alt+Tab).
pub fn apply_app_window_icon(handle: isize) {
    #[cfg(target_os = "windows")]
    {
        windows::apply_app_window_icon(handle);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = handle;
    }
}

/// Returns whether the host OS supports zero-lag, halo-free native window backdrop blur
/// (macOS NSVisualEffectView or Windows 11 22H2+ DWMWA_SYSTEMBACKDROP_TYPE).
/// Windows 10's legacy SetWindowCompositionAttribute Acrylic causes drag latency and
/// renders a thick gray blur halo over the invisible 8px WS_THICKFRAME margin.
pub fn supports_smooth_glass_backdrop() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::supports_smooth_glass_backdrop()
    }
    #[cfg(target_os = "macos")]
    {
        true
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        false
    }
}

/// Choose the optimal GPUI `WindowBackgroundAppearance` for interactive Liquid Glass windows:
/// - Windows 11 22H2+: `MicaBackdrop` (hardware DWM system backdrop, zero drag lag/halo)
/// - macOS: `Blurred` (`NSVisualEffectView`)
/// - Windows 10 & other platforms: `Opaque` (silky drag + zero outer blur halo; rich GPU glass layers)
pub fn interactive_window_background() -> gpui::WindowBackgroundAppearance {
    #[cfg(target_os = "windows")]
    {
        if supports_smooth_glass_backdrop() {
            gpui::WindowBackgroundAppearance::MicaBackdrop
        } else {
            gpui::WindowBackgroundAppearance::Opaque
        }
    }
    #[cfg(target_os = "macos")]
    {
        gpui::WindowBackgroundAppearance::Blurred
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        gpui::WindowBackgroundAppearance::Opaque
    }
}

/// Apply native rounded corners and DWM theme polarity for Liquid Glass windows.
pub fn apply_glass_window_chrome(handle: isize, dark_mode: bool) {
    #[cfg(target_os = "windows")]
    {
        windows::apply_glass_window_chrome(handle, dark_mode);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (handle, dark_mode);
    }
}

/// Synchronize Liquid Glass DWM chrome across every open Kip window (Main + Settings).
pub fn apply_glass_chrome_to_all_own_windows(dark_mode: bool) {
    #[cfg(target_os = "windows")]
    {
        windows::apply_glass_chrome_to_all_own_windows(dark_mode);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dark_mode;
    }
}

/// Query whether Kip is registered to launch automatically at OS login.
pub fn is_launch_at_login_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::is_launch_at_login_enabled()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Enable or disable OS launch-at-login for the current Kip executable.
pub fn set_launch_at_login(enabled: bool) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        windows::set_launch_at_login(enabled)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
        anyhow::bail!("当前平台暂未接入开机自启")
    }
}

/// Create a desktop shortcut pointing to the current Kip executable.
pub fn create_desktop_shortcut() -> Result<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows::create_desktop_shortcut()
    }
    #[cfg(not(target_os = "windows"))]
    {
        anyhow::bail!("当前平台暂不支持创建桌面快捷方式")
    }
}

/// Speak text aloud using the OS native offline speech synthesizer (non-blocking, replaces prior speech).
pub fn speak_text(text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        windows::speak_text(trimmed);
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("say").arg(trimmed).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("spd-say").arg(trimmed).spawn();
    }
}

/// Stop any active speech synthesis playback.
pub fn stop_speaking() {
    #[cfg(target_os = "windows")]
    {
        windows::stop_speaking();
    }
}

/// Read the logical window rect `(x, y, width, height)` of a native window handle.
pub fn get_window_bounds_logical(handle: isize, scale: f32) -> Option<SavedWindowBounds> {
    #[cfg(target_os = "windows")]
    {
        windows::get_window_bounds_logical(handle, scale)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (handle, scale);
        None
    }
}

/// Check whether saved logical window bounds intersect the active desktop virtual screen.
pub fn is_saved_bounds_visible(bounds: &SavedWindowBounds) -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::is_saved_bounds_visible(bounds)
    }
    #[cfg(not(target_os = "windows"))]
    {
        bounds.width >= 320.0 && bounds.height >= 420.0
    }
}

/// Run local native OCR on a BGRA8 image buffer (Windows.Media.Ocr on Windows).
pub fn run_local_ocr(image: &CapturedScreen) -> OcrResult {
    #[cfg(target_os = "windows")]
    {
        windows::run_local_ocr(image)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = image;
        OcrResult {
            text: String::new(),
            engine_name: "Local OCR".into(),
            elapsed: Duration::ZERO,
            note: Some("当前平台尚未接入系统 OCR".into()),
        }
    }
}

/// Toggle OS always-on-top for a specific Kip native window handle (never third-party apps).
pub fn set_window_topmost(handle: isize, topmost: bool) {
    #[cfg(target_os = "windows")]
    {
        windows::set_window_topmost(handle, topmost);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (handle, topmost);
    }
}

/// Return a verified native window handle belonging to the current Kip process.
pub fn own_window_handle() -> isize {
    #[cfg(target_os = "windows")]
    {
        windows::own_window_handle()
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

/// Hide a native window immediately with zero fade animation and flush compositor.
pub fn hide_window_immediately(handle: isize) {
    #[cfg(target_os = "windows")]
    {
        windows::hide_window_immediately(handle);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = handle;
    }
}

/// Wait until the OS compositor has presented the latest frame (e.g., after hiding a window).
pub fn flush_compositor() {
    #[cfg(target_os = "windows")]
    {
        windows::flush_compositor();
    }
}

/// Restore and bring a previously hidden native window back to the foreground.
pub fn show_window(handle: isize) {
    #[cfg(target_os = "windows")]
    {
        windows::show_window(handle);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = handle;
    }
}

/// Returns whether a native window handle is currently visible.
pub fn is_window_visible(handle: isize) -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::is_window_visible(handle)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = handle;
        true
    }
}

/// Reveal the current process's GPUI window completely off-screen with zero monitor flash,
/// zero taskbar icon, and zero focus steal (used for headless automated UI acceptance).
pub fn show_own_gpui_window_offscreen(phys_width: i32, phys_height: i32) -> isize {
    #[cfg(target_os = "windows")]
    {
        windows::show_own_gpui_window_offscreen(phys_width, phys_height)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (phys_width, phys_height);
        0
    }
}

/// Probe whether a global hotkey is currently available on the OS (Win32 RegisterHotKey).
pub fn probe_global_hotkey(binding: &HotkeyBinding) -> ProbeResult {
    #[cfg(target_os = "windows")]
    {
        windows::probe_global_hotkey(binding)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = binding;
        ProbeResult::Available
    }
}

/// Platform global hotkey runtime handle.
pub struct GlobalHotkeyRuntime {
    #[cfg(target_os = "windows")]
    inner: windows::WinGlobalHotkeyRuntime,
}

impl GlobalHotkeyRuntime {
    pub fn spawn(tx: Sender<HotkeyAction>) -> Self {
        #[cfg(target_os = "windows")]
        {
            Self {
                inner: windows::WinGlobalHotkeyRuntime::spawn(tx),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = tx;
            Self {}
        }
    }

    pub fn reload(&self, cfg: &HotkeyConfig) -> HashMap<HotkeyAction, RegistrationStatus> {
        #[cfg(target_os = "windows")]
        {
            self.inner.reload(cfg)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = cfg;
            HashMap::new()
        }
    }
}

/// Open an external http/https URL in the user's default browser.
pub fn open_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        anyhow::bail!("仅支持打开 http/https 链接");
    }
    #[cfg(target_os = "windows")]
    {
        windows::open_url(trimmed)
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(trimmed).spawn()?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(trimmed)
            .spawn()?;
        Ok(())
    }
}

/// Events triggered from the OS system tray / status bar icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    ToggleWindow,
    ShowWindow,
    ScreenshotOcr,
    SelectionTranslate,
    ClipboardTranslate,
    SilentOcrCopy,
    OpenSettings,
    CheckForUpdates,
    Quit,
}

/// Platform system tray runtime handle (keeps Kip resident in the taskbar notification area).
#[derive(Clone)]
pub struct SystemTrayRuntime {
    #[cfg(target_os = "windows")]
    inner: Arc<windows::WinSystemTray>,
}

impl SystemTrayRuntime {
    pub fn spawn(tx: Sender<TrayEvent>, initial_hotkeys: HotkeyConfig) -> Self {
        #[cfg(target_os = "windows")]
        {
            Self {
                inner: Arc::new(windows::WinSystemTray::spawn(tx, initial_hotkeys)),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (tx, initial_hotkeys);
            Self {}
        }
    }

    pub fn update_hotkeys(&self, hotkeys: HotkeyConfig) {
        #[cfg(target_os = "windows")]
        {
            self.inner.update_hotkeys(hotkeys);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = hotkeys;
        }
    }

    pub fn show_notification(&self, title: &str, body: &str) {
        #[cfg(target_os = "windows")]
        {
            self.inner.show_notification(title, body);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (title, body);
        }
    }

    pub fn shutdown(&self) {
        #[cfg(target_os = "windows")]
        {
            self.inner.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_screen(w: u32, h: u32) -> CapturedScreen {
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                bgra[idx] = (x % 256) as u8;
                bgra[idx + 1] = (y % 256) as u8;
                bgra[idx + 2] = 0x80;
                bgra[idx + 3] = 0xFF;
            }
        }
        CapturedScreen {
            width: w,
            height: h,
            origin_x: 100,
            origin_y: 50,
            scale_factor: 1.0,
            bgra: Arc::new(bgra),
            capture_elapsed: Duration::from_millis(5),
        }
    }

    #[test]
    fn captured_screen_crop_preserves_pixels_and_clamps_bounds() {
        let screen = synthetic_screen(20, 10);
        let cropped = screen.crop(5, 3, 8, 4).expect("valid crop");
        assert_eq!(cropped.width, 8);
        assert_eq!(cropped.height, 4);
        assert_eq!(cropped.origin_x, 105);
        assert_eq!(cropped.origin_y, 53);
        // Pixel (0, 0) in cropped corresponds to (5, 3) in source
        assert_eq!(cropped.bgra[0], 5);
        assert_eq!(cropped.bgra[1], 3);
        assert_eq!(cropped.bgra[2], 0x80);
        assert_eq!(cropped.bgra[3], 0xFF);

        // Out-of-bounds width/height clamps cleanly without panicking
        let clamped = screen.crop(18, 8, 100, 100).expect("clamped crop");
        assert_eq!(clamped.width, 2);
        assert_eq!(clamped.height, 2);

        // Zero-area crop returns None
        assert!(screen.crop(0, 0, 0, 5).is_none());
    }
}
