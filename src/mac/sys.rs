use std::io;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertStyle, NSApplication, NSEvent, NSScreen, NSWorkspace};
use objc2_foundation::{NSRect, NSString};
use thiserror::Error;

use crate::geometry::{Rect, Screen};
use crate::mac::ax::AxError;
use crate::mac::hotkeys::HotkeyError;

#[derive(Debug, Error)]
pub enum MacError {
    #[error(transparent)]
    Ax(#[from] AxError),
    #[error("hotkey: {0}")]
    Hotkey(#[from] HotkeyError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("this must run on the main thread")]
    NotMainThread,
    #[error("macOS reports no screens")]
    NoScreens,
}

pub type Error = MacError;

pub fn main_thread() -> Result<MainThreadMarker, MacError> {
    MainThreadMarker::new().ok_or(MacError::NotMainThread)
}

pub fn error_box(title: &str, text: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("{title}: {text}");
        return;
    };
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Critical);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    // a background app's alert would otherwise open behind the front window
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    alert.runModal();
}

/// A Cocoa rect (origin at the bottom left of the main screen, y up) in the global coordinates
/// that the accessibility API uses (origin at the top left of the main screen, y down).
fn to_global(r: NSRect, main_height: f64) -> Rect {
    Rect {
        left: r.origin.x.round() as i32,
        top: (main_height - r.origin.y - r.size.height).round() as i32,
        width: r.size.width.round() as i32,
        height: r.size.height.round() as i32,
    }
}

/// Monitors are numbered in the order macOS lists them, so 1 is the main screen with the menu bar.
pub fn screens() -> Result<Vec<Screen>, MacError> {
    let mtm = main_thread()?;
    let list = NSScreen::screens(mtm);
    let main_height = list.iter().next().ok_or(MacError::NoScreens)?.frame().size.height;
    Ok(list
        .iter()
        .enumerate()
        .map(|(i, s)| Screen {
            number: i as u32 + 1,
            monitor: to_global(s.frame(), main_height),
            work: to_global(s.visibleFrame(), main_height),
            primary: i == 0,
        })
        .collect())
}

fn contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r.left && x < r.left + r.width && y >= r.top && y < r.top + r.height
}

fn screen_at(screens: &[Screen], x: i32, y: i32) -> Option<Screen> {
    screens.iter().find(|s| contains(s.monitor, x, y)).or_else(|| screens.iter().find(|s| s.primary)).copied()
}

pub fn screen_at_cursor() -> Result<Screen, MacError> {
    let all = screens()?;
    let main_height = f64::from(all.iter().find(|s| s.primary).ok_or(MacError::NoScreens)?.monitor.height);
    let p = NSEvent::mouseLocation();
    screen_at(&all, p.x.floor() as i32, (main_height - p.y).floor() as i32).ok_or(MacError::NoScreens)
}

/// The process id of the app in front, or 0 when there is none.
pub fn frontmost_pid() -> i32 {
    NSWorkspace::sharedWorkspace().frontmostApplication().map_or(0, |app| app.processIdentifier())
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSPoint, NSSize};

    fn ns(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect { origin: NSPoint { x, y }, size: NSSize { width: w, height: h } }
    }

    #[test]
    fn main_screen_frames_flip_to_top_left_origin() {
        assert_eq!(to_global(ns(0.0, 0.0, 1440.0, 900.0), 900.0), Rect { left: 0, top: 0, width: 1440, height: 900 });
        // the visible frame skips a 25 point menu bar at the top and a 70 point Dock at the bottom
        assert_eq!(to_global(ns(0.0, 70.0, 1440.0, 805.0), 900.0), Rect { left: 0, top: 25, width: 1440, height: 805 });
    }

    #[test]
    fn a_screen_above_the_main_one_has_negative_top() {
        assert_eq!(to_global(ns(0.0, 900.0, 1920.0, 1080.0), 900.0), Rect { left: 0, top: -1080, width: 1920, height: 1080 });
    }

    #[test]
    fn cursor_screen_is_the_one_under_the_point_or_the_main_one() {
        let main = Screen { number: 1, monitor: Rect { left: 0, top: 0, width: 1440, height: 900 }, work: Rect::default(), primary: true };
        let right = Screen { number: 2, monitor: Rect { left: 1440, top: 0, width: 1920, height: 1080 }, work: Rect::default(), primary: false };
        let all = [main, right];
        assert_eq!(screen_at(&all, 1500, 10), Some(right));
        assert_eq!(screen_at(&all, 10, 10), Some(main));
        assert_eq!(screen_at(&all, -50, -50), Some(main));
    }
}
