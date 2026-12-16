//! Finds the window an app entry stands for, and starts the program when it has none.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Instant;

use objc2_app_kit::{NSRunningApplication, NSWorkspace};

use super::ax::Element;
use super::MacError;
use crate::config::same_path;

pub const CANNOT_COMPLETE: i32 = objc2_application_services::AXError::CannotComplete.0;

pub struct PendingLaunch {
    pub exe: PathBuf,
    pub before: HashSet<u32>,
    pub started: Instant,
}

fn url_path(url: Option<objc2::rc::Retained<objc2_foundation::NSURL>>) -> Option<PathBuf> {
    url.and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string()))
}

/// The app bundle, or for a bare program its executable, matches `exe`.
fn is_program(app: &NSRunningApplication, exe: &Path) -> bool {
    [url_path(app.bundleURL()), url_path(app.executableURL())].iter().flatten().any(|p| same_path(p, exe))
}

pub fn pids_of(exe: &Path) -> Vec<i32> {
    NSWorkspace::sharedWorkspace().runningApplications().iter().filter(|a| !a.isTerminated() && is_program(a, exe)).map(|a| a.processIdentifier()).collect()
}

pub struct Candidate {
    pub window: Element,
    pub id: u32,
    pub title: String,
}

/// The standard windows of every running copy of `exe`, minimized ones included.
pub fn candidates(exe: &Path) -> Result<Vec<Candidate>, MacError> {
    let mut found = Vec::new();
    for pid in pids_of(exe) {
        let windows = match Element::application(pid).windows() {
            Ok(windows) => windows,
            // an app that is still starting does not answer yet; the launch timeout covers one that never does
            Err(MacError::Ax { code: CANNOT_COMPLETE, .. }) => continue,
            Err(e) => return Err(e),
        };
        for window in windows {
            if window.is_standard_window()? {
                let id = window.window_id()?;
                let title = window.title()?;
                found.push(Candidate { window, id, title });
            }
        }
    }
    Ok(found)
}

/// An open window of `exe` no other entry manages. With a `title`, only a window whose title
/// contains it, ignoring case, so two entries for one program each find their own window.
pub fn pick_existing<'a>(candidates: &'a [Candidate], title: &str, taken: &[u32]) -> Option<&'a Candidate> {
    let title = title.trim().to_lowercase();
    candidates.iter().filter(|c| !taken.contains(&c.id)).find(|c| title.is_empty() || c.title.to_lowercase().contains(&title))
}

pub fn find_existing(exe: &Path, title: &str, taken: &[u32]) -> Result<Option<Element>, MacError> {
    let all = candidates(exe)?;
    Ok(pick_existing(&all, title, taken).map(|c| c.window.clone()))
}

/// Splits arguments like a shell does for the simple cases: spaces separate, double quotes group.
pub fn split_args(args: &str) -> Result<Vec<String>, MacError> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in args.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    out.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if quoted {
        return Err(MacError::Other(format!("the arguments have an unclosed quote: {args}")));
    }
    if started {
        out.push(current);
    }
    Ok(out)
}

pub fn launch(exe: &Path, args: &str) -> Result<PendingLaunch, MacError> {
    let before = candidates(exe)?.into_iter().map(|c| c.id).collect();
    let args = split_args(args)?;
    let is_bundle = exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"));
    if is_bundle {
        // open asks a running copy for a new window instead of starting a second one
        let status = Command::new("/usr/bin/open").arg("-a").arg(exe).arg("--args").args(&args).status()?;
        if !status.success() {
            return Err(MacError::Other(format!("could not start {} ({status})", exe.display())));
        }
    } else {
        let mut child = Command::new(exe).args(&args).spawn().map_err(|e| MacError::Other(format!("could not start {}: {e}", exe.display())))?;
        thread::spawn(move || child.wait());
    }
    Ok(PendingLaunch { exe: exe.to_owned(), before, started: Instant::now() })
}

/// The first window of the program that was not there before the launch and no entry manages.
pub fn poll(pending: &PendingLaunch, taken: &[u32]) -> Result<Option<Element>, MacError> {
    let all = candidates(&pending.exe)?;
    Ok(all.into_iter().find(|c| !pending.before.contains(&c.id) && !taken.contains(&c.id)).map(|c| c.window))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_args_handles_spaces_and_quotes() {
        assert_eq!(split_args("").unwrap(), Vec::<String>::new());
        assert_eq!(split_args("  -a  b ").unwrap(), ["-a", "b"]);
        assert_eq!(split_args(r#"--dir "/Users/me/My Files" -x"#).unwrap(), ["--dir", "/Users/me/My Files", "-x"]);
        assert_eq!(split_args(r#""""#).unwrap(), [""]);
        assert!(split_args(r#"-a "open"#).is_err());
    }
}
