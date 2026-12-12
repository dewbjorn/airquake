# <img src="assets/airquake.png" width="32" alt=""> Airquake

[![Latest release](https://img.shields.io/github/v/release/dewbjorn/airquake)](https://github.com/dewbjorn/airquake/releases/latest)
![Windows 10 and 11](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-blue)

Airquake turns any Windows program into a drop-down window, like the console in Quake. Press a hotkey and the program slides in from the edge of the screen. Press it again and it slides away.

![Alacritty sliding down from the top, then the settings window switching it to slide up from the bottom](assets/demo.gif)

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
- Can dim the rest of the screen while the window is shown.
- Configured in a settings window. Can start with Windows.

It works with ordinary Win32 apps, Windows Terminal and Electron apps.

## Install

1. Download `airquake-*.exe` from the [latest release](https://github.com/dewbjorn/airquake/releases/latest).
2. Run it. The settings window opens.
3. Click **Add** and pick a program. Click **Record** and press the hotkey you want, or type one like `Ctrl+Alt+Backquote`. Then click **Save**.

Airquake runs in the system tray. Run the exe again any time to get back to the settings.

> [!NOTE]
> The exe isn't signed yet, so Windows SmartScreen may warn you the first time you run it.
> Apps running as administrator can't be controlled unless Airquake runs as administrator too.

## Building

Airquake is written in Rust and cross-compiled from WSL with mingw-w64.

```sh
cargo build --release   # target/x86_64-pc-windows-gnu/release/airquake.exe
cargo test              # runs the tests on Windows through WSL interop
```

`scripts/smoke.ps1` drives the real app end to end: it presses hotkeys, records one in the settings window, drags window edges, moves windows between monitors, and checks focus return, dimming, edge peeks and two windows of one program. Copy the exe to a Windows folder and run it there with Airquake closed.

GitHub Actions builds the releases from tags. Bump the version in `Cargo.toml`, run `cargo update -p airquake --offline`, commit it as `Release X.Y.Z`, then push the commit and its tag together with `git push --atomic origin main vX.Y.Z`. The workflow skips the `main` run for release commits, since the tag run tests the same code.
