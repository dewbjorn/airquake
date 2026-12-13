use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use thiserror::Error;

use crate::config::{self, AppConfig, Config, ConfigError, Edge, FieldError, Monitor};
use crate::geometry::Screen;
use crate::hotkey::Hotkey;
use crate::settings_theme::{self as theme, card, hint};
#[cfg(windows)]
use crate::{
    autostart,
    ipc::{self, IpcError},
    recorder::{Outcome, RecordingProcess},
    win,
};
#[cfg(target_os = "macos")]
use crate::mac::{
    autostart,
    ipc::{self, IpcError},
    recorder::{Outcome, RecordingProcess},
    screens as win,
};

#[cfg(windows)]
type PlatformError = windows::core::Error;
#[cfg(target_os = "macos")]
type PlatformError = crate::mac::MacError;

#[cfg(windows)]
const START_AT_LOGIN: &str = "Start with Windows";
#[cfg(target_os = "macos")]
const START_AT_LOGIN: &str = "Start at login";

#[cfg(windows)]
const RECORD_HINT: &str = "Press the keys now, e.g. Ctrl+Alt+`. Esc cancels.";
#[cfg(target_os = "macos")]
const RECORD_HINT: &str = "Press the keys now, e.g. Ctrl+Opt+`. Esc cancels.";

#[cfg(windows)]
const PROGRAM_EXTENSIONS: &[&str] = &["exe"];
#[cfg(target_os = "macos")]
const PROGRAM_EXTENSIONS: &[&str] = &["app"];

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("cannot read the {START_AT_LOGIN} setting: {0}")]
    Registry(#[from] PlatformError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("cannot list the monitors: {0}")]
    Screens(PlatformError),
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
            .with_inner_size([900.0, 800.0])
            .with_min_inner_size([720.0, 480.0]),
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
    eframe::run_native(
        "Airquake settings",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )?;
    Ok(())
}

enum Status {
    None,
    // shown as a toast above Save that fades out, since it needs nothing from the user
    Info(String, Instant),
    Error(String),
}

const TOAST_SHOWN: f32 = 1.8;
const TOAST_FADE: f32 = 0.4;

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
        self.update_recording(ui.ctx(), focused);
        let wait = if self.recording.is_some() { Duration::from_millis(30) } else { Duration::from_secs(1) };
        ui.ctx().request_repaint_after(wait);
        let bar = egui::Frame::new().fill(theme::SIDEBAR).inner_margin(egui::Margin::symmetric(16, 10));
        let bar_top = egui::Panel::bottom("bottom").frame(bar).show(ui, |ui| self.bottom_bar(ui)).response.rect.top();
        let side = egui::Frame::new().fill(theme::SIDEBAR).inner_margin(egui::Margin::same(12));
        egui::Panel::left("apps").resizable(false).exact_size(230.0).frame(side).show(ui, |ui| self.app_list(ui));
        let main = egui::Frame::new().fill(theme::BACKGROUND).inner_margin(egui::Margin::symmetric(20, 16));
        egui::CentralPanel::default().frame(main).show(ui, |ui| match self.selected {
            Some(index) => {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.app_form(ui, index));
            }
            None => {
                ui.centered_and_justified(|ui| {
                    ui.label(egui::RichText::new("Select an app on the left, or add one.").color(theme::MUTED));
                });
            }
        });
        self.toast(ui.ctx(), bar_top);
    }
}

impl SettingsApp {
    fn update_recording(&mut self, ctx: &egui::Context, focused: bool) {
        #[cfg(target_os = "macos")]
        if let Some(recording) = &mut self.recording {
            recording.process.feed(ctx);
        }
        #[cfg(windows)]
        let _ = ctx;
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
                self.status = Status::Info("Loaded changes made to config.json outside this window.".into(), Instant::now());
            }
            Err(e) => self.status = Status::Error(format!("config.json changed but cannot be read - {e}")),
        }
    }

    fn app_list(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("APPS").size(11.5).strong().color(theme::MUTED));
        ui.add_space(2.0);
        for (index, app) in self.config.apps.iter().enumerate() {
            let flagged = self.errors.iter().any(|e| e.app_index == index);
            if app_row(ui, app, self.selected == Some(index), flagged).clicked() {
                self.selected = Some(index);
                self.recording = None;
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("+ Add").clicked() {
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
        ui.horizontal(|ui| {
            let title = if app.name.trim().is_empty() { "New app" } else { app.name.as_str() };
            ui.heading(egui::RichText::new(title).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(&mut app.enabled, "Enabled");
            });
        });
        ui.add_space(4.0);

        card(ui, "Program", |ui| {
            form_grid(ui, "program", |ui| {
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
                        if ui.add(egui::TextEdit::singleline(&mut text).desired_width(250.0)).changed() {
                            app.exe = PathBuf::from(text);
                        }
                        if ui.button("Browse...").clicked() {
                            if let Some(picked) = rfd::FileDialog::new().add_filter("Programs", PROGRAM_EXTENSIONS).pick_file() {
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
                    hint(ui, "Optional. Picks which open window to use, e.g. tmux, when a program has several.");
                    // keeps this hint from reading as part of the hotkey below it
                    ui.add_space(8.0);
                });
                ui.end_row();

                ui.label("Hotkey");
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        match listening {
                            Some(state) => {
                                let mut shown = format!("{}...", state.held.prefix());
                                ui.add_enabled(false, hotkey_field(&mut shown));
                            }
                            None => {
                                ui.add(hotkey_field(&mut app.hotkey));
                            }
                        }
                        let button = if listening.is_some() { theme::secondary_button("Cancel") } else { theme::primary_button("Record") };
                        record_clicked = ui.add(button).clicked();
                    });
                    let text = if listening.is_some() {
                        RECORD_HINT
                    } else {
                        "Click Record and press the keys"
                    };
                    hint(ui, text);
                    field_error(ui, &errors, index, "hotkey");
                });
                ui.end_row();
            });
        });
        ui.add_space(8.0);

        card(ui, "Placement", |ui| {
            form_grid(ui, "placement", |ui| {
                ui.label("Monitor");
                let current = monitors.iter().find(|(m, _)| *m == app.monitor).map_or("", |(_, label)| label.as_str());
                egui::ComboBox::from_id_salt("monitor").selected_text(current).show_ui(ui, |ui| {
                    for (monitor, label) in &monitors {
                        ui.selectable_value(&mut app.monitor, *monitor, label);
                    }
                });
                ui.end_row();

                ui.label("Slide from");
                ui.horizontal(|ui| {
                    for (edge, label) in EDGES {
                        if ui.add(theme::segment(label, app.slide_from == edge)).clicked() {
                            app.slide_from = edge;
                        }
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
            });
        });
        ui.add_space(8.0);

        card(ui, "Behavior", |ui| {
            form_grid(ui, "behavior", |ui| {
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
            });
            ui.add_space(6.0);
            egui::Grid::new("switches").num_columns(2).spacing([28.0, 8.0]).show(ui, |ui| {
                ui.checkbox(&mut app.show_at_edge, "Peek when the mouse rests on the edge");
                if cfg!(windows) {
                    ui.checkbox(&mut app.always_on_top, "Always on top while shown");
                }
                ui.end_row();
                if app.dim_pct > 0 {
                    ui.add_enabled(false, egui::Checkbox::new(&mut false, "Hide when clicking away"))
                        .on_disabled_hover_text("Off while dimming: only a click on the dimmed area hides the window.");
                } else {
                    ui.checkbox(&mut app.hide_on_focus_loss, "Hide when clicking away");
                }
                if cfg!(windows) {
                    ui.checkbox(&mut app.hide_from_taskbar, "Hide from taskbar");
                    ui.end_row();
                    ui.checkbox(&mut app.hide_title_bar, "Hide title bar while shown");
                }
                ui.end_row();
            });
            #[cfg(target_os = "macos")]
            {
                if ui.checkbox(&mut app.smooth_slide, "Smooth slide (needs Screen Recording)").changed() && app.smooth_slide {
                    crate::mac::proxy::can_capture(true);
                }
                if app.smooth_slide {
                    hint(ui, "Slides a picture of the window, so it can leave the screen. Turn on Airquake in System Settings > Privacy & Security > Screen Recording, then restart Airquake.");
                } else {
                    hint(ui, "macOS keeps windows below the menu bar and partly on screen, so the window slides as far as it can and rolls down from the top.");
                }
                hint(ui, "macOS does not let one app keep another app's window on top, out of the Dock, or without its title bar.");
            }
            if app.dim_pct > 0 {
                hint(ui, "While dimming, only a click on the dimmed area hides the window.");
            }
        });
        if record_clicked {
            self.toggle_recording(index);
        }
    }

    fn toast(&self, ctx: &egui::Context, bar_top: f32) {
        let Status::Info(text, at) = &self.status else { return };
        let age = at.elapsed().as_secs_f32();
        if age >= TOAST_SHOWN + TOAST_FADE {
            return;
        }
        let opacity = ((TOAST_SHOWN + TOAST_FADE - age) / TOAST_FADE).min(1.0);
        let above_bar = ctx.content_rect().bottom() - bar_top + 8.0;
        egui::Area::new(egui::Id::new("toast"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -above_bar))
            .show(ctx, |ui| {
                ui.set_opacity(opacity);
                egui::Frame::new()
                    .fill(theme::CARD)
                    .stroke(egui::Stroke::new(1.0, theme::ACCENT))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| ui.label(text.as_str()));
            });
        ctx.request_repaint_after(Duration::from_millis(30));
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        let expected = autostart::run_command(&self.exe);
        ui.horizontal(|ui| {
            let mut enabled = self.autostart_value.as_deref() == Some(expected.as_str());
            if ui.checkbox(&mut enabled, START_AT_LOGIN).changed() {
                self.set_autostart(enabled, &expected);
            }
            if let Some(other) = self.autostart_value.as_deref().filter(|v| *v != expected) {
                ui.colored_label(theme::WARN, format!("{START_AT_LOGIN} points to {other}"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(theme::primary_button("Save").min_size(egui::vec2(96.0, 30.0))).clicked() {
                    self.save();
                }
                match &self.status {
                    Status::Error(text) => {
                        ui.colored_label(theme::ERROR, text);
                    }
                    _ if self.config != self.saved => {
                        ui.colored_label(theme::WARN, "Unsaved changes");
                    }
                    Status::Info(..) | Status::None => {}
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
            Err(e) => self.status = Status::Error(format!("{START_AT_LOGIN} - {e}")),
        }
    }

    fn save(&mut self) {
        if let Err(errors) = config::validate(&self.config, config::exe_exists) {
            self.status = Status::Error(format!("Not saved. Fix {} problem(s) marked in red.", errors.len()));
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
            Ok(()) => Status::Info("Saved. Airquake reloaded the config.".into(), Instant::now()),
            Err(IpcError::NotRunning) => Status::Info("Saved. Airquake is not running, changes apply when it starts.".into(), Instant::now()),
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

fn upgrade_autostart(exe: &std::path::Path) -> Result<Option<String>, PlatformError> {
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
        ui.label(egui::RichText::new(&e.message).small().color(theme::ERROR));
    }
}

fn hotkey_field(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).desired_width(250.0).font(egui::TextStyle::Monospace)
}

fn form_grid(ui: &mut egui::Ui, id: &str, add_rows: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id).num_columns(2).min_col_width(110.0).spacing([16.0, 7.0]).show(ui, add_rows);
}

/// One app in the list: its name over its hotkey. Named after the app alone for screen readers,
/// which is also how the smoke test finds it.
fn app_row(ui: &mut egui::Ui, app: &AppConfig, selected: bool, flagged: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &app.name));
    let painter = ui.painter();
    let fill = if selected {
        theme::SELECTED
    } else if response.hovered() {
        theme::CARD
    } else {
        egui::Color32::TRANSPARENT
    };
    painter.rect_filled(rect, egui::CornerRadius::same(6), fill);
    if selected {
        let bar = egui::Rect::from_min_size(rect.left_top() + egui::vec2(0.0, 8.0), egui::vec2(3.0, rect.height() - 16.0));
        painter.rect_filled(bar, egui::CornerRadius::same(2), theme::ACCENT);
    }
    let left = rect.left() + 14.0;
    let name_color = if app.enabled { theme::TEXT } else { theme::MUTED };
    let name = if app.name.trim().is_empty() { "New app" } else { app.name.as_str() };
    painter.text(egui::pos2(left, rect.top() + 15.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), name_color);
    let hotkey = if app.hotkey.trim().is_empty() { "No hotkey" } else { app.hotkey.as_str() };
    painter.text(egui::pos2(left, rect.top() + 32.0), egui::Align2::LEFT_CENTER, hotkey, egui::FontId::monospace(11.5), theme::MUTED);
    let right = egui::pos2(rect.right() - 12.0, rect.center().y);
    if flagged {
        painter.circle_filled(right, 4.0, theme::ERROR);
    } else if !app.enabled {
        painter.text(right, egui::Align2::RIGHT_CENTER, "Off", egui::FontId::proportional(11.5), theme::MUTED);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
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
        let expected = if cfg!(windows) { "Ctrl+Alt+Backquote" } else { "Ctrl+Opt+Backquote" };
        assert_eq!(config.apps[0].hotkey, expected);
    }
}
