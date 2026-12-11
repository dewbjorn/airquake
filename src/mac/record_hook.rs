use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;

use crate::mac::ffi::*;
use crate::mac::keys;
use crate::recorder::{lock, Recorder, RecordingState};

// set while the tap runs, so the callback can turn it back on when macOS disables it
static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

/// A keyboard event tap that records the next hotkey. It sees keys that are registered as
/// hotkeys, and keeps them from macOS and other programs while recording. It needs the
/// Accessibility permission, and runs on its own thread's run loop.
pub struct RecordingHook {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn modifier_down(code: u16, flags: u64) -> Option<bool> {
    let mask = match code {
        0x37 | 0x36 => kCGEventFlagMaskCommand,
        0x38 | 0x3C => kCGEventFlagMaskShift,
        0x3A | 0x3D => kCGEventFlagMaskAlternate,
        0x3B | 0x3E => kCGEventFlagMaskControl,
        _ => return None,
    };
    Some(flags & mask != 0)
}

unsafe extern "C" fn on_key(_proxy: CGEventTapProxy, kind: u32, event: CGEventRef, _refcon: *mut c_void) -> CGEventRef {
    if kind == kCGEventTapDisabledByTimeout || kind == kCGEventTapDisabledByUserInput {
        let tap = TAP.load(Ordering::Relaxed);
        if !tap.is_null() {
            unsafe { CGEventTapEnable(tap, true) };
        }
        return event;
    }
    let code = unsafe { CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) } as u16;
    let down = match kind {
        kCGEventKeyDown => true,
        kCGEventKeyUp => false,
        kCGEventFlagsChanged => match modifier_down(code, unsafe { CGEventGetFlags(event) }) {
            Some(down) => down,
            // Caps Lock and Fn are not hotkey modifiers
            None => return event,
        },
        _ => return event,
    };
    let Some(vk) = keys::vk_of(code) else { return event };
    let swallow = lock().as_mut().is_some_and(|r| r.key(vk, down));
    if swallow {
        std::ptr::null()
    } else {
        event
    }
}

impl RecordingHook {
    pub fn start() -> Result<RecordingHook, String> {
        let already_down = keys::all_codes()
            .filter(|&code| unsafe { CGEventSourceKeyState(kCGEventSourceStateCombinedSessionState, code) })
            .filter_map(keys::vk_of)
            .collect();
        *lock() = Some(Recorder::new(already_down));
        let stop = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel();
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::spawn(move || tap_thread(started_tx, &thread_stop));
        match started_rx.recv().expect("the tap thread reports before it exits") {
            Ok(()) => Ok(RecordingHook { stop, thread: Some(thread) }),
            Err(e) => {
                thread.join().expect("tap thread panicked");
                *lock() = None;
                Err(e)
            }
        }
    }

    pub fn state(&self) -> RecordingState {
        let guard = lock();
        let recorder = guard.as_ref().expect("the recorder lives as long as the hook");
        RecordingState { held: recorder.modifiers(), outcome: recorder.outcome(), finished: recorder.finished() }
    }
}

impl Drop for RecordingHook {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().expect("tap thread panicked");
        }
        *lock() = None;
    }
}

fn tap_thread(started: mpsc::Sender<Result<(), String>>, stop: &AtomicBool) {
    let mask = (1u64 << kCGEventKeyDown) | (1u64 << kCGEventKeyUp) | (1u64 << kCGEventFlagsChanged);
    let tap = unsafe {
        CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault, mask, on_key, std::ptr::null_mut())
    };
    if tap.is_null() {
        let message = "macOS refused the keyboard tap. Give Airquake the Accessibility permission in System Settings > Privacy & Security > Accessibility";
        started.send(Err(message.to_string())).expect("start() waits for this");
        return;
    }
    TAP.store(tap as *mut c_void, Ordering::Relaxed);
    unsafe {
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);
        started.send(Ok(())).expect("start() waits for this");
        // short turns, so a stop request is seen even if it came before the loop started
        while !stop.load(Ordering::Relaxed) {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, false);
        }
        CGEventTapEnable(tap, false);
        TAP.store(std::ptr::null_mut(), Ordering::Relaxed);
        CFRunLoopRemoveSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
        CFMachPortInvalidate(tap);
        CFRelease(source);
        CFRelease(tap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_flags_tell_press_from_release() {
        assert_eq!(modifier_down(0x37, kCGEventFlagMaskCommand), Some(true));
        assert_eq!(modifier_down(0x37, 0), Some(false));
        assert_eq!(modifier_down(0x3E, kCGEventFlagMaskControl | kCGEventFlagMaskShift), Some(true));
        assert_eq!(modifier_down(0x39, 0), None);
    }
}
