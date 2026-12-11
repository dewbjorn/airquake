use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
#[cfg(windows)]
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
#[cfg(windows)]
use std::thread::JoinHandle;
use std::time::Duration;

#[cfg(windows)]
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows::Win32::System::Threading::GetCurrentThreadId;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    HC_ACTION, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
};

use crate::hotkey::{self, Hotkey, Modifiers};
#[cfg(target_os = "macos")]
pub use crate::mac::record_hook::RecordingHook;

const ESCAPE: u16 = 0x1B;
pub const HELPER_ARG: &str = "--record-hotkey";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Recorded(Hotkey),
    Cancelled,
}

/// Turns key events into a hotkey: modifiers are held, then one key is pressed.
#[derive(Debug, Default)]
pub struct Recorder {
    // keys whose down event was swallowed, so their up event must be swallowed too
    held: Vec<u16>,
    // keys already down when recording started; the rest of the system saw their down event
    outside: Vec<u16>,
    outcome: Option<Outcome>,
}

impl Recorder {
    pub fn new(already_down: Vec<u16>) -> Recorder {
        Recorder { outside: already_down, ..Recorder::default() }
    }

    /// Handles one key event and says whether to keep it from the rest of the system.
    pub fn key(&mut self, vk: u16, down: bool) -> bool {
        if self.outside.contains(&vk) {
            if !down {
                self.outside.retain(|&k| k != vk);
            }
            return false;
        }
        if !down {
            let ours = self.held.contains(&vk);
            self.held.retain(|&k| k != vk);
            return ours;
        }
        if self.outcome.is_some() {
            return false;
        }
        if !self.held.contains(&vk) {
            self.held.push(vk);
        }
        if hotkey::is_key_vk(vk) {
            let mods = self.modifiers();
            if mods.any() {
                self.outcome = Some(Outcome::Recorded(Hotkey { mods, vk }));
            } else if vk == ESCAPE {
                self.outcome = Some(Outcome::Cancelled);
            }
        }
        true
    }

    pub fn modifiers(&self) -> Modifiers {
        let held = |keys: &[u16]| self.held.iter().any(|k| keys.contains(k));
        Modifiers {
            ctrl: held(&[0x11, 0xA2, 0xA3]),
            alt: held(&[0x12, 0xA4, 0xA5]),
            shift: held(&[0x10, 0xA0, 0xA1]),
            win: held(&[0x5B, 0x5C]),
        }
    }

    pub fn outcome(&self) -> Option<Outcome> {
        self.outcome
    }

    /// Done and every swallowed key is released, so the hook can go without leaving a key stuck.
    pub fn finished(&self) -> bool {
        self.outcome.is_some() && self.held.is_empty()
    }
}

static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);

pub(crate) fn lock() -> MutexGuard<'static, Option<Recorder>> {
    // the hook must answer quickly and never panic, and a poisoned recorder is still usable
    RECORDER.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(windows)]
/// A low-level keyboard hook that records the next hotkey. It sees the Win key and keys that
/// are registered as hotkeys, and keeps them from Windows and other programs while recording.
/// It runs on its own thread: Windows calls the hook through that thread's message loop.
pub struct RecordingHook {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordingState {
    pub held: Modifiers,
    pub outcome: Option<Outcome>,
    pub finished: bool,
}

#[cfg(windows)]
impl RecordingHook {
    pub fn start() -> windows::core::Result<RecordingHook> {
        let already_down = (0x01..=0xFEu16).filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0).collect();
        *lock() = Some(Recorder::new(already_down));
        let (started_tx, started_rx) = mpsc::channel();
        let thread = std::thread::spawn(move || hook_thread(started_tx));
        match started_rx.recv().expect("the hook thread reports before it exits") {
            Ok(thread_id) => Ok(RecordingHook { thread_id, thread: Some(thread) }),
            Err(e) => {
                thread.join().expect("hook thread panicked");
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

#[cfg(windows)]
impl Drop for RecordingHook {
    fn drop(&mut self) {
        unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.expect("stop the hook thread");
        if let Some(thread) = self.thread.take() {
            thread.join().expect("hook thread panicked");
        }
        *lock() = None;
    }
}

#[cfg(windows)]
fn hook_thread(started: mpsc::Sender<windows::core::Result<u32>>) {
    let hook = unsafe {
        GetModuleHandleW(None)
            .and_then(|module| SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(HINSTANCE(module.0)), 0))
    };
    let hook = match hook {
        Ok(hook) => hook,
        Err(e) => {
            started.send(Err(e)).expect("start() waits for this");
            return;
        }
    };
    started.send(Ok(unsafe { GetCurrentThreadId() })).expect("start() waits for this");
    let mut msg = MSG::default();
    // the hook is called from inside GetMessageW; the loop ends on the WM_QUIT from drop()
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        unsafe { DispatchMessageW(&msg) };
    }
    unsafe {
        let _ = UnhookWindowsHookEx(hook);
    }
}

#[cfg(windows)]
unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let swallow = lock().as_mut().is_some_and(|r| r.key(info.vkCode as u16, down));
        if swallow {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Message {
    Held(Modifiers),
    Done(Outcome),
    // every swallowed key is released, so the helper can go without leaving a key stuck
    Finished,
}

fn write_message(out: &mut impl Write, message: Message) -> io::Result<()> {
    match message {
        Message::Held(m) => {
            let bit = |on: bool| if on { '1' } else { '0' };
            writeln!(out, "held {}{}{}{}", bit(m.ctrl), bit(m.alt), bit(m.shift), bit(m.win))?
        }
        Message::Done(Outcome::Recorded(hotkey)) => writeln!(out, "recorded {hotkey}")?,
        Message::Done(Outcome::Cancelled) => writeln!(out, "cancelled")?,
        Message::Finished => writeln!(out, "finished")?,
    }
    out.flush()
}

fn parse_message(line: &str) -> Result<Message, String> {
    if line == "finished" {
        return Ok(Message::Finished);
    }
    if line == "cancelled" {
        return Ok(Message::Done(Outcome::Cancelled));
    }
    if let Some(text) = line.strip_prefix("recorded ") {
        let hotkey = Hotkey::parse(text).map_err(|e| format!("the recorder sent a bad hotkey '{text}': {e}"))?;
        return Ok(Message::Done(Outcome::Recorded(hotkey)));
    }
    if let Some(bits) = line.strip_prefix("held ").filter(|b| b.len() == 4 && b.chars().all(|c| c == '0' || c == '1')) {
        let on = |i: usize| bits.as_bytes()[i] == b'1';
        return Ok(Message::Held(Modifiers { ctrl: on(0), alt: on(1), shift: on(2), win: on(3) }));
    }
    Err(format!("the recorder sent an unknown line '{line}'"))
}

/// The helper process: records one hotkey and reports it on stdout.
pub fn run_helper() -> Result<(), String> {
    let hook = RecordingHook::start().map_err(|e| format!("cannot install the keyboard hook: {e}"))?;
    // stdin closes when the settings window goes away; without this a crashed settings window
    // would leave the hook swallowing every key
    std::thread::spawn(|| {
        let _ = io::stdin().read_to_end(&mut Vec::new());
        std::process::exit(0);
    });
    let mut out = io::stdout().lock();
    let mut last_held = None;
    let mut reported = false;
    loop {
        let state = hook.state();
        if last_held != Some(state.held) && state.outcome.is_none() {
            write_message(&mut out, Message::Held(state.held)).map_err(|e| e.to_string())?;
            last_held = Some(state.held);
        }
        if let (false, Some(outcome)) = (reported, state.outcome) {
            write_message(&mut out, Message::Done(outcome)).map_err(|e| e.to_string())?;
            reported = true;
        }
        if state.finished {
            return write_message(&mut out, Message::Finished).map_err(|e| e.to_string());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Records a hotkey from the settings window. The hook runs in a helper process: a hook inside
/// the settings process gets no keys while the settings window is in front.
pub struct RecordingProcess {
    child: Child,
    shared: Arc<Mutex<Result<RecordingState, String>>>,
}

impl RecordingProcess {
    pub fn start() -> io::Result<RecordingProcess> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg(HELPER_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child.stdout.take().expect("stdout is piped");
        let idle = RecordingState { held: Modifiers::default(), outcome: None, finished: false };
        let shared = Arc::new(Mutex::new(Ok(idle)));
        let writer = Arc::clone(&shared);
        std::thread::spawn(move || read_messages(stdout, &writer));
        Ok(RecordingProcess { child, shared })
    }

    pub fn state(&self) -> Result<RecordingState, String> {
        self.shared.lock().expect("the reader thread never panics holding the lock").clone()
    }
}

fn read_messages(stdout: impl Read, shared: &Mutex<Result<RecordingState, String>>) {
    let set = |next: Result<RecordingState, String>| *shared.lock().expect("never poisoned") = next;
    for line in BufReader::new(stdout).lines() {
        let line = match line {
            Ok(line) => line,
            Err(e) => return set(Err(format!("cannot read from the recorder: {e}"))),
        };
        let current = shared.lock().expect("never poisoned").clone();
        let Ok(mut state) = current else { return };
        match parse_message(&line) {
            Ok(Message::Held(held)) => state.held = held,
            Ok(Message::Done(outcome)) => state.outcome = Some(outcome),
            Ok(Message::Finished) => state.finished = true,
            Err(e) => return set(Err(e)),
        }
        set(Ok(state));
    }
    let ended_early = shared.lock().expect("never poisoned").as_ref().is_ok_and(|s| !s.finished);
    if ended_early {
        set(Err("the recorder stopped without an answer".to_string()));
    }
}

impl Drop for RecordingProcess {
    fn drop(&mut self) {
        if self.child.try_wait().expect("check the recorder").is_none() {
            self.child.kill().expect("stop the recorder");
        }
        self.child.wait().expect("reap the recorder");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    #[cfg(windows)]
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };

    fn press(r: &mut Recorder, keys: &[(u16, bool)]) -> Vec<bool> {
        keys.iter().map(|&(vk, down)| r.key(vk, down)).collect()
    }

    fn hotkey(text: &str) -> Hotkey {
        Hotkey::parse(text).unwrap()
    }

    #[test]
    fn records_modifiers_then_a_key() {
        let mut r = Recorder::default();
        press(&mut r, &[(0xA2, true), (0xA4, true), (0xC0, true)]);
        assert_eq!(r.outcome(), Some(Outcome::Recorded(hotkey("Ctrl+Alt+Backquote"))));
    }

    #[test]
    fn records_the_win_key() {
        let mut r = Recorder::default();
        press(&mut r, &[(0x5B, true), (0x41, true)]);
        assert_eq!(r.outcome(), Some(Outcome::Recorded(hotkey("Win+A"))));
    }

    #[test]
    fn a_key_without_modifiers_keeps_waiting() {
        let mut r = Recorder::default();
        press(&mut r, &[(0x41, true), (0x41, false)]);
        assert_eq!(r.outcome(), None);
        press(&mut r, &[(0x10, true), (0x41, true)]);
        assert_eq!(r.outcome(), Some(Outcome::Recorded(hotkey("Shift+A"))));
    }

    #[test]
    fn escape_alone_cancels_but_with_modifiers_is_a_hotkey() {
        let mut r = Recorder::default();
        press(&mut r, &[(ESCAPE, true)]);
        assert_eq!(r.outcome(), Some(Outcome::Cancelled));
        let mut r = Recorder::default();
        press(&mut r, &[(0x11, true), (ESCAPE, true)]);
        assert_eq!(r.outcome(), Some(Outcome::Recorded(hotkey("Ctrl+Escape"))));
    }

    #[test]
    fn released_modifiers_no_longer_count() {
        let mut r = Recorder::default();
        press(&mut r, &[(0x11, true), (0x11, false), (0x12, true)]);
        assert_eq!(r.modifiers(), Modifiers { alt: true, ..Modifiers::default() });
    }

    #[test]
    fn swallows_every_key_it_sees_go_down_until_released() {
        let mut r = Recorder::default();
        let swallowed = press(&mut r, &[(0x5B, true), (0x45, true), (0x45, false), (0x5B, false)]);
        assert_eq!(swallowed, [true, true, true, true]);
        assert!(r.finished());
    }

    #[test]
    fn is_not_finished_while_a_swallowed_key_is_still_down() {
        let mut r = Recorder::default();
        press(&mut r, &[(0x11, true), (0x41, true), (0x41, false)]);
        assert!(r.outcome().is_some());
        assert!(!r.finished());
        press(&mut r, &[(0x11, false)]);
        assert!(r.finished());
    }

    #[test]
    fn keys_pressed_after_the_outcome_pass_through() {
        let mut r = Recorder::default();
        press(&mut r, &[(0x11, true), (0x41, true)]);
        assert_eq!(press(&mut r, &[(0x42, true), (0x42, false)]), [false, false]);
    }

    #[test]
    fn keys_down_before_recording_are_left_alone() {
        let mut r = Recorder::new(vec![0x10]);
        let passed = press(&mut r, &[(0x10, true), (0x41, true), (0x10, false)]);
        assert_eq!(passed, [false, true, false]);
        assert_eq!(r.outcome(), None);
        assert_eq!(r.modifiers(), Modifiers::default());
    }

    #[cfg(windows)]
    fn key_input(vk: u16, down: bool) -> INPUT {
        let flags = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        }
    }

    #[test]
    fn messages_survive_the_pipe() {
        let messages = [
            Message::Held(Modifiers { ctrl: true, alt: false, shift: true, win: false }),
            Message::Held(Modifiers::default()),
            Message::Done(Outcome::Recorded(hotkey("Win+Shift+Q"))),
            Message::Done(Outcome::Cancelled),
            Message::Finished,
        ];
        for message in messages {
            let mut out = Vec::new();
            write_message(&mut out, message).unwrap();
            let line = String::from_utf8(out).unwrap();
            assert_eq!(parse_message(line.trim_end()), Ok(message), "{line}");
        }
    }

    #[test]
    fn rejects_garbled_lines() {
        assert!(parse_message("held 10").is_err());
        assert!(parse_message("recorded Ctrl+Nope").is_err());
        assert!(parse_message("hello").is_err());
    }

    #[test]
    fn a_recorder_that_dies_early_is_an_error() {
        let shared = Mutex::new(Ok(RecordingState { held: Modifiers::default(), outcome: None, finished: false }));
        read_messages("held 1100\n".as_bytes(), &shared);
        assert_eq!(shared.lock().unwrap().clone(), Err("the recorder stopped without an answer".to_string()));
    }

    #[test]
    fn a_finished_recording_reads_back() {
        let shared = Mutex::new(Ok(RecordingState { held: Modifiers::default(), outcome: None, finished: false }));
        read_messages("held 1100\nrecorded Ctrl+Alt+F11\nfinished\n".as_bytes(), &shared);
        let state = shared.lock().unwrap().clone().unwrap();
        assert_eq!(state.outcome, Some(Outcome::Recorded(hotkey("Ctrl+Alt+F11"))));
        assert!(state.finished);
    }

    #[test]
    fn the_hotkey_arrives_before_the_keys_are_released() {
        let (reader, mut writer) = io::pipe().unwrap();
        let shared = Arc::new(Mutex::new(Ok(RecordingState { held: Modifiers::default(), outcome: None, finished: false })));
        let target = Arc::clone(&shared);
        let thread = std::thread::spawn(move || read_messages(reader, &target));
        writer.write_all(b"held 1100\nrecorded Ctrl+Alt+F11\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while shared.lock().unwrap().clone().unwrap().outcome.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let state = shared.lock().unwrap().clone().unwrap();
        assert_eq!(state.outcome, Some(Outcome::Recorded(hotkey("Ctrl+Alt+F11"))));
        assert!(!state.finished);
        writer.write_all(b"finished\n").unwrap();
        drop(writer);
        thread.join().unwrap();
        assert!(shared.lock().unwrap().clone().unwrap().finished);
    }

    #[cfg(windows)]
    #[test]
    fn hook_records_real_key_presses() {
        let hook = RecordingHook::start().unwrap();
        let keys = [(0x11, true), (0x12, true), (0x7A, true), (0x7A, false), (0x12, false), (0x11, false)];
        let inputs: Vec<INPUT> = keys.iter().map(|&(vk, down)| key_input(vk, down)).collect();
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        assert_eq!(sent as usize, inputs.len(), "SendInput was blocked");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !hook.state().finished && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let state = hook.state();
        assert_eq!(state.outcome, Some(Outcome::Recorded(hotkey("Ctrl+Alt+F11"))));
        assert!(state.finished);
    }
}
