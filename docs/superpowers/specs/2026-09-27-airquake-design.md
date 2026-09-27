# airquake - design

Date - 2026-09-27

## Goal

A Windows tray app that turns any application into a quake-style drop-down window. The user binds an exe to a global hotkey. Pressing the hotkey launches the app if needed, then slides its window down from the top of the screen. Pressing it again slides it away.

Success looks like this.

- One hotkey per app summons and dismisses it, with a short slide animation.
- Works for ordinary Win32 apps, Windows Terminal and Electron apps.
- Bindings are edited in a GUI, not by hand.
- Failures (taken hotkey, missing exe, elevated target) are reported, never silent.

## Decisions

| Topic | Choice |
|---|---|
| Language | Rust, `windows` crate for Win32 |
| Settings UI | egui / eframe, `rfd` for the file dialog |
| Build | Cross-compile from WSL, target `x86_64-pc-windows-gnu` (mingw-w64) |
| Binding model | Exe path + hotkey, set in config |
| Show behavior | Slide from top of the monitor under the cursor, size as % of work area |

## Out of scope for v1

- Binding a window by grabbing the focused window
- Per-app monitor choice
- Slide directions other than from the top
- Controlling elevated (admin) apps

## Architecture

One exe, two modes. eframe (winit) can create its event loop only once per process, so the settings window runs in its own process.

### Main mode - `airquake.exe`

- Always running, no visible window.
- Plain Win32 message loop on a message-only window of class `airquake.main`.
- Owns the tray icon, hotkeys, foreground tracking and animation timers.
- Single instance, enforced with the named mutex `Local\airquake`. A second launch shows an error box ("airquake is already running") and exits.

### Settings mode - `airquake.exe --settings`

- Started from the tray menu. The main process keeps the child process handle and does not spawn a second one while it is alive. It brings the existing window to the front instead.
- egui window that reads and writes the config file.
- After a successful save it finds the `airquake.main` message-only window and posts `WM_APP + 1` (reload).

### Config

Path - `%APPDATA%\airquake\config.json`. Created with an empty `apps` list on first run.

```json
{
  "apps": [
    {
      "name": "Terminal",
      "exe": "C:\\Users\\ardet\\AppData\\Local\\Microsoft\\WindowsApps\\wt.exe",
      "args": "",
      "hotkey": "Ctrl+Alt+Backquote",
      "width_pct": 100,
      "height_pct": 40,
      "animation_ms": 150,
      "hide_on_focus_loss": true,
      "always_on_top": true,
      "hide_from_taskbar": true
    }
  ]
}
```

Validation rules.

- `exe` must exist.
- `hotkey` must parse, and must be unique across apps.
- `width_pct` and `height_pct` in 10-100.
- `animation_ms` in 0-1000. 0 means instant.
- Boolean fields default to `true` when absent.
- Unknown fields are an error.

A config that fails to parse or validate shows an error box naming the field and the reason, and the main process exits. No fallback to defaults.

Start with Windows is not in the config. The registry value is the only source of truth, so the two cannot disagree.

- Key `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `airquake` = `"<full path to airquake.exe>"`.
- The settings window reads it on open and writes or deletes it when the checkbox changes.

### Hotkey format

`Mod+Mod+Key`. Modifiers are `Ctrl`, `Alt`, `Shift`, `Win`, at least one required. Key is one of `A`-`Z`, `0`-`9`, `F1`-`F24`, `Backquote`, `Space`, `Tab`, `Enter`, `Escape`, `Minus`, `Equals`, `Comma`, `Period`, `Slash`, `Semicolon`, `Quote`, `LeftBracket`, `RightBracket`, `Backslash`, `Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Up`, `Down`, `Left`, `Right`. Registered with `RegisterHotKey` and `MOD_NOREPEAT`.

## Modules

| Module | Job |
|---|---|
| `config` | Load, validate, save the config file |
| `hotkey` | Parse and format hotkey strings, register and unregister |
| `window_finder` | Launch the exe or attach to a running one, find its main window |
| `quake_window` | Show, hide, slide, apply and restore window state |
| `focus_watch` | Foreground-change hook, decide whether to auto-hide |
| `tray` | Tray icon, menu, error balloons |
| `autostart` | Read, set and clear the Run registry value |
| `settings_ui` | egui settings window |
| `geometry` | Pure math - target rect from work area and %, animation interpolation |

Pure logic (`config` validation, `hotkey` parsing, `geometry`, the focus-loss decision) has no Win32 calls so it can be unit tested.

## Runtime behavior

### Startup

1. Take the single-instance mutex.
2. Load and validate config.
3. Register each hotkey. If one fails (already taken), show a tray error naming the key and app. Other bindings stay active.
4. For each app, look for an already-running window whose process image path matches `exe`. If found, adopt it (record its original state, hide it).

### Finding the window

- Launch with `CreateProcessW` using `exe` and `args`.
- Poll `EnumWindows` every 100 ms for up to 10 s. A candidate is a visible, unowned, top-level window with a non-empty title.
- First match by the launched process ID. Fallback - match by process image path (`QueryFullProcessImageNameW`), which covers apps that relaunch through a stub (Windows Terminal, some Electron apps).
- On timeout, tray error "No window found for <name> within 10s".
- If `OpenProcess` fails with access denied for a candidate, report "<name> runs elevated, airquake cannot control it".

### Hotkey pressed

| State | Action |
|---|---|
| Not running, or its window was closed | Launch, find window, then show |
| Hidden | Show |
| Shown and focused | Hide |
| Shown, not focused | Focus, no hide |

Show.

1. Monitor = `MonitorFromPoint(cursor)`, rect = its work area.
2. Target size = `width_pct` x `height_pct` of the work area, horizontally centered, top edge at the work area top.
3. Place the window just above the top edge, show it, set `HWND_TOPMOST` if `always_on_top`, remove its taskbar button with `ITaskbarList::DeleteTab` if `hide_from_taskbar`.
4. Animate the top edge down to the target over `animation_ms` using `SetWindowPos` on a ~10 ms timer with ease-out. 0 ms means place directly.
5. `SetForegroundWindow`. Windows can block this; the hotkey press counts as user input, so it is allowed in practice. If it still fails, show a tray error rather than retry in a loop.

Hide.

1. Animate the window up above the work area top over `animation_ms`.
2. `ShowWindow(SW_HIDE)`. A hidden window is already absent from the taskbar and Alt-Tab.

A hotkey pressed mid-animation reverses direction from the current position.

### Auto-hide on focus loss

- One `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` with `WINEVENT_OUTOFCONTEXT`.
- For each shown app with `hide_on_focus_loss`, if the new foreground window belongs to a different process, hide the app.
- Windows from the same process (dialogs, popups) do not trigger a hide.

### Tray menu

- Settings
- Show all (shows every managed window at its quake position, the manual escape hatch)
- Reload config
- Exit

### Reload

Triggered by `WM_APP + 1` or the tray item. Unregister all hotkeys, load and validate the new config, register again. Apps whose `exe` is unchanged keep their tracked window. Removed apps get their original state restored and are shown. If the new config is invalid, show the error and keep the old bindings running.

### Exit and restore

For every managed window, restore original position, size, topmost state and taskbar button, then show it. This runs on tray Exit, on `WM_ENDSESSION` (logoff or shutdown) and from a panic hook.

Known risk - if the process is killed hard (Task Manager, power loss), managed windows stay hidden. The user must restart those apps.

## Settings window

- Left - list of bindings by name. Add and Remove buttons.
- Right - form for the selected binding.
  - Name, exe (text field plus Browse button via `rfd`), args.
  - Hotkey capture field. Click it, press the combo, it records the string. Esc cancels capture.
  - Sliders for width %, height %, animation ms.
  - Checkboxes for hide on focus loss, always on top, hide from taskbar.
- Bottom - "Start with Windows" checkbox, Save button.
- Save runs the same validation as the main process. Errors show next to the offending field and nothing is written.

## Error handling

- Specific error types per module (`thiserror`), no catch-all handlers.
- Startup errors (bad config, second instance) show a message box and exit.
- Runtime errors (hotkey taken, window not found, elevated target, launch failure) show a tray balloon naming the app and the cause. The app keeps running.

## Testing

- Unit tests for `config` validation, `hotkey` parse and format round-trip, `geometry` rect and easing math, and the focus-loss decision function.
- Tests are built for the Windows target and run from WSL through interop. `.cargo/config.toml` sets the target runner so `cargo test` executes the `.exe` directly.
- Manual checklist for Win32 behavior, run against Notepad, Windows Terminal and VS Code.
  - Launch on first hotkey, attach when already running.
  - Slide in and out on the monitor under the cursor, correct size.
  - Auto-hide on focus loss when enabled, stays when disabled.
  - Dialog from the app does not trigger auto-hide.
  - Topmost and taskbar hiding apply while shown.
  - Taken hotkey reports an error.
  - Exit restores all windows.
  - Settings save triggers live reload.
  - Start with Windows adds and removes the Run value.

## Build

- One-time WSL setup - `sudo apt install mingw-w64` and `rustup target add x86_64-pc-windows-gnu`.
- `.cargo/config.toml` sets the default target to `x86_64-pc-windows-gnu`.
- `cargo build --release` produces a single `airquake.exe`, built with `windows_subsystem = "windows"` so no console window appears.
