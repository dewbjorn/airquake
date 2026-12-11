#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
mod geometry;
mod hotkey;
mod quake;
mod recorder;
mod settings_ui;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod focus_watch;
#[cfg(windows)]
mod ipc;
#[cfg(windows)]
mod quake_window;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod win;
#[cfg(windows)]
mod window_finder;
#[cfg(windows)]
use win as platform;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac::{app, autostart, ipc, sys as platform};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [] => app::run(app::Startup::OpenSettings).map_err(|e| e.to_string()),
        [flag] if flag == "--background" => app::run(app::Startup::Background).map_err(|e| e.to_string()),
        [flag] if flag == "--settings" => settings_ui::run().map_err(|e| e.to_string()),
        [flag] if flag == recorder::HELPER_ARG => recorder::run_helper(),
        _ => Err(format!("unknown arguments: {}", args.join(" "))),
    };
    if let Err(message) = result {
        platform::error_box("Airquake", &message);
        std::process::exit(1);
    }
}
