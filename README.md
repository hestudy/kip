<p align="center">
  <img src="assets/icon.svg" width="72" height="72" alt="Kip Logo">
</p>

<h1 align="center">Kip</h1>

<p align="center">
  <strong>极速原生、零 WebView 的跨平台截图 OCR 与多引擎翻译桌面工具</strong><br>
  基于 Rust + GPUI 构建 · ~120ms 冷启动 · ~60MB 空闲常驻内存
</p>

<p align="center">
  <a href="https://github.com/hestudy/kip/releases/latest">下载最新版 (Windows / macOS / Linux)</a> ·
  <a href="#核心特性">核心特性</a> ·
  <a href="#默认快捷键">默认快捷键</a> ·
  <a href="#本地构建与验收">本地构建</a>
</p>

---

## 核心特性

- **极速原生体验**：纯 Rust + GPUI GPU 加速渲染，无 Electron / WebView 负担，系统托盘低内存常驻，支持单实例自动唤醒与开机自启动。
- **多屏精准截图 OCR**：
  - 自动识别鼠标所在显示器（支持多屏与不同 DPI 缩放），瞬时无动画隐藏主窗抓屏，框选时提供 **6× 像素放大镜准星**。
  - 支持 **3 套 OCR 引擎**：系统原生 OCR（小图自动放大 + 深色反相增强）、离线高精度 **PP-OCRv5 / v6 / v4**（ONNX 懒加载与空闲自动卸载内存）、**视觉大模型 VLM**。
  - 支持**静默截图 OCR 并复制**（后台异步识别 + 系统托盘气泡通知）、**剪贴板贴图识字**（`Ctrl+V`）与**拖入本地图片文件识别**（PNG / JPG / BMP / WebP）。
- **多引擎并发翻译（开箱即用）**：
  - 内置免 Key 直连引擎：**有道简洁词典**（音标、词性、双语例句）、**微软必应翻译**、**Google 翻译**。
  - 可自由扩展多实例 **OpenAI 兼容大模型**（SSE 实时流式输出，预置 OpenAI / DeepSeek / Gemini / OpenRouter / Ollama）、**DeepL 官方 API** 以及 **自定义 HTTP 模板**（如 DeepLX）。
  - 支持 **10 种常用语言**（简中 / 繁中 / 英 / 日 / 韩 / 法 / 德 / 西 / 俄 / 自动检测）、**划词翻译（选中即译）**、**PDF 智能合并断行**、**离线语音朗读（TTS）**、**本地翻译历史**与**单引擎失败重试**。
- **智能全局热键冲突检测**：三层实时检测（应用内冲突、常见桌面软件占用提示、Win32 `RegisterHotKey` 实测探测 + 一键推荐空闲热键）。
- **检查更新与内置一键更新**：对接 GitHub Releases，支持静默后台检测、SHA-256 完整性校验、进度条与取消下载，以及无黑窗后台自替换、异常自动回滚与自动重启。

---

## 下载与使用

前往 [**Releases 页面**](https://github.com/hestudy/kip/releases/latest) 下载对应系统的便携运行包（均附带 `SHA256SUMS.txt` 校验并支持内置一键更新）：

| 平台 | 安装包 | 运行方式 |
| --- | --- | --- |
| **Windows (x86_64)** | `kip-windows-x86_64.zip` | 解压至任意有写入权限的目录，双击 `kip.exe`（可在设置中一键开启开机自启或创建桌面快捷方式） |
| **macOS (Apple Silicon)** | `kip-macos-aarch64.tar.gz` | `tar -xzf kip-macos-aarch64.tar.gz && ./kip`（首次运行若遇 Gatekeeper 提示，可在「系统设置 → 隐私与安全性」允许或执行 `xattr -dr com.apple.quarantine ./kip`） |
| **macOS (Intel)** | `kip-macos-x86_64.tar.gz` | `tar -xzf kip-macos-x86_64.tar.gz && ./kip` |
| **Linux (x86_64)** | `kip-linux-x86_64.tar.gz` | `tar -xzf kip-linux-x86_64.tar.gz && ./kip`（需系统具备 Vulkan 驱动与 X11/Wayland 桌面环境） |

> 注：Windows 端支持完整原生能力（Win32 多屏抓屏、系统托盘、全局热键、划词翻译、系统原生 OCR）；macOS / Linux 端目前提供便携运行包，支持原生 GPUI 界面、多引擎并发翻译、离线 PP-OCR / 视觉大模型图片拖入识别与内置自更新，其余系统级钩子将持续补齐。

---

## 默认快捷键

所有全局热键均可在「**设置 → 快捷键**」自定义：

| 功能 | 默认快捷键 | 说明 |
| --- | --- | --- |
| 截图识别并翻译 | `Alt + S` | 自动隐藏主窗、在当前显示器全屏框选文字并翻译 |
| 呼出 / 隐藏主窗 | `Alt + K` | 随时唤起或收起 Kip 悬浮窗 |
| 划词翻译（选中即译） | `Alt + Q` | 在任意软件选中文字后按下即刻翻译，并自动还原剪贴板 |
| 剪贴板快捷翻译 | `Alt + D` | 翻译剪贴板文字，若为截图/图片则自动 OCR 识字翻译 |
| 静默截图 OCR 并复制 | `Alt + Shift + S` | 后台异步识别文字并写入剪贴板，弹出系统气泡通知 |
| 切换窗口置顶 | `Ctrl + Shift + P` | 固定主窗在所有窗口最前端 |
| 打开偏好设置 | `Ctrl + ,` | 窗口内打开设置面板 |
| 彻底退出 Kip | `Ctrl + Q` | 退出托盘常驻进程 |

---

## 本地构建与验收

```powershell
# 格式化、Clippy 零警告检查、单元测试
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test

# 构建发布版
cargo build --release

# 运行完整无头自动化验收（含 UI 截图、滚轮像素验证、合成图 OCR 精度与性能门禁）
.\scripts\agent-accept.ps1
```
