<p align="center">
  <img src="assets/airquake.png" width="128" alt="Airquake logo">
</p>

<h1 align="center">Airquake</h1>

<p align="center">
  <b>Any Windows app, one hotkey away.</b><br>
  Press a key and the app slides in from the edge of your screen. Press it again and it slides away.
</p>

<p align="center">
  <a href="https://github.com/dewbjorn/airquake/releases/latest"><img src="https://img.shields.io/github/v/release/dewbjorn/airquake?style=for-the-badge&color=7c3aed" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078d4?style=for-the-badge&logo=windows" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/Rust-stable-dea584?style=for-the-badge&logo=rust" alt="Rust">
</p>

Quake had a console that dropped down from the top of the screen at the press of a key. Airquake does that for any program: a terminal, your notes, a chat app, a music player.

## What it does

- 🎯 Each app gets its own hotkey. If the app isn't running, Airquake launches it first.
- 🪂 Apps slide in from the top, bottom, left or right edge, with a short ease-out animation.
- 🖥️ An app shows on the monitor you pick, or on whichever one your mouse is on.
- 📐 Drag the window bigger or move it to another monitor, and Airquake keeps it that way.
- 🙈 An app can hide when you click elsewhere, stay on top, stay out of the taskbar, and drop its title bar.
- ⚙️ You set everything up in a settings window, not a config file. Airquake can also start with Windows.

It works with ordinary Win32 apps, Windows Terminal and Electron apps.

## Get it

1. Download `airquake-*.exe` from the [latest release](https://github.com/dewbjorn/airquake/releases/latest).
2. Run it. The settings window opens.
3. Click **Add**, pick a program, type a hotkey like `Ctrl+Alt+Backquote` and click **Save**.

Airquake runs in the system tray. Run the exe again any time to get back to the settings.

> [!NOTE]
> The exe isn't signed yet, so Windows SmartScreen may warn you the first time you run it.
> Apps running as administrator can't be controlled unless Airquake runs as administrator too.

## Build it yourself

Airquake is written in Rust and cross-compiled from WSL with mingw-w64.

```sh
cargo build --release   # target/x86_64-pc-windows-gnu/release/airquake.exe
cargo test              # runs the tests on Windows through WSL interop
```

`scripts/smoke.ps1` drives the real app end to end: it presses hotkeys, drags window edges and moves windows between monitors. Copy the exe to a Windows folder and run it there with Airquake closed.

GitHub Actions builds the releases. Push a tag that matches the version in `Cargo.toml`, like `v0.1.0`.
