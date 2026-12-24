#![windows_subsystem = "windows"]

mod app;
mod autostart;
mod config;
mod dim;
mod edge_trigger;
mod focus_watch;
mod geometry;
mod hotkey;
mod http;
mod ipc;
mod quake_window;
mod recorder;
mod settings_theme;
mod settings_ui;
mod shell_worker;
mod tray;
mod update;
mod win;
mod window_finder;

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
