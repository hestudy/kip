<#
.SYNOPSIS
    Kip local verification gate: format + clippy + unit tests + build + Windows native smoke test.

.EXAMPLE
    .\scripts\verify.ps1
    .\scripts\verify.ps1 -LiveNetwork
    .\scripts\verify.ps1 -Release
#>
[CmdletBinding()]
param(
    [switch]$SkipFmt,
    [switch]$LiveNetwork,
    [switch]$Release
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot

function Write-Step([string]$Name) {
    Write-Host "`n==> $Name" -ForegroundColor Cyan
}

function Fail([string]$Message) {
    Write-Host "[FAIL] $Message" -ForegroundColor Red
    Pop-Location
    exit 1
}

try {
    if (-not $SkipFmt) {
        Write-Step "1/5 Format check (cargo fmt --check)"
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) {
            Fail "Formatting check failed. Run 'cargo fmt --all' to fix."
        }
    }

    Write-Step "2/5 Static lint gate (cargo clippy --all-targets -- -D warnings)"
    cargo clippy --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) {
        Fail "Clippy reported warnings or errors."
    }

    Write-Step "3/5 Offline unit tests (cargo test)"
    cargo test
    if ($LASTEXITCODE -ne 0) {
        Fail "Unit tests failed."
    }

    if ($LiveNetwork) {
        Write-Step "3b/5 Live free-provider contract probe (Youdao / Google / Bing)"
        cargo test live_probe_free_providers -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) {
            Fail "Live free-provider contract probe failed."
        }
    }

    $profile = if ($Release) { "release" } else { "debug" }
    Write-Step "4/5 Build Kip ($profile)"
    Stop-Process -Name kip -Force -ErrorAction SilentlyContinue
    if ($Release) {
        cargo build --release
    } else {
        cargo build
    }
    if ($LASTEXITCODE -ne 0) {
        Fail "Build failed."
    }

    Write-Step "5/5 Windows native smoke test (process stability + main window + system tray)"
    $exe = Join-Path $RepoRoot "target\$profile\kip.exe"
    if (-not (Test-Path $exe)) {
        Fail "Executable not found at $exe"
    }

    $outLog = Join-Path $env:TEMP "kip_smoke_out.log"
    $errLog = Join-Path $env:TEMP "kip_smoke_err.log"
    Remove-Item $outLog, $errLog -ErrorAction SilentlyContinue

    $env:RUST_BACKTRACE = "1"
    $proc = Start-Process -FilePath $exe -ArgumentList @("--headless-smoke") -PassThru -RedirectStandardOutput $outLog -RedirectStandardError $errLog
    $exitedEarly = $proc.WaitForExit(3500)

    if ($exitedEarly) {
        $stderr = Get-Content $errLog -Raw -ErrorAction SilentlyContinue
        Fail "kip.exe exited early with code $($proc.ExitCode). Stderr:`n$stderr"
    }

    $inspectCode = @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public class KipSmokeInspect {
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }

    public static string[] ListWindows(uint targetPid) {
        var list = new List<string>();
        EnumWindows((hWnd, lParam) => {
            GetWindowThreadProcessId(hWnd, out uint pid);
            if (pid == targetPid) {
                var cls = new StringBuilder(256);
                GetClassName(hWnd, cls, 256);
                GetWindowRect(hWnd, out RECT r);
                list.Add($"{cls}|vis={IsWindowVisible(hWnd)}|size={r.Right - r.Left}x{r.Bottom - r.Top}");
            }
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
}
"@
    if (-not ("KipSmokeInspect" -as [type])) {
        Add-Type -TypeDefinition $inspectCode
    }

    $windows = [KipSmokeInspect]::ListWindows([uint32]$proc.Id)
    $liveProc = Get-Process -Id $proc.Id -ErrorAction SilentlyContinue
    $wsMB = if ($liveProc) { [math]::Round($liveProc.WorkingSet64 / 1MB, 1) } else { 0 }
    $privMB = if ($liveProc) { [math]::Round($liveProc.PrivateMemorySize64 / 1MB, 1) } else { 0 }

    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue

    $stderr = Get-Content $errLog -Raw -ErrorAction SilentlyContinue
    $hasMain = ($windows | Where-Object { $_ -like "Zed::Window|*" }).Count -gt 0
    $hasTray = ($windows | Where-Object { $_ -like "KipSystemTrayWindow|*" }).Count -gt 0

    Write-Host "  Windows found: $($windows -join ', ')"
    Write-Host "  Memory: WorkingSet=${wsMB}MB | Private=${privMB}MB"

    if (-not [string]::IsNullOrWhiteSpace($stderr)) {
        Fail "kip.exe emitted stderr output:`n$stderr"
    }
    if (-not $hasMain) {
        Fail "Main GPUI window (Zed::Window) was not created."
    }
    if (-not $hasTray) {
        Fail "System tray window (KipSystemTrayWindow) was not created."
    }

    Write-Host "`n[PASS] All Kip verification gates succeeded!" -ForegroundColor Green
} finally {
    Pop-Location
}
