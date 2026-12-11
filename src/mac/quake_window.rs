use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use thiserror::Error;

use crate::config::AppConfig;
use crate::geometry::{self, Edge, Rect, Screen, Slide};
use crate::mac::ax::{AxError, Element, ResizeWatch};
use crate::mac::ffi::kAXErrorInvalidUIElement;
use crate::mac::sys;
pub use crate::quake::{followed_config, toggle_action, PhaseKind, ToggleAction};

#[derive(Debug, Error)]
pub enum QuakeError {
    #[error("{0}")]
    Ax(#[from] AxError),
}

#[derive(Clone, Copy)]
enum Phase {
    Hidden,
    Shown,
    Sliding { slide: Slide, started: Instant, showing: bool },
}

struct Saved {
    window: Element,
    app: Element,
    frame: Rect,
    app_hidden: bool,
}

static SAVED: Mutex<Vec<Saved>> = Mutex::new(Vec::new());

fn lock_saved() -> MutexGuard<'static, Vec<Saved>> {
    // poisoned only after a panic, which is exactly when restoring matters most
    SAVED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn take_saved(window: &Element) -> Option<Saved> {
    let mut list = lock_saved();
    list.iter().position(|s| s.window.same(window)).map(|i| list.remove(i))
}

const HIDDEN: &str = "AXHidden";

pub struct QuakeWindow {
    pid: i32,
    app: Element,
    window: Element,
    resize: ResizeWatch,
    phase: Phase,
    edge: Edge,
    monitor: Rect,
    shown: Rect,
    hidden: Rect,
    current: i32,
}

impl QuakeWindow {
    pub fn adopt(pid: i32, window: Element) -> Result<QuakeWindow, QuakeError> {
        let app = Element::application(pid);
        let frame = window.frame()?;
        let app_hidden = app.bool_attr(HIDDEN)?.unwrap_or(false);
        lock_saved().push(Saved { window: window.clone(), app: app.clone(), frame, app_hidden });
        let prepared = (|| -> Result<ResizeWatch, QuakeError> {
            if window.bool_attr("AXMinimized")? == Some(true) {
                window.set_bool("AXMinimized", false)?;
            }
            let resize = ResizeWatch::install(pid, &window)?;
            app.set_bool(HIDDEN, true)?;
            Ok(resize)
        })();
        let resize = match prepared {
            Ok(resize) => resize,
            Err(e) => {
                if let Some(saved) = take_saved(&window) {
                    let _ = restore(&saved);
                }
                return Err(e);
            }
        };
        Ok(QuakeWindow {
            pid,
            app,
            window,
            resize,
            phase: Phase::Hidden,
            edge: Edge::Top,
            monitor: Rect::default(),
            shown: Rect::default(),
            hidden: Rect::default(),
            current: 0,
        })
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    pub fn visible_rect(&self) -> Result<Rect, AxError> {
        self.window.frame()
    }

    /// Whether the user dragged the window's edge since the last call.
    pub fn take_user_resized(&self) -> bool {
        self.resize.take()
    }

    /// Takes where the window is now as its shown place on `screen`, so the next slide out
    /// starts there instead of jumping back to where Airquake put it.
    pub fn rebase(&mut self, screen: Screen) -> Result<(), AxError> {
        if !matches!(self.phase, Phase::Shown) {
            return Ok(());
        }
        self.shown = self.window.frame()?;
        self.monitor = screen.monitor;
        self.hidden = geometry::hidden_rect(self.shown, self.monitor, self.edge);
        self.current = geometry::axis_pos(self.shown, self.edge);
        Ok(())
    }

    pub fn is_alive(&self) -> bool {
        !matches!(self.window.frame(), Err(AxError { code: kAXErrorInvalidUIElement, .. }))
    }

    pub fn kind(&self) -> PhaseKind {
        match self.phase {
            Phase::Hidden => PhaseKind::Hidden,
            Phase::Shown => PhaseKind::Shown,
            Phase::Sliding { showing: true, .. } => PhaseKind::SlidingIn,
            Phase::Sliding { showing: false, .. } => PhaseKind::SlidingOut,
        }
    }

    pub fn is_focused(&self) -> bool {
        sys::frontmost_pid() == self.pid
    }

    pub fn focus(&self) -> Result<(), QuakeError> {
        self.app.set_bool("AXFrontmost", true)?;
        self.window.perform("AXRaise")?;
        Ok(())
    }

    pub fn show(&mut self, cfg: &AppConfig, screen: Screen) -> Result<(), QuakeError> {
        let from = match self.phase {
            Phase::Shown | Phase::Sliding { showing: true, .. } => return Ok(()),
            Phase::Sliding { showing: false, .. } => self.current,
            Phase::Hidden => {
                let wanted = geometry::shown_rect(screen.work, cfg.width_pct, cfg.height_pct, cfg.slide_from);
                self.window.set_size(wanted.width, wanted.height)?;
                // apps such as terminals round the size to whole rows, so slide the size they took
                let actual = self.window.frame()?;
                self.edge = cfg.slide_from;
                self.monitor = screen.monitor;
                self.shown = geometry::anchored(screen.work, actual.width, actual.height, self.edge);
                self.hidden = geometry::hidden_rect(self.shown, self.monitor, self.edge);
                self.current = geometry::axis_pos(self.hidden, self.edge);
                self.place(self.current)?;
                self.app.set_bool(HIDDEN, false)?;
                // showing the app can pull the window back onto the screen
                self.place(self.current)?;
                self.current
            }
        };
        self.start(from, geometry::axis_pos(self.shown, self.edge), true, cfg)?;
        self.focus()
    }

    pub fn hide(&mut self, cfg: &AppConfig) -> Result<(), QuakeError> {
        match self.phase {
            Phase::Hidden | Phase::Sliding { showing: false, .. } => Ok(()),
            Phase::Shown | Phase::Sliding { showing: true, .. } => {
                self.start(self.current, geometry::axis_pos(self.hidden, self.edge), false, cfg)
            }
        }
    }

    fn start(&mut self, from: i32, to: i32, showing: bool, cfg: &AppConfig) -> Result<(), QuakeError> {
        let full_distance = (geometry::axis_pos(self.shown, self.edge) - geometry::axis_pos(self.hidden, self.edge)).abs();
        let slide = geometry::slide_between(from, to, full_distance, cfg.animation_ms);
        self.phase = Phase::Sliding { slide, started: Instant::now(), showing };
        self.step(Instant::now()).map(|_| ())
    }

    pub fn step(&mut self, now: Instant) -> Result<bool, QuakeError> {
        let Phase::Sliding { slide, started, showing } = self.phase else {
            return Ok(false);
        };
        let elapsed = now.saturating_duration_since(started).as_millis().min(u128::from(u32::MAX)) as u32;
        let pos = slide.at(elapsed);
        if let Err(e) = self.place(pos) {
            self.phase = Phase::Hidden;
            return Err(e.into());
        }
        self.current = pos;
        if !slide.finished(elapsed) {
            return Ok(true);
        }
        if showing {
            self.phase = Phase::Shown;
        } else {
            self.phase = Phase::Hidden;
            self.app.set_bool(HIDDEN, true)?;
        }
        Ok(false)
    }

    fn place(&self, pos: i32) -> Result<(), AxError> {
        let r = geometry::with_axis_pos(self.shown, self.edge, pos);
        self.window.set_position(r.left, r.top)
    }

    pub fn release(self) -> Result<(), QuakeError> {
        match take_saved(&self.window) {
            Some(saved) => Ok(restore(&saved)?),
            None => Ok(()),
        }
    }
}

/// The app to give the focus back to after hiding: the one that had it, unless that is the
/// app being shown or Airquake itself.
pub fn focus_target(foreground_pid: i32, own: Option<i32>) -> Option<i32> {
    let airquake = std::process::id() as i32;
    (foreground_pid != 0 && Some(foreground_pid) != own && foreground_pid != airquake).then_some(foreground_pid)
}

pub fn return_focus(pid: i32) -> Result<(), QuakeError> {
    match Element::application(pid).set_bool("AXFrontmost", true) {
        // the app quit in the meantime
        Err(AxError { code: kAXErrorInvalidUIElement, .. }) => Ok(()),
        other => Ok(other?),
    }
}

fn restore(saved: &Saved) -> Result<(), AxError> {
    let position = saved.window.set_position(saved.frame.left, saved.frame.top);
    if matches!(position, Err(AxError { code: kAXErrorInvalidUIElement, .. })) {
        return Ok(());
    }
    let size = saved.window.set_size(saved.frame.width, saved.frame.height);
    let hidden = saved.app.set_bool(HIDDEN, saved.app_hidden);
    position?;
    size?;
    hidden
}

pub fn restore_all() -> Vec<AxError> {
    let saved: Vec<Saved> = lock_saved().drain(..).collect();
    saved.iter().filter_map(|s| restore(s).err()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_target_remembers_other_apps_only() {
        let own = 10;
        assert_eq!(focus_target(20, Some(own)), Some(20));
        assert_eq!(focus_target(20, None), Some(20));
        assert_eq!(focus_target(own, Some(own)), None);
        assert_eq!(focus_target(0, Some(own)), None);
        assert_eq!(focus_target(std::process::id() as i32, None), None);
    }
}
