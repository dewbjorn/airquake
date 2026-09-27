param([Parameter(Mandatory = $true)][string]$Exe)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class W {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO { public int cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags; }
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
    [DllImport("user32.dll")] public static extern IntPtr MonitorFromPoint(POINT p, uint flags);
    [DllImport("user32.dll")] public static extern bool GetMonitorInfo(IntPtr monitor, ref MONITORINFO info);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hwnd, int attr, out RECT rect, int size);
}
'@

[void][W]::SetThreadDpiAwarenessContext([IntPtr](-4))

if (Get-Process airquake -ErrorAction SilentlyContinue) { throw 'airquake is already running. Exit it from the tray first.' }
if (Get-Process msinfo32 -ErrorAction SilentlyContinue) { throw 'System Information (msinfo32) is open. Close it first.' }

$dir = Join-Path $env:TEMP "airquake-smoke-$PID"
New-Item -ItemType Directory -Path $dir | Out-Null
$config = Join-Path $dir 'config.json'
# Windows PowerShell writes a UTF-8 BOM here, which also exercises BOM handling
@'
{ "apps": [ { "name": "System Information", "exe": "C:\\Windows\\System32\\msinfo32.exe",
  "hotkey": "Ctrl+Alt+F10", "width_pct": 50, "height_pct": 50, "animation_ms": 150,
  "hide_on_focus_loss": false } ] }
'@ | Set-Content -Path $config -Encoding UTF8

$script:failures = @()
function Check([string]$name, [bool]$ok) {
    if ($ok) { Write-Host "PASS $name" } else { Write-Host "FAIL $name"; $script:failures += $name }
}
function Press-Hotkey {
    foreach ($vk in 0x11, 0x12, 0x79) { [W]::keybd_event($vk, 0, 0, [UIntPtr]::Zero) }
    foreach ($vk in 0x79, 0x12, 0x11) { [W]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
}

$start = Get-Date
$env:AIRQUAKE_CONFIG = $config
$aq = Start-Process -FilePath $Exe -PassThru
try {
    Start-Sleep -Milliseconds 1000
    Check 'airquake is running' (-not $aq.HasExited)

    $before = [W]::GetForegroundWindow()
    Press-Hotkey
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 100 -and $hwnd -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 100
        $p = Get-Process msinfo32 -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $start } | Select-Object -First 1
        if ($p) { $hwnd = $p.MainWindowHandle }
    }
    Check 'launched window found' ($hwnd -ne [IntPtr]::Zero)
    Start-Sleep -Milliseconds 800

    $pt = New-Object W+POINT
    [void][W]::GetCursorPos([ref]$pt)
    $info = New-Object W+MONITORINFO
    $info.cbSize = [Runtime.InteropServices.Marshal]::SizeOf($info)
    [void][W]::GetMonitorInfo([W]::MonitorFromPoint($pt, 2), [ref]$info)
    $work = $info.rcWork
    $ww = $work.Right - $work.Left
    $wh = $work.Bottom - $work.Top
    $wantW = [Math]::Floor($ww * 50 / 100)
    $wantH = [Math]::Floor($wh * 50 / 100)
    $wantL = $work.Left + [Math]::Floor(($ww - $wantW) / 2)
    $r = New-Object W+RECT
    [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)

    Check 'visible after first press' ([W]::IsWindowVisible($hwnd))
    Check "top at work area top (got $($r.Top), want $($work.Top))" ([Math]::Abs($r.Top - $work.Top) -le 2)
    Check "left centered (got $($r.Left), want $wantL)" ([Math]::Abs($r.Left - $wantL) -le 2)
    Check "width 50% (got $($r.Right - $r.Left), want $wantW)" ([Math]::Abs(($r.Right - $r.Left) - $wantW) -le 2)
    Check "height 50% (got $($r.Bottom - $r.Top), want $wantH)" ([Math]::Abs(($r.Bottom - $r.Top) - $wantH) -le 2)

    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'hidden after second press' (-not [W]::IsWindowVisible($hwnd))
    Check 'focus returned to the window focused before' ([W]::GetForegroundWindow() -eq $before)

    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'visible after third press' ([W]::IsWindowVisible($hwnd))
}
finally {
    Stop-Process -Id $aq.Id -ErrorAction SilentlyContinue
    Get-Process msinfo32 -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $start } | Stop-Process
    Remove-Item -Recurse -Force $dir
}

if ($script:failures.Count -gt 0) { Write-Host "$($script:failures.Count) check(s) failed"; exit 1 }
Write-Host 'smoke test passed'
