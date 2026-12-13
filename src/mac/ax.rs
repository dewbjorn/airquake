//! A thin layer over the Accessibility API, which is how one app moves another app's windows.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use objc2_application_services::{AXError, AXIsProcessTrustedWithOptions, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType, CGPoint, CGSize};

use super::MacError;
use crate::geometry::Rect;

extern "C-unwind" {
    // private, but the only way from a window element to its window number; window managers
    // such as yabai and Rectangle rely on it too
    fn _AXUIElementGetWindow(element: &AXUIElement, id: *mut u32) -> AXError;
}

/// Whether macOS lets Airquake use Accessibility. With `prompt`, macOS shows its dialog that
/// leads to the setting when the answer is no.
pub fn is_trusted(prompt: bool) -> bool {
    let key = CFString::from_static_str("AXTrustedCheckOptionPrompt");
    let value = CFBoolean::new(prompt);
    let options = CFDictionary::<CFString, CFBoolean>::from_slices(&[&*key], &[value]);
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_ref())) }
}

fn check(call: impl FnOnce() -> String, err: AXError) -> Result<(), MacError> {
    if err == AXError::Success {
        Ok(())
    } else if err == AXError::APIDisabled {
        Err(MacError::NotTrusted)
    } else {
        Err(MacError::Ax { call: call(), code: err.0 })
    }
}

#[derive(Clone)]
pub struct Element(CFRetained<AXUIElement>);

impl std::fmt::Debug for Element {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Element({:p})", &*self.0)
    }
}

impl Element {
    pub fn application(pid: i32) -> Element {
        let app = Element(unsafe { AXUIElement::new_application(pid) });
        // a hung app must not freeze Airquake; the default waits six seconds
        unsafe { app.0.set_messaging_timeout(0.5) };
        app
    }

    fn copy(&self, name: &'static str) -> Result<Option<CFRetained<CFType>>, MacError> {
        let attr = CFString::from_static_str(name);
        let mut value: *const CFType = ptr::null();
        let err = unsafe { self.0.copy_attribute_value(&attr, NonNull::from(&mut value)) };
        if err == AXError::NoValue || err == AXError::AttributeUnsupported {
            return Ok(None);
        }
        check(|| format!("reading {name}"), err)?;
        Ok(NonNull::new(value.cast_mut()).map(|p| unsafe { CFRetained::from_raw(p) }))
    }

    fn set(&self, name: &'static str, value: &CFType) -> Result<(), MacError> {
        let attr = CFString::from_static_str(name);
        check(|| format!("setting {name}"), unsafe { self.0.set_attribute_value(&attr, value) })
    }

    fn element(&self, name: &'static str) -> Result<Option<Element>, MacError> {
        Ok(self.copy(name)?.and_then(|v| v.downcast::<AXUIElement>().ok()).map(Element))
    }

    fn string(&self, name: &'static str) -> Result<String, MacError> {
        Ok(self.copy(name)?.and_then(|v| v.downcast::<CFString>().ok()).map(|s| s.to_string()).unwrap_or_default())
    }

    fn bool(&self, name: &'static str) -> Result<bool, MacError> {
        Ok(self.copy(name)?.and_then(|v| v.downcast::<CFBoolean>().ok()).is_some_and(|b| b.as_bool()))
    }

    fn set_bool(&self, name: &'static str, on: bool) -> Result<(), MacError> {
        self.set(name, CFBoolean::new(on))
    }

    pub fn windows(&self) -> Result<Vec<Element>, MacError> {
        let Some(value) = self.copy("AXWindows")? else { return Ok(Vec::new()) };
        let array = value.downcast::<CFArray>().map_err(|_| MacError::Other("AXWindows is not a list".into()))?;
        let array: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(array) };
        Ok(array.iter().filter_map(|v| v.downcast::<AXUIElement>().ok()).map(Element).collect())
    }

    pub fn focused_window(&self) -> Result<Option<Element>, MacError> {
        self.element("AXFocusedWindow")
    }

    pub fn title(&self) -> Result<String, MacError> {
        self.string("AXTitle")
    }

    /// An ordinary document or app window, not a sheet, palette, tooltip or menu.
    pub fn is_standard_window(&self) -> Result<bool, MacError> {
        Ok(self.string("AXRole")? == "AXWindow" && self.string("AXSubrole")? == "AXStandardWindow")
    }

    pub fn is_minimized(&self) -> Result<bool, MacError> {
        self.bool("AXMinimized")
    }

    pub fn set_minimized(&self, on: bool) -> Result<(), MacError> {
        self.set_bool("AXMinimized", on)
    }

    pub fn is_full_screen(&self) -> Result<bool, MacError> {
        self.bool("AXFullScreen")
    }

    pub fn is_hidden(&self) -> Result<bool, MacError> {
        self.bool("AXHidden")
    }

    pub fn set_hidden(&self, on: bool) -> Result<(), MacError> {
        self.set_bool("AXHidden", on)
    }

    pub fn set_frontmost(&self) -> Result<(), MacError> {
        self.set_bool("AXFrontmost", true)
    }

    pub fn set_main(&self) -> Result<(), MacError> {
        self.set_bool("AXMain", true)
    }

    /// Chromium and Electron animate every move while this is on, which turns a slide into a crawl.
    pub fn enhanced_ui(&self) -> Result<Option<bool>, MacError> {
        Ok(self.copy("AXEnhancedUserInterface")?.and_then(|v| v.downcast::<CFBoolean>().ok()).map(|b| b.as_bool()))
    }

    pub fn set_enhanced_ui(&self, on: bool) -> Result<(), MacError> {
        self.set_bool("AXEnhancedUserInterface", on)
    }

    pub fn raise(&self) -> Result<(), MacError> {
        let action = CFString::from_static_str("AXRaise");
        check(|| "raising the window".into(), unsafe { self.0.perform_action(&action) })
    }

    fn value<T>(&self, name: &'static str, kind: AXValueType, mut out: T) -> Result<T, MacError> {
        let Some(value) = self.copy(name)? else {
            return Err(MacError::Other(format!("the window has no {name}")));
        };
        let value = value.downcast::<AXValue>().map_err(|_| MacError::Other(format!("{name} is not a value")))?;
        if !unsafe { value.value(kind, NonNull::from(&mut out).cast::<c_void>()) } {
            return Err(MacError::Other(format!("{name} has an unexpected type")));
        }
        Ok(out)
    }

    fn set_value<T>(&self, name: &'static str, kind: AXValueType, mut v: T) -> Result<(), MacError> {
        let value = unsafe { AXValue::new(kind, NonNull::from(&mut v).cast::<c_void>()) }
            .ok_or_else(|| MacError::Other(format!("cannot make a value for {name}")))?;
        self.set(name, &value)
    }

    pub fn frame(&self) -> Result<Rect, MacError> {
        let p: CGPoint = self.value("AXPosition", AXValueType::CGPoint, CGPoint::new(0.0, 0.0))?;
        let s: CGSize = self.value("AXSize", AXValueType::CGSize, CGSize::new(0.0, 0.0))?;
        Ok(Rect { left: p.x.round() as i32, top: p.y.round() as i32, width: s.width.round() as i32, height: s.height.round() as i32 })
    }

    pub fn set_position(&self, x: i32, y: i32) -> Result<(), MacError> {
        self.set_value("AXPosition", AXValueType::CGPoint, CGPoint::new(f64::from(x), f64::from(y)))
    }

    pub fn set_size(&self, width: i32, height: i32) -> Result<(), MacError> {
        self.set_value("AXSize", AXValueType::CGSize, CGSize::new(f64::from(width), f64::from(height)))
    }

    pub fn pid(&self) -> Result<i32, MacError> {
        let mut pid = 0;
        check(|| "reading the window's process".into(), unsafe { self.0.pid(NonNull::from(&mut pid)) })?;
        Ok(pid)
    }

    /// The window number the window server knows the window by; it stays the same while the
    /// window lives, so Airquake uses it to tell windows apart.
    pub fn window_id(&self) -> Result<u32, MacError> {
        let mut id = 0;
        check(|| "reading the window number".into(), unsafe { _AXUIElementGetWindow(&self.0, &mut id) })?;
        Ok(id)
    }

    /// False once the window has closed.
    pub fn is_alive(&self) -> bool {
        let attr = CFString::from_static_str("AXRole");
        let mut value: *const CFType = ptr::null();
        let err = unsafe { self.0.copy_attribute_value(&attr, NonNull::from(&mut value)) };
        if let Some(p) = NonNull::new(value.cast_mut()) {
            drop(unsafe { CFRetained::from_raw(p) });
        }
        err != AXError::InvalidUIElement
    }
}
