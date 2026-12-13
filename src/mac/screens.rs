//! Screens and the mouse in the coordinates Accessibility uses: points, with the origin at the
//! top left of the main screen and y growing downward. AppKit puts the origin at the bottom left.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSScreen};
use objc2_core_graphics::CGEvent;
use objc2_foundation::{NSPoint, NSRect, NSSize};

use super::MacError;
use crate::geometry::{Rect, Screen};

fn flip(r: NSRect, main_height: f64) -> Rect {
    let top = main_height - (r.origin.y + r.size.height);
    Rect { left: r.origin.x.round() as i32, top: top.round() as i32, width: r.size.width.round() as i32, height: r.size.height.round() as i32 }
}

/// Every screen, numbered from 1 in the order macOS lists them; the first one has the menu bar.
pub fn screens() -> Result<Vec<Screen>, MacError> {
    let mtm = MainThreadMarker::new().ok_or(MacError::NotMainThread("listing screens"))?;
    let all = NSScreen::screens(mtm);
    let Some(main) = all.firstObject() else {
        return Err(MacError::Other("macOS lists no screens".into()));
    };
    let main_height = main.frame().size.height;
    Ok(all
        .iter()
        .enumerate()
        .map(|(i, s)| Screen {
            number: i as u32 + 1,
            monitor: flip(s.frame(), main_height),
            work: flip(s.visibleFrame(), main_height),
            primary: i == 0,
        })
        .collect())
}

/// The rect in AppKit coordinates, for placing Airquake's own windows.
pub fn to_appkit(r: Rect, mtm: MainThreadMarker) -> Result<NSRect, MacError> {
    let main = NSScreen::screens(mtm).firstObject().ok_or_else(|| MacError::Other("macOS lists no screens".into()))?;
    let bottom = main.frame().size.height - f64::from(r.top + r.height);
    Ok(NSRect::new(NSPoint::new(f64::from(r.left), bottom), NSSize::new(f64::from(r.width), f64::from(r.height))))
}

pub fn cursor_pos() -> Result<(i32, i32), MacError> {
    let event = CGEvent::new(None).ok_or_else(|| MacError::Other("cannot read the mouse position".into()))?;
    let p = CGEvent::location(Some(&event));
    Ok((p.x.floor() as i32, p.y.floor() as i32))
}

pub fn mouse_button_down() -> bool {
    NSEvent::pressedMouseButtons() != 0
}

pub fn screen_at_cursor() -> Result<Screen, MacError> {
    let (x, y) = cursor_pos()?;
    let all = screens()?;
    all.iter()
        .find(|s| s.monitor.contains(x, y))
        .or_else(|| all.first())
        .copied()
        .ok_or_else(|| MacError::Other("macOS lists no screens".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flip_turns_appkit_rects_upside_down_around_the_main_screen() {
        // a 1440x900 main screen with a 25pt menu bar, and a second screen above-right of it
        let visible = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 875.0));
        assert_eq!(flip(visible, 900.0), Rect { left: 0, top: 25, width: 1440, height: 875 });
        let above = NSRect::new(NSPoint::new(1440.0, 900.0), NSSize::new(1920.0, 1080.0));
        assert_eq!(flip(above, 900.0), Rect { left: 1440, top: -1080, width: 1920, height: 1080 });
    }
}
