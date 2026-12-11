use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

pub const VALUE_NAME: &str = "airquake";
pub const LABEL: &str = "Start at login";

#[derive(Debug, Error)]
pub enum AutostartError {
    #[error("HOME is not set")]
    NoHome,
    #[error("cannot access {}: {source}", .path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{} is not a launch agent Airquake wrote", .0.display())]
    Unexpected(PathBuf),
}

pub type Error = AutostartError;

fn agents_dir() -> Result<PathBuf, AutostartError> {
    let home = std::env::var_os("HOME").ok_or(AutostartError::NoHome)?;
    Ok(PathBuf::from(home).join("Library/LaunchAgents"))
}

fn agent_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.plist"))
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub fn run_command(exe: &Path) -> String {
    format!("{} --background", shell_quote(&exe.to_string_lossy()))
}

/// Only Windows ever wrote the old command.
pub fn is_legacy_command(_command: &str, _exe: &Path) -> bool {
    false
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

// launchd runs the command through the shell, so the plist holds the same text the settings
// window compares against
fn plist(label: &str, command: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{}</string>
	<key>ProgramArguments</key>
	<array>
		<string>/bin/sh</string>
		<string>-c</string>
		<string>{}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
"#,
        escape(label),
        escape(command)
    )
}

fn command_of(plist: &str) -> Option<String> {
    let args = plist.split("<key>ProgramArguments</key>").nth(1)?;
    let array = args.split("</array>").next()?;
    let strings: Vec<&str> = array.split("<string>").skip(1).filter_map(|s| s.split("</string>").next()).collect();
    match strings.as_slice() {
        ["/bin/sh", "-c", command] => Some(unescape(command)),
        _ => None,
    }
}

pub fn current(value_name: &str) -> Result<Option<String>, AutostartError> {
    current_in(&agents_dir()?, value_name)
}

pub fn enable(value_name: &str, command: &str) -> Result<(), AutostartError> {
    enable_in(&agents_dir()?, value_name, command)
}

pub fn disable(value_name: &str) -> Result<(), AutostartError> {
    disable_in(&agents_dir()?, value_name)
}

fn current_in(dir: &Path, value_name: &str) -> Result<Option<String>, AutostartError> {
    let path = agent_path(dir, value_name);
    match fs::read_to_string(&path) {
        Ok(text) => command_of(&text).map(Some).ok_or(AutostartError::Unexpected(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(AutostartError::Io { path, source }),
    }
}

fn enable_in(dir: &Path, value_name: &str, command: &str) -> Result<(), AutostartError> {
    let path = agent_path(dir, value_name);
    let io_err = |source| AutostartError::Io { path: path.clone(), source };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err)?;
    }
    fs::write(&path, plist(value_name, command)).map_err(io_err)
}

fn disable_in(dir: &Path, value_name: &str) -> Result<(), AutostartError> {
    let path = agent_path(dir, value_name);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(AutostartError::Io { path, source: e }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_command_quotes_for_the_shell() {
        assert_eq!(
            run_command(Path::new("/Applications/Air quake.app/Contents/MacOS/airquake")),
            "'/Applications/Air quake.app/Contents/MacOS/airquake' --background"
        );
        assert_eq!(run_command(Path::new("/tmp/it's")), r"'/tmp/it'\''s' --background");
    }

    #[test]
    fn plist_command_round_trips() {
        let command = "'/a & <b>/airquake' --background";
        assert_eq!(command_of(&plist("airquake", command)).as_deref(), Some(command));
    }

    #[test]
    fn foreign_plists_are_not_read_as_ours() {
        assert_eq!(command_of("<plist><dict></dict></plist>"), None);
    }

    #[test]
    fn launch_agent_round_trip() {
        // a temporary folder, since a new plist in ~/Library/LaunchAgents makes macOS announce a login item
        let dir = std::env::temp_dir().join(format!("airquake-test-{}-agents", std::process::id()));
        let command = "'/nonexistent/airquake-test' --background";
        assert_eq!(current_in(&dir, "airquake").unwrap(), None);
        enable_in(&dir, "airquake", command).unwrap();
        let read_back = current_in(&dir, "airquake");
        disable_in(&dir, "airquake").unwrap();
        assert_eq!(read_back.unwrap().as_deref(), Some(command));
        assert_eq!(current_in(&dir, "airquake").unwrap(), None);
        disable_in(&dir, "airquake").unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }
}
