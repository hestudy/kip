use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use async_channel::Sender;
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use smallvec::smallvec;

use crate::config::{HotkeyAction, HotkeyBinding, HotkeyConfig};
use crate::hotkeys::{ProbeResult, RegistrationStatus};

#[cfg(target_os = "windows")]
mod windows;

/// A captured desktop frame in raw BGRA8 layout (zero-copy friendly for GPUI RenderImage).
#[derive(Clone)]
pub struct CapturedScreen {
    pub width: u32,
    pub height: u32,
    /// Origin in physical screen pixels (for multi-monitor support later).
    pub origin_x: i32,
    pub origin_y: i32,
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

/// Capture the primary display instantaneously using the native OS backend.
pub fn capture_primary_screen() -> Result<CapturedScreen> {
    #[cfg(target_os = "windows")]
    {
        windows::capture_primary_screen()
    }
    #[cfg(not(target_os = "windows"))]
    {
        anyhow::bail!("Native screen capture not implemented on this platform yet")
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

/// Toggle OS always-on-top for the currently active window.
pub fn set_active_window_topmost(topmost: bool) {
    #[cfg(target_os = "windows")]
    {
        windows::set_active_window_topmost(topmost);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = topmost;
    }
}

/// Capture an opaque handle to the currently active native window.
pub fn active_window_handle() -> isize {
    #[cfg(target_os = "windows")]
    {
        windows::active_window_handle()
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
    ScreenshotOcr,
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
