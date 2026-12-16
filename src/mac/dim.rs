//! A black panel over one screen, just below the shown window, that darkens everything else.
//! It is a non-activating panel, so a click on it reaches Airquake without taking focus first.

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSBackingStoreType, NSColor, NSPanel, NSWindowCollectionBehavior, NSWindowOrderingMode, NSWindowStyleMask};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use super::screens;
use super::MacError;
use crate::geometry::Rect;

pub struct DimLayer {
    panel: Retained<NSPanel>,
}

impl DimLayer {
    pub fn create() -> Result<DimLayer, MacError> {
        let mtm = MainThreadMarker::new().ok_or(MacError::NotMainThread("the dim layer"))?;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(NSPanel::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false);
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setBackgroundColor(Some(&NSColor::blackColor()));
        panel.setOpaque(false);
        panel.setHasShadow(false);
        panel.setAlphaValue(0.0);
        panel.setIgnoresMouseEvents(false);
        // panels hide when their app is not active, and Airquake never is
        panel.setHidesOnDeactivate(false);
        panel.setCollectionBehavior(NSWindowCollectionBehavior::MoveToActiveSpace | NSWindowCollectionBehavior::Transient);
        Ok(DimLayer { panel })
    }

    pub fn window_number(&self) -> isize {
        self.panel.windowNumber()
    }

    /// Covers `monitor`, placed just below the window with number `below`.
    pub fn cover(&self, monitor: Rect, below: u32) -> Result<(), MacError> {
        let mtm = MainThreadMarker::new().ok_or(MacError::NotMainThread("the dim layer"))?;
        self.panel.setFrame_display(screens::to_appkit(monitor, mtm)?, false);
        self.panel.orderWindow_relativeTo(NSWindowOrderingMode::Below, below as isize);
        Ok(())
    }

    /// Covers `monitor` above all ordinary windows, for while the shown window is away and a
    /// picture of it, which sits higher still, slides in.
    pub fn cover_all(&self, monitor: Rect) -> Result<(), MacError> {
        let mtm = MainThreadMarker::new().ok_or(MacError::NotMainThread("the dim layer"))?;
        self.panel.setFrame_display(screens::to_appkit(monitor, mtm)?, false);
        self.panel.orderFrontRegardless();
        Ok(())
    }

    pub fn set_alpha(&self, alpha: u8) {
        self.panel.setAlphaValue(f64::from(alpha) / 255.0);
    }

    pub fn hide(&self) {
        self.panel.orderOut(None);
    }
}

impl Drop for DimLayer {
    fn drop(&mut self) {
        self.panel.orderOut(None);
        self.panel.close();
    }
}
