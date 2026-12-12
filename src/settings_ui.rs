use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use eframe::egui;
use thiserror::Error;

use crate::autostart;
use crate::config::{self, AppConfig, Config, ConfigError, Edge, FieldError, Monitor};
use crate::geometry::Screen;
use crate::hotkey::Hotkey;
use crate::ipc::{self, IpcError};
use crate::recorder::{Outcome, RecordingProcess};
use crate::win;

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("cannot read the Start with Windows setting: {0}")]
    Registry(#[from] windows::core::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("cannot list the monitors: {0}")]
    Screens(windows::core::Error),
    #[error("cannot record keys: {0}")]
    Record(String),
    #[error("the built-in window icon is broken: {0}")]
    Icon(String),
    #[error("settings window failed: {0}")]
    Gui(#[from] eframe::Error),
}

fn monitor_options(screens: &[Screen], current: Monitor) -> Vec<(Monitor, String)> {
    let mut options = vec![
        (Monitor::Mouse, "Monitor under the mouse".to_string()),
        (Monitor::Active, "Monitor of the active window".to_string()),
    ];
    for s in screens {
        let primary = if s.primary { " (primary)" } else { "" };
        let m = s.monitor;
        let label = format!("{} - {}x{} at {},{}{primary}", s.number, m.width, m.height, m.left, m.top);
        options.push((Monitor::Number(s.number), label));
    }
    if let Monitor::Number(n) = current {
        if !screens.iter().any(|s| s.number == n) {
            options.push((current, format!("{n} (not connected)")));
        }
    }
    options
}

fn window_icon() -> Result<egui::IconData, SettingsError> {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/airquake.png")).map_err(|e| SettingsError::Icon(e.to_string()))
}

const EDGES: [(Edge, &str); 4] =
    [(Edge::Top, "Top"), (Edge::Bottom, "Bottom"), (Edge::Left, "Left"), (Edge::Right, "Right")];

pub fn run() -> Result<(), SettingsError> {
    let path = config::config_path()?;
    let config = config::read_or_create(&path)?;
    let stamp = modified(&path)?;
    let exe = std::env::current_exe()?;
    let autostart_value = upgrade_autostart(&exe)?;
    let errors = config::validate(&config, config::exe_exists).err().unwrap_or_default();
    let screens = win::screens().map_err(SettingsError::Screens)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Airquake settings")
            .with_icon(window_icon()?)
            .with_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    let app = SettingsApp {
        path,
        saved: config.clone(),
        stamp,
        config,
        selected: None,
        errors,
        status: Status::None,
        exe,
        autostart_value,
        screens,
        recording: None,
    };
    eframe::run_native("Airquake settings", options, Box::new(move |_cc| Ok(Box::new(app))))?;
    Ok(())
}

enum Status {
    None,
    Info(String),
    Error(String),
}

struct SettingsApp {
    path: PathBuf,
    config: Config,
    // the file as last read or written, to tell unsaved edits from changes Airquake made
    saved: Config,
    stamp: Option<SystemTime>,
    selected: Option<usize>,
    errors: Vec<FieldError>,
    status: Status,
    exe: PathBuf,
    autostart_value: Option<String>,
    screens: Vec<Screen>,
    recording: Option<Recording>,
}

struct Recording {
    index: usize,
    process: RecordingProcess,
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pick_up_external_changes();
        let focused = ui.ctx().input(|i| i.viewport().focused) != Some(false);
        self.update_recording(focused);
        let wait = if self.recording.is_some() { Duration::from_millis(30) } else { Duration::from_secs(1) };
        ui.ctx().request_repaint_after(wait);
        egui::Panel::bottom("bottom").show(ui, |ui| self.bottom_bar(ui));
        egui::Panel::left("apps").resizable(false).default_size(200.0).show(ui, |ui| self.app_list(ui));
        egui::CentralPanel::default().show(ui, |ui| match self.selected {
            Some(index) => self.app_form(ui, index),
            None => {
                ui.label("Select an app or click Add.");
            }
        });
    }
}

impl SettingsApp {
    fn update_recording(&mut self, focused: bool) {
        let Some(recording) = &self.recording else { return };
        let state = match recording.process.state() {
            Ok(state) => state,
            Err(message) => {
                self.status = Status::Error(SettingsError::Record(message).to_string());
                self.recording = None;
                return;
            }
        };
        if state.outcome.is_none() && !focused {
            self.recording = None;
            return;
        }
        if let Some(Outcome::Recorded(hotkey)) = state.outcome {
            if let Some(app) = self.config.apps.get_mut(recording.index) {
                app.hotkey = hotkey.to_string();
            }
        }
        if state.finished {
            self.recording = None;
        }
    }

    fn toggle_recording(&mut self, index: usize) {
        if self.recording.take().is_some() {
            return;
        }
        match RecordingProcess::start() {
            Ok(process) => self.recording = Some(Recording { index, process }),
            Err(e) => self.status = Status::Error(SettingsError::Record(e.to_string()).to_string()),
        }
    }

    fn pick_up_external_changes(&mut self) {
        let stamp = match modified(&self.path) {
            Ok(stamp) => stamp,
            Err(e) => {
                self.status = Status::Error(format!("cannot check {} for changes: {e}", self.path.display()));
                return;
            }
        };
        if stamp == self.stamp || stamp.is_none() {
            return;
        }
        self.stamp = stamp;
        match config::read(&self.path) {
            Ok(disk) => {
                if self.config == self.saved {
                    self.errors.clear();
                }
                self.config = merge_external(&self.config, &self.saved, &disk);
                self.saved = disk;
                if self.selected.is_some_and(|i| i >= self.config.apps.len()) {
                    self.selected = None;
                }
                self.status = Status::Info("Loaded changes made to config.json outside this window.".into());
            }
            Err(e) => self.status = Status::Error(format!("config.json changed but cannot be read - {e}")),
        }
    }

    fn app_list(&mut self, ui: &mut egui::Ui) {
        for (index, app) in self.config.apps.iter().enumerate() {
            let flagged = self.errors.iter().any(|e| e.app_index == index);
            let off = if app.enabled { "" } else { " (off)" };
            let flag = if flagged { " (!)" } else { "" };
            let label = format!("{}{off}{flag}", app.name);
            if ui.selectable_label(self.selected == Some(index), label).clicked() {
                self.selected = Some(index);
                self.recording = None;
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Add").clicked() {
                self.config.apps.push(AppConfig::template());
                self.selected = Some(self.config.apps.len() - 1);
            }
            if ui.add_enabled(self.selected.is_some(), egui::Button::new("Remove")).clicked() {
                if let Some(index) = self.selected.take() {
                    self.config.apps.remove(index);
                    self.errors.clear();
                    self.recording = None;
                }
            }
        });
    }

    fn app_form(&mut self, ui: &mut egui::Ui, index: usize) {
        let errors = self.errors.clone();
        let monitors = monitor_options(&self.screens, self.config.apps[index].monitor);
        let listening = self.recording.as_ref().filter(|r| r.index == index).and_then(|r| r.process.state().ok()).filter(|s| s.outcome.is_none());
        let mut record_clicked = false;
        let app = &mut self.config.apps[index];
        egui::Grid::new("form").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("");
            ui.checkbox(&mut app.enabled, "Enabled");
            ui.end_row();

            ui.label("Name");
            ui.vertical(|ui| {
                ui.text_edit_singleline(&mut app.name);
                field_error(ui, &errors, index, "name");
            });
            ui.end_row();

            ui.label("Program");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    let mut text = app.exe.display().to_string();
                    if ui.text_edit_singleline(&mut text).changed() {
                        app.exe = PathBuf::from(text);
                    }
                    if ui.button("Browse...").clicked() {
                        if let Some(picked) = rfd::FileDialog::new().add_filter("Programs", &["exe"]).pick_file() {
                            app.exe = picked;
                        }
                    }
                });
                field_error(ui, &errors, index, "exe");
            });
            ui.end_row();

            ui.label("Arguments");
            ui.text_edit_singleline(&mut app.args);
            ui.end_row();

            ui.label("Window title");
            ui.vertical(|ui| {
                ui.text_edit_singleline(&mut app.title);
                ui.small("Optional. Picks which open window to use, e.g. tmux, when a program has several");
            });
            ui.end_row();

            ui.label("Hotkey");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    match listening {
                        Some(state) => {
                            let mut shown = format!("{}...", state.held.prefix());
                            ui.add_enabled(false, egui::TextEdit::singleline(&mut shown));
                        }
                        None => {
                            ui.text_edit_singleline(&mut app.hotkey);
                        }
                    }
                    let label = if listening.is_some() { "Cancel" } else { "Record" };
                    record_clicked = ui.button(label).clicked();
                });
                let hint = if listening.is_some() {
                    "Press the keys now, e.g. Ctrl+Alt+`. Esc cancels."
                } else {
                    "Click Record and press the keys, or type them, e.g. Ctrl+Alt+Backquote"
                };
                ui.small(hint);
                field_error(ui, &errors, index, "hotkey");
            });
            ui.end_row();

            ui.label("Monitor");
            let current = monitors.iter().find(|(m, _)| *m == app.monitor).map_or("", |(_, label)| label.as_str());
            egui::ComboBox::from_id_salt("monitor").selected_text(current).show_ui(ui, |ui| {
                for (monitor, label) in &monitors {
                    ui.selectable_value(&mut app.monitor, *monitor, label);
                }
            });
            ui.end_row();

            ui.label("Slide from");
            let current = EDGES.iter().find(|(e, _)| *e == app.slide_from).map_or("", |(_, label)| *label);
            egui::ComboBox::from_id_salt("slide_from").selected_text(current).show_ui(ui, |ui| {
                for (edge, label) in EDGES {
                    ui.selectable_value(&mut app.slide_from, edge, label);
                }
            });
            ui.end_row();

            ui.label("Width");
            ui.vertical(|ui| {
                ui.add(egui::Slider::new(&mut app.width_pct, 10..=100).suffix("%"));
                field_error(ui, &errors, index, "width_pct");
            });
            ui.end_row();

            ui.label("Height");
            ui.vertical(|ui| {
                ui.add(egui::Slider::new(&mut app.height_pct, 10..=100).suffix("%"));
                field_error(ui, &errors, index, "height_pct");
            });
            ui.end_row();

            ui.label("Slide duration");
            ui.vertical(|ui| {
                ui.add(egui::Slider::new(&mut app.animation_ms, 0..=1000).suffix(" ms"));
                field_error(ui, &errors, index, "animation_ms");
            });
            ui.end_row();

            ui.label("Dim behind");
            ui.vertical(|ui| {
                ui.add(egui::Slider::new(&mut app.dim_pct, 0..=80).suffix("%"));
                field_error(ui, &errors, index, "dim_pct");
            });
            ui.end_row();

            ui.label("");
            ui.checkbox(&mut app.show_at_edge, "Peek when the mouse rests on the edge");
            ui.end_row();

            ui.label("");
            if app.dim_pct > 0 {
                ui.horizontal(|ui| {
                    ui.add_enabled(false, egui::Checkbox::new(&mut true, "Hide when clicking away"));
                    ui.small("Always on while dimming");
                });
            } else {
                ui.checkbox(&mut app.hide_on_focus_loss, "Hide when clicking away");
            }
            ui.end_row();

            ui.label("");
            ui.checkbox(&mut app.always_on_top, "Always on top while shown");
            ui.end_row();

            ui.label("");
            ui.checkbox(&mut app.hide_from_taskbar, "Hide from taskbar");
            ui.end_row();

            ui.label("");
            ui.checkbox(&mut app.hide_title_bar, "Hide title bar while shown");
            ui.end_row();
        });
        if record_clicked {
            self.toggle_recording(index);
        }
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let expected = autostart::run_command(&self.exe);
            let mut enabled = self.autostart_value.as_deref() == Some(expected.as_str());
            if ui.checkbox(&mut enabled, "Start with Windows").changed() {
                self.set_autostart(enabled, &expected);
            }
            if let Some(other) = self.autostart_value.as_deref().filter(|v| *v != expected) {
                ui.colored_label(ui.visuals().warn_fg_color, format!("Start with Windows points to {other}"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Save").clicked() {
                    self.save();
                }
                match &self.status {
                    Status::None => {}
                    Status::Info(text) => {
                        ui.label(text);
                    }
                    Status::Error(text) => {
                        ui.colored_label(ui.visuals().error_fg_color, text);
                    }
                }
            });
        });
    }

    fn set_autostart(&mut self, enabled: bool, command: &str) {
        let changed = if enabled {
            autostart::enable(autostart::VALUE_NAME, command)
        } else {
            autostart::disable(autostart::VALUE_NAME)
        };
        match changed.and_then(|()| autostart::current(autostart::VALUE_NAME)) {
            Ok(value) => self.autostart_value = value,
            Err(e) => self.status = Status::Error(format!("Start with Windows - {e}")),
        }
    }

    fn save(&mut self) {
        if let Err(errors) = config::validate(&self.config, config::exe_exists) {
            self.status = Status::Error(format!("Not saved. Fix {} problem(s) marked (!).", errors.len()));
            self.errors = errors;
            return;
        }
        self.errors.clear();
        normalize_hotkeys(&mut self.config);
        if let Err(e) = config::save(&self.path, &self.config) {
            self.status = Status::Error(e.to_string());
            return;
        }
        self.saved = self.config.clone();
        match modified(&self.path) {
            Ok(stamp) => self.stamp = stamp,
            Err(e) => {
                self.status = Status::Error(format!("Saved, but cannot check {} for changes: {e}", self.path.display()));
                return;
            }
        }
        self.status = match ipc::post_reload() {
            Ok(()) => Status::Info("Saved. Airquake reloaded the config.".into()),
            Err(IpcError::NotRunning) => Status::Info("Saved. Airquake is not running, changes apply when it starts.".into()),
            Err(e) => Status::Error(format!("Saved, but reload failed - {e}")),
        };
    }
}

fn modified(path: &Path) -> io::Result<Option<SystemTime>> {
    match fs::metadata(path) {
        Ok(meta) => meta.modified().map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// `disk` is the file now, `base` the file when `local` was loaded from it. Without unsaved
/// edits the file wins. With them, an app takes the disk value of each field Airquake writes
/// itself (monitor and size), unless that field was edited here too.
fn merge_external(local: &Config, base: &Config, disk: &Config) -> Config {
    if local == base {
        return disk.clone();
    }
    let by_name = |config: &Config, name: &str| config.apps.iter().find(|a| config::same_name(&a.name, name)).cloned();
    // an unsaved rename still finds its app through the program, as long as no other app uses it
    let by_program = |config: &Config, exe: &Path| {
        let mut matches = config.apps.iter().filter(|a| config::same_path(&a.exe, exe));
        match (matches.next(), matches.next()) {
            (Some(only), None) => Some(only.clone()),
            _ => None,
        }
    };
    let mut merged = local.clone();
    for app in &mut merged.apps {
        let Some(before) = by_name(base, &app.name).or_else(|| by_program(base, &app.exe)) else { continue };
        let Some(after) = by_name(disk, &before.name) else { continue };
        if app.monitor == before.monitor {
            app.monitor = after.monitor;
        }
        if app.width_pct == before.width_pct {
            app.width_pct = after.width_pct;
        }
        if app.height_pct == before.height_pct {
            app.height_pct = after.height_pct;
        }
    }
    merged
}

fn upgrade_autostart(exe: &std::path::Path) -> windows::core::Result<Option<String>> {
    let value = autostart::current(autostart::VALUE_NAME)?;
    match value {
        Some(command) if autostart::is_legacy_command(&command, exe) => {
            autostart::enable(autostart::VALUE_NAME, &autostart::run_command(exe))?;
            autostart::current(autostart::VALUE_NAME)
        }
        other => Ok(other),
    }
}

fn normalize_hotkeys(config: &mut Config) {
    for app in &mut config.apps {
        app.hotkey = Hotkey::parse(&app.hotkey).expect("validate() checked every hotkey").to_string();
    }
}

fn field_error(ui: &mut egui::Ui, errors: &[FieldError], index: usize, field: &str) {
    for e in errors.iter().filter(|e| e.app_index == index && e.field == field) {
        ui.colored_label(ui.visuals().error_fg_color, &e.message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;

    fn screen(number: u32, left: i32, primary: bool) -> Screen {
        let monitor = Rect { left, top: 0, width: 2560, height: 1440 };
        Screen { number, monitor, work: monitor, primary }
    }

    #[test]
    fn monitor_options_list_mouse_active_then_each_screen() {
        let screens = [screen(1, 0, true), screen(2, 2560, false)];
        let options = monitor_options(&screens, Monitor::Mouse);
        let labels: Vec<&str> = options.iter().map(|(_, label)| label.as_str()).collect();
        assert_eq!(
            labels,
            ["Monitor under the mouse", "Monitor of the active window", "1 - 2560x1440 at 0,0 (primary)", "2 - 2560x1440 at 2560,0"]
        );
        assert_eq!(options[3].0, Monitor::Number(2));
    }

    #[test]
    fn monitor_options_keep_a_disconnected_choice() {
        let options = monitor_options(&[screen(1, 0, true)], Monitor::Number(3));
        assert_eq!(options.last().unwrap(), &(Monitor::Number(3), "3 (not connected)".to_string()));
    }

    #[test]
    fn window_icon_decodes() {
        let icon = window_icon().unwrap();
        assert_eq!((icon.width, icon.height), (256, 256));
    }

    fn app(name: &str, exe: &str) -> AppConfig {
        AppConfig { name: name.into(), exe: PathBuf::from(exe), ..AppConfig::template() }
    }

    #[test]
    fn merge_without_unsaved_edits_takes_the_file() {
        let base = Config { apps: vec![app("A", r"C:\a.exe")] };
        let disk = Config { apps: vec![app("Renamed", r"C:\a.exe"), app("B", r"C:\b.exe")] };
        assert_eq!(merge_external(&base, &base, &disk), disk);
    }

    #[test]
    fn merge_keeps_unsaved_edits_and_takes_size_and_monitor_from_the_file() {
        let base = Config { apps: vec![app("A", r"C:\a.exe"), app("B", r"C:\b.exe")] };
        let mut local = base.clone();
        local.apps[0].name = "Edited".into();
        local.apps[1].width_pct = 70;
        let mut disk = base.clone();
        disk.apps[0].height_pct = 80;
        disk.apps[0].monitor = Monitor::Number(2);
        disk.apps[1].width_pct = 90;
        let merged = merge_external(&local, &base, &disk);
        assert_eq!(merged.apps[0], AppConfig { height_pct: 80, monitor: Monitor::Number(2), ..local.apps[0].clone() });
        assert_eq!(merged.apps[1].width_pct, 70);
    }

    #[test]
    fn merge_tells_apart_two_entries_for_one_program() {
        let base = Config { apps: vec![app("Tmux", r"C:\term.exe"), app("SSH", r"C:\term.exe")] };
        let mut local = base.clone();
        local.apps[0].hotkey = "Ctrl+T".into();
        let mut disk = base.clone();
        disk.apps[1].height_pct = 75;
        let merged = merge_external(&local, &base, &disk);
        assert_eq!(merged.apps[0].height_pct, base.apps[0].height_pct);
        assert_eq!(merged.apps[1].height_pct, 75);
    }

    #[test]
    fn merge_matches_apps_by_program_not_position() {
        let base = Config { apps: vec![app("A", r"C:\a.exe"), app("B", r"C:\b.exe")] };
        let local = Config { apps: vec![app("B", r"C:\b.exe")] };
        let mut disk = base.clone();
        disk.apps[1].height_pct = 75;
        assert_eq!(merge_external(&local, &base, &disk).apps[0].height_pct, 75);
    }

    #[test]
    fn modified_is_none_for_a_missing_file() {
        let path = std::env::temp_dir().join(format!("airquake-test-{}-no-such-config.json", std::process::id()));
        assert_eq!(modified(&path).unwrap(), None);
    }

    #[test]
    fn normalize_hotkeys_rewrites_to_canonical_names() {
        let mut app = AppConfig::template();
        app.hotkey = "alt + ctrl + `".into();
        let mut config = Config { apps: vec![app] };
        normalize_hotkeys(&mut config);
        assert_eq!(config.apps[0].hotkey, "Ctrl+Alt+Backquote");
    }
}
