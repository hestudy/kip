# AGENTS.md — Kip Engineering & Automated Acceptance Protocol

Kip is a cross-platform, zero-WebView, GPU-accelerated OCR & translation desktop app written in Rust + GPUI (`0.3.0`).

## Architecture Map

- `src/main.rs` — App bootstrap, global hotkey/tray event loops, headless CLI acceptance entrypoints (`--headless-smoke`, `--accept-scene`, `--verify-ocr`).
- `src/config.rs` — Persistent `%APPDATA%\Kip\config.json` schema (`KipConfig`, ordered `Vec<TranslationServiceConfig>`, `OcrConfig`, `HotkeyConfig`, legacy migration).
- `src/translator.rs` — Shared `NativeTls + PlatformVerifier` HTTP client (`build_http_agent`) and 6 configurable providers (Youdao Dict, Bing Free, Google Free, OpenAI-compatible SSE streaming, DeepL, Custom HTTP template).
- `src/ocr.rs` — Lazy-loaded `OcrManager` (System OCR, RapidOCR/ONNX `PP-OCRv5`/`v6`/`v4` with ModelScope downloader & idle auto-unload, Vision LLM).
- `src/hotkeys.rs` — 3-layer hotkey conflict engine (app-internal, OS/common-app heuristics, live Win32 `RegisterHotKey` probe + verified-free suggestions).
- `src/platform/` — Thin OS-native layer (`windows.rs`: Win32 BGRA capture, DWM zero-fade hide, `Windows.Media.Ocr` small-crop enhancement, global hotkey thread, native system tray with synthesized `K` icon).
- `src/ui/` — `main_window.rs`, `settings_window.rs`, `capture_overlay.rs`, `text_input.rs` (GPUI `WrappedLine` multiline & single-line editor).
- `src/accept.rs` — Deterministic offline UI scenes and `--verify-ocr` CLI runner for automated agent QA.

## Hard Rules

1. **Always use `translator::build_http_agent(...)`** for every outbound HTTP/HTTPS call (`TlsProvider::NativeTls` + `RootCerts::PlatformVerifier`). Never construct raw `ureq::Agent::config_builder()` directly (defaults to disabled `rustls` and panics at runtime).
2. **GPUI scrolling rule**: Never put `.flex().flex_col()` directly on an `overflow_y_scroll()` container. Use a block-level scroll viewport wrapping an inner flex stack whose children have `.flex_none()`. Always add `.min_w_0()` on `flex_1()` text columns so right-aligned controls cannot clip off-screen.
3. **Zero warnings**: `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all -- --check` must pass.
4. **No console window on Windows**: Keep `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]` in `src/main.rs`.

## Mandatory Pre-Delivery Acceptance Workflow

Before reporting any code or UI change as complete:

1. **Run the headless automated acceptance harness** (renders off-screen at `(-8000, -8000)` via `PrintWindow` + `PostMessage(WM_MOUSEWHEEL)` — zero screen flicker, zero focus steal, zero mouse hijack):
   ```powershell
   .\scripts\agent-accept.ps1
   ```
   (Use `-LiveNetwork` when modifying translation providers or HTTP/TLS logic.)
2. **Verify exit code `0` and inspect `.accept-artifacts/report.json`**:
   - All unit tests pass (`0 failed`), `fmt` & `clippy` clean.
   - `scroll_checks.source_input_diff_pct >= 1.0` and `scroll_checks.engine_card_diff_pct >= 1.0`.
   - `ocr_check` accurately extracts text from the synthetic golden image.
   - Startup latency `< 350ms` (debug) and private memory `< 100MB` (idle, without ONNX loaded).
3. **Visually inspect generated UI screenshots** (using your image-reading tool on `.accept-artifacts/*.png`):
   - `main_long_text.png` & `*_after_*_scroll.png` — verify multiline input wraps cleanly, scrolled pixels moved, cards are not squished, zero border transparency halo.
   - `main_light.png` — verify light theme readability and contrast.
   - `settings_translation.png`, `settings_ocr.png`, `settings_hotkeys.png`, `settings_general.png` — verify zero right-edge button clipping, clean spacing, readable badges.
4. **If ANY gate fails or ANY screenshot has a visual defect, fix it and re-run `.\scripts\agent-accept.ps1` before replying to the user.**
