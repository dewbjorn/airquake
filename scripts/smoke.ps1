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
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern int GetWindowRgn(IntPtr hwnd, IntPtr region);
    [DllImport("gdi32.dll")] public static extern IntPtr CreateRectRgn(int l, int t, int r, int b);
    [DllImport("gdi32.dll")] public static extern bool DeleteObject(IntPtr o);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr hwnd, int x, int y, int w, int h, bool repaint);
    [DllImport("user32.dll")] public static extern bool GetLayeredWindowAttributes(IntPtr hwnd, out uint key, out byte alpha, out uint flags);
    [DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr hwnd, int index);
    [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr hwnd, uint cmd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
}
'@

[void][W]::SetThreadDpiAwarenessContext([IntPtr](-4))

# by window class, so a renamed exe (like a downloaded airquake-v0.1.0.exe) is caught too
if ([W]::FindWindowW('airquake.main', [NullString]::Value) -ne [IntPtr]::Zero) { throw 'Airquake is already running. Exit it from the tray first.' }
if (Get-Process msinfo32 -ErrorAction SilentlyContinue) { throw 'System Information (msinfo32) is open. Close it first.' }

$dir = Join-Path $env:TEMP "airquake-smoke-$PID"
New-Item -ItemType Directory -Path $dir | Out-Null
$config = Join-Path $dir 'config.json'
# Windows PowerShell writes a UTF-8 BOM here, which also exercises BOM handling
@'
{ "auto_update": false, "apps": [ { "name": "System Information", "exe": "C:\\Windows\\System32\\msinfo32.exe",
  "hotkey": "Ctrl+Alt+F10", "width_pct": 50, "height_pct": 50, "animation_ms": 150,
  "hide_on_focus_loss": false } ] }
'@ | Set-Content -Path $config -Encoding UTF8

$script:failures = @()
function Check([string]$name, [bool]$ok) {
    if ($ok) { Write-Host "PASS $name" } else { Write-Host "FAIL $name"; $script:failures += $name }
}
function Has-Region([IntPtr]$hwnd) {
    $rgn = [W]::CreateRectRgn(0, 0, 0, 0)
    $kind = [W]::GetWindowRgn($hwnd, $rgn)
    [void][W]::DeleteObject($rgn)
    $kind -ne 0
}
function Write-Config([string]$edge, [string]$monitor = '"mouse"', [string]$hideTitleBar = 'false', [int]$dim = 0, [string]$atEdge = 'false', [string]$hideOnFocusLoss = 'false') {
    @"
{ "auto_update": false, "apps": [ { "name": "System Information", "exe": "C:\\Windows\\System32\\msinfo32.exe",
  "hotkey": "Ctrl+Alt+F10", "width_pct": 50, "height_pct": 50, "animation_ms": 150,
  "hide_on_focus_loss": $hideOnFocusLoss, "slide_from": "$edge", "monitor": $monitor, "hide_title_bar": $hideTitleBar,
  "dim_pct": $dim, "show_at_edge": $atEdge } ] }
"@ | Set-Content -Path $config -Encoding UTF8
}
function Focus-Window([IntPtr]$target) {
    # a lone Alt press lets this script move focus, which Windows otherwise refuses to a background process
    [W]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero)
    [W]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
    [void][W]::SetForegroundWindow($target)
    Start-Sleep -Milliseconds 500
}
function Find-Settings { [W]::FindWindowW([NullString]::Value, 'Airquake settings') }
function Move-To-Next-Monitor([byte]$arrow) {
    foreach ($vk in 0x5B, 0x10) { [W]::keybd_event($vk, 0, 0, [UIntPtr]::Zero) }
    [W]::keybd_event($arrow, 0, 1, [UIntPtr]::Zero)
    [W]::keybd_event($arrow, 0, 3, [UIntPtr]::Zero)
    foreach ($vk in 0x10, 0x5B) { [W]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
}
function Drag([int]$x, [int]$y, [int]$dy) {
    [void][W]::SetCursorPos($x, $y)
    Start-Sleep -Milliseconds 200
    [W]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    for ($step = 1; $step -le 10; $step++) {
        Start-Sleep -Milliseconds 30
        [void][W]::SetCursorPos($x, $y + [Math]::Floor($dy * $step / 10))
    }
    Start-Sleep -Milliseconds 200
    [W]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
}
function AltTab-Names {
    [W]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero)
    [W]::keybd_event(0x09, 0, 0, [UIntPtr]::Zero)
    [W]::keybd_event(0x09, 0, 2, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 900
    try {
        $root = [System.Windows.Automation.AutomationElement]::RootElement
        $byClass = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ClassNameProperty, 'XamlExplorerHostIslandWindow')
        $switcher = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $byClass)
        if (-not $switcher) { return @() }
        $isItem = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem)
        @($switcher.FindAll([System.Windows.Automation.TreeScope]::Descendants, $isItem) | ForEach-Object { $_.Current.Name })
    } finally {
        [W]::keybd_event(0x1B, 0, 0, [UIntPtr]::Zero)
        [W]::keybd_event(0x1B, 0, 2, [UIntPtr]::Zero)
        [W]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 300
    }
}
function Press-Hotkey([byte]$key = 0x79) {
    foreach ($vk in 0x11, 0x12, $key) { [W]::keybd_event($vk, 0, 0, [UIntPtr]::Zero) }
    foreach ($vk in $key, 0x12, 0x11) { [W]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
}
function Wait-Launched($since, $skip) {
    for ($i = 0; $i -lt 100; $i++) {
        Start-Sleep -Milliseconds 100
        $found = Get-Process charmap -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $since -and $_.MainWindowHandle -ne [IntPtr]::Zero -and $_.MainWindowHandle -ne $skip } | Select-Object -First 1
        if ($found) { return $found.MainWindowHandle }
    }
    [IntPtr]::Zero
}

$start = Get-Date
$env:AIRQUAKE_CONFIG = $config
$aq = Start-Process -FilePath $Exe -ArgumentList '--background' -PassThru
try {
    Start-Sleep -Milliseconds 1000
    Check 'airquake is running' (-not $aq.HasExited)
    Check 'no settings window when started in the background' ((Find-Settings) -eq [IntPtr]::Zero)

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
    # the edge a window slides from reaches the monitor edge, covering a taskbar there
    $mon = $info.rcMonitor
    $ww = $work.Right - $work.Left
    $wh = $work.Bottom - $work.Top
    $wantW = [Math]::Floor($ww * 50 / 100)
    $wantH = [Math]::Floor($wh * 50 / 100)
    $wantL = $work.Left + [Math]::Floor(($ww - $wantW) / 2)
    $r = New-Object W+RECT
    [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)

    Check 'visible after first press' ([W]::IsWindowVisible($hwnd))
    Check "top at monitor top (got $($r.Top), want $($mon.Top))" ([Math]::Abs($r.Top - $mon.Top) -le 2)
    Check "left centered (got $($r.Left), want $wantL)" ([Math]::Abs($r.Left - $wantL) -le 2)
    Check "width 50% (got $($r.Right - $r.Left), want $wantW)" ([Math]::Abs(($r.Right - $r.Left) - $wantW) -le 2)
    Check "height 50% (got $($r.Bottom - $r.Top), want $wantH)" ([Math]::Abs(($r.Bottom - $r.Top) - $wantH) -le 2)

    # the invisible resize border sits just below the visible bottom edge
    Drag ($r.Left + [Math]::Floor(($r.Right - $r.Left) / 2)) ($r.Bottom + 3) 150
    [void][W]::SetCursorPos($pt.X, $pt.Y)
    Start-Sleep -Milliseconds 500
    $heightBefore = $r.Bottom - $r.Top
    [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
    $after = $r.Bottom - $r.Top
    Check "dragging the bottom edge made it taller (height $heightBefore -> $after)" ($after -gt $heightBefore + 50)
    $wantPct = [Math]::Floor(($after * 100 + [Math]::Floor($wh / 2)) / $wh)
    $savedPct = (Get-Content -Raw $config | ConvertFrom-Json).apps[0].height_pct
    Check "resized height saved to config (got $savedPct, want $wantPct)" ($savedPct -eq $wantPct)

    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'hidden after second press' (-not [W]::IsWindowVisible($hwnd))
    Check 'focus returned to the window focused before' ([W]::GetForegroundWindow() -eq $before)

    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'visible after third press' ([W]::IsWindowVisible($hwnd))

    $other = Start-Process charmap -PassThru
    try {
        $otherHwnd = [IntPtr]::Zero
        for ($i = 0; $i -lt 50 -and $otherHwnd -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 100; $other.Refresh(); $otherHwnd = $other.MainWindowHandle }
        Start-Sleep -Milliseconds 500
        Check 'another window took focus while shown' ([W]::GetForegroundWindow() -eq $otherHwnd)
        Press-Hotkey
        Start-Sleep -Milliseconds 500
        Check 'hotkey focuses the shown window' ([W]::GetForegroundWindow() -eq $hwnd)
        Press-Hotkey
        Start-Sleep -Milliseconds 800
        Check 'hidden after focusing and pressing again' (-not [W]::IsWindowVisible($hwnd))
        Check 'focus returned to the window used last, not the first one' ([W]::GetForegroundWindow() -eq $otherHwnd)

        # window A has focus when the window slides in, then window B takes it, then a click moves it back
        $windowB = Start-Process charmap -PassThru
        try {
            $bHwnd = [IntPtr]::Zero
            for ($i = 0; $i -lt 50 -and $bHwnd -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 100; $windowB.Refresh(); $bHwnd = $windowB.MainWindowHandle }
            Focus-Window $otherHwnd
            Check 'window A has focus' ([W]::GetForegroundWindow() -eq $otherHwnd)
            Press-Hotkey
            Start-Sleep -Milliseconds 800
            Focus-Window $bHwnd
            Check 'window B took focus while shown' ([W]::GetForegroundWindow() -eq $bHwnd)
            [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
            $back = New-Object W+POINT
            [void][W]::GetCursorPos([ref]$back)
            [void][W]::SetCursorPos([int](($r.Left + $r.Right) / 2), [int](($r.Top + $r.Bottom) / 2))
            Start-Sleep -Milliseconds 100
            [W]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
            [W]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
            [void][W]::SetCursorPos($back.X, $back.Y)
            Start-Sleep -Milliseconds 500
            Check 'a click focuses the shown window' ([W]::GetForegroundWindow() -eq $hwnd)
            Press-Hotkey
            Start-Sleep -Milliseconds 800
            Check 'hidden after clicking it and pressing the hotkey' (-not [W]::IsWindowVisible($hwnd))
            Check 'focus returned to window B, used before the click' ([W]::GetForegroundWindow() -eq $bHwnd)
        } finally {
            Stop-Process -Id $windowB.Id -ErrorAction SilentlyContinue
        }
    } finally {
        Stop-Process -Id $other.Id -ErrorAction SilentlyContinue
    }
    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'visible again' ([W]::IsWindowVisible($hwnd))

    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Write-Config 'top' '"mouse"' 'false' 50 'false' 'true'
    [void][W]::PostMessageW([W]::FindWindowW('airquake.main', [NullString]::Value), 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 500
    Press-Hotkey
    Start-Sleep -Milliseconds 800
    $dimmer = [W]::FindWindowW('airquake.dim', [NullString]::Value)
    Check 'dim layer shown with the window' ($dimmer -ne [IntPtr]::Zero -and [W]::IsWindowVisible($dimmer))
    if ($dimmer -ne [IntPtr]::Zero) {
        $key = [uint32]0; $alpha = [byte]0; $flags = [uint32]0
        [void][W]::GetLayeredWindowAttributes($dimmer, [ref]$key, [ref]$alpha, [ref]$flags)
        Check "dim layer at 50% (alpha $alpha, want 128)" ($alpha -eq 128)
        $dr = New-Object W+RECT
        [void][W]::GetWindowRect($dimmer, [ref]$dr)
        $mon = $info.rcMonitor
        Check "dim layer covers the monitor (got $($dr.Left),$($dr.Top),$($dr.Right),$($dr.Bottom))" ($dr.Left -eq $mon.Left -and $dr.Top -eq $mon.Top -and $dr.Right -eq $mon.Right -and $dr.Bottom -eq $mon.Bottom)
        $ex = [W]::GetWindowLongW($dimmer, -20)
        Check 'dim layer catches clicks and stays on top' (($ex -band 0x20) -eq 0 -and ($ex -band 0x8) -ne 0)
        Check 'the window stays in front of the dim layer' ([W]::GetForegroundWindow() -eq $hwnd)
        # GW_HWNDNEXT walks down the z-order, so the layer must come straight after the window
        Check 'the dim layer sits right under the window' ([W]::GetWindow($hwnd, 2) -eq $dimmer)
        Add-Type -AssemblyName System.Windows.Forms
        if ([System.Windows.Forms.Screen]::AllScreens.Count -gt 1) {
            $moved = $false
            foreach ($arrow in 0x27, 0x25) {
                Move-To-Next-Monitor $arrow
                Start-Sleep -Milliseconds 800
                [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
                $now = [System.Windows.Forms.Screen]::FromPoint((New-Object System.Drawing.Point(($r.Left + 10), ($r.Top + 10))))
                if ($now.Bounds.Left -ne $mon.Left -or $now.Bounds.Top -ne $mon.Top) { $moved = $true; break }
            }
            Check 'Win+Shift+Arrow moved the dimmed window to another monitor' $moved
            [void][W]::GetWindowRect($dimmer, [ref]$dr)
            $nb = $now.Bounds
            Check "the dim layer followed it (got $($dr.Left),$($dr.Top),$($dr.Right),$($dr.Bottom), want $($nb.Left),$($nb.Top),$($nb.Right),$($nb.Bottom))" ($dr.Left -eq $nb.Left -and $dr.Top -eq $nb.Top -and $dr.Right -eq $nb.Right -and $dr.Bottom -eq $nb.Bottom)
        } else {
            Write-Host 'SKIP dim layer following: only one monitor connected'
        }
    }
    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'dim layer hidden with the window' (-not [W]::IsWindowVisible($dimmer))

    # hide_on_focus_loss is on in this config, and dimming must still keep focus changes from hiding the window
    $before = Start-Process charmap -PassThru
    try {
        $beforeHwnd = [IntPtr]::Zero
        $beforeHwnd = [IntPtr]::Zero
        for ($i = 0; $i -lt 50 -and $beforeHwnd -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 100; $before.Refresh(); $beforeHwnd = $before.MainWindowHandle }
        Focus-Window $beforeHwnd
        Press-Hotkey
        Start-Sleep -Milliseconds 800
        Focus-Window $beforeHwnd
        Start-Sleep -Milliseconds 400
        Check 'focus moving to another window leaves a dimmed window shown' ([W]::IsWindowVisible($hwnd) -and [W]::IsWindowVisible($dimmer))
        [void][W]::GetWindowRect($dimmer, [ref]$dr)
        $spot = New-Object W+POINT
        $spot.X = $dr.Right - 40; $spot.Y = $dr.Bottom - 40
        Check 'a click on the backdrop lands on the dim layer, not the app under it' ([W]::WindowFromPoint($spot) -eq $dimmer)
        $back = New-Object W+POINT
        [void][W]::GetCursorPos([ref]$back)
        [void][W]::SetCursorPos($spot.X, $spot.Y)
        Start-Sleep -Milliseconds 100
        [W]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
        [W]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
        [void][W]::SetCursorPos($back.X, $back.Y)
        Start-Sleep -Milliseconds 800
        Check 'clicking the dim layer hides the window' (-not [W]::IsWindowVisible($hwnd))
        Check 'clicking the dim layer hides the layer' (-not [W]::IsWindowVisible($dimmer))
        Check 'focus returned to the window used before' ([W]::GetForegroundWindow() -eq $beforeHwnd)
    } finally {
        Stop-Process -Id $before.Id -ErrorAction SilentlyContinue
    }

    Write-Config 'top' '"mouse"' 'false' 0 'true'
    [void][W]::PostMessageW([W]::FindWindowW('airquake.main', [NullString]::Value), 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 500
    $mon = $info.rcMonitor
    $centerX = [int](($mon.Left + $mon.Right) / 2)
    [void][W]::SetCursorPos($centerX, $mon.Top)
    Start-Sleep -Milliseconds 100
    [void][W]::SetCursorPos($pt.X, $pt.Y)
    Start-Sleep -Milliseconds 600
    Check 'passing the top edge does not show the window' (-not [W]::IsWindowVisible($hwnd))
    [void][W]::SetCursorPos($mon.Left + 20, $mon.Top)
    Start-Sleep -Milliseconds 600
    Check 'resting on the edge beside the window span does not show it' (-not [W]::IsWindowVisible($hwnd))
    [void][W]::SetCursorPos($centerX, $mon.Top)
    Start-Sleep -Milliseconds 800
    Check 'resting on the top edge peeks the window' ([W]::IsWindowVisible($hwnd))
    Check 'a peek does not take focus' ([W]::GetForegroundWindow() -ne $hwnd)
    $outside = @(($mon.Right - 40), ($mon.Bottom - 40))
    [void][W]::SetCursorPos($outside[0], $outside[1])
    Start-Sleep -Milliseconds 1000
    Check 'a peek hides once the mouse leaves it' (-not [W]::IsWindowVisible($hwnd))

    [void][W]::SetCursorPos($centerX, $mon.Top)
    Start-Sleep -Milliseconds 800
    Check 'resting on the edge peeks it again' ([W]::IsWindowVisible($hwnd))
    [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
    [void][W]::SetCursorPos([int](($r.Left + $r.Right) / 2), [int](($r.Top + $r.Bottom) / 2))
    Start-Sleep -Milliseconds 100
    [W]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
    [W]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Milliseconds 400
    Check 'clicking a peek focuses it' ([W]::GetForegroundWindow() -eq $hwnd)
    [void][W]::SetCursorPos($outside[0], $outside[1])
    Start-Sleep -Milliseconds 1000
    Check 'a clicked peek stays when the mouse leaves' ([W]::IsWindowVisible($hwnd))
    [void][W]::SetCursorPos($pt.X, $pt.Y)
    Press-Hotkey
    Start-Sleep -Milliseconds 800
    Check 'the hotkey hides a pinned peek' (-not [W]::IsWindowVisible($hwnd))

    Write-Config 'top'
    [void][W]::PostMessageW([W]::FindWindowW('airquake.main', [NullString]::Value), 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 500
    Press-Hotkey
    Start-Sleep -Milliseconds 800

    # PowerShell passes $null to a string parameter as "", which would match only untitled windows
    $main = [W]::FindWindowW('airquake.main', [NullString]::Value)
    foreach ($edge in 'bottom', 'left', 'right') {
        for ($i = 0; $i -lt 2 -and [W]::IsWindowVisible($hwnd); $i++) { Press-Hotkey; Start-Sleep -Milliseconds 800 }
        Check "hidden before $edge" (-not [W]::IsWindowVisible($hwnd))
        Write-Config $edge
        Check "reload posted for $edge" ([W]::PostMessageW($main, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero))
        Start-Sleep -Milliseconds 500
        Press-Hotkey
        Start-Sleep -Milliseconds 800
        [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
        $midTop = $work.Top + [Math]::Floor(($wh - $wantH) / 2)
        $ok = switch ($edge) {
            'bottom' { [Math]::Abs($r.Bottom - $mon.Bottom) -le 2 -and [Math]::Abs($r.Left - $wantL) -le 2 }
            'left'   { [Math]::Abs($r.Left - $mon.Left) -le 2 -and [Math]::Abs($r.Top - $midTop) -le 2 }
            'right'  { [Math]::Abs($r.Right - $mon.Right) -le 2 -and [Math]::Abs($r.Top - $midTop) -le 2 }
        }
        Check "$edge placement (got $($r.Left),$($r.Top),$($r.Right),$($r.Bottom))" $ok
        Check "$edge leaves no clip region after the slide" (-not (Has-Region $hwnd))
    }

    for ($i = 0; $i -lt 2 -and [W]::IsWindowVisible($hwnd); $i++) { Press-Hotkey; Start-Sleep -Milliseconds 800 }
    Write-Config 'top' '"mouse"' 'true'
    [void][W]::PostMessageW($main, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 500
    Press-Hotkey
    Start-Sleep -Milliseconds 800
    [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
    $placed = [Math]::Abs($r.Top - $work.Top) -le 2 -and [Math]::Abs($r.Left - $wantL) -le 2 -and
        [Math]::Abs(($r.Right - $r.Left) - $wantW) -le 2 -and [Math]::Abs(($r.Bottom - $r.Top) - $wantH) -le 2
    Check "no title bar placement (got $($r.Left),$($r.Top),$($r.Right),$($r.Bottom))" $placed
    Drag ($r.Left + [Math]::Floor(($r.Right - $r.Left) / 2)) ($r.Bottom + 3) 150
    [void][W]::SetCursorPos($pt.X, $pt.Y)
    Start-Sleep -Milliseconds 500
    $heightBefore = $r.Bottom - $r.Top
    [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
    Check "no title bar window still resizes (height $heightBefore -> $($r.Bottom - $r.Top))" (($r.Bottom - $r.Top) -gt $heightBefore + 50)

    # the always-on-top quake window would cover the settings window and catch the clicks
    for ($i = 0; $i -lt 2 -and [W]::IsWindowVisible($hwnd); $i++) { Press-Hotkey; Start-Sleep -Milliseconds 800 }
    $again = Start-Process -FilePath $Exe -PassThru
    $again.WaitForExit(5000) | Out-Null
    Check "second launch exits cleanly (code $($again.ExitCode))" ($again.HasExited -and $again.ExitCode -eq 0)
    $settings = [IntPtr]::Zero
    for ($i = 0; $i -lt 50 -and $settings -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 100; $settings = Find-Settings }
    Check 'second launch opens settings' ($settings -ne [IntPtr]::Zero)

    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    function Find-Named([string]$name) {
        $byName = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::NameProperty, $name)
        for ($i = 0; $i -lt 100; $i++) {
            # fetched again each time: egui attaches its accessibility tree a moment after the window appears
            $ui = [System.Windows.Automation.AutomationElement]::FromHandle($settings)
            $found = $ui.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byName)
            if ($found) { return $found }
            Start-Sleep -Milliseconds 100
        }
        $all = $ui.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
        $names = ($all | ForEach-Object { "'$($_.Current.Name)'" }) -join ', '
        throw "settings window has no element named '$name', only: $names"
    }
    function Click-Element($element) {
        $b = $element.Current.BoundingRectangle
        $x = [int]($b.X + $b.Width / 2); $y = [int]($b.Y + $b.Height / 2)
        # glide in like a real mouse: egui can miss a press that arrives with the cursor's first move onto a button
        for ($k = 10; $k -ge 0; $k--) { [void][W]::SetCursorPos($x - 8 * $k, $y + 4 * $k); Start-Sleep -Milliseconds 20 }
        Start-Sleep -Milliseconds 100
        [W]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero)
        [W]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 300
    }
    function Edit-Values {
        $isEdit = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Edit)
        $ui = [System.Windows.Automation.AutomationElement]::FromHandle($settings)
        $ui.FindAll([System.Windows.Automation.TreeScope]::Descendants, $isEdit) | ForEach-Object {
            $_.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value
        }
    }
    function Wait-Value([string]$value) {
        for ($i = 0; $i -lt 30; $i++) {
            $values = @(Edit-Values)
            if ($values -contains $value) { break }
            Start-Sleep -Milliseconds 100
        }
        $values
    }
    $item = Find-Named 'System Information'
    # recorded keys go to the window in front, and the second launch may not have brought it there;
    # the window takes focus only once egui has attached its accessibility tree, which Find-Named waits for
    ([System.Windows.Automation.AutomationElement]::FromHandle($settings)).SetFocus()
    Click-Element $item
    Click-Element (Find-Named 'Record')
    $values = @(Wait-Value '...')
    Check "Record listens for keys (fields: $($values -join ', '))" ($values -contains '...' -and $values -notcontains 'Ctrl+Alt+F10')
    Click-Element (Find-Named 'Cancel')
    $values = @(Edit-Values)
    Check "Cancel keeps the hotkey (fields: $($values -join ', '))" ($values -contains 'Ctrl+Alt+F10')
    Click-Element (Find-Named 'Record')
    [void](Wait-Value '...')
    Check 'settings window is in front while recording' ([W]::GetForegroundWindow() -eq $settings)
    foreach ($vk in 0x11, 0x12) { [W]::keybd_event($vk, 0, 0, [UIntPtr]::Zero) }
    $values = @(Wait-Value 'Ctrl+Alt+...')
    Check "held modifiers show while recording (fields: $($values -join ', '))" ($values -contains 'Ctrl+Alt+...')
    [W]::keybd_event(0x7A, 0, 0, [UIntPtr]::Zero)
    $values = @(Wait-Value 'Ctrl+Alt+F11')
    Check "the hotkey shows while its keys are still down (fields: $($values -join ', '))" ($values -contains 'Ctrl+Alt+F11')
    foreach ($vk in 0x7A, 0x12, 0x11) { [W]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
    $values = @(Wait-Value 'Ctrl+Alt+F11')
    Check "the hotkey stays after release (fields: $($values -join ', '))" ($values -contains 'Ctrl+Alt+F11')
    [void][W]::SetCursorPos($pt.X, $pt.Y)
    Get-Process | Where-Object { $_.Path -eq (Resolve-Path $Exe).Path -and $_.Id -ne $aq.Id } | Stop-Process

    Add-Type -AssemblyName System.Windows.Forms
    $other = [System.Windows.Forms.Screen]::AllScreens | Where-Object { -not $_.Bounds.Contains($pt.X, $pt.Y) } | Select-Object -First 1
    if ($other) {
        $number = [int]($other.DeviceName -replace '^\\\\\.\\DISPLAY', '')
        for ($i = 0; $i -lt 2 -and [W]::IsWindowVisible($hwnd); $i++) { Press-Hotkey; Start-Sleep -Milliseconds 800 }
        Write-Config 'top' "$number"
        [void][W]::PostMessageW($main, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 500
        Press-Hotkey
        Start-Sleep -Milliseconds 800
        [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
        $wa = $other.WorkingArea
        $inside = $r.Top -eq $wa.Top -and $r.Left -ge $wa.Left -and $r.Right -le $wa.Right
        Check "shown on monitor $number, not the mouse's (got $($r.Left),$($r.Top), work area $($wa.Left),$($wa.Top),$($wa.Right),$($wa.Bottom))" $inside

        $mouseScreen = [System.Windows.Forms.Screen]::AllScreens | Where-Object { $_.Bounds.Contains($pt.X, $pt.Y) } | Select-Object -First 1
        $mouseNumber = [int]($mouseScreen.DeviceName -replace '^\\\\\.\\DISPLAY', '')
        foreach ($arrow in 0x27, 0x25) {
            [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
            if ($mouseScreen.Bounds.Contains($r.Left + 10, $r.Top + 10)) { break }
            Move-To-Next-Monitor $arrow
            Start-Sleep -Milliseconds 800
        }
        [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
        Check "Win+Shift+Arrow moved the window to monitor $mouseNumber" ($mouseScreen.Bounds.Contains($r.Left + 10, $r.Top + 10))
        Press-Hotkey
        Start-Sleep -Milliseconds 800
        Check 'hidden after moving monitors' (-not [W]::IsWindowVisible($hwnd))
        $saved = (Get-Content -Raw $config | ConvertFrom-Json).apps[0].monitor
        Check "new monitor saved to config (got $saved, want $mouseNumber)" ($saved -eq $mouseNumber)
        Press-Hotkey
        Start-Sleep -Milliseconds 800
        [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
        $mw = $mouseScreen.WorkingArea
        Check "shown again on monitor $mouseNumber (got $($r.Left),$($r.Top))" ($r.Top -eq $mw.Top -and $r.Left -ge $mw.Left -and $r.Right -le $mw.Right)

        Press-Hotkey
        Start-Sleep -Milliseconds 800
        Write-Config 'top' '"active"'
        [void][W]::PostMessageW($main, 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 500
        $elsewhere = Start-Process charmap -PassThru
        try {
            $elsewhereHwnd = [IntPtr]::Zero
            for ($i = 0; $i -lt 50 -and $elsewhereHwnd -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 100; $elsewhere.Refresh(); $elsewhereHwnd = $elsewhere.MainWindowHandle }
            [void][W]::MoveWindow($elsewhereHwnd, $wa.Left + 100, $wa.Top + 100, 500, 400, $true)
            Focus-Window $elsewhereHwnd
            Press-Hotkey
            Start-Sleep -Milliseconds 800
            [void][W]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
            $inside = $r.Top -eq $wa.Top -and $r.Left -ge $wa.Left -and $r.Right -le $wa.Right
            Check "shown on the active window's monitor $number, not the mouse's (got $($r.Left),$($r.Top))" $inside
            Press-Hotkey
            Start-Sleep -Milliseconds 800
        } finally {
            Stop-Process -Id $elsewhere.Id -ErrorAction SilentlyContinue
        }
    } else {
        Write-Host 'SKIP specific monitor: only one monitor connected'
    }

    for ($i = 0; $i -lt 2 -and [W]::IsWindowVisible($hwnd); $i++) { Press-Hotkey; Start-Sleep -Milliseconds 800 }
    $mapsSince = Get-Date
    @"
{ "auto_update": false, "apps": [
  { "name": "System Information", "exe": "C:\\Windows\\System32\\msinfo32.exe", "hotkey": "Ctrl+Alt+F10", "width_pct": 50, "height_pct": 50, "animation_ms": 150, "hide_on_focus_loss": false },
  { "name": "Map one", "exe": "C:\\Windows\\System32\\charmap.exe", "hotkey": "Ctrl+Alt+F8", "width_pct": 40, "height_pct": 50, "animation_ms": 150, "hide_on_focus_loss": false, "slide_from": "left" },
  { "name": "Map two", "exe": "C:\\Windows\\System32\\charmap.exe", "hotkey": "Ctrl+Alt+F9", "width_pct": 40, "height_pct": 50, "animation_ms": 150, "hide_on_focus_loss": false, "slide_from": "right" } ] }
"@ | Set-Content -Path $config -Encoding UTF8
    [void][W]::PostMessageW([W]::FindWindowW('airquake.main', [NullString]::Value), 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 500
    try {
        Press-Hotkey 0x77
        $one = Wait-Launched $mapsSince ([IntPtr]::Zero)
        Start-Sleep -Milliseconds 800
        Check 'first app for a program launches its window' ($one -ne [IntPtr]::Zero -and [W]::IsWindowVisible($one))
        Press-Hotkey 0x78
        $two = Wait-Launched $mapsSince $one
        Start-Sleep -Milliseconds 800
        Check 'second app for the same program gets a window of its own' ($two -ne [IntPtr]::Zero -and $two -ne $one -and [W]::IsWindowVisible($two))
        # the first window is shown but no longer focused, so its hotkey focuses it before hiding it
        Press-Hotkey 0x77
        Start-Sleep -Milliseconds 500
        Check 'the first hotkey focuses its own window' ([W]::GetForegroundWindow() -eq $one)
        Press-Hotkey 0x77
        Start-Sleep -Milliseconds 800
        Check 'the first hotkey then hides only its own window' (-not [W]::IsWindowVisible($one) -and [W]::IsWindowVisible($two))
        for ($i = 0; $i -lt 2 -and [W]::IsWindowVisible($two); $i++) { Press-Hotkey 0x78; Start-Sleep -Milliseconds 800 }
        Check 'the second hotkey hides the other window' (-not [W]::IsWindowVisible($two))
    } finally {
        Get-Process charmap -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $mapsSince } | Stop-Process
    }
    Write-Config 'top'
    [void][W]::PostMessageW([W]::FindWindowW('airquake.main', [NullString]::Value), 0x8001, [IntPtr]::Zero, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 500

    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    Check 'hidden from Alt+Tab while managed' (@(AltTab-Names) -notcontains 'System Information')
    $again = Start-Process -FilePath $Exe -PassThru
    $again.WaitForExit(5000) | Out-Null
    $settings = [IntPtr]::Zero
    for ($i = 0; $i -lt 50 -and $settings -eq [IntPtr]::Zero; $i++) { Start-Sleep -Milliseconds 100; $settings = Find-Settings }
    Check 'settings window open before exit' ($settings -ne [IntPtr]::Zero)
    # WM_QUIT ends the message loop the same way tray Exit does, so Airquake restores the window
    [void][W]::PostMessageW($main, 0x12, [IntPtr]::Zero, [IntPtr]::Zero)
    $aq.WaitForExit(5000) | Out-Null
    Check "airquake exits cleanly (code $($aq.ExitCode))" ($aq.HasExited -and $aq.ExitCode -eq 0)
    Check 'exiting closes the settings window' ((Find-Settings) -eq [IntPtr]::Zero)
    $leftover = @(Get-Process | Where-Object { $_.Path -eq (Resolve-Path $Exe).Path })
    Check "no settings process left after exit ($($leftover.Count) left)" ($leftover.Count -eq 0)
    $names = @(AltTab-Names)
    Check "back in Alt+Tab after exit (switcher: $($names -join ', '))" ($names -contains 'System Information')
}
finally {
    # also the settings windows it spawned, which a failed check can leave open
    Get-Process | Where-Object { $_.Path -eq (Resolve-Path $Exe).Path } | Stop-Process
    Get-Process msinfo32 -ErrorAction SilentlyContinue | Where-Object { $_.StartTime -gt $start } | Stop-Process
    Remove-Item -Recurse -Force $dir
}

if ($script:failures.Count -gt 0) { Write-Host "$($script:failures.Count) check(s) failed"; exit 1 }
Write-Host 'smoke test passed'
