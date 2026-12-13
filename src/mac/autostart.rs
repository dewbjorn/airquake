//! Start at login through a LaunchAgent in the user's library. It works without a signed app,
//! unlike SMAppService, and starts Airquake in the background at the next login.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::MacError;

pub const VALUE_NAME: &str = "io.github.dewbjorn.airquake";
const BACKGROUND: &str = "--background";

fn agents_dir() -> Result<PathBuf, MacError> {
    let home = std::env::var_os("HOME").ok_or_else(|| MacError::Other("HOME is not set".into()))?;
    Ok(PathBuf::from(home).join("Library/LaunchAgents"))
}

fn plist_path(dir: &Path, label: &str) -> PathBuf {
    dir.join(format!("{label}.plist"))
}

/// What the agent runs, as the settings window shows and compares it.
pub fn run_command(exe: &Path) -> String {
    format!("{} {BACKGROUND}", exe.display())
}

// only Windows had an older form of the command
pub fn is_legacy_command(_command: &str, _exe: &Path) -> bool {
    false
}

/// The command the agent runs now, or None when there is no agent.
pub fn current(label: &str) -> Result<Option<String>, MacError> {
    current_in(&agents_dir()?, label)
}

fn current_in(dir: &Path, label: &str) -> Result<Option<String>, MacError> {
    let path = plist_path(dir, label);
    if !path.exists() {
        return Ok(None);
    }
    let out = Command::new("/usr/bin/plutil").args(["-extract", "ProgramArguments", "json", "-o", "-"]).arg(&path).output()?;
    if !out.status.success() {
        return Err(MacError::Other(format!("{} has no ProgramArguments: {}", path.display(), String::from_utf8_lossy(&out.stderr).trim())));
    }
    let args: Vec<String> = serde_json::from_slice(&out.stdout).map_err(|e| MacError::Other(format!("{}: {e}", path.display())))?;
    Ok(Some(args.join(" ")))
}

pub fn enable(label: &str, command: &str) -> Result<(), MacError> {
    enable_in(&agents_dir()?, label, command)
}

fn enable_in(dir: &Path, label: &str, command: &str) -> Result<(), MacError> {
    let exe = command
        .strip_suffix(&format!(" {BACKGROUND}"))
        .ok_or_else(|| MacError::Other(format!("not an Airquake start command: {command}")))?;
    fs::create_dir_all(dir)?;
    let path = plist_path(dir, label);
    fs::write(&path, plist(label, &[exe, BACKGROUND]))?;
    Ok(())
}

pub fn disable(label: &str) -> Result<(), MacError> {
    disable_in(&agents_dir()?, label)
}

fn disable_in(dir: &Path, label: &str) -> Result<(), MacError> {
    match fs::remove_file(plist_path(dir, label)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn plist(label: &str, args: &[&str]) -> String {
    let args: String = args.iter().map(|a| format!("        <string>{}</string>\n", xml_escape(a))).collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{}</string>
    <key>ProgramArguments</key>
    <array>
{args}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#,
        xml_escape(label)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("airquake-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn enable_then_current_reads_the_command_back() {
        let dir = temp_dir("agents");
        let command = run_command(Path::new("/Applications/Air & Quake.app/Contents/MacOS/airquake"));
        enable_in(&dir, VALUE_NAME, &command).unwrap();
        assert_eq!(current_in(&dir, VALUE_NAME).unwrap().as_deref(), Some(command.as_str()));
        disable_in(&dir, VALUE_NAME).unwrap();
        assert_eq!(current_in(&dir, VALUE_NAME).unwrap(), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn enable_refuses_a_command_it_did_not_make() {
        let dir = temp_dir("agents-refuse");
        assert!(enable_in(&dir, VALUE_NAME, "/bin/sh -c evil").is_err());
        assert!(!plist_path(&dir, VALUE_NAME).exists());
    }
}
