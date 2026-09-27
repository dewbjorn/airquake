use std::collections::HashSet;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Instant;

use thiserror::Error;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::config::same_path;
use crate::win;

#[derive(Debug, Error)]
pub enum FindError {
    #[error("could not start {}: {source}", .exe.display())]
    Launch { exe: PathBuf, source: windows::core::Error },
    #[error(transparent)]
    Win(#[from] windows::core::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub hwnd: isize,
    pub pid: u32,
    pub image: Option<PathBuf>,
}

pub struct PendingLaunch {
    pub pid: u32,
    pub exe: PathBuf,
    pub before: HashSet<isize>,
    pub started: Instant,
}

pub fn command_line(exe: &Path, args: &str) -> String {
    let quoted = format!("\"{}\"", exe.display());
    let args = args.trim();
    if args.is_empty() {
        quoted
    } else {
        format!("{quoted} {args}")
    }
}

pub fn pick_window(
    candidates: &[Candidate],
    launched_pid: u32,
    exe: &Path,
    before: &HashSet<isize>,
    foreground: isize,
) -> Option<isize> {
    let new = || candidates.iter().filter(|c| !before.contains(&c.hwnd));
    candidates
        .iter()
        .find(|c| c.pid == launched_pid)
        .or_else(|| new().find(|c| c.image.as_deref().is_some_and(|image| same_path(image, exe))))
        .or_else(|| new().find(|c| c.hwnd == foreground))
        .map(|c| c.hwnd)
}

fn candidates() -> windows::core::Result<Vec<Candidate>> {
    Ok(win::top_level_windows()?
        .into_iter()
        .filter(|&hwnd| win::is_candidate(hwnd))
        .map(|hwnd| {
            let pid = win::window_pid(hwnd);
            // a process we may not query simply cannot match by path
            Candidate { hwnd: hwnd.0 as isize, pid, image: win::process_image_path(pid).ok() }
        })
        .collect())
}

pub fn find_existing(exe: &Path) -> Result<Option<HWND>, FindError> {
    Ok(candidates()?
        .into_iter()
        .find(|c| c.image.as_deref().is_some_and(|image| same_path(image, exe)))
        .map(|c| HWND(c.hwnd as *mut c_void)))
}

pub fn launch(exe: &Path, args: &str) -> Result<PendingLaunch, FindError> {
    let before = candidates()?.into_iter().map(|c| c.hwnd).collect();
    let mut command = win::wide(&command_line(exe, args));
    let dir = exe.parent().map(|d| win::wide(&d.to_string_lossy()));
    let startup = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            &startup,
            &mut info,
        )
    }
    .map_err(|source| FindError::Launch { exe: exe.to_owned(), source })?;
    unsafe {
        let thread = CloseHandle(info.hThread);
        let process = CloseHandle(info.hProcess);
        thread?;
        process?;
    }
    Ok(PendingLaunch { pid: info.dwProcessId, exe: exe.to_owned(), before, started: Instant::now() })
}

pub fn poll(pending: &PendingLaunch) -> Result<Option<HWND>, FindError> {
    let foreground = unsafe { GetForegroundWindow() }.0 as isize;
    let picked = pick_window(&candidates()?, pending.pid, &pending.exe, &pending.before, foreground);
    Ok(picked.map(|h| HWND(h as *mut c_void)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(hwnd: isize, pid: u32, image: &str) -> Candidate {
        Candidate { hwnd, pid, image: Some(PathBuf::from(image)) }
    }

    const EXE: &str = r"C:\Apps\term.exe";

    #[test]
    fn command_line_quotes_exe() {
        assert_eq!(command_line(Path::new(r"C:\a b\x.exe"), ""), r#""C:\a b\x.exe""#);
        assert_eq!(command_line(Path::new(r"C:\x.exe"), " -p Dev "), r#""C:\x.exe" -p Dev"#);
    }

    #[test]
    fn pick_window_prefers_launched_pid() {
        let cands = [cand(1, 50, r"C:\other.exe"), cand(2, 99, EXE)];
        assert_eq!(pick_window(&cands, 50, Path::new(EXE), &HashSet::new(), 0), Some(1));
    }

    #[test]
    fn pick_window_falls_back_to_image_path() {
        let cands = [cand(2, 99, r"c:/apps/TERM.exe")];
        assert_eq!(pick_window(&cands, 50, Path::new(EXE), &HashSet::new(), 0), Some(2));
    }

    #[test]
    fn pick_window_ignores_windows_that_existed_before_launch() {
        let cands = [cand(2, 99, EXE), cand(3, 77, r"C:\WindowsApps\WindowsTerminal.exe")];
        let before = HashSet::from([2]);
        assert_eq!(pick_window(&cands, 50, Path::new(EXE), &before, 3), Some(3));
    }

    #[test]
    fn pick_window_stub_launch_uses_new_foreground_window() {
        let cands = [cand(3, 77, r"C:\WindowsApps\WindowsTerminal.exe")];
        assert_eq!(pick_window(&cands, 50, Path::new(r"C:\WindowsApps\wt.exe"), &HashSet::new(), 3), Some(3));
    }

    #[test]
    fn pick_window_old_foreground_window_is_not_taken() {
        let cands = [cand(3, 77, r"C:\other.exe")];
        let before = HashSet::from([3]);
        assert_eq!(pick_window(&cands, 50, Path::new(EXE), &before, 3), None);
    }

    #[test]
    fn pick_window_nothing_matches() {
        let cands = [cand(3, 77, r"C:\other.exe")];
        assert_eq!(pick_window(&cands, 50, Path::new(EXE), &HashSet::new(), 0), None);
    }
}
