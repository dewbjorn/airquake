use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use objc2_app_kit::NSWorkspace;
use thiserror::Error;

use crate::config::same_path;
use crate::mac::ax::{AxError, Element};

#[derive(Debug, Error)]
pub enum FindError {
    #[error("could not start {}: {source}", .exe.display())]
    Launch { exe: PathBuf, source: io::Error },
    #[error("could not start {}: {message}", .exe.display())]
    Open { exe: PathBuf, message: String },
    #[error(transparent)]
    Ax(#[from] AxError),
}

pub struct PendingLaunch {
    pub exe: PathBuf,
    pub started: Instant,
}

/// A program in the config is either an app bundle (`/Applications/X.app`) or an executable.
pub fn is_bundle(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

fn matches(exe: &Path, bundle: Option<&Path>, executable: Option<&Path>) -> bool {
    let candidate = if is_bundle(exe) { bundle } else { executable };
    candidate.is_some_and(|path| same_path(path, exe))
}

fn running_pids(exe: &Path) -> Vec<i32> {
    let path_of = |url: Option<objc2::rc::Retained<objc2_foundation::NSURL>>| {
        url.and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string()))
    };
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|app| !app.isTerminated())
        .filter(|app| matches(exe, path_of(app.bundleURL()).as_deref(), path_of(app.executableURL()).as_deref()))
        .map(|app| app.processIdentifier())
        .collect()
}

/// The window to manage: the app's main window, else its focused one, else its first normal window.
fn pick_window(pid: i32) -> Result<Option<Element>, AxError> {
    let app = Element::application(pid);
    if let Some(window) = app.element_attr("AXMainWindow")? {
        return Ok(Some(window));
    }
    if let Some(window) = app.element_attr("AXFocusedWindow")? {
        return Ok(Some(window));
    }
    for window in app.elements_attr("AXWindows")? {
        if window.string_attr("AXSubrole")?.as_deref() == Some("AXStandardWindow") {
            return Ok(Some(window));
        }
    }
    Ok(None)
}

pub fn find_existing(exe: &Path) -> Result<Option<(i32, Element)>, FindError> {
    for pid in running_pids(exe) {
        if let Some(window) = pick_window(pid)? {
            return Ok(Some((pid, window)));
        }
    }
    Ok(None)
}

/// Splits arguments like a shell does for plain words and "double" or 'single' quoted ones.
pub fn split_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut in_word = false;
    for c in args.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            (None, c) => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(current);
    }
    out
}

/// Starts the program. An app that is already running but has no window is asked to reopen,
/// which makes most apps open a new window.
pub fn launch(exe: &Path, args: &str) -> Result<PendingLaunch, FindError> {
    let args = split_args(args);
    if is_bundle(exe) {
        let mut command = Command::new("/usr/bin/open");
        command.arg("-a").arg(exe);
        if !args.is_empty() {
            command.arg("--args").args(&args);
        }
        let output = command.output().map_err(|source| FindError::Launch { exe: exe.to_owned(), source })?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(FindError::Open { exe: exe.to_owned(), message });
        }
    } else {
        let mut child = Command::new(exe)
            .args(&args)
            .current_dir(exe.parent().unwrap_or(Path::new("/")))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|source| FindError::Launch { exe: exe.to_owned(), source })?;
        // reaps the program when it exits, so it does not linger as a zombie
        std::thread::spawn(move || child.wait());
    }
    Ok(PendingLaunch { exe: exe.to_owned(), started: Instant::now() })
}

pub fn poll(pending: &PendingLaunch) -> Result<Option<(i32, Element)>, FindError> {
    find_existing(&pending.exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundles_match_by_bundle_path_and_programs_by_executable() {
        let bundle = Path::new("/Applications/Ghostty.app");
        let inner = Path::new("/Applications/Ghostty.app/Contents/MacOS/ghostty");
        assert!(matches(bundle, Some(bundle), Some(inner)));
        assert!(matches(Path::new("/applications/ghostty.app/"), Some(bundle), Some(inner)));
        assert!(matches(inner, Some(bundle), Some(inner)));
        assert!(!matches(bundle, None, Some(inner)));
        assert!(!matches(Path::new("/Applications/Other.app"), Some(bundle), Some(inner)));
    }

    #[test]
    fn split_args_handles_quotes() {
        assert_eq!(split_args(""), Vec::<String>::new());
        assert_eq!(split_args("  -e  htop "), ["-e", "htop"]);
        assert_eq!(split_args(r#"--title "My Term" -x ''"#), ["--title", "My Term", "-x", ""]);
        assert_eq!(split_args("it's"), ["its"]);
    }

    #[test]
    fn is_bundle_checks_the_extension() {
        assert!(is_bundle(Path::new("/Applications/Safari.app")));
        assert!(!is_bundle(Path::new("/usr/local/bin/alacritty")));
    }
}
