<#
.SYNOPSIS
    Full Agent Automated Acceptance Harness for Kip.
    Runs static gates + offline tests + builds kip.exe + captures live UI screenshots
    for every key scene + verifies real scroll-wheel pixel diffs + runs synthetic OCR
    accuracy test + writes machine-readable .accept-artifacts/report.json.

.EXAMPLE
    .\scripts\agent-accept.ps1
    .\scripts\agent-accept.ps1 -LiveNetwork
#>
[CmdletBinding()]
param(
    [switch]$LiveNetwork,
    [switch]$Release,
    [switch]$SkipStatic
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$OutDir = Join-Path $RepoRoot ".accept-artifacts"
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
Get-ChildItem $OutDir -Filter "*.png" -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
Get-ChildItem $OutDir -Filter "*.json" -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue

Push-Location $RepoRoot

Add-Type -AssemblyName System.Drawing
$winHelper = @"
using System;
using System.Runtime.InteropServices;
using System.Text;

public class KipAcceptWin32 {
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdcBlt, uint nFlags);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out RECT pvAttribute, int cbAttribute);

    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }

    public const uint WM_MOUSEWHEEL = 0x020A;
    public const uint PW_RENDERFULLCONTENT = 0x00000002;
    public const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;

    public static void EnablePerMonitorDpi() {
        try {
            // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = (HANDLE)-4
            if (!SetProcessDpiAwarenessContext(new IntPtr(-4))) {
                SetProcessDPIAware();
            }
        } catch {
            try { SetProcessDPIAware(); } catch { }
        }
    }

    public static bool GetVisibleBounds(IntPtr hWnd, out RECT rect) {
        if (DwmGetWindowAttribute(hWnd, DWMWA_EXTENDED_FRAME_BOUNDS, out rect, Marshal.SizeOf<RECT>()) == 0
            && rect.Right - rect.Left > 100 && rect.Bottom - rect.Top > 100) {
            return true;
        }
        return GetWindowRect(hWnd, out rect);
    }

    public static IntPtr FindMainWindow(uint targetPid, out RECT outRect) {
        IntPtr found = IntPtr.Zero;
        RECT rect = new RECT();
        EnumWindows((hWnd, lParam) => {
            GetWindowThreadProcessId(hWnd, out uint pid);
            if (pid == targetPid && IsWindowVisible(hWnd)) {
                var cls = new StringBuilder(256);
                GetClassName(hWnd, cls, 256);
                if (cls.ToString() == "Zed::Window") {
                    GetVisibleBounds(hWnd, out rect);
                    if (rect.Right - rect.Left > 100 && rect.Bottom - rect.Top > 100) {
                        found = hWnd;
                        return false;
                    }
                }
            }
            return true;
        }, IntPtr.Zero);
        outRect = rect;
        return found;
    }

    /// Post real WM_MOUSEWHEEL directly to the off-screen window handle without moving the
    /// user's cursor, activating any window, or disturbing the desktop.
    public static void PostScrollAt(IntPtr hWnd, int screenX, int screenY, int wheelNotches) {
        long lparamVal = (((long)(ushort)(short)screenY) << 16) | (long)(ushort)(short)screenX;
        IntPtr lParam = new IntPtr(unchecked((long)lparamVal));
        int delta = wheelNotches < 0 ? -120 : 120;
        long wparamVal = ((long)(ushort)(short)delta) << 16;
        IntPtr wParam = new IntPtr(unchecked((long)wparamVal));
        for (int i = 0; i < Math.Abs(wheelNotches); i++) {
            PostMessageW(hWnd, WM_MOUSEWHEEL, wParam, lParam);
            System.Threading.Thread.Sleep(35);
        }
    }
}
"@
if (-not ("KipAcceptWin32" -as [type])) {
    Add-Type -TypeDefinition $winHelper
}
[KipAcceptWin32]::EnablePerMonitorDpi()

function Capture-WindowHeadless([IntPtr]$hwnd, $rect, [string]$outPath) {
    $w = [Math]::Max(1, $rect.Right - $rect.Left)
    $h = [Math]::Max(1, $rect.Bottom - $rect.Top)
    $bmp = [System.Drawing.Bitmap]::new($w, $h, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $hdc = $g.GetHdc()
        try {
            $ok = [KipAcceptWin32]::PrintWindow($hwnd, $hdc, [KipAcceptWin32]::PW_RENDERFULLCONTENT)
        } finally {
            $g.ReleaseHdc($hdc)
        }
        if (-not $ok) {
            throw "PrintWindow(PW_RENDERFULLCONTENT) returned false for hwnd=$hwnd"
        }
        $bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $g.Dispose()
        $bmp.Dispose()
    }
}

function Measure-RegionDiffPercent([string]$imgA, [string]$imgB, [double]$x0Frac, [double]$y0Frac, [double]$x1Frac, [double]$y1Frac) {
    $a = [System.Drawing.Bitmap]::new($imgA)
    $b = [System.Drawing.Bitmap]::new($imgB)
    try {
        $w = [Math]::Min($a.Width, $b.Width)
        $h = [Math]::Min($a.Height, $b.Height)
        $x0 = [int]($w * $x0Frac)
        $y0 = [int]($h * $y0Frac)
        $x1 = [int]($w * $x1Frac)
        $y1 = [int]($h * $y1Frac)
        [long]$total = 0
        [long]$changed = 0
        for ($y = $y0; $y -lt $y1; $y += 3) {
            for ($x = $x0; $x -lt $x1; $x += 3) {
                $ca = $a.GetPixel($x, $y)
                $cb = $b.GetPixel($x, $y)
                $diff = [Math]::Abs([int]$ca.R - [int]$cb.R) + [Math]::Abs([int]$ca.G - [int]$cb.G) + [Math]::Abs([int]$ca.B - [int]$cb.B)
                if ($diff -gt 18) { $changed++ }
                $total++
            }
        }
        if ($total -eq 0) { return 0.0 }
        return [Math]::Round(($changed * 100.0) / $total, 2)
    } finally {
        $a.Dispose()
        $b.Dispose()
    }
}

function New-OcrFixturePng([string]$outPath, [string]$line1, [string]$line2) {
    $bmp = [System.Drawing.Bitmap]::new(680, 140, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $font = [System.Drawing.Font]::new("Microsoft YaHei UI", 22, [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
    $brush = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(20, 24, 32))
    try {
        $g.Clear([System.Drawing.Color]::White)
        $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
        $g.DrawString($line1, $font, $brush, [System.Drawing.PointF]::new(28, 28))
        $g.DrawString($line2, $font, $brush, [System.Drawing.PointF]::new(28, 76))
        $bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $brush.Dispose()
        $font.Dispose()
        $g.Dispose()
        $bmp.Dispose()
    }
}

function Write-Step([string]$Msg) {
    Write-Host "`n==> $Msg" -ForegroundColor Cyan
}

$report = [ordered]@{
    timestamp = (Get-Date).ToString("o")
    passed = $true
    failures = [System.Collections.Generic.List[string]]::new()
    gates = [ordered]@{}
    scenes = [ordered]@{}
    scroll_checks = [ordered]@{}
    ocr_check = $null
}

function Record-Failure([string]$Reason) {
    $report.passed = $false
    $report.failures.Add($Reason)
    Write-Host "  [FAIL] $Reason" -ForegroundColor Red
}

try {
    # 1. Base static & unit test gates
    if (-not $SkipStatic) {
        Write-Step "1/4 Base verification gates (fmt + clippy + unit tests + build + smoke)"
        $verifyArgs = @()
        if ($LiveNetwork) { $verifyArgs += "-LiveNetwork" }
        if ($Release) { $verifyArgs += "-Release" }
        & (Join-Path $PSScriptRoot "verify.ps1") @verifyArgs
        if ($LASTEXITCODE -ne 0) {
            Record-Failure "Base verify.ps1 gate failed"
            throw "Base verification failed"
        }
        $report.gates["base_verify"] = "PASS"
    }

    $profile = if ($Release) { "release" } else { "debug" }
    $exe = Join-Path $RepoRoot "target\$profile\kip.exe"

    # 2. Capture visual scenes + run real scroll-wheel pixel diff checks
    Write-Step "2/4 Visual scene capture & real scroll-wheel pixel-diff verification"
    $scenes = @(
        "main_long_text",
        "main_light",
        "main_states",
        "settings_translation",
        "settings_ocr",
        "settings_hotkeys",
        "settings_general",
        "settings_light"
    )

    foreach ($scene in $scenes) {
        Stop-Process -Name kip -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 120

        $readyFile = Join-Path $OutDir "$scene.ready.json"
        $errFile = Join-Path $OutDir "$scene.stderr.log"
        Remove-Item $readyFile, $errFile -ErrorAction SilentlyContinue

        $proc = Start-Process -FilePath $exe -ArgumentList @("--accept-scene", $scene, "--out", $OutDir, "--auto-close-ms", "12000") -PassThru -RedirectStandardError $errFile

        # Wait up to 6s for scene ready signal + window paint
        $ready = $false
        for ($i = 0; $i -lt 60; $i++) {
            if ($proc.HasExited) { break }
            if (Test-Path $readyFile) { $ready = $true; break }
            Start-Sleep -Milliseconds 100
        }
        Start-Sleep -Milliseconds 350

        if ($proc.HasExited) {
            $err = Get-Content $errFile -Raw -ErrorAction SilentlyContinue
            Record-Failure "Scene '$scene' exited early (code=$($proc.ExitCode)): $err"
            continue
        }

        $readyData = if ($ready) { Get-Content $readyFile -Raw | ConvertFrom-Json } else { $null }
        $rect = New-Object KipAcceptWin32+RECT
        $hwnd = if ($readyData -and $readyData.hwnd -and [long]$readyData.hwnd -ne 0) {
            $hPtr = [IntPtr]::new([long]$readyData.hwnd)
            [void][KipAcceptWin32]::GetWindowRect($hPtr, [ref]$rect)
            $hPtr
        } else {
            [KipAcceptWin32]::FindMainWindow([uint32]$proc.Id, [ref]$rect)
        }
        if ($hwnd -eq [IntPtr]::Zero -or ($rect.Right - $rect.Left) -lt 100) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
            Record-Failure "Scene '$scene' did not expose a valid off-screen Zed::Window"
            continue
        }

        Start-Sleep -Milliseconds 180
        $pngPath = Join-Path $OutDir "$scene.png"
        Capture-WindowHeadless $hwnd $rect $pngPath

        $w = $rect.Right - $rect.Left
        $h = $rect.Bottom - $rect.Top
        $liveProc = Get-Process -Id $proc.Id -ErrorAction SilentlyContinue
        $privMB = if ($liveProc) { [math]::Round($liveProc.PrivateMemorySize64 / 1MB, 1) } else { 0 }

        $report.scenes[$scene] = [ordered]@{
            screenshot = $pngPath
            width = $w
            height = $h
            startup_ms = if ($readyData) { [math]::Round([double]$readyData.startup_ms, 1) } else { $null }
            private_mb = $privMB
        }
        Write-Host "  Captured (headless) $scene -> ${w}x${h} (Private=${privMB}MB) [$pngPath]"

        # On main_long_text, verify real WM_MOUSEWHEEL scrolling on BOTH the multiline input AND the engine card
        # without moving the user's cursor or touching the visible desktop!
        if ($scene -eq "main_long_text") {
            # A. Scroll inside the multiline source input box (2 notches keeps outer list stationary)
            $inputX = [int]($rect.Left + $w * 0.50)
            $inputY = [int]($rect.Top + $h * 0.24)
            [KipAcceptWin32]::PostScrollAt($hwnd, $inputX, $inputY, -2)
            Start-Sleep -Milliseconds 260
            $afterInputPng = Join-Path $OutDir "main_long_text_after_input_scroll.png"
            Capture-WindowHeadless $hwnd $rect $afterInputPng
            $inputDiff = Measure-RegionDiffPercent $pngPath $afterInputPng 0.06 0.14 0.94 0.38
            $report.scroll_checks["source_input_diff_pct"] = $inputDiff
            $report.scroll_checks["source_input_after_png"] = $afterInputPng
            Write-Host "  Scroll check (source input): pixel diff = ${inputDiff}%"
            if ($inputDiff -lt 1.0) {
                Record-Failure "Multiline source input did not visually scroll on WM_MOUSEWHEEL (diff=${inputDiff}%)"
            }

            # B. Scroll inside the first translation engine card body (scale-proportional Y ~68% of window height)
            $cardX = [int]($rect.Left + $w * 0.50)
            $cardY = [int]($rect.Top + $h * 0.68)
            [KipAcceptWin32]::PostScrollAt($hwnd, $cardX, $cardY, -4)
            Start-Sleep -Milliseconds 260
            $afterCardPng = Join-Path $OutDir "main_long_text_after_card_scroll.png"
            Capture-WindowHeadless $hwnd $rect $afterCardPng
            $cardDiff = Measure-RegionDiffPercent $afterInputPng $afterCardPng 0.06 0.54 0.94 0.90
            $report.scroll_checks["engine_card_diff_pct"] = $cardDiff
            $report.scroll_checks["engine_card_after_png"] = $afterCardPng
            Write-Host "  Scroll check (engine card):  pixel diff = ${cardDiff}%"
            if ($cardDiff -lt 1.0) {
                Record-Failure "Translation engine card did not visually scroll on WM_MOUSEWHEEL (diff=${cardDiff}%)"
            }
        }

        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        $errText = Get-Content $errFile -Raw -ErrorAction SilentlyContinue
        if (-not [string]::IsNullOrWhiteSpace($errText)) {
            Record-Failure "Scene '$scene' wrote stderr: $errText"
        }
    }

    # 3. Real CLI OCR verification on a freshly generated crisp synthetic image
    Write-Step "3/4 Real OCR pipeline check (kip.exe --verify-ocr)"
    $ocrFixturePng = Join-Path $OutDir "ocr_golden_sample.png"
    $ocrOutJson = Join-Path $OutDir "ocr_verify.json"
    New-OcrFixturePng $ocrFixturePng "Kip Native GPU OCR 2026" "极速离线文字识别验证通过"

    $ocrProc = Start-Process -FilePath $exe -ArgumentList @("--verify-ocr", $ocrFixturePng, "--out", $ocrOutJson) -PassThru -Wait
    if ($ocrProc.ExitCode -ne 0 -or -not (Test-Path $ocrOutJson)) {
        Record-Failure "kip.exe --verify-ocr failed with exit code $($ocrProc.ExitCode)"
    } else {
        $ocrRes = Get-Content $ocrOutJson -Raw | ConvertFrom-Json
        $report.ocr_check = $ocrRes
        $textNorm = ($ocrRes.text -replace '\s+', '')
        Write-Host "  OCR engine=$($ocrRes.engine_name) elapsed=$([math]::Round([double]$ocrRes.elapsed_ms,1))ms text='$($ocrRes.text -replace "`n", " / ")'"
        if (-not ($textNorm -match "Kip" -and $textNorm -match "2026" -and $textNorm -match "识别")) {
            Record-Failure "OCR golden sample accuracy check failed. Got: '$($ocrRes.text)'"
        }
    }

    # 4. Write machine-readable acceptance report
    Write-Step "4/4 Writing machine-readable acceptance report"
    $reportPath = Join-Path $OutDir "report.json"
    $report | ConvertTo-Json -Depth 6 | Set-Content -Path $reportPath -Encoding UTF8
    Write-Host "  Report saved: $reportPath"

    if ($report.passed) {
        Write-Host "`n[PASS] Agent automated acceptance PASSED! Inspect PNGs in $OutDir for visual QA." -ForegroundColor Green
        exit 0
    } else {
        Write-Host "`n[FAIL] Agent automated acceptance FAILED ($($report.failures.Count) issue(s))." -ForegroundColor Red
        exit 1
    }
} finally {
    Stop-Process -Name kip -Force -ErrorAction SilentlyContinue
    Pop-Location
}
