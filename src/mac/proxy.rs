//! A picture of a window that Airquake slides in its own panel.
//!
//! macOS keeps every window of another app partly on screen and below the menu bar, so the
//! real window cannot leave the screen. Airquake slides a snapshot of it instead, and hides or
//! reveals the real window while the snapshot covers it.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSBackingStoreType, NSColor, NSPanel, NSView, NSWindowCollectionBehavior, NSWindowStyleMask};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGImage, CGPreflightScreenCaptureAccess, CGRectNull, CGRequestScreenCaptureAccess, CGWindowImageOption, CGWindowListOption};
use objc2_quartz_core::{kCAGravityResize, CALayer, CATransaction};

use super::{screens, MacError};
use crate::geometry::Rect;

// just below the menu bar, so a window slides out from under it
const LEVEL: isize = objc2_app_kit::NSMainMenuWindowLevel - 1;

/// Whether Airquake may take pictures of windows. With `prompt`, macOS asks once.
pub fn can_capture(prompt: bool) -> bool {
    CGPreflightScreenCaptureAccess() || (prompt && CGRequestScreenCaptureAccess())
}

/// The window as it looks now, without its shadow. None when it is not on screen.
pub fn capture(window_id: u32) -> Option<CFRetained<CGImage>> {
    let options = CGWindowImageOption::BoundsIgnoreFraming | CGWindowImageOption::BestResolution;
    // the only capture call that answers synchronously; ScreenCaptureKit is callback based
    #[allow(deprecated)]
    let image = objc2_core_graphics::CGWindowListCreateImage(unsafe { CGRectNull }, CGWindowListOption::OptionIncludingWindow, window_id, options);
    image.filter(|i| CGImage::width(Some(i)) > 0)
}

pub struct Proxy {
    panel: Retained<NSPanel>,
    picture: Retained<CALayer>,
    clip: Rect,
}

impl Proxy {
    pub fn create() -> Result<Proxy, MacError> {
        let mtm = MainThreadMarker::new().ok_or(MacError::NotMainThread("the slide"))?;
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1.0, 1.0));
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(NSPanel::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false);
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setOpaque(false);
        panel.setHasShadow(false);
        panel.setIgnoresMouseEvents(true);
        panel.setHidesOnDeactivate(false);
        panel.setLevel(LEVEL);
        panel.setCollectionBehavior(NSWindowCollectionBehavior::MoveToActiveSpace | NSWindowCollectionBehavior::Transient);
        let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
        view.setWantsLayer(true);
        let root = view.layer().ok_or_else(|| MacError::Other("the slide panel has no layer".into()))?;
        // the panel covers the slide area; the picture is cut off where it leaves it
        root.setMasksToBounds(true);
        let picture = CALayer::new();
        picture.setContentsGravity(unsafe { kCAGravityResize });
        root.addSublayer(&picture);
        panel.setContentView(Some(&view));
        Ok(Proxy { panel, picture, clip: Rect::default() })
    }

    /// Shows `image` at `at`, visible only inside `clip`. Both in screen points, top left origin.
    pub fn show(&mut self, image: &CGImage, clip: Rect, at: Rect) -> Result<(), MacError> {
        let mtm = MainThreadMarker::new().ok_or(MacError::NotMainThread("the slide"))?;
        self.clip = clip;
        self.panel.setFrame_display(screens::to_appkit(clip, mtm)?, false);
        let scale = self.panel.backingScaleFactor();
        without_animation(|| {
            self.picture.setContentsScale(scale);
            let object = (image as *const CGImage).cast::<AnyObject>();
            unsafe { self.picture.setContents(Some(&*object)) };
        });
        self.move_to(at);
        self.panel.orderFrontRegardless();
        Ok(())
    }

    pub fn move_to(&self, at: Rect) {
        // layer coordinates start at the bottom left of the panel
        let x = f64::from(at.left - self.clip.left);
        let y = f64::from(self.clip.height - (at.top - self.clip.top) - at.height);
        let frame = CGRect::new(CGPoint::new(x, y), CGSize::new(f64::from(at.width), f64::from(at.height)));
        without_animation(|| self.picture.setFrame(frame));
    }

    pub fn hide(&self) {
        self.panel.orderOut(None);
        without_animation(|| unsafe { self.picture.setContents(None) });
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.panel.orderOut(None);
        self.panel.close();
    }
}

// Core Animation would otherwise ease every change over a quarter second, behind the slide
fn without_animation(change: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    change();
    CATransaction::commit();
}
