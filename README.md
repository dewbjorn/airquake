# <img src="assets/airquake.png" width="32" alt=""> Airquake

[![Latest release](https://img.shields.io/github/v/release/dewbjorn/airquake)](https://github.com/dewbjorn/airquake/releases/latest)
![Windows 10 and 11, macOS 11 and later](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011%20%7C%20macOS%2011%2B-blue)

Airquake turns any Windows program into a drop-down window, like the console in Quake. Press a hotkey and the program slides in from the edge of the screen. Press it again and it slides away.

![A terminal sliding down from the top and notes sliding in from the left, then the tray settings changing the terminal to slide from the bottom, the left and the top with the screen dimmed behind it](assets/demo.gif)

## Features

- One hotkey per program. If the program isn't running, Airquake launches it first.
- Several entries can use the same program, each with its own window and hotkey. An optional window title picks which open window each one uses.
- Record a hotkey by pressing it, including combinations with the Win key.
- Slides in from the top, bottom, left or right edge of the screen.
- Can peek in when the mouse rests on that edge, and hide again when the mouse leaves. Clicking a peek keeps it open.
- Shows on a monitor you choose, the one under the mouse, or the one with the active window.
- Keeps the size you drag the window to and the monitor you move it to.
- When the window slides away, focus goes back to the window you were using.
- Optionally hides when you click elsewhere, stays on top, stays out of the taskbar, and hides the title bar.
- Can dim the rest of the screen while the window is shown. Clicking the dimmed area hides the window.
- Configured in a settings window. Can start with Windows.

It works with ordinary Win32 apps, Windows Terminal and Electron apps. On macOS it works with any app whose windows Accessibility can move, which is nearly all of them.

## Install

1. Download `airquake-*.exe` from the [latest release](https://github.com/dewbjorn/airquake/releases/latest).
2. Run it. The settings window opens.
3. Click **Add** and pick a program. Click **Record** and press the hotkey you want, or type one like `Ctrl+Alt+Backquote`. Then click **Save**.

Airquake runs in the system tray. Run the exe again any time to get back to the settings.

> [!NOTE]
> The exe isn't signed yet, so Windows SmartScreen may warn you the first time you run it.
> Apps running as administrator can't be controlled unless Airquake runs as administrator too.

### macOS

1. Download `airquake-*-macos.zip` from the [latest release](https://github.com/dewbjorn/airquake/releases/latest). The one app runs on Intel and Apple silicon Macs.
2. Unzip it and move `Airquake.app` to Applications. The app isn't notarized, so clear the download flag once: `xattr -dr com.apple.quarantine /Applications/Airquake.app`.
3. Open it. macOS asks for Accessibility permission, which Airquake needs to move other apps' windows. Turn it on in System Settings > Privacy & Security > Accessibility.
4. Add apps as on Windows. Pick the `.app` from Applications. Hotkeys use Ctrl, Opt, Shift and Cmd.

Airquake lives in the menu bar. Open the app again to get back to the settings.

macOS works differently in a few places:

- macOS keeps every window below the menu bar and partly on screen. By default the window slides in from 40 px inside the edge, and from the top it rolls down from under the menu bar. Turn on "Smooth slide" to slide a picture of the window instead, which can leave the screen. That needs Screen Recording permission.
- macOS has no way to hide one window of another app. When the window is the app's only one, Airquake hides the app. Otherwise it minimizes the window, so the app's other windows stay.
- One app can't keep another app's window on top, out of the Dock, or without its title bar, so those settings are Windows only.
- Recording a hotkey reads the keys the settings window gets. A hotkey another app already owns may not reach it.

## Building

Airquake is written in Rust and cross-compiled from WSL with mingw-w64.

```sh
cargo build --release   # target/x86_64-pc-windows-gnu/release/airquake.exe
cargo test              # runs the tests on Windows through WSL interop
```

On a Mac, build the universal app with rustup and both Apple targets:

```sh
rustup target add x86_64-apple-darwin aarch64-apple-darwin
cargo test --target "$(rustc -vV | sed -n 's/host: //p')"
./scripts/bundle-macos.sh        # target/macos/Airquake.app and a zip of it
```

The bundle is signed ad hoc with a designated requirement that names only its bundle identifier, so the Accessibility permission carries over to the next build. Start the bundle with `open`, not from a shell. Otherwise macOS checks the terminal's permission and not Airquake's.

`scripts/smoke.ps1` drives the real app end to end: it presses hotkeys, records one in the settings window, drags window edges, moves windows between monitors, and checks focus return, dimming, edge peeks and two windows of one program. Copy the exe to a Windows folder and run it there with Airquake closed.
