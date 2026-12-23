use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result};
use async_channel::Sender;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::{
    ERROR_HOTKEY_ALREADY_REGISTERED, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateBitmap, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, EnumWindows, GWL_EXSTYLE, GetClassNameW,
    GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongW,
    GetWindowThreadProcessId, HICON, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, ICONINFO,
    IsWindowVisible, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage,
    PostThreadMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
    SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_DESTROY,
    WM_HOTKEY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_USER, WNDCLASSW, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPED,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::config::{HotkeyAction, HotkeyBinding, HotkeyConfig};
use crate::hotkeys::{ProbeResult, RegistrationStatus};

use super::{CapturedScreen, OcrResult, TrayEvent};

/// Ultra-fast native Win32 primary-monitor capture directly into top-down BGRA8 memory.
/// Avoids any PNG/JPEG encoding and matches GPUI's native RenderImage pixel format directly.
pub fn capture_primary_screen() -> Result<CapturedScreen> {
    let start = Instant::now();

    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if width <= 0 || height <= 0 {
            anyhow::bail!("Invalid screen dimensions: {}x{}", width, height);
        }

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            anyhow::bail!("GetDC(None) failed");
        }

        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            anyhow::bail!("CreateCompatibleDC failed");
        }

        let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
        if bitmap.is_invalid() {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            anyhow::bail!("CreateCompatibleBitmap failed");
        }

        let old_obj = SelectObject(mem_dc, bitmap.into());
        let blit_res = BitBlt(mem_dc, 0, 0, width, height, Some(screen_dc), 0, 0, SRCCOPY);

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative height produces a top-down DIB directly matching GPU textures.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let byte_len = (width as usize) * (height as usize) * 4;
        let mut bgra = vec![0u8; byte_len];

        let lines = if blit_res.is_ok() {
            GetDIBits(
                mem_dc,
                bitmap,
                0,
                height as u32,
                Some(bgra.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        let _ = SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);

        blit_res.context("BitBlt screen capture failed")?;
        if lines == 0 {
            anyhow::bail!("GetDIBits returned 0 scanlines");
        }

        // GDI BI_RGB leaves alpha byte as 0; mark every pixel opaque (0xFF) for GPUI compositing.
        for px in bgra.as_chunks_mut::<4>().0 {
            px[3] = 0xFF;
        }

        Ok(CapturedScreen {
            width: width as u32,
            height: height as u32,
            origin_x: 0,
            origin_y: 0,
            bgra: Arc::new(bgra),
            capture_elapsed: start.elapsed(),
        })
    }
}

/// Run Windows built-in WinRT OCR (`Windows.Media.Ocr`) with smart preprocessing for small crops:
/// - Auto 2x–3x bilinear upscaling when the cropped area is small
/// - Sampled edge-color quiet-zone padding so letters aren't clipped at the border
/// - Automatic dark-mode color-inversion retry when the first pass returns empty
/// - Cleanup of spurious spaces inserted between Chinese characters
pub fn run_local_ocr(image: &CapturedScreen) -> OcrResult {
    let start = Instant::now();

    match try_windows_ocr(image) {
        Ok((text, lang_tag, extra_tag)) => {
            let cleaned = clean_cjk_ocr_spaces(text.trim());
            let note = if cleaned.is_empty() {
                Some(format!(
                    "Windows OCR ({lang_tag}) 未在选区中检测到文字（选区过小或对比度过低）"
                ))
            } else {
                extra_tag
            };
            OcrResult {
                text: cleaned,
                engine_name: format!("Windows.Media.Ocr ({lang_tag})"),
                elapsed: start.elapsed(),
                note,
            }
        }
        Err(err) => OcrResult {
            text: String::new(),
            engine_name: "Windows.Media.Ocr".into(),
            elapsed: start.elapsed(),
            note: Some(format!("{err}")),
        },
    }
}

fn try_windows_ocr(image: &CapturedScreen) -> Result<(String, String, Option<String>)> {
    let langs =
        OcrEngine::AvailableRecognizerLanguages().context("无法读取 Windows OCR 语言列表")?;
    let count = langs.Size().unwrap_or(0);
    if count == 0 {
        anyhow::bail!("当前 Win10 LTSC 未预装系统 OCR 语言包（可接入内置离线 PP-OCRv4 ONNX 引擎）");
    }

    // Collect installed engines, prioritizing zh-Hans then en-US then others.
    let mut ordered_langs = Vec::new();
    for i in 0..count {
        if let Ok(lang) = langs.GetAt(i) {
            let tag = lang
                .LanguageTag()
                .map(|s| s.to_string())
                .unwrap_or_default();
            ordered_langs.push((tag, lang));
        }
    }
    ordered_langs.sort_by_key(|(tag, _)| {
        let lower = tag.to_lowercase();
        if lower.starts_with("zh") {
            0
        } else if lower.starts_with("en") {
            1
        } else {
            2
        }
    });

    let (primary_tag, primary_lang) = ordered_langs
        .first()
        .context("没有可用的 Windows OCR 语言")?;
    let engine =
        OcrEngine::TryCreateFromLanguage(primary_lang).context("创建 Windows OCR 引擎失败")?;

    // Pass 1: Upscaled + edge-color padded normal image
    let (pw, ph, buf, scale, is_dark_bg) = preprocess_for_ocr(image, false);
    let mut text = recognize_bgra(&engine, pw, ph, &buf)?;
    let mut used_invert = false;

    // Pass 2: If empty (very common on dark-mode UI or tiny crops), retry with inverted black-on-white!
    if text.trim().is_empty() {
        let (iw, ih, inv_buf, _, _) = preprocess_for_ocr(image, true);
        let retry = recognize_bgra(&engine, iw, ih, &inv_buf)?;
        if !retry.trim().is_empty() {
            text = retry;
            used_invert = true;
        }
    }

    // Pass 3: If still empty and a second language (e.g. en-US) is installed, try it too.
    let mut final_tag = primary_tag.clone();
    if text.trim().is_empty() && ordered_langs.len() > 1 {
        for (tag, lang) in ordered_langs.iter().skip(1) {
            if let Ok(alt_engine) = OcrEngine::TryCreateFromLanguage(lang)
                && let Ok(alt_text) = recognize_bgra(&alt_engine, pw, ph, &buf)
                && !alt_text.trim().is_empty()
            {
                text = alt_text;
                final_tag = tag.clone();
                break;
            }
        }
    }

    let detail = if !text.trim().is_empty() && (scale > 1 || used_invert) {
        let mut hints = Vec::new();
        if scale > 1 {
            hints.push(format!("{scale}×小图增强"));
        }
        if used_invert {
            hints.push(if is_dark_bg {
                "深色反相增强".into()
            } else {
                "反相重试命中".into()
            });
        }
        Some(format!(
            "Windows.Media.Ocr ({final_tag}) · {}",
            hints.join(" + ")
        ))
    } else {
        None
    };

    Ok((text, final_tag, detail))
}

fn recognize_bgra(engine: &OcrEngine, width: u32, height: u32, bgra: &[u8]) -> Result<String> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bgra)?;
    let ibuf = writer.DetachBuffer()?;

    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
    )
    .context("创建 SoftwareBitmap 失败")?;

    let ocr_res = engine
        .RecognizeAsync(&bitmap)?
        .join()
        .context("执行 Windows OCR 识别失败")?;

    let lines = ocr_res.Lines()?;
    let mut out = Vec::new();
    for i in 0..lines.Size().unwrap_or(0) {
        if let Ok(line) = lines.GetAt(i)
            && let Ok(t) = line.Text()
        {
            out.push(t.to_string());
        }
    }
    Ok(out.join("\n"))
}

/// Bilinear upscale small crops and add quiet-zone padding filled with sampled edge background color.
fn preprocess_for_ocr(image: &CapturedScreen, invert: bool) -> (u32, u32, Vec<u8>, u32, bool) {
    let sw = image.width.max(1);
    let sh = image.height.max(1);

    let desired_scale = if sh < 64 || sw < 140 {
        3
    } else if sh < 150 || sw < 360 {
        2
    } else {
        1
    };

    // Keep maximum scaled dimension bounded so recognition stays fast.
    let scale = if sw * desired_scale > 2400 || sh * desired_scale > 2400 {
        1
    } else {
        desired_scale
    };

    let pad: u32 = if scale >= 2 { 36 } else { 24 };
    let scaled_w = sw * scale;
    let scaled_h = sh * scale;
    let out_w = scaled_w + pad * 2;
    let out_h = scaled_h + pad * 2;

    // Sample average edge color from border pixels for seamless quiet-zone padding.
    let (mut sum_b, mut sum_g, mut sum_r, mut count) = (0u64, 0u64, 0u64, 0u64);
    let src = &image.bgra;
    let sample = |x: u32, y: u32, sb: &mut u64, sg: &mut u64, sr: &mut u64, c: &mut u64| {
        let idx = ((y as usize) * (sw as usize) + (x as usize)) * 4;
        if idx + 3 < src.len() {
            *sb += src[idx] as u64;
            *sg += src[idx + 1] as u64;
            *sr += src[idx + 2] as u64;
            *c += 1;
        }
    };
    for x in (0..sw).step_by((sw as usize / 32).max(1)) {
        sample(x, 0, &mut sum_b, &mut sum_g, &mut sum_r, &mut count);
        sample(x, sh - 1, &mut sum_b, &mut sum_g, &mut sum_r, &mut count);
    }
    for y in (0..sh).step_by((sh as usize / 32).max(1)) {
        sample(0, y, &mut sum_b, &mut sum_g, &mut sum_r, &mut count);
        sample(sw - 1, y, &mut sum_b, &mut sum_g, &mut sum_r, &mut count);
    }
    let avg_b = (sum_b / count.max(1)) as u8;
    let avg_g = (sum_g / count.max(1)) as u8;
    let avg_r = (sum_r / count.max(1)) as u8;
    let luma = 0.299 * (avg_r as f32) + 0.587 * (avg_g as f32) + 0.114 * (avg_b as f32);
    let is_dark_bg = luma < 115.0;

    let fill_px = if invert {
        [255 - avg_b, 255 - avg_g, 255 - avg_r, 255]
    } else {
        [avg_b, avg_g, avg_r, 255]
    };

    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    for px in out.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&fill_px);
    }

    // Fast bilinear resize into centered padded region.
    let sw_f = sw as f32;
    let sh_f = sh as f32;
    let scale_f = scale as f32;

    for dy in 0..scaled_h {
        let sy_f = ((dy as f32 + 0.5) / scale_f - 0.5).clamp(0.0, (sh_f - 1.0).max(0.0));
        let y0 = sy_f.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy_f - (y0 as f32);

        for dx in 0..scaled_w {
            let sx_f = ((dx as f32 + 0.5) / scale_f - 0.5).clamp(0.0, (sw_f - 1.0).max(0.0));
            let x0 = sx_f.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx_f - (x0 as f32);

            let i00 = ((y0 as usize) * (sw as usize) + (x0 as usize)) * 4;
            let i10 = ((y0 as usize) * (sw as usize) + (x1 as usize)) * 4;
            let i01 = ((y1 as usize) * (sw as usize) + (x0 as usize)) * 4;
            let i11 = ((y1 as usize) * (sw as usize) + (x1 as usize)) * 4;

            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            let mut b = (src[i00] as f32 * w00
                + src[i10] as f32 * w10
                + src[i01] as f32 * w01
                + src[i11] as f32 * w11)
                .round() as u8;
            let mut g = (src[i00 + 1] as f32 * w00
                + src[i10 + 1] as f32 * w10
                + src[i01 + 1] as f32 * w01
                + src[i11 + 1] as f32 * w11)
                .round() as u8;
            let mut r = (src[i00 + 2] as f32 * w00
                + src[i10 + 2] as f32 * w10
                + src[i01 + 2] as f32 * w01
                + src[i11 + 2] as f32 * w11)
                .round() as u8;

            if invert {
                b = 255 - b;
                g = 255 - g;
                r = 255 - r;
            }

            let dst = (((dy + pad) as usize) * (out_w as usize) + ((dx + pad) as usize)) * 4;
            out[dst] = b;
            out[dst + 1] = g;
            out[dst + 2] = r;
            out[dst + 3] = 255;
        }
    }

    (out_w, out_h, out, scale, is_dark_bg)
}

fn is_cjk(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
        || ('\u{3400}'..='\u{4DBF}').contains(&c)
        || ('\u{3000}'..='\u{303F}').contains(&c)
        || ('\u{FF00}'..='\u{FFEF}').contains(&c)
}

/// Remove artificial spaces that `Windows.Media.Ocr` inserts between adjacent CJK characters
/// while preserving spaces between English words.
fn clean_cjk_ocr_spaces(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    for i in 0..chars.len() {
        let c = chars[i];
        if c == ' ' {
            let prev_cjk = i > 0 && is_cjk(chars[i - 1]);
            let next_cjk = i + 1 < chars.len() && is_cjk(chars[i + 1]);
            if prev_cjk && next_cjk {
                continue;
            }
        }
        out.push(c);
    }
    out
}

pub fn set_active_window_topmost(topmost: bool) {
    unsafe {
        let hwnd = GetForegroundWindow();
        if !hwnd.0.is_null() {
            let insert_after = if topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let _ = SetWindowPos(
                hwnd,
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

pub fn active_window_handle() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn hide_window_immediately(handle: isize) {
    if handle == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(handle as *mut c_void);
        // Disable Windows DWM fade-out animation so hiding is truly instantaneous (no ghost frame).
        let disable: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disable as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

pub fn flush_compositor() {
    unsafe {
        // Two VSync flushes guarantee DWM has recomposited the desktop without the hidden window.
        let _ = DwmFlush();
        let _ = DwmFlush();
    }
}

pub fn show_window(handle: isize) {
    if handle == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(handle as *mut c_void);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn is_window_visible(handle: isize) -> bool {
    if handle == 0 {
        return false;
    }
    unsafe { IsWindowVisible(HWND(handle as *mut c_void)).as_bool() }
}

/// Reveal the current process's GPUI window (`Zed::Window`) completely off-screen (-8000, -8000)
/// with `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` so it renders live GPU frames without ever appearing
/// on any monitor, entering the taskbar, or stealing keyboard focus.
pub fn show_own_gpui_window_offscreen(phys_width: i32, phys_height: i32) -> isize {
    struct SearchCtx {
        target_pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam.0 as *mut SearchCtx);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == ctx.target_pid {
                let mut cls = [0u16; 64];
                let len = GetClassNameW(hwnd, &mut cls);
                if len > 0 && String::from_utf16_lossy(&cls[..len as usize]) == "Zed::Window" {
                    ctx.found = hwnd;
                    return BOOL(0);
                }
            }
            BOOL(1)
        }
    }

    unsafe {
        let mut ctx = SearchCtx {
            target_pid: GetCurrentProcessId(),
            found: HWND::default(),
        };
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut SearchCtx as isize));
        if ctx.found.0.is_null() {
            return 0;
        }
        let hwnd = ctx.found;
        let disable: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disable as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next_ex =
            (ex | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) & !(WS_EX_APPWINDOW.0 | WS_EX_TOPMOST.0);
        let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, next_ex as i32);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_BOTTOM),
            -8000,
            -8000,
            phys_width.max(120),
            phys_height.max(120),
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
        );
        hwnd.0 as isize
    }
}

fn binding_to_win32(binding: &HotkeyBinding) -> Result<(HOT_KEY_MODIFIERS, u32), String> {
    let mut mods = MOD_NOREPEAT;
    if binding.ctrl {
        mods |= MOD_CONTROL;
    }
    if binding.alt {
        mods |= MOD_ALT;
    }
    if binding.shift {
        mods |= MOD_SHIFT;
    }
    if binding.win {
        mods |= MOD_WIN;
    }

    let vk = key_name_to_vk(&binding.key)
        .ok_or_else(|| format!("暂不支持将按键「{}」注册为 Windows 全局热键", binding.key))?;
    Ok((mods, vk))
}

fn key_name_to_vk(key: &str) -> Option<u32> {
    let k = key.trim().to_uppercase();
    if k.len() == 1 {
        let ch = k.as_bytes()[0];
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Some(ch as u32);
        }
    }
    if let Some(num_str) = k.strip_prefix('F')
        && let Ok(n) = num_str.parse::<u32>()
        && (1..=12).contains(&n)
    {
        return Some(0x70 + (n - 1));
    }
    match k.as_str() {
        "SPACE" => Some(0x20),
        "TAB" => Some(0x09),
        "ENTER" => Some(0x0D),
        "INSERT" => Some(0x2D),
        "DELETE" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" => Some(0x21),
        "PAGEDOWN" => Some(0x22),
        "UP" => Some(0x26),
        "DOWN" => Some(0x28),
        "LEFT" => Some(0x25),
        "RIGHT" => Some(0x27),
        "`" => Some(0xC0),
        "-" => Some(0xBD),
        "=" => Some(0xBB),
        "[" => Some(0xDB),
        "]" => Some(0xDD),
        ";" => Some(0xBA),
        "'" => Some(0xDE),
        "," => Some(0xBC),
        "." => Some(0xBE),
        "/" => Some(0xBF),
        "\\" => Some(0xDC),
        _ => None,
    }
}

fn is_already_registered_error(err: &windows::core::Error) -> bool {
    err.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult()
        || (err.code().0 as u32 & 0xFFFF) == ERROR_HOTKEY_ALREADY_REGISTERED.0
}

pub fn probe_global_hotkey(binding: &HotkeyBinding) -> ProbeResult {
    let (mods, vk) = match binding_to_win32(binding) {
        Ok(v) => v,
        Err(reason) => return ProbeResult::Unsupported(reason),
    };

    const PROBE_ID: i32 = 0x7F11;
    unsafe {
        match RegisterHotKey(None, PROBE_ID, mods, vk) {
            Ok(()) => {
                let _ = UnregisterHotKey(None, PROBE_ID);
                ProbeResult::Available
            }
            Err(err) => {
                if is_already_registered_error(&err) {
                    ProbeResult::OccupiedByExternal
                } else {
                    ProbeResult::Unsupported(format!("系统拒绝注册该快捷键 ({err})"))
                }
            }
        }
    }
}

const WM_RELOAD_HOTKEYS: u32 = WM_USER + 1;

struct ReloadRequest {
    config: HotkeyConfig,
    reply: mpsc::Sender<HashMap<HotkeyAction, RegistrationStatus>>,
}

pub struct WinGlobalHotkeyRuntime {
    thread_id: u32,
    pending: Arc<Mutex<Option<ReloadRequest>>>,
}

impl WinGlobalHotkeyRuntime {
    pub fn spawn(tx: Sender<HotkeyAction>) -> Self {
        let pending: Arc<Mutex<Option<ReloadRequest>>> = Arc::new(Mutex::new(None));
        let pending_clone = pending.clone();
        let (tid_tx, tid_rx) = mpsc::channel();

        thread::spawn(move || unsafe {
            let tid = GetCurrentThreadId();
            // Force-create the thread message queue before sharing thread_id.
            let mut msg = MSG::default();
            let _ = tid_tx.send(tid);

            let mut registered_ids: Vec<i32> = Vec::new();

            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.message == WM_HOTKEY {
                    if let Some(action) = HotkeyAction::from_id(msg.wParam.0 as i32) {
                        let _ = tx.send_blocking(action);
                    }
                } else if msg.message == WM_RELOAD_HOTKEYS {
                    let req = pending_clone.lock().ok().and_then(|mut g| g.take());
                    if let Some(req) = req {
                        for id in registered_ids.drain(..) {
                            let _ = UnregisterHotKey(None, id);
                        }
                        let mut outcomes = HashMap::new();
                        for action in HotkeyAction::ALL {
                            if let Some(binding) = req.config.get(action) {
                                match binding_to_win32(binding) {
                                    Ok((mods, vk)) => {
                                        let id = action.id();
                                        match RegisterHotKey(None, id, mods, vk) {
                                            Ok(()) => {
                                                registered_ids.push(id);
                                                outcomes
                                                    .insert(action, RegistrationStatus::Registered);
                                            }
                                            Err(err) => {
                                                if is_already_registered_error(&err) {
                                                    outcomes.insert(
                                                        action,
                                                        RegistrationStatus::OccupiedByExternal,
                                                    );
                                                } else {
                                                    outcomes.insert(
                                                        action,
                                                        RegistrationStatus::Unsupported(format!(
                                                            "{err}"
                                                        )),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    Err(reason) => {
                                        outcomes.insert(
                                            action,
                                            RegistrationStatus::Unsupported(reason),
                                        );
                                    }
                                }
                            } else {
                                outcomes.insert(action, RegistrationStatus::Unbound);
                            }
                        }
                        let _ = req.reply.send(outcomes);
                    }
                }
            }

            for id in registered_ids {
                let _ = UnregisterHotKey(None, id);
            }
        });

        let thread_id = tid_rx.recv().unwrap_or(0);
        // Tiny yield so the spawned thread enters GetMessageW and creates its message queue.
        thread::sleep(std::time::Duration::from_millis(15));

        Self { thread_id, pending }
    }

    pub fn reload(&self, cfg: &HotkeyConfig) -> HashMap<HotkeyAction, RegistrationStatus> {
        if self.thread_id == 0 {
            return HashMap::new();
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        if let Ok(mut guard) = self.pending.lock() {
            *guard = Some(ReloadRequest {
                config: cfg.clone(),
                reply: reply_tx,
            });
        }
        unsafe {
            // Retry briefly in case the message queue is still initializing on the first call.
            for _ in 0..10 {
                if PostThreadMessageW(self.thread_id, WM_RELOAD_HOTKEYS, WPARAM(0), LPARAM(0))
                    .is_ok()
                {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        reply_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_default()
    }
}

// ============================================================================
// Native Windows System Tray (Notification Area) with crisp generated K icon
// ============================================================================

const WM_TRAY_CALLBACK: u32 = WM_USER + 42;
const WM_TRAY_SHUTDOWN: u32 = WM_USER + 43;
const TRAY_ICON_ID: u32 = 1;

const CMD_TOGGLE: usize = 1001;
const CMD_SCREENSHOT: usize = 1002;
const CMD_CLIPBOARD: usize = 1003;
const CMD_SILENT_OCR: usize = 1004;
const CMD_SETTINGS: usize = 1005;
const CMD_CHECK_UPDATE: usize = 1006;
const CMD_QUIT: usize = 1007;

pub fn open_url(url: &str) -> Result<()> {
    let url_w = to_wide_null(url);
    let ret = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(url_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    if (ret.0 as isize) <= 32 {
        anyhow::bail!("无法打开默认浏览器 (ShellExecuteW={})", ret.0 as isize);
    }
    Ok(())
}

struct TraySharedState {
    tx: Sender<TrayEvent>,
    hotkeys: Mutex<HotkeyConfig>,
    taskbar_created_msg: u32,
    hicon: Mutex<isize>,
}

static TRAY_STATE: OnceLock<Arc<TraySharedState>> = OnceLock::new();

pub struct WinSystemTray {
    hwnd: Mutex<isize>,
    state: Arc<TraySharedState>,
}

impl WinSystemTray {
    pub fn spawn(tx: Sender<TrayEvent>, initial_hotkeys: HotkeyConfig) -> Self {
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let state = Arc::new(TraySharedState {
            tx,
            hotkeys: Mutex::new(initial_hotkeys),
            taskbar_created_msg,
            hicon: Mutex::new(0),
        });
        let _ = TRAY_STATE.set(state.clone());

        let (hwnd_tx, hwnd_rx) = mpsc::channel();
        let state_bg = state.clone();

        thread::spawn(move || unsafe {
            let class_name = w!("KipSystemTrayWindow");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                Default::default(),
                class_name,
                w!("Kip Tray"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .unwrap_or_default();

            let hicon = create_kip_tray_icon();
            if let Ok(mut g) = state_bg.hicon.lock() {
                *g = hicon.0 as isize;
            }

            if !hwnd.0.is_null() {
                add_tray_icon(hwnd, hicon);
            }
            let _ = hwnd_tx.send(hwnd.0 as isize);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if !hwnd.0.is_null() {
                remove_tray_icon(hwnd);
            }
            if !hicon.0.is_null() {
                let _ = DestroyIcon(hicon);
            }
        });

        let hwnd = hwnd_rx.recv().unwrap_or(0);
        Self {
            hwnd: Mutex::new(hwnd),
            state,
        }
    }

    pub fn update_hotkeys(&self, hotkeys: HotkeyConfig) {
        if let Ok(mut g) = self.state.hotkeys.lock() {
            *g = hotkeys;
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut g) = self.hwnd.lock() {
            let h = *g;
            if h != 0 {
                *g = 0;
                unsafe {
                    let hwnd = HWND(h as *mut c_void);
                    remove_tray_icon(hwnd);
                    let _ = PostMessageW(Some(hwnd), WM_TRAY_SHUTDOWN, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

impl Drop for WinSystemTray {
    fn drop(&mut self) {
        self.shutdown();
    }
}

unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_CALLBACK,
        hIcon: hicon,
        ..Default::default()
    };
    let tip = "Kip — 极速截图 OCR 与翻译";
    for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
        *dst = ch;
    }
    let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn show_tray_context_menu(hwnd: HWND, state: &TraySharedState) {
    let hotkeys = state.hotkeys.lock().map(|g| g.clone()).unwrap_or_default();

    let fmt_item = |label: &str, action: HotkeyAction| -> Vec<u16> {
        if let Some(b) = hotkeys.get(action) {
            to_wide_null(&format!("{label}\t{}", b.compact()))
        } else {
            to_wide_null(label)
        }
    };

    let Ok(hmenu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };

    let m_toggle = fmt_item("显示 / 隐藏 Kip", HotkeyAction::ToggleWindow);
    let m_capture = fmt_item("截图识别并翻译", HotkeyAction::ScreenshotOcr);
    let m_clip = fmt_item("剪贴板快捷翻译", HotkeyAction::ClipboardTranslate);
    let m_silent = fmt_item("静默截图 OCR 并复制", HotkeyAction::SilentOcrCopy);
    let m_settings = to_wide_null("偏好设置…\tCtrl+,");
    let m_update = to_wide_null("检查更新…");
    let m_quit = to_wide_null("退出 Kip");

    unsafe {
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_TOGGLE, PCWSTR(m_toggle.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_SCREENSHOT, PCWSTR(m_capture.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_CLIPBOARD, PCWSTR(m_clip.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_SILENT_OCR, PCWSTR(m_silent.as_ptr()));
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_SETTINGS, PCWSTR(m_settings.as_ptr()));
        let _ = AppendMenuW(
            hmenu,
            MF_STRING,
            CMD_CHECK_UPDATE,
            PCWSTR(m_update.as_ptr()),
        );
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(hmenu, MF_STRING, CMD_QUIT, PCWSTR(m_quit.as_ptr()));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);

        let selected = TrackPopupMenu(
            hmenu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(hmenu);

        let event = match selected.0 as usize {
            CMD_TOGGLE => Some(TrayEvent::ToggleWindow),
            CMD_SCREENSHOT => Some(TrayEvent::ScreenshotOcr),
            CMD_CLIPBOARD => Some(TrayEvent::ClipboardTranslate),
            CMD_SILENT_OCR => Some(TrayEvent::SilentOcrCopy),
            CMD_SETTINGS => Some(TrayEvent::OpenSettings),
            CMD_CHECK_UPDATE => Some(TrayEvent::CheckForUpdates),
            CMD_QUIT => Some(TrayEvent::Quit),
            _ => None,
        };
        if let Some(ev) = event {
            let _ = state.tx.send_blocking(ev);
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_TRAY_CALLBACK {
        let mouse_msg = (lparam.0 as u32) & 0xFFFF;
        if let Some(state) = TRAY_STATE.get() {
            match mouse_msg {
                WM_LBUTTONUP => {
                    let _ = state.tx.send_blocking(TrayEvent::ToggleWindow);
                }
                WM_RBUTTONUP => {
                    unsafe { show_tray_context_menu(hwnd, state) };
                }
                _ => {}
            }
        }
        return LRESULT(0);
    }

    if msg == WM_TRAY_SHUTDOWN {
        unsafe {
            remove_tray_icon(hwnd);
            let _ = DestroyWindow(hwnd);
        }
        return LRESULT(0);
    }

    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }

    // Re-register tray icon automatically if Windows Explorer restarts.
    if let Some(state) = TRAY_STATE.get()
        && state.taskbar_created_msg != 0
        && msg == state.taskbar_created_msg
    {
        if let Ok(g) = state.hicon.lock()
            && *g != 0
        {
            unsafe { add_tray_icon(hwnd, HICON(*g as *mut c_void)) };
        }
        return LRESULT(0);
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Synthesize a crisp 32x32 Indigo (#4f46e5) rounded squircle icon with a bold white 'K'
/// directly in memory — zero external .ico dependency.
unsafe fn create_kip_tray_icon() -> HICON {
    const SIZE: i32 = 32;
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];

    // 4x4 supersampling for razor-sharp anti-aliased squircle and letter 'K'.
    let radius = 7.0_f32;
    let half = 15.0_f32;
    let cx = 15.5_f32;
    let cy = 15.5_f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut bg_cov = 0.0_f32;
            let mut fg_cov = 0.0_f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = x as f32 + (sx as f32 + 0.5) * 0.25;
                    let py = y as f32 + (sy as f32 + 0.5) * 0.25;

                    // Rounded-rect SDF
                    let dx = (px - cx).abs() - (half - radius);
                    let dy = (py - cy).abs() - (half - radius);
                    let outside = dx.max(0.0).hypot(dy.max(0.0));
                    let sdf = outside + dx.max(dy).min(0.0) - radius;
                    if sdf <= 0.0 {
                        bg_cov += 1.0 / 16.0;
                        if point_in_letter_k(px, py) {
                            fg_cov += 1.0 / 16.0;
                        }
                    }
                }
            }

            if bg_cov > 0.0 {
                // Slight vertical gradient from #6366f1 (top) to #4338ca (bottom)
                let t = (y as f32) / (SIZE as f32);
                let br = 99.0 * (1.0 - t) + 67.0 * t;
                let bg = 102.0 * (1.0 - t) + 56.0 * t;
                let bb = 241.0 * (1.0 - t) + 202.0 * t;

                let k_mix = (fg_cov / bg_cov).clamp(0.0, 1.0);
                let r = (br * (1.0 - k_mix) + 255.0 * k_mix).round() as u8;
                let g = (bg * (1.0 - k_mix) + 255.0 * k_mix).round() as u8;
                let b = (bb * (1.0 - k_mix) + 255.0 * k_mix).round() as u8;
                let a = (bg_cov * 255.0).round().clamp(0.0, 255.0) as u8;

                // Premultiplied BGRA for Windows 32-bit alpha HICON
                let idx = ((y * SIZE + x) * 4) as usize;
                pixels[idx] = ((b as u16 * a as u16) / 255) as u8;
                pixels[idx + 1] = ((g as u16 * a as u16) / 255) as u8;
                pixels[idx + 2] = ((r as u16 * a as u16) / 255) as u8;
                pixels[idx + 3] = a;
            }
        }
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let hdc = GetDC(None);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let color_bmp = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            .unwrap_or_default();
        let _ = ReleaseDC(None, hdc);

        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
        }

        let mask_bmp = CreateBitmap(SIZE, SIZE, 1, 1, None);
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let hicon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
        hicon
    }
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq > 0.0 {
        (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let proj_x = ax + t * abx;
    let proj_y = ay + t * aby;
    (px - proj_x).hypot(py - proj_y)
}

fn point_in_letter_k(x: f32, y: f32) -> bool {
    // Crisp bold 'K' centered inside 32x32 canvas
    let stroke = 2.15_f32;
    let stem = dist_to_segment(x, y, 10.8, 8.2, 10.8, 23.8) <= stroke;
    let upper_arm = dist_to_segment(x, y, 12.2, 16.5, 21.4, 8.4) <= stroke;
    let lower_arm = dist_to_segment(x, y, 14.5, 14.6, 21.8, 23.8) <= stroke;
    stem || upper_arm || lower_arm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_cjk_ocr_spaces_removes_only_cjk_internal_spaces() {
        assert_eq!(
            clean_cjk_ocr_spaces("了 解 Bob 是 什 么"),
            "了解 Bob 是什么"
        );
        assert_eq!(
            clean_cjk_ocr_spaces("Instant native GPU screenshot"),
            "Instant native GPU screenshot"
        );
    }

    #[test]
    fn preprocess_for_ocr_upscales_small_dark_crop_and_inverts() {
        // Tiny 40x20 dark crop (#101218)
        let mut bgra = vec![0u8; 40 * 20 * 4];
        for px in bgra.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[0x18, 0x12, 0x10, 0xFF]);
        }
        let screen = CapturedScreen {
            width: 40,
            height: 20,
            origin_x: 0,
            origin_y: 0,
            bgra: Arc::new(bgra),
            capture_elapsed: std::time::Duration::ZERO,
        };
        let (w, h, buf, scale, is_dark) = preprocess_for_ocr(&screen, true);
        assert_eq!(scale, 3);
        assert!(is_dark);
        // 40*3 + 36*2 = 192, 20*3 + 36*2 = 132
        assert_eq!(w, 192);
        assert_eq!(h, 132);
        assert_eq!(buf.len(), (w * h * 4) as usize);
        // Inverted pixel should be bright (255 - 0x18 = 0xE7)
        assert_eq!(buf[0], 0xFF - 0x18);
        assert_eq!(buf[3], 0xFF);
    }
}
