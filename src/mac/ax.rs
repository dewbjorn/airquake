use std::ffi::c_void;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::geometry::Rect;
use crate::mac::ffi::*;

/// An owned (+1) CoreFoundation reference.
pub struct Cf(CFTypeRef);

// CoreFoundation retain counts are thread safe, and the accessibility API may be called from any thread
unsafe impl Send for Cf {}
unsafe impl Sync for Cf {}

impl Cf {
    /// Takes ownership of a reference from a Create or Copy function; `None` when it is null.
    pub unsafe fn owned(ptr: CFTypeRef) -> Option<Cf> {
        (!ptr.is_null()).then_some(Cf(ptr))
    }

    pub fn ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Clone for Cf {
    fn clone(&self) -> Cf {
        Cf(unsafe { CFRetain(self.0) })
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub fn cfstr(text: &str) -> Cf {
    let ptr = unsafe {
        CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as CFIndex, kCFStringEncodingUTF8, false)
    };
    unsafe { Cf::owned(ptr) }.expect("a Rust string is valid UTF-8")
}

fn string_of(s: CFStringRef) -> String {
    let len = unsafe { CFStringGetLength(s) };
    let mut buf = vec![0u8; len as usize * 4 + 1];
    if !unsafe { CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as CFIndex, kCFStringEncodingUTF8) } {
        return String::new();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxError {
    pub code: AXError,
    pub what: String,
}

impl fmt::Display for AxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            kAXErrorAPIDisabled => write!(
                f,
                "Airquake needs the Accessibility permission. Turn it on in System Settings > Privacy & Security > Accessibility, then restart Airquake"
            ),
            kAXErrorInvalidUIElement => write!(f, "the window is gone ({})", self.what),
            kAXErrorCannotComplete => write!(f, "the app did not answer ({})", self.what),
            code => write!(f, "accessibility error {code} ({})", self.what),
        }
    }
}

impl std::error::Error for AxError {}

pub type AxResult<T> = Result<T, AxError>;

fn check(code: AXError, what: impl FnOnce() -> String) -> AxResult<()> {
    if code == kAXErrorSuccess {
        Ok(())
    } else {
        Err(AxError { code, what: what() })
    }
}

pub fn is_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Shows the macOS prompt that adds Airquake to the Accessibility list in System Settings.
pub fn request_trust() -> bool {
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let options = Cf::owned(CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            kCFTypeDictionaryKeyCallBacks.as_ptr() as *const c_void,
            kCFTypeDictionaryValueCallBacks.as_ptr() as *const c_void,
        ))
        .expect("CFDictionaryCreate with one entry");
        AXIsProcessTrustedWithOptions(options.ptr())
    }
}

/// An accessibility element: an app or one of its windows.
#[derive(Clone)]
pub struct Element(Cf);

impl Element {
    pub fn application(pid: i32) -> Element {
        let element = unsafe { Cf::owned(AXUIElementCreateApplication(pid)) }.expect("AXUIElementCreateApplication never returns null");
        // a hung app must not freeze the hotkeys for the default 6 seconds
        unsafe { AXUIElementSetMessagingTimeout(element.ptr(), 1.0) };
        Element(element)
    }

    pub fn ptr(&self) -> AXUIElementRef {
        self.0.ptr()
    }

    pub fn same(&self, other: &Element) -> bool {
        unsafe { CFEqual(self.ptr(), other.ptr()) }
    }

    /// The attribute's value, or `None` when the element has no such attribute or no value.
    fn copy(&self, attribute: &str) -> AxResult<Option<Cf>> {
        let name = cfstr(attribute);
        let mut value: CFTypeRef = std::ptr::null();
        let code = unsafe { AXUIElementCopyAttributeValue(self.ptr(), name.ptr(), &mut value) };
        match code {
            kAXErrorNoValue | kAXErrorAttributeUnsupported => Ok(None),
            code => {
                check(code, || format!("reading {attribute}"))?;
                Ok(unsafe { Cf::owned(value) })
            }
        }
    }

    fn set(&self, attribute: &str, value: CFTypeRef) -> AxResult<()> {
        let name = cfstr(attribute);
        check(unsafe { AXUIElementSetAttributeValue(self.ptr(), name.ptr(), value) }, || format!("setting {attribute}"))
    }

    pub fn bool_attr(&self, attribute: &str) -> AxResult<Option<bool>> {
        Ok(self
            .copy(attribute)?
            .filter(|v| unsafe { CFGetTypeID(v.ptr()) == CFBooleanGetTypeID() })
            .map(|v| unsafe { CFBooleanGetValue(v.ptr()) }))
    }

    pub fn set_bool(&self, attribute: &str, value: bool) -> AxResult<()> {
        self.set(attribute, unsafe { if value { kCFBooleanTrue } else { kCFBooleanFalse } })
    }

    pub fn string_attr(&self, attribute: &str) -> AxResult<Option<String>> {
        Ok(self
            .copy(attribute)?
            .filter(|v| unsafe { CFGetTypeID(v.ptr()) == CFStringGetTypeID() })
            .map(|v| string_of(v.ptr())))
    }

    pub fn element_attr(&self, attribute: &str) -> AxResult<Option<Element>> {
        Ok(self.copy(attribute)?.filter(|v| unsafe { CFGetTypeID(v.ptr()) == AXUIElementGetTypeID() }).map(Element))
    }

    pub fn elements_attr(&self, attribute: &str) -> AxResult<Vec<Element>> {
        let Some(array) = self.copy(attribute)?.filter(|v| unsafe { CFGetTypeID(v.ptr()) == CFArrayGetTypeID() }) else {
            return Ok(Vec::new());
        };
        let count = unsafe { CFArrayGetCount(array.ptr()) };
        Ok((0..count)
            .map(|i| unsafe { CFArrayGetValueAtIndex(array.ptr(), i) })
            .filter(|&item| unsafe { CFGetTypeID(item) == AXUIElementGetTypeID() })
            .map(|item| Element(Cf(unsafe { CFRetain(item) })))
            .collect())
    }

    pub fn perform(&self, action: &str) -> AxResult<()> {
        let name = cfstr(action);
        check(unsafe { AXUIElementPerformAction(self.ptr(), name.ptr()) }, || format!("{action}"))
    }

    fn value<T: Default>(&self, attribute: &str, kind: u32) -> AxResult<T> {
        let value = self.copy(attribute)?.ok_or_else(|| AxError { code: kAXErrorNoValue, what: format!("reading {attribute}") })?;
        let mut out = T::default();
        if !unsafe { AXValueGetValue(value.ptr(), kind, &mut out as *mut T as *mut c_void) } {
            return Err(AxError { code: kAXErrorNoValue, what: format!("{attribute} has an unexpected type") });
        }
        Ok(out)
    }

    /// The window frame in global screen points, with the origin at the top left of the main screen.
    pub fn frame(&self) -> AxResult<Rect> {
        let pos: CGPoint = self.value("AXPosition", kAXValueCGPointType)?;
        let size: CGSize = self.value("AXSize", kAXValueCGSizeType)?;
        Ok(Rect {
            left: pos.x.round() as i32,
            top: pos.y.round() as i32,
            width: size.width.round() as i32,
            height: size.height.round() as i32,
        })
    }

    pub fn set_position(&self, left: i32, top: i32) -> AxResult<()> {
        let point = CGPoint { x: f64::from(left), y: f64::from(top) };
        let value = unsafe { Cf::owned(AXValueCreate(kAXValueCGPointType, &point as *const CGPoint as *const c_void)) }
            .expect("AXValueCreate for a point");
        self.set("AXPosition", value.ptr())
    }

    pub fn set_size(&self, width: i32, height: i32) -> AxResult<()> {
        let size = CGSize { width: f64::from(width), height: f64::from(height) };
        let value = unsafe { Cf::owned(AXValueCreate(kAXValueCGSizeType, &size as *const CGSize as *const c_void)) }
            .expect("AXValueCreate for a size");
        self.set("AXSize", value.ptr())
    }
}

/// Notices when the user resizes a window by dragging its edge. Apps also resize their own
/// windows, such as terminals snapping to whole rows, but never with the mouse button held.
pub struct ResizeWatch {
    observer: Cf,
    window: Element,
    resized: Box<AtomicBool>,
}

const RESIZED: &str = "AXResized";

unsafe extern "C" fn on_resized(_observer: AXObserverRef, _element: AXUIElementRef, _notification: CFStringRef, refcon: *mut c_void) {
    let left_button_down = unsafe { CGEventSourceButtonState(kCGEventSourceStateCombinedSessionState, 0) };
    if left_button_down {
        unsafe { &*(refcon as *const AtomicBool) }.store(true, Ordering::Relaxed);
    }
}

impl ResizeWatch {
    pub fn install(pid: i32, window: &Element) -> AxResult<ResizeWatch> {
        let mut observer: AXObserverRef = std::ptr::null();
        check(unsafe { AXObserverCreate(pid, on_resized, &mut observer) }, || "watching the window size".into())?;
        let observer = unsafe { Cf::owned(observer) }.expect("AXObserverCreate succeeded");
        let resized = Box::new(AtomicBool::new(false));
        let name = cfstr(RESIZED);
        let refcon = &*resized as *const AtomicBool as *mut c_void;
        let code = unsafe { AXObserverAddNotification(observer.ptr(), window.ptr(), name.ptr(), refcon) };
        if code != kAXErrorNotificationAlreadyRegistered {
            check(code, || "watching the window size".into())?;
        }
        unsafe { CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer.ptr()), kCFRunLoopDefaultMode) };
        Ok(ResizeWatch { observer, window: window.clone(), resized })
    }

    /// Whether the user resized the window since the last call.
    pub fn take(&self) -> bool {
        self.resized.swap(false, Ordering::Relaxed)
    }
}

impl Drop for ResizeWatch {
    fn drop(&mut self) {
        let name = cfstr(RESIZED);
        unsafe {
            // fails when the window is already gone, which removes the notification too
            AXObserverRemoveNotification(self.observer.ptr(), self.window.ptr(), name.ptr());
            CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(self.observer.ptr()), kCFRunLoopDefaultMode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfstr_round_trips() {
        let s = cfstr("AXPosition é");
        assert_eq!(string_of(s.ptr()), "AXPosition é");
    }

    #[test]
    fn permission_error_says_where_to_turn_it_on() {
        let e = AxError { code: kAXErrorAPIDisabled, what: "x".into() };
        assert!(e.to_string().contains("Privacy & Security > Accessibility"));
    }

    #[test]
    fn own_app_element_is_equal_to_itself() {
        let pid = std::process::id() as i32;
        assert!(Element::application(pid).same(&Element::application(pid)));
    }
}
