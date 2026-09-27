param([Parameter(Mandatory = $true)][string]$Exe)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class W {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrW(IntPtr hwnd, int index);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
}
'@

[void][W]::SetThreadDpiAwarenessContext([IntPtr](-4))

if (Get-Process airquake -ErrorAction SilentlyContinue) { throw 'airquake is already running. Exit it from the tray first.' }
if (Get-Process msinfo32 -ErrorAction SilentlyContinue) { throw 'System Information (msinfo32) is open. Close it first.' }

$script:failures = @()
function Check([string]$name, [bool]$ok) {
    if ($ok) { Write-Host "PASS $name" } else { Write-Host "FAIL $name"; $script:failures += $name }
}
function Press-Hotkey {
    foreach ($vk in 0x11, 0x12, 0x79) { [W]::keybd_event($vk, 0, 0, [UIntPtr]::Zero) }
    foreach ($vk in 0x79, 0x12, 0x11) { [W]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
}
function Snapshot([IntPtr]$hwnd) {
    $r = New-Object W+RECT
    [void][W]::GetWindowRect($hwnd, [ref]$r)
    [pscustomobject]@{
        Rect    = "$($r.Left),$($r.Top),$($r.Right),$($r.Bottom)"
        Style   = '{0:X}' -f ([W]::GetWindowLongPtrW($hwnd, -16).ToInt64() -band 0x7FFFFFFF)
        ExStyle = '{0:X}' -f ([W]::GetWindowLongPtrW($hwnd, -20).ToInt64())
        Visible = [W]::IsWindowVisible($hwnd)
    }
}
function Write-Config([string]$path, [bool]$enabled) {
    $on = $enabled.ToString().ToLower()
    @"
{ "apps": [ { "name": "System Information", "exe": "C:\\Windows\\System32\\msinfo32.exe",
  "hotkey": "Ctrl+Alt+F10", "width_pct": 50, "height_pct": 50, "animation_ms": 100,
  "hide_on_focus_loss": false, "always_on_top": true, "hide_from_taskbar": true,
  "hide_title_bar": true, "enabled": $on } ] }
"@ | Set-Content -Path $path -Encoding UTF8
}

$dir = Join-Path $env:TEMP "airquake-restore-$PID"
New-Item -ItemType Directory -Path $dir | Out-Null
$config = Join-Path $dir 'config.json'
Write-Config $config $true

$start = Get-Date
$info = Start-Process -FilePath 'C:\Windows\System32\msinfo32.exe' -PassThru
$aq = $null
try {
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 100 -and $hwnd -eq [IntPtr]::Zero; $i++) {
        Start-Sleep -Milliseconds 100
        $p = Get-Process msinfo32 -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $start } | Select-Object -First 1
        if ($p) { $hwnd = $p.MainWindowHandle }
    }
    Check 'window opened before airquake' ($hwnd -ne [IntPtr]::Zero)
    Start-Sleep -Milliseconds 1500
    $before = Snapshot $hwnd
    Write-Host "before: $before"

    $env:AIRQUAKE_CONFIG = $config
    $aq = Start-Process -FilePath $Exe -PassThru
    Start-Sleep -Milliseconds 1500
    Check 'attached window hidden' (-not [W]::IsWindowVisible($hwnd))
    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'shown by hotkey' ([W]::IsWindowVisible($hwnd))
    $shown = Snapshot $hwnd
    Write-Host "shown:  $shown"
    Check "slid in to the top edge (got $($shown.Rect))" (-not $shown.Rect.Contains(',-'))

    Write-Config $config $false
    # PowerShell passes $null to a string parameter as "", which would match only untitled windows
    $main = [W]::FindWindowW('airquake.main', [NullString]::Value)
    Check 'airquake main window found' ($main -ne [IntPtr]::Zero)
    Check 'reload posted' ([W]::PostMessageW($main, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero))
    Start-Sleep -Milliseconds 1500
    Check 'airquake still running' (-not $aq.HasExited)
    $after = Snapshot $hwnd
    Write-Host "after:  $after"
    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'hotkey released by disable' ([W]::IsWindowVisible($hwnd))

    foreach ($field in 'Rect', 'Style', 'ExStyle', 'Visible') {
        Check "$field restored (got $($after.$field), want $($before.$field))" ($after.$field -eq $before.$field)
    }
}
finally {
    if ($aq) { Stop-Process -Id $aq.Id -ErrorAction SilentlyContinue }
    Stop-Process -Id $info.Id -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $dir
}

if ($script:failures.Count -gt 0) { Write-Host "$($script:failures.Count) check(s) failed"; exit 1 }
Write-Host 'restore test passed'
