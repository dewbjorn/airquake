use std::collections::HashMap;
use std::env;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crate::geometry::Edge;
use crate::hotkey::Hotkey;

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawMonitor", into = "RawMonitor")]
pub enum Monitor {
    #[default]
    Mouse,
    // the monitor of the window that had focus when the hotkey was pressed
    Active,
    Number(u32),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum RawMonitor {
    Number(u32),
    Text(String),
}

impl TryFrom<RawMonitor> for Monitor {
    type Error = String;

    fn try_from(raw: RawMonitor) -> Result<Monitor, String> {
        match raw {
            RawMonitor::Number(n) if n >= 1 => Ok(Monitor::Number(n)),
            RawMonitor::Text(text) if text == "mouse" => Ok(Monitor::Mouse),
            RawMonitor::Text(text) if text == "active" => Ok(Monitor::Active),
            RawMonitor::Number(n) => Err(format!("monitor {n} does not exist, numbers start at 1")),
            RawMonitor::Text(text) => Err(format!("monitor must be \"mouse\", \"active\" or a number, not \"{text}\"")),
        }
    }
}

impl From<Monitor> for RawMonitor {
    fn from(monitor: Monitor) -> RawMonitor {
        match monitor {
            Monitor::Mouse => RawMonitor::Text("mouse".into()),
            Monitor::Active => RawMonitor::Text("active".into()),
            Monitor::Number(n) => RawMonitor::Number(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    pub name: String,
    pub exe: PathBuf,
    #[serde(default)]
    pub args: String,
    pub hotkey: String,
    pub width_pct: u32,
    pub height_pct: u32,
    pub animation_ms: u32,
    #[serde(default = "yes")]
    pub hide_on_focus_loss: bool,
    #[serde(default = "yes")]
    pub always_on_top: bool,
    #[serde(default = "yes")]
    pub hide_from_taskbar: bool,
    #[serde(default)]
    pub hide_title_bar: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub monitor: Monitor,
    #[serde(default)]
    pub slide_from: Edge,
    #[serde(default)]
    pub dim_pct: u32,
    #[serde(default)]
    pub show_at_edge: bool,
    // macOS only: slide a picture of the window, which needs Screen Recording permission
    #[serde(default)]
    pub smooth_slide: bool,
    // picks among the program's windows when Airquake adopts one that is already open
    #[serde(default)]
    pub title: String,
}

impl AppConfig {
    /// While dimming, only a click on the dimmed area hides the window, so focus moving to a window
    /// on an undimmed monitor leaves it shown.
    pub fn hides_on_focus_loss(&self) -> bool {
        self.hide_on_focus_loss && self.dim_pct == 0
    }

    pub fn template() -> AppConfig {
        AppConfig {
            name: "New app".into(),
            exe: PathBuf::new(),
            args: String::new(),
            hotkey: String::new(),
            width_pct: 100,
            height_pct: 40,
            animation_ms: 150,
            hide_on_focus_loss: true,
            always_on_top: true,
            hide_from_taskbar: true,
            hide_title_bar: false,
            enabled: true,
            monitor: Monitor::Mouse,
            slide_from: Edge::Top,
            dim_pct: 0,
            show_at_edge: false,
            smooth_slide: false,
            title: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub apps: Vec<AppConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub app_index: usize,
    pub field: &'static str,
    pub message: String,
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "apps[{}].{}: {}", self.app_index, self.field, self.message)
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[cfg(windows)]
    #[error("APPDATA is not set, cannot locate the config file")]
    NoAppData,
    #[cfg(target_os = "macos")]
    #[error("HOME is not set, cannot locate the config file")]
    NoHome,
    #[error("cannot read {}: {source}", .path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("{} is not valid config JSON: {source}", .path.display())]
    Parse { path: PathBuf, source: serde_json::Error },
    #[error("{} has problems:\n{}", .path.display(), join_errors(.errors))]
    Invalid { path: PathBuf, errors: Vec<FieldError> },
    #[error("cannot write {}: {source}", .path.display())]
    Write { path: PathBuf, source: io::Error },
    #[error("{} has no enabled app named '{name}'", .path.display())]
    AppMissing { path: PathBuf, name: String },
}

fn join_errors(errors: &[FieldError]) -> String {
    errors.iter().map(FieldError::to_string).collect::<Vec<_>>().join("\n")
}

pub fn config_path() -> Result<PathBuf, ConfigError> {
    if let Some(path) = env::var_os("AIRQUAKE_CONFIG") {
        return Ok(PathBuf::from(path));
    }
    #[cfg(windows)]
    let dir = PathBuf::from(env::var_os("APPDATA").ok_or(ConfigError::NoAppData)?);
    #[cfg(target_os = "macos")]
    let dir = PathBuf::from(env::var_os("HOME").ok_or(ConfigError::NoHome)?).join("Library").join("Application Support");
    Ok(dir.join("airquake").join("config.json"))
}

pub fn parse(text: &str) -> Result<Config, serde_json::Error> {
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))
}

pub fn read(path: &Path) -> Result<Config, ConfigError> {
    let text = fs::read_to_string(path).map_err(|source| ConfigError::Read { path: path.to_owned(), source })?;
    parse(&text).map_err(|source| ConfigError::Parse { path: path.to_owned(), source })
}

pub fn read_or_create(path: &Path) -> Result<Config, ConfigError> {
    match read(path) {
        Err(ConfigError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            let config = Config::default();
            save(path, &config)?;
            Ok(config)
        }
        other => other,
    }
}

pub fn same_name(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Changes the enabled app named `name` in the file, leaving the rest of the file as it is on disk.
pub fn update_app(path: &Path, name: &str, change: impl FnOnce(&mut AppConfig)) -> Result<(), ConfigError> {
    let mut config = read(path)?;
    let app = config
        .apps
        .iter_mut()
        .find(|a| a.enabled && same_name(&a.name, name))
        .ok_or_else(|| ConfigError::AppMissing { path: path.to_owned(), name: name.to_owned() })?;
    change(app);
    save(path, &config)
}

pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let config = read_or_create(path)?;
    validate(&config, exe_exists).map_err(|errors| ConfigError::Invalid { path: path.to_owned(), errors })?;
    Ok(config)
}

pub fn validate(config: &Config, exe_exists: impl Fn(&Path) -> bool) -> Result<(), Vec<FieldError>> {
    let mut errors = Vec::new();
    let mut hotkeys: HashMap<Hotkey, usize> = HashMap::new();
    for (index, app) in config.apps.iter().enumerate() {
        let mut fail = |field: &'static str, message: String| {
            errors.push(FieldError { app_index: index, field, message })
        };
        if app.name.trim().is_empty() {
            fail("name", "name must not be empty".into());
        } else if config.apps[..index].iter().any(|a| same_name(&a.name, &app.name)) {
            // the name is what ties an app to its window and its saved size
            fail("name", format!("another app is already named '{}'", app.name.trim()));
        }
        if app.exe.as_os_str().is_empty() {
            fail("exe", "choose a program".into());
        } else if !exe_exists(&app.exe) {
            fail("exe", format!("program not found: {}", app.exe.display()));
        }
        match Hotkey::parse(&app.hotkey) {
            Ok(hotkey) if app.enabled => match hotkeys.get(&hotkey) {
                Some(&other) => fail("hotkey", format!("same hotkey as '{}'", config.apps[other].name)),
                None => {
                    hotkeys.insert(hotkey, index);
                }
            },
            Ok(_) => {}
            Err(e) => fail("hotkey", e.to_string()),
        }
        if !(10..=100).contains(&app.width_pct) {
            fail("width_pct", "width must be 10-100%".into());
        }
        if !(10..=100).contains(&app.height_pct) {
            fail("height_pct", "height must be 10-100%".into());
        }
        if app.animation_ms > 1000 {
            fail("animation_ms", "slide duration must be 0-1000 ms".into());
        }
        if app.dim_pct > 80 {
            fail("dim_pct", "dim must be 0-80%".into());
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

pub fn save(path: &Path, config: &Config) -> Result<(), ConfigError> {
    let write_err = |source: io::Error| ConfigError::Write { path: path.to_owned(), source };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(write_err)?;
    }
    let text = serde_json::to_string_pretty(config).expect("config always serializes");
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(write_err)?;
    fs::rename(&tmp, path).map_err(write_err)
}

#[cfg(windows)]
pub fn exe_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|m| !m.is_dir()).unwrap_or(false)
}

/// A program on macOS is an app bundle, which is a folder, or an executable file.
#[cfg(target_os = "macos")]
pub fn exe_exists(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => path.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")),
        Ok(_) => true,
        Err(_) => false,
    }
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    normalize(a) == normalize(b)
}

#[cfg(windows)]
fn normalize(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

// the default macOS volume ignores case; a trailing slash on a bundle path is the same bundle
#[cfg(target_os = "macos")]
fn normalize(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches('/').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str, exe: &str, hotkey: &str) -> AppConfig {
        AppConfig {
            name: name.into(),
            exe: PathBuf::from(exe),
            args: String::new(),
            hotkey: hotkey.into(),
            width_pct: 100,
            height_pct: 40,
            animation_ms: 150,
            hide_on_focus_loss: true,
            always_on_top: true,
            hide_from_taskbar: true,
            hide_title_bar: false,
            enabled: true,
            monitor: Monitor::Mouse,
            slide_from: Edge::Top,
            dim_pct: 0,
            show_at_edge: false,
            smooth_slide: false,
            title: String::new(),
        }
    }

    fn all_exist(_: &Path) -> bool {
        true
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("airquake-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    const MINIMAL: &str = r#"{"apps":[{"name":"T","exe":"C:\\t.exe","hotkey":"Ctrl+A","width_pct":50,"height_pct":50,"animation_ms":0}]}"#;

    #[test]
    fn parse_defaults_booleans_to_true_and_args_to_empty() {
        let app = &parse(MINIMAL).unwrap().apps[0];
        assert!(app.hide_on_focus_loss && app.always_on_top && app.hide_from_taskbar);
        assert_eq!(app.args, "");
    }

    #[test]
    fn dimming_turns_off_hiding_on_focus_loss() {
        let on = AppConfig { hide_on_focus_loss: true, ..AppConfig::template() };
        assert!(on.hides_on_focus_loss());
        assert!(!AppConfig { dim_pct: 30, ..on }.hides_on_focus_loss());
    }

    #[test]
    fn parse_defaults_hide_title_bar_to_false() {
        assert!(!parse(MINIMAL).unwrap().apps[0].hide_title_bar);
        assert!(!AppConfig::template().hide_title_bar);
    }

    #[test]
    fn parse_rejects_unknown_field() {
        let text = MINIMAL.replace("width_pct", "widht_pct");
        assert!(parse(&text).unwrap_err().to_string().contains("widht_pct"));
    }

    #[test]
    fn parse_accepts_utf8_bom() {
        let text = format!("\u{feff}{MINIMAL}");
        assert_eq!(parse(&text).unwrap().apps.len(), 1);
    }

    #[test]
    fn validate_accepts_good_config() {
        let config = Config { apps: vec![sample("A", r"C:\a.exe", "Ctrl+A"), sample("B", r"C:\b.exe", "Ctrl+B")] };
        assert_eq!(validate(&config, all_exist), Ok(()));
    }

    #[test]
    fn validate_reports_missing_and_empty_exe() {
        let config = Config { apps: vec![sample("A", r"C:\a.exe", "Ctrl+A"), sample("B", "", "Ctrl+B")] };
        let errors = validate(&config, |_| false).unwrap_err();
        assert_eq!(errors.len(), 2);
        assert_eq!((errors[0].app_index, errors[0].field), (0, "exe"));
        assert!(errors[0].message.contains(r"C:\a.exe"));
        assert_eq!(errors[1].message, "choose a program");
    }

    #[test]
    fn validate_catches_duplicate_hotkey_spelled_differently() {
        let config = Config { apps: vec![sample("A", r"C:\a.exe", "Ctrl+Alt+A"), sample("B", r"C:\b.exe", "alt+ctrl+a")] };
        let errors = validate(&config, all_exist).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!((errors[0].app_index, errors[0].field), (1, "hotkey"));
        assert_eq!(errors[0].message, "same hotkey as 'A'");
    }

    #[test]
    fn validate_allows_one_program_twice() {
        let config = Config { apps: vec![sample("Tmux", r"C:\a.exe", "Ctrl+A"), sample("SSH", "c:/A.EXE", "Ctrl+B")] };
        assert_eq!(validate(&config, all_exist), Ok(()));
    }

    #[test]
    fn validate_catches_duplicate_names() {
        let config = Config { apps: vec![sample("Term", r"C:\a.exe", "Ctrl+A"), sample(" term ", r"C:\b.exe", "Ctrl+B")] };
        let errors = validate(&config, all_exist).unwrap_err();
        assert_eq!((errors[0].app_index, errors[0].field), (1, "name"));
        assert_eq!(errors[0].message, "another app is already named 'term'");
    }

    #[test]
    fn parse_defaults_enabled_to_true() {
        assert!(parse(MINIMAL).unwrap().apps[0].enabled);
        assert!(AppConfig::template().enabled);
    }

    #[test]
    fn parse_defaults_monitor_to_mouse_and_edge_to_top() {
        let app = &parse(MINIMAL).unwrap().apps[0];
        assert_eq!((app.monitor, app.slide_from), (Monitor::Mouse, Edge::Top));
    }

    #[test]
    fn monitor_is_mouse_or_a_number_from_one() {
        let with = |value: &str| parse(&MINIMAL.replace(r#""animation_ms":0"#, &format!(r#""animation_ms":0,"monitor":{value}"#)));
        assert_eq!(with("2").unwrap().apps[0].monitor, Monitor::Number(2));
        assert_eq!(with(r#""mouse""#).unwrap().apps[0].monitor, Monitor::Mouse);
        assert_eq!(with(r#""active""#).unwrap().apps[0].monitor, Monitor::Active);
        assert!(with("0").is_err());
        assert!(with(r#""left""#).is_err());
    }

    #[test]
    fn monitor_and_edge_serialize_as_written_in_config() {
        let mut app = AppConfig::template();
        app.monitor = Monitor::Number(3);
        app.slide_from = Edge::Right;
        let text = serde_json::to_string(&app).unwrap();
        assert!(text.contains(r#""monitor":3"#), "{text}");
        assert!(text.contains(r#""slide_from":"right""#), "{text}");
        assert!(serde_json::to_string(&AppConfig::template()).unwrap().contains(r#""monitor":"mouse""#));
    }

    #[test]
    fn disabled_apps_do_not_conflict() {
        let mut off = sample("B", r"C:\a.exe", "Ctrl+Alt+A");
        off.enabled = false;
        let config = Config { apps: vec![sample("A", r"C:\a.exe", "Ctrl+Alt+A"), off] };
        assert_eq!(validate(&config, all_exist), Ok(()));
    }

    #[test]
    fn disabled_apps_still_need_valid_fields() {
        let mut off = sample("", r"C:\a.exe", "Nope");
        off.enabled = false;
        let errors = validate(&Config { apps: vec![off] }, all_exist).unwrap_err();
        let fields: Vec<&str> = errors.iter().map(|e| e.field).collect();
        assert_eq!(fields, ["name", "hotkey"]);
    }

    #[test]
    fn validate_checks_ranges_name_and_hotkey() {
        let mut app = sample(" ", r"C:\a.exe", "A");
        app.width_pct = 5;
        app.height_pct = 101;
        app.animation_ms = 1001;
        app.dim_pct = 81;
        let errors = validate(&Config { apps: vec![app] }, all_exist).unwrap_err();
        let fields: Vec<&str> = errors.iter().map(|e| e.field).collect();
        assert_eq!(fields, ["name", "hotkey", "width_pct", "height_pct", "animation_ms", "dim_pct"]);
    }

    #[test]
    fn field_error_display() {
        let e = FieldError { app_index: 1, field: "hotkey", message: "bad".into() };
        assert_eq!(e.to_string(), "apps[1].hotkey: bad");
    }

    #[test]
    fn read_or_create_writes_empty_config() {
        let dir = temp_dir("create");
        let path = dir.join("config.json");
        assert_eq!(read_or_create(&path).unwrap(), Config::default());
        assert_eq!(parse(&fs::read_to_string(&path).unwrap()).unwrap(), Config::default());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_then_read_round_trips() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("config.json");
        let config = Config { apps: vec![sample("A", r"C:\a.exe", "Ctrl+A")] };
        save(&path, &config).unwrap();
        assert_eq!(read_or_create(&path).unwrap(), config);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_does_not_create_a_missing_file() {
        let dir = temp_dir("read-missing");
        let path = dir.join("config.json");
        assert!(matches!(read(&path), Err(ConfigError::Read { .. })));
        assert!(!path.exists());
    }

    #[test]
    fn update_app_changes_only_the_enabled_app_with_that_name() {
        let dir = temp_dir("update");
        let path = dir.join("config.json");
        let mut off = sample("Off", r"C:\a.exe", "Ctrl+A");
        off.enabled = false;
        let on = sample("On", r"C:\A.EXE", "Ctrl+B");
        let other = sample("Other", r"C:\a.exe", "Ctrl+C");
        save(&path, &Config { apps: vec![off.clone(), on.clone(), other.clone()] }).unwrap();
        update_app(&path, "on", |app| app.monitor = Monitor::Number(2)).unwrap();
        let after = read(&path).unwrap();
        assert_eq!(after.apps[0], off);
        assert_eq!(after.apps[1], AppConfig { monitor: Monitor::Number(2), ..on });
        assert_eq!(after.apps[2], other);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn update_app_fails_when_the_app_is_gone() {
        let dir = temp_dir("update-missing");
        let path = dir.join("config.json");
        save(&path, &Config { apps: vec![sample("B", r"C:\b.exe", "Ctrl+B")] }).unwrap();
        let result = update_app(&path, "A", |app| app.height_pct = 80);
        assert!(matches!(result, Err(ConfigError::AppMissing { .. })));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn load_rejects_invalid_config() {
        let dir = temp_dir("invalid");
        let path = dir.join("config.json");
        save(&path, &Config { apps: vec![sample("A", r"C:\does-not-exist.exe", "Ctrl+A")] }).unwrap();
        assert!(matches!(load(&path), Err(ConfigError::Invalid { .. })));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn exe_exists_checks_files_only() {
        let dir = temp_dir("exists");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("x.exe");
        fs::write(&file, b"").unwrap();
        assert!(exe_exists(&file));
        assert!(!exe_exists(&dir));
        assert!(!exe_exists(&dir.join("missing.exe")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn exe_exists_accepts_files_and_app_bundles_only() {
        let dir = temp_dir("exists");
        fs::create_dir_all(dir.join("X.app")).unwrap();
        fs::write(dir.join("tool"), b"").unwrap();
        assert!(exe_exists(&dir.join("tool")));
        assert!(exe_exists(&dir.join("X.app")));
        assert!(!exe_exists(&dir));
        assert!(!exe_exists(&dir.join("missing")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn same_path_ignores_case_and_a_trailing_slash() {
        assert!(same_path(Path::new("/Applications/Ghostty.app/"), Path::new("/applications/ghostty.app")));
        assert!(!same_path(Path::new("/Applications/A.app"), Path::new("/Applications/B.app")));
    }

    #[cfg(windows)]
    #[test]
    fn exe_exists_accepts_app_execution_alias() {
        let Some(local) = std::env::var_os("LOCALAPPDATA") else { return };
        let alias = PathBuf::from(local).join(r"Microsoft\WindowsApps\wt.exe");
        if fs::symlink_metadata(&alias).is_err() {
            return;
        }
        assert!(exe_exists(&alias));
    }

    #[cfg(windows)]
    #[test]
    fn same_path_ignores_case_and_slashes() {
        assert!(same_path(Path::new(r"C:\Apps\X.exe"), Path::new("c:/apps/x.EXE")));
        assert!(!same_path(Path::new(r"C:\Apps\X.exe"), Path::new(r"C:\Apps\Y.exe")));
    }
}
