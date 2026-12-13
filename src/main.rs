#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("Airquake runs on Windows and macOS only");

mod config;
mod edge_trigger;
mod geometry;
mod hotkey;
mod placement;
mod settings_theme;
mod settings_ui;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod dim;
#[cfg(windows)]
mod focus_watch;
#[cfg(windows)]
mod ipc;
#[cfg(windows)]
mod quake_window;
#[cfg(windows)]
mod recorder;
#[cfg(windows)]
mod shell_worker;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod win;
#[cfg(windows)]
mod window_finder;

#[cfg(target_os = "macos")]
mod mac;

#[cfg(windows)]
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
        win::error_box("Airquake", &message);
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
fn main() {
    // Finder and launchd add -psn_* on old systems; nothing else is passed to an app bundle
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("-psn_")).collect();
    let result = match args.as_slice() {
        [] => mac::app::run(mac::app::Startup::OpenSettings).map_err(|e| e.to_string()),
        [flag] if flag == "--background" => mac::app::run(mac::app::Startup::Background).map_err(|e| e.to_string()),
        [flag] if flag == "--settings" => settings_ui::run().map_err(|e| e.to_string()),
        _ => Err(format!("unknown arguments: {}", args.join(" "))),
    };
    if let Err(message) = result {
        mac::alert::error_box("Airquake", &message);
        std::process::exit(1);
    }
}
