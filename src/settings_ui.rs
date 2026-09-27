use std::path::PathBuf;

use eframe::egui;
use thiserror::Error;

use crate::autostart;
use crate::config::{self, AppConfig, Config, ConfigError, FieldError};
use crate::hotkey::{self, Hotkey, Modifiers};
use crate::ipc::{self, IpcError};

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("cannot read the Start with Windows setting: {0}")]
    Registry(#[from] windows::core::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("settings window failed: {0}")]
    Gui(#[from] eframe::Error),
}

pub fn egui_key_name(key: egui::Key) -> Option<String> {
    use egui::Key::*;
    let special = match key {
        Backtick => "Backquote",
        Space => "Space",
        Tab => "Tab",
        Enter => "Enter",
        Escape => "Escape",
        Minus => "Minus",
        Equals => "Equals",
        Comma => "Comma",
        Period => "Period",
        Slash => "Slash",
        Semicolon => "Semicolon",
        Quote => "Quote",
        OpenBracket => "LeftBracket",
        CloseBracket => "RightBracket",
        Backslash => "Backslash",
        Insert => "Insert",
        Delete => "Delete",
        Home => "Home",
        End => "End",
        PageUp => "PageUp",
        PageDown => "PageDown",
        ArrowUp => "Up",
        ArrowDown => "Down",
        ArrowLeft => "Left",
        ArrowRight => "Right",
        _ => "",
    };
    let name = if special.is_empty() { key.name().to_string() } else { special.to_string() };
    hotkey::key_from_name(&name).map(|_| name)
}

fn recorded_hotkey(ctrl: bool, alt: bool, shift: bool, key_name: &str) -> Option<String> {
    let vk = hotkey::key_from_name(key_name)?;
    Some(Hotkey { mods: Modifiers { ctrl, alt, shift, win: false }, vk }.to_string())
}

fn capture_label(ctrl: bool, alt: bool, shift: bool) -> String {
    let held: Vec<&str> = [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")]
        .into_iter()
        .filter_map(|(down, name)| down.then_some(name))
        .collect();
    if held.is_empty() {
        "Press keys... (Esc cancels)".to_string()
    } else {
        format!("{}+... (Esc cancels)", held.join("+"))
    }
}

pub fn run() -> Result<(), SettingsError> {
    let path = config::config_path()?;
    let config = config::read_or_create(&path)?;
    let exe = std::env::current_exe()?;
    let autostart_value = autostart::current(autostart::VALUE_NAME)?;
    let errors = config::validate(&config, config::exe_exists).err().unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("airquake settings")
            .with_inner_size([760.0, 520.0]),
        ..Default::default()
    };
    let app = SettingsApp {
        path,
        config,
        selected: None,
        errors,
        capturing: false,
        status: Status::None,
        exe,
        autostart_value,
    };
    eframe::run_native("airquake settings", options, Box::new(move |_cc| Ok(Box::new(app))))?;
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
    selected: Option<usize>,
    errors: Vec<FieldError>,
    capturing: bool,
    status: Status,
    exe: PathBuf,
    autostart_value: Option<String>,
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.capturing {
            let ctx = ui.ctx().clone();
            self.capture_hotkey(&ctx);
        }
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
    fn capture_hotkey(&mut self, ctx: &egui::Context) {
        let Some(index) = self.selected else {
            self.capturing = false;
            return;
        };
        let pressed = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                _ => None,
            })
        });
        let Some((key, mods)) = pressed else { return };
        self.capturing = false;
        if key == egui::Key::Escape && !mods.any() {
            return;
        }
        let recorded = egui_key_name(key).and_then(|name| recorded_hotkey(mods.ctrl, mods.alt, mods.shift, &name));
        match recorded {
            Some(text) => self.config.apps[index].hotkey = text,
            None => self.status = Status::Error(format!("{key:?} cannot be used in a hotkey")),
        }
    }

    fn app_list(&mut self, ui: &mut egui::Ui) {
        for (index, app) in self.config.apps.iter().enumerate() {
            let flagged = self.errors.iter().any(|e| e.app_index == index);
            let label = if flagged { format!("{} (!)", app.name) } else { app.name.clone() };
            if ui.selectable_label(self.selected == Some(index), label).clicked() {
                self.selected = Some(index);
                self.capturing = false;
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
                }
            }
        });
    }

    fn app_form(&mut self, ui: &mut egui::Ui, index: usize) {
        let errors = self.errors.clone();
        let capturing = self.capturing;
        let mut start_capture = false;
        let app = &mut self.config.apps[index];
        egui::Grid::new("form").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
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

            ui.label("Hotkey");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut app.hotkey);
                    let label = if capturing {
                        let held = ui.input(|input| input.modifiers);
                        capture_label(held.ctrl, held.alt, held.shift)
                    } else {
                        "Record".to_string()
                    };
                    if ui.button(label).clicked() {
                        start_capture = true;
                    }
                });
                ui.small("For Win key combos, type them, e.g. Win+Backquote");
                field_error(ui, &errors, index, "hotkey");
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

            ui.label("");
            ui.checkbox(&mut app.hide_on_focus_loss, "Hide when clicking away");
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
        if start_capture {
            self.capturing = true;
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
        self.status = match ipc::post_reload() {
            Ok(()) => Status::Info("Saved. airquake reloaded the config.".into()),
            Err(IpcError::NotRunning) => Status::Info("Saved. airquake is not running, changes apply when it starts.".into()),
            Err(e) => Status::Error(format!("Saved, but reload failed - {e}")),
        };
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
    use eframe::egui::Key;

    #[test]
    fn letters_digits_and_function_keys() {
        assert_eq!(egui_key_name(Key::A).as_deref(), Some("A"));
        assert_eq!(egui_key_name(Key::Num5).as_deref(), Some("5"));
        assert_eq!(egui_key_name(Key::F12).as_deref(), Some("F12"));
    }

    #[test]
    fn named_keys_map_to_config_names() {
        assert_eq!(egui_key_name(Key::Backtick).as_deref(), Some("Backquote"));
        assert_eq!(egui_key_name(Key::ArrowUp).as_deref(), Some("Up"));
        assert_eq!(egui_key_name(Key::OpenBracket).as_deref(), Some("LeftBracket"));
        assert_eq!(egui_key_name(Key::PageDown).as_deref(), Some("PageDown"));
    }

    #[test]
    fn every_mapped_name_is_a_valid_hotkey_key() {
        for key in [Key::Backtick, Key::Space, Key::Minus, Key::Equals, Key::Slash, Key::Quote, Key::Delete] {
            let name = egui_key_name(key).unwrap();
            assert!(crate::hotkey::key_from_name(&name).is_some(), "{name}");
        }
    }

    #[test]
    fn capture_label_shows_held_modifiers() {
        assert_eq!(capture_label(false, false, false), "Press keys... (Esc cancels)");
        assert_eq!(capture_label(true, true, false), "Ctrl+Alt+... (Esc cancels)");
        assert_eq!(capture_label(false, false, true), "Shift+... (Esc cancels)");
    }

    #[test]
    fn normalize_hotkeys_rewrites_to_canonical_names() {
        let mut app = AppConfig::template();
        app.hotkey = "alt + ctrl + `".into();
        let mut config = Config { apps: vec![app] };
        normalize_hotkeys(&mut config);
        assert_eq!(config.apps[0].hotkey, "Ctrl+Alt+Backquote");
    }

    #[test]
    fn recorded_hotkey_string() {
        assert_eq!(recorded_hotkey(true, true, false, "Backquote"), Some("Ctrl+Alt+Backquote".to_string()));
        assert_eq!(recorded_hotkey(false, false, false, "Nope"), None);
    }
}
