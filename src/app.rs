use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use thiserror::Error;
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, InSendMessage, KillTimer, PostMessageW,
    GetForegroundWindow, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetTimer, TranslateMessage,
    EVENT_SYSTEM_MOVESIZESTART, MSG, WINDOW_EX_STYLE, WM_CLOSE, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
    WS_OVERLAPPED,
};

use crate::config::{self, AppConfig, Config, ConfigError, Monitor};
use crate::edge_trigger::{EdgeDwell, FailureLatch, Leave};
use crate::geometry::{self, Rect, Screen};
use crate::focus_watch::{self, FocusError, FocusHook, LocationHook, MoveSizeHook};
use crate::hotkey::{self, Hotkey};
use crate::http;
use crate::ipc::{self, IpcError};
use crate::quake_window::{self, PhaseKind, QuakeError, QuakeWindow, ToggleAction};
use crate::shell_worker::ShellWorker;
use crate::tray::{MenuCommand, Tray};
use crate::update::{UpdateError, Updater, Version};
use crate::win;
use crate::window_finder::{self, FindError, PendingLaunch};

const ANIM_TIMER: usize = 1;
const LAUNCH_TIMER: usize = 2;
const EDGE_TIMER: usize = 3;
const SETTLE_TIMER: usize = 4;
const UPDATE_TIMER: usize = 5;
// tools that animate a move call SetWindowPos every frame, so wait until the window stops
const SETTLE_MS: u32 = 30;
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(10);
// right after login the network is often not up yet
const FIRST_UPDATE_TICK_MS: u32 = 30_000;
// a check that found no connection is tried again at the next tick, any other after a day
const UPDATE_TICK_MS: u32 = 60 * 60 * 1000;
const UPDATE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Airquake is already running")]
    AlreadyRunning,
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Focus(#[from] FocusError),
    #[error("Windows error: {0}")]
    Win(#[from] windows::core::Error),
    #[error("cannot find the Airquake exe: {0}")]
    Exe(std::io::Error),
    #[error("cannot start Airquake again: {0}")]
    Relaunch(std::io::Error),
    #[error(transparent)]
    Update(#[from] UpdateError),
}

#[derive(Debug, Error)]
enum ActionError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Quake(#[from] QuakeError),
    #[error(transparent)]
    Find(#[from] FindError),
    #[error(transparent)]
    Win(#[from] windows::core::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Error)]
#[error("{step}: {source}")]
struct EdgeError {
    step: String,
    source: ActionError,
}

fn edge_err(step: impl Into<String>, source: impl Into<ActionError>) -> EdgeError {
    EdgeError { step: step.into(), source: source.into() }
}

struct Managed {
    cfg: AppConfig,
    registered: bool,
    window: Option<QuakeWindow>,
    pending: Option<PendingLaunch>,
    return_to: Option<HWND>,
    drag_start: Option<Rect>,
    edge: EdgeDwell,
    // shown from the edge without focus; hides when the mouse leaves, until focus pins it
    peeking: bool,
    leave: Leave,
}

struct App {
    hwnd: HWND,
    config_path: PathBuf,
    tray: Tray,
    shell: ShellWorker,
    apps: Vec<Managed>,
    settings: Option<Child>,
    // the window that had focus before the latest foreground change
    last_foreground: HWND,
    edge_timer: bool,
    edge_failure: FailureLatch,
    updates: Updates,
}

type Checked = Result<Option<Version>, UpdateError>;

struct Updates {
    updater: Updater,
    enabled: bool,
    checking: bool,
    last_check: Option<Instant>,
    ready: Option<Version>,
    restart: bool,
    cleanup_failure: FailureLatch,
    results: (Sender<Checked>, Receiver<Checked>),
}

impl Updates {
    fn new(updater: Updater) -> Updates {
        Updates { updater, enabled: false, checking: false, last_check: None, ready: None, restart: false, cleanup_failure: FailureLatch::default(), results: channel() }
    }

    fn due(&self) -> bool {
        self.enabled && !self.checking && self.last_check.is_none_or(|at| at.elapsed() >= UPDATE_INTERVAL)
    }

    /// The version to offer in the tray menu.
    fn offered(&self) -> Option<Version> {
        self.ready.filter(|_| self.enabled)
    }
}

struct SingleInstance(HANDLE);

impl SingleInstance {
    fn acquire() -> Result<SingleInstance, AppError> {
        let handle = unsafe { CreateMutexW(None, true, w!("Local\\airquake"))? };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle)? };
            return Err(AppError::AlreadyRunning);
        }
        Ok(SingleInstance(handle))
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    OpenSettings,
    Background,
}

enum Ended {
    Exit,
    // the exe on disk is a new version now
    Updated(Version),
    // the next start applies the downloaded version
    Restart,
}

pub fn run(startup: Startup) -> Result<(), AppError> {
    // here because Windows allows it only once per process
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)? };
    // read before an update renames the running exe
    let exe = std::env::current_exe().map_err(AppError::Exe)?;
    // the single instance lock is released when this returns, so the new process can take it
    let config_path = config::config_path()?;
    let updater = Updater::new(&exe, &config_path);
    let version = match run_instance(startup, config_path.clone(), &updater, None)? {
        Ended::Exit => return Ok(()),
        Ended::Restart => return relaunch(&exe, Startup::Background).map_err(AppError::Relaunch),
        Ended::Updated(version) => version,
    };
    let Err(e) = relaunch(&exe, startup) else { return Ok(()) };
    updater.roll_back()?;
    let mut problem = failed_launch_text(version, &e);
    if let Err(e) = updater.skip(version) {
        problem.push_str(&format!("\n{e}"));
    }
    match run_instance(startup, config_path, &updater, Some(problem))? {
        Ended::Exit => Ok(()),
        Ended::Restart | Ended::Updated(_) => relaunch(&exe, Startup::Background).map_err(AppError::Relaunch),
    }
}

fn failed_launch_text(version: Version, error: &std::io::Error) -> String {
    // Windows' own text can hold an unfilled "%1" and is too long for a notification
    let reason = error.raw_os_error().map_or_else(|| error.to_string(), |code| format!("Windows error {code}"));
    format!("{version} could not be started, so the old version stays in use. Airquake will try again with the next release. ({reason})")
}

fn relaunch(exe: &Path, startup: Startup) -> std::io::Result<()> {
    let mut command = Command::new(exe);
    if startup == Startup::Background {
        command.arg("--background");
    }
    let child = command.spawn()?;
    // so the settings window can open in front; fails when this process may not take the foreground
    let _ = unsafe { AllowSetForegroundWindow(child.id()) };
    Ok(())
}

/// `failed_update` is what went wrong with an update this process just rolled back.
fn run_instance(startup: Startup, config_path: PathBuf, updater: &Updater, failed_update: Option<String>) -> Result<Ended, AppError> {
    let _instance = match SingleInstance::acquire() {
        Err(AppError::AlreadyRunning) if startup == Startup::OpenSettings => {
            return match ipc::post_open_settings() {
                Ok(()) => Ok(Ended::Exit),
                // the other instance holds the mutex but has not created its window yet
                Err(IpcError::NotRunning) => Err(AppError::AlreadyRunning),
                Err(IpcError::Win(e)) => Err(e.into()),
            };
        }
        other => other?,
    };
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let cfg = config::load(&config_path)?;
    let applied = if cfg.auto_update && failed_update.is_none() { updater.apply_staged(Version::current()) } else { Ok(None) };
    if let Ok(Some(version)) = applied {
        return Ok(Ended::Updated(version));
    }
    let hwnd = create_main_window()?;
    crate::dim::register(hwnd)?;
    let tray = Tray::add(hwnd)?;
    let shell = ShellWorker::start(tray.toaster());
    let _focus = FocusHook::install(hwnd)?;
    let _move_size = MoveSizeHook::install(hwnd)?;
    let _location = LocationHook::install(hwnd)?;
    install_panic_hook();
    let last_foreground = unsafe { GetForegroundWindow() };
    let mut app = App { hwnd, config_path, tray, shell, apps: Vec::new(), settings: None, last_foreground, edge_timer: false, edge_failure: FailureLatch::default(), updates: Updates::new(updater.clone()) };
    app.apply(cfg);
    if let Some(text) = failed_update.or(applied.err().map(|e| e.to_string())) {
        app.report("update", &text);
    }
    start_timer(hwnd, UPDATE_TIMER, FIRST_UPDATE_TICK_MS)?;
    if startup == Startup::OpenSettings {
        app.on_open_settings();
    }
    let result = message_loop(&mut app);
    app.shutdown();
    result.map(|()| if app.updates.restart { Ended::Restart } else { Ended::Exit })
}

fn create_main_window() -> windows::core::Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: ipc::MAIN_CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(windows::core::Error::from_thread());
        }
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        // a hidden top-level window, because message-only windows get neither WM_ENDSESSION nor broadcasts
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            ipc::MAIN_CLASS,
            w!("Airquake"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
    if msg == ipc::WM_APP_TRAY && InSendMessage().as_bool() {
        PostMessageW(Some(hwnd), msg, wparam, lparam).expect("repost tray message");
        return LRESULT(0);
    }
    if taskbar_created != 0 && msg == taskbar_created {
        PostMessageW(Some(hwnd), ipc::WM_APP_TASKBAR_CREATED, WPARAM(0), LPARAM(0)).expect("post taskbar created");
        return LRESULT(0);
    }
    if msg == WM_ENDSESSION && wparam.0 != 0 {
        // the session is ending; there is nobody left to report restore failures to
        let _ = quake_window::restore_all();
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn message_loop(app: &mut App) -> Result<(), AppError> {
    let mut msg = MSG::default();
    loop {
        let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        match status.0 {
            -1 => return Err(windows::core::Error::from_thread().into()),
            0 => return Ok(()),
            _ => {}
        }
        match route(&msg, app.hwnd) {
            Event::Hotkey(id) => app.on_hotkey(id),
            Event::AnimTimer => app.on_anim_timer(),
            Event::LaunchTimer => app.on_launch_timer(),
            Event::EdgeTimer => app.on_edge_timer(),
            Event::SettleTimer => app.on_settle_timer(),
            Event::UpdateTimer => app.on_update_timer(),
            Event::UpdateChecked => app.on_update_checked(),
            Event::Reload => app.reload(),
            Event::Foreground(hwnd) => app.on_foreground(hwnd),
            Event::TrayMenu => app.on_tray_menu(),
            Event::OpenSettings => app.on_open_settings(),
            Event::MoveSize { started, hwnd } => app.on_move_size(started, hwnd),
            Event::Location(hwnd) => app.on_location(hwnd),
            Event::DimClick(layer) => app.on_dim_click(layer),
            Event::TaskbarCreated => {
                app.shell.readd_icon();
            }
            Event::Dispatch => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Hotkey(i32),
    AnimTimer,
    LaunchTimer,
    EdgeTimer,
    SettleTimer,
    UpdateTimer,
    UpdateChecked,
    Reload,
    Foreground(HWND),
    TrayMenu,
    OpenSettings,
    MoveSize { started: bool, hwnd: HWND },
    Location(HWND),
    DimClick(HWND),
    TaskbarCreated,
    Dispatch,
}

// COM, menus and other windows on this thread run their own timers, often with id 1
fn route(msg: &MSG, main: HWND) -> Event {
    if msg.hwnd != main {
        return Event::Dispatch;
    }
    match msg.message {
        WM_HOTKEY => Event::Hotkey(msg.wParam.0 as i32),
        WM_TIMER if msg.wParam.0 == ANIM_TIMER => Event::AnimTimer,
        WM_TIMER if msg.wParam.0 == LAUNCH_TIMER => Event::LaunchTimer,
        WM_TIMER if msg.wParam.0 == EDGE_TIMER => Event::EdgeTimer,
        WM_TIMER if msg.wParam.0 == SETTLE_TIMER => Event::SettleTimer,
        WM_TIMER if msg.wParam.0 == UPDATE_TIMER => Event::UpdateTimer,
        ipc::WM_APP_UPDATE_CHECKED => Event::UpdateChecked,
        ipc::WM_APP_RELOAD => Event::Reload,
        ipc::WM_APP_FOREGROUND => Event::Foreground(HWND(msg.lParam.0 as *mut c_void)),
        ipc::WM_APP_TRAY => match (msg.lParam.0 & 0xFFFF) as u32 {
            WM_RBUTTONUP => Event::TrayMenu,
            WM_LBUTTONDBLCLK => Event::OpenSettings,
            _ => Event::Dispatch,
        },
        ipc::WM_APP_TASKBAR_CREATED => Event::TaskbarCreated,
        ipc::WM_APP_OPEN_SETTINGS => Event::OpenSettings,
        ipc::WM_APP_LOCATION => Event::Location(HWND(msg.lParam.0 as *mut c_void)),
        ipc::WM_APP_DIM_CLICK => Event::DimClick(HWND(msg.lParam.0 as *mut c_void)),
        ipc::WM_APP_MOVE_SIZE => Event::MoveSize {
            started: msg.wParam.0 as u32 == EVENT_SYSTEM_MOVESIZESTART,
            hwnd: HWND(msg.lParam.0 as *mut c_void),
        },
        _ => Event::Dispatch,
    }
}

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        quake_window::restore_all();
        win::error_box("Airquake crashed", &info.to_string());
        default(info);
    }));
}

/// The screen to show on, plus a warning when the configured monitor is not connected.
/// `active` is the window that had focus when the hotkey was pressed, if there was one.
fn screen_for(monitor: Monitor, active: Option<HWND>) -> windows::core::Result<(Screen, Option<String>)> {
    let fallback = match (monitor, active) {
        (Monitor::Active, Some(hwnd)) => win::screen_of_window(hwnd)?,
        _ => win::screen_at_cursor()?,
    };
    let choice = match monitor {
        Monitor::Mouse | Monitor::Active => None,
        Monitor::Number(n) => Some(n),
    };
    let (screen, missing) = geometry::choose_screen(choice, &win::screens()?, fallback);
    let warning = missing.map(|n| format!("monitor {n} is not connected, showing on the monitor under the mouse"));
    Ok((screen, warning))
}

/// Slides the window out and gives focus back to the window it came from. Returns a warning when
/// the window's new place could not be saved, which does not stop the slide.
fn hide_and_return(m: &mut Managed, config_path: &Path) -> Result<Option<(String, String)>, ActionError> {
    let warning = follow_window(m, config_path, None)
        .err()
        .map(|e| (m.cfg.name.clone(), format!("could not keep the window's new place: {e}")));
    if let Some(window) = &mut m.window {
        window.hide(&m.cfg)?;
    }
    if let Some(target) = m.return_to.take() {
        quake_window::return_focus(target)?;
    }
    Ok(warning)
}

/// After a drag, or before a slide out: take where the window is now as its shown place and save
/// what the user changed. `drag_start` is where a drag began; only then can a size change be the
/// user's, since apps such as terminals adjust their own size to whole rows.
fn follow_window(m: &mut Managed, config_path: &Path, drag_start: Option<Rect>) -> Result<(), ActionError> {
    let Some(window) = &mut m.window else { return Ok(()) };
    if window.kind() != PhaseKind::Shown {
        return Ok(());
    }
    let visible = window.visible_rect()?;
    let Some(screen) = geometry::screen_for_rect(visible, &win::screens()?) else {
        return Ok(());
    };
    window.rebase(screen)?;
    let edge = m.cfg.slide_from;
    let resized = drag_start.is_some_and(|start| geometry::axis_len(start, edge) != geometry::axis_len(visible, edge));
    let next = quake_window::followed_config(&m.cfg, &screen, visible, resized);
    if next != m.cfg {
        config::update_app(config_path, &m.cfg.name, |app| {
            app.monitor = next.monitor;
            app.width_pct = next.width_pct;
            app.height_pct = next.height_pct;
        })?;
        m.cfg = next;
    }
    Ok(())
}

fn start_timer(hwnd: HWND, id: usize, ms: u32) -> windows::core::Result<()> {
    if unsafe { SetTimer(Some(hwnd), id, ms, None) } == 0 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(())
}

impl App {
    fn report(&self, name: &str, text: &str) {
        self.shell.toast(&format!("Airquake - {name}"), text);
    }

    fn apply(&mut self, cfg: Config) {
        self.updates.enabled = cfg.auto_update;
        let mut old = std::mem::take(&mut self.apps);
        for (index, m) in old.iter().enumerate() {
            if m.registered {
                if let Err(e) = hotkey::unregister(Some(self.hwnd), index as i32 + 1) {
                    self.report(&m.cfg.name, &format!("could not release hotkey {}: {e}", m.cfg.hotkey));
                }
            }
        }
        for app_cfg in cfg.apps.into_iter().filter(|a| a.enabled) {
            let index = self.apps.len();
            let hotkey = Hotkey::parse(&app_cfg.hotkey).expect("load() validated every hotkey");
            let reused = old
                .iter()
                .position(|m| config::same_name(&m.cfg.name, &app_cfg.name) && config::same_path(&m.cfg.exe, &app_cfg.exe))
                .map(|i| old.remove(i));
            let (window, pending) = reused.map_or((None, None), |m| (m.window, m.pending));
            let registered = match hotkey::register(Some(self.hwnd), index as i32 + 1, hotkey) {
                Ok(()) => true,
                Err(e) => {
                    self.report(&app_cfg.name, &format!("hotkey {} is taken by another program: {e}", app_cfg.hotkey));
                    false
                }
            };
            let managed =
                Managed { cfg: app_cfg, registered, window, pending, return_to: None, drag_start: None, edge: EdgeDwell::default(), peeking: false, leave: Leave::default() };
            self.apps.push(managed);
        }
        for m in old {
            if let Some(window) = m.window {
                if let Err(e) = window.release(&self.shell, &m.cfg.name) {
                    self.report(&m.cfg.name, &format!("could not restore window: {e}"));
                }
            }
        }
        // after the release above, so a window that just left one app can be adopted by another
        for index in 0..self.apps.len() {
            if self.apps[index].window.is_none() && self.apps[index].pending.is_none() {
                self.attach_existing(index);
            }
        }
        self.sync_edge_timer();
    }

    // polling only while some app shows at the edge; a mouse hook would cost more for every app
    fn sync_edge_timer(&mut self) {
        let wanted = self.apps.iter().any(|m| m.cfg.show_at_edge);
        if wanted == self.edge_timer {
            return;
        }
        let result = if wanted {
            start_timer(self.hwnd, EDGE_TIMER, 50)
        } else {
            unsafe { KillTimer(Some(self.hwnd), EDGE_TIMER) }
        };
        match result {
            Ok(()) => self.edge_timer = wanted,
            Err(e) => self.report("edge trigger", &e.to_string()),
        }
    }

    fn on_edge_timer(&mut self) {
        match self.poll_edges(Instant::now()) {
            Ok(()) => self.edge_failure.clear(),
            Err(e) => {
                let text = e.to_string();
                if self.edge_failure.fail(&text) {
                    self.report("edge trigger", &text);
                }
            }
        }
    }

    fn poll_edges(&mut self, now: Instant) -> Result<(), EdgeError> {
        let Some(cursor) = win::cursor_pos_if_readable().map_err(|e| edge_err("reading the mouse position", e))? else {
            return Ok(());
        };
        for index in self.edge_due(cursor, now)? {
            if let Err(e) = self.peek(index) {
                let name = self.apps[index].cfg.name.clone();
                self.report(&name, &e.to_string());
            }
        }
        self.end_peeks(cursor, now)
    }

    /// Slides a window in from the edge without taking focus. A program that is not running yet
    /// opens the usual way: a new window takes focus anyway.
    fn peek(&mut self, index: usize) -> Result<(), ActionError> {
        let m = &mut self.apps[index];
        let Some(window) = m.window.as_mut().filter(|w| w.is_alive()) else {
            return self.toggle(index);
        };
        let foreground = unsafe { GetForegroundWindow() };
        let (screen, missing) = screen_for(m.cfg.monitor, (!foreground.is_invalid()).then_some(foreground))?;
        start_timer(self.hwnd, ANIM_TIMER, 10)?;
        window.show(&m.cfg, &self.shell, screen, false)?;
        m.peeking = true;
        m.leave = Leave::default();
        if let Some(text) = missing {
            let name = m.cfg.name.clone();
            self.report(&name, &text);
        }
        Ok(())
    }

    /// Hides peeked windows the mouse has left. Focus never moved to them, so none goes back.
    fn end_peeks(&mut self, (x, y): (i32, i32), now: Instant) -> Result<(), EdgeError> {
        let mut started = false;
        for m in &mut self.apps {
            let Some(window) = &m.window else { continue };
            match window.kind() {
                PhaseKind::Hidden | PhaseKind::SlidingOut => m.peeking = false,
                PhaseKind::SlidingIn => {}
                PhaseKind::Shown if m.peeking => {
                    let frame = window.visible_rect().map_err(|e| edge_err(format!("reading {}'s window frame", m.cfg.name), e))?;
                    if m.leave.update(frame.contains(x, y), now) {
                        m.peeking = false;
                        follow_window(m, &self.config_path, None).map_err(|e| edge_err(format!("keeping {}'s window place", m.cfg.name), e))?;
                        if let Some(window) = &mut m.window {
                            window.hide(&m.cfg).map_err(|e| edge_err(format!("hiding {}", m.cfg.name), e))?;
                            started = true;
                        }
                    }
                }
                PhaseKind::Shown => {}
            }
        }
        if started {
            start_timer(self.hwnd, ANIM_TIMER, 10).map_err(|e| edge_err("starting the slide animation", e))?;
        }
        Ok(())
    }

    /// The apps whose edge the cursor has rested on long enough to slide them in.
    fn edge_due(&mut self, (x, y): (i32, i32), now: Instant) -> Result<Vec<usize>, EdgeError> {
        let screens = win::screens().map_err(|e| edge_err("listing monitors", e))?;
        let monitors: Vec<Rect> = screens.iter().map(|s| s.monitor).collect();
        let button_down = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|&vk| unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0);
        let foreground = unsafe { GetForegroundWindow() };
        let blocked = button_down || win::is_fullscreen(foreground).map_err(|e| edge_err("checking for a full-screen window", e))?;
        let mut due = Vec::new();
        for (index, m) in self.apps.iter_mut().enumerate() {
            if !m.cfg.show_at_edge {
                continue;
            }
            let hidden = m.pending.is_none()
                && m.window.as_ref().is_none_or(|w| matches!(w.kind(), PhaseKind::Hidden | PhaseKind::SlidingOut));
            let touching = hidden && !blocked && {
                let active = (!foreground.is_invalid()).then_some(foreground);
                let (screen, _) = screen_for(m.cfg.monitor, active).map_err(|e| edge_err(format!("finding {}'s monitor", m.cfg.name), e))?;
                let along = geometry::shown_rect(geometry::slide_area(&screen, m.cfg.slide_from), m.cfg.width_pct, m.cfg.height_pct, m.cfg.slide_from);
                geometry::touches_edge(x, y, screen.monitor, along, m.cfg.slide_from, &monitors)
            };
            if m.edge.update(touching, now) {
                due.push(index);
            }
        }
        Ok(due)
    }

    /// The windows apps manage now, which no other app may take.
    fn taken(&self) -> Vec<isize> {
        self.apps.iter().filter_map(|m| m.window.as_ref().map(|w| w.hwnd().0 as isize)).collect()
    }

    fn attach_existing(&mut self, index: usize) {
        let taken = self.taken();
        let cfg = &self.apps[index].cfg;
        let found = window_finder::find_existing(&cfg.exe, &cfg.title, &taken)
            .map_err(ActionError::from)
            .and_then(|hwnd| hwnd.map(QuakeWindow::adopt).transpose().map_err(ActionError::from));
        match found {
            Ok(window) => self.apps[index].window = window,
            Err(e) => {
                let name = self.apps[index].cfg.name.clone();
                self.report(&name, &e.to_string());
            }
        }
    }

    fn on_hotkey(&mut self, id: i32) {
        let Some(index) = usize::try_from(id - 1).ok().filter(|&i| i < self.apps.len()) else {
            return;
        };
        if let Err(e) = self.toggle(index) {
            let name = self.apps[index].cfg.name.clone();
            self.report(&name, &e.to_string());
        }
    }

    fn toggle(&mut self, index: usize) -> Result<(), ActionError> {
        let hwnd = self.hwnd;
        let foreground = unsafe { GetForegroundWindow() };
        let taken = self.taken();
        let m = &mut self.apps[index];
        if m.pending.is_some() {
            return Ok(());
        }
        if m.window.as_ref().is_some_and(|w| !w.is_alive()) {
            if let Some(dead) = m.window.take() {
                dead.release(&self.shell, &m.cfg.name)?;
            }
        }
        if m.window.is_none() {
            match window_finder::find_existing(&m.cfg.exe, &m.cfg.title, &taken)? {
                Some(found) => m.window = Some(QuakeWindow::adopt(found)?),
                None => {
                    m.pending = Some(window_finder::launch(&m.cfg.exe, &m.cfg.args)?);
                    m.return_to = quake_window::focus_target(foreground, None);
                    start_timer(hwnd, LAUNCH_TIMER, 100)?;
                    return Ok(());
                }
            }
        }
        let Some(window) = &m.window else {
            return Ok(());
        };
        let action = quake_window::toggle_action(window.kind(), window.is_focused());
        // before the action: show() starts the slide and can still fail afterwards when Windows refuses focus
        start_timer(hwnd, ANIM_TIMER, 10)?;
        let mut warning = None;
        match action {
            ToggleAction::Show => {
                if let Some(window) = &m.window {
                    m.return_to = quake_window::focus_target(foreground, Some(window.hwnd()));
                }
                let (screen, missing) = screen_for(m.cfg.monitor, m.return_to)?;
                warning = missing.map(|text| (m.cfg.name.clone(), text));
                if let Some(window) = &mut m.window {
                    window.show(&m.cfg, &self.shell, screen, true)?;
                }
            }
            ToggleAction::Hide => warning = hide_and_return(m, &self.config_path)?,
            ToggleAction::Focus => {
                // the window the user moved to while this one stayed shown is the one to go back to
                if let Some(target) = quake_window::focus_target(foreground, Some(window.hwnd())) {
                    m.return_to = Some(target);
                }
                window.focus()?;
            }
        }
        if let Some((name, text)) = warning {
            self.report(&name, &text);
        }
        Ok(())
    }

    fn on_launch_timer(&mut self) {
        let mut waiting = false;
        let mut problems = Vec::new();
        let mut taken = self.taken();
        for m in &mut self.apps {
            let Some(pending) = &m.pending else { continue };
            match window_finder::poll(pending, &taken) {
                Ok(Some(found)) => {
                    m.pending = None;
                    taken.push(found.0 as isize);
                    let shown = screen_for(m.cfg.monitor, m.return_to).map_err(ActionError::from).and_then(|(screen, missing)| {
                        if let Some(text) = missing {
                            problems.push((m.cfg.name.clone(), text));
                        }
                        let mut window = QuakeWindow::adopt(found)?;
                        let result = window.show(&m.cfg, &self.shell, screen, true);
                        m.window = Some(window);
                        Ok(result?)
                    });
                    if let Err(e) = shown {
                        problems.push((m.cfg.name.clone(), e.to_string()));
                    }
                }
                Ok(None) if pending.started.elapsed() > LAUNCH_TIMEOUT => {
                    m.pending = None;
                    problems.push((m.cfg.name.clone(), format!("no window found within {}s", LAUNCH_TIMEOUT.as_secs())));
                }
                Ok(None) => waiting = true,
                Err(e) => {
                    m.pending = None;
                    problems.push((m.cfg.name.clone(), e.to_string()));
                }
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
        if !waiting {
            if let Err(e) = unsafe { KillTimer(Some(self.hwnd), LAUNCH_TIMER) } {
                self.report("timer", &e.to_string());
            }
        }
        if let Err(e) = start_timer(self.hwnd, ANIM_TIMER, 10) {
            self.report("timer", &e.to_string());
        }
    }

    fn on_anim_timer(&mut self) {
        let now = Instant::now();
        let mut animating = false;
        let mut problems = Vec::new();
        for m in &mut self.apps {
            if m.window.as_ref().is_some_and(|w| !w.is_alive()) {
                if let Some(dead) = m.window.take() {
                    if let Err(e) = dead.release(&self.shell, &m.cfg.name) {
                        problems.push((m.cfg.name.clone(), e.to_string()));
                    }
                }
                continue;
            }
            if let Some(window) = &mut m.window {
                match window.step(now) {
                    Ok(still) => animating |= still,
                    Err(e) => problems.push((m.cfg.name.clone(), e.to_string())),
                }
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
        if !animating {
            if let Err(e) = unsafe { KillTimer(Some(self.hwnd), ANIM_TIMER) } {
                self.report("timer", &e.to_string());
            }
        }
    }

    fn on_foreground(&mut self, foreground: HWND) {
        let foreground_pid = win::window_pid(foreground);
        let previous = std::mem::replace(&mut self.last_foreground, foreground);
        let mut problems = Vec::new();
        for m in &mut self.apps {
            let Some(window) = &m.window else { continue };
            let visible = matches!(window.kind(), PhaseKind::Shown | PhaseKind::SlidingIn);
            // focus can come back by a click as well as by the hotkey; either way the window it came
            // from is the one to return to
            if visible && foreground_pid == window.pid() {
                m.peeking = false;
            }
            if visible && foreground_pid == window.pid() && win::window_pid(previous) != window.pid() {
                if let Some(target) = quake_window::focus_target(previous, Some(window.hwnd())) {
                    m.return_to = Some(target);
                }
            }
            if !visible || !focus_watch::should_hide(window.pid(), foreground_pid, m.cfg.hides_on_focus_loss()) {
                continue;
            }
            if let Err(e) = follow_window(m, &self.config_path, None) {
                problems.push((m.cfg.name.clone(), format!("could not keep the window's new place: {e}")));
            }
            if let Some(window) = &mut m.window {
                if let Err(e) = window.hide(&m.cfg) {
                    problems.push((m.cfg.name.clone(), e.to_string()));
                }
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
        if let Err(e) = start_timer(self.hwnd, ANIM_TIMER, 10) {
            self.report("timer", &e.to_string());
        }
    }

    fn on_dim_click(&mut self, layer: HWND) {
        let Some(m) = self.apps.iter_mut().find(|m| m.window.as_ref().and_then(QuakeWindow::dim_hwnd) == Some(layer)) else {
            return;
        };
        m.peeking = false;
        let name = m.cfg.name.clone();
        let result = hide_and_return(m, &self.config_path).and_then(|warning| {
            start_timer(self.hwnd, ANIM_TIMER, 10)?;
            Ok(warning)
        });
        match result {
            Ok(Some((name, text))) => self.report(&name, &text),
            Ok(None) => {}
            Err(e) => self.report(&name, &e.to_string()),
        }
    }

    fn on_location(&mut self, hwnd: HWND) {
        let Some(m) = self.apps.iter_mut().find(|m| m.window.as_ref().is_some_and(|w| w.hwnd() == hwnd)) else {
            return;
        };
        let mut problems = Vec::new();
        if let Some(Err(e)) = m.window.as_mut().map(QuakeWindow::follow_dim) {
            problems.push(format!("could not move the dim layer: {e}"));
        }
        // a mouse drag is handled when it ends; this catches moves without one, like Win+Shift+Arrow.
        // Each change restarts the timer, so the snap waits for the last frame of an animated move.
        if m.drag_start.is_none() {
            let moved = match &m.window {
                Some(window) => window.changed_monitor().map_err(ActionError::from),
                None => Ok(false),
            };
            let result = moved.and_then(|moved| if moved { Ok(start_timer(self.hwnd, SETTLE_TIMER, SETTLE_MS)?) } else { Ok(()) });
            if let Err(e) = result {
                problems.push(format!("could not keep the window's new place: {e}"));
            }
        }
        let name = m.cfg.name.clone();
        for text in problems {
            self.report(&name, &text);
        }
    }

    fn on_settle_timer(&mut self) {
        if let Err(e) = unsafe { KillTimer(Some(self.hwnd), SETTLE_TIMER) } {
            self.report("Airquake", &format!("could not stop the settle timer: {e}"));
        }
        let mut problems = Vec::new();
        for m in &mut self.apps {
            if m.drag_start.is_some() {
                continue;
            }
            let moved = match &m.window {
                Some(window) => window.changed_monitor().map_err(ActionError::from),
                None => Ok(false),
            };
            let result = moved.and_then(|moved| if moved { follow_window(m, &self.config_path, None) } else { Ok(()) });
            if let Err(e) = result {
                problems.push((m.cfg.name.clone(), format!("could not keep the window's new place: {e}")));
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
    }

    fn on_move_size(&mut self, started: bool, hwnd: HWND) {
        let Some(m) = self.apps.iter_mut().find(|m| m.window.as_ref().is_some_and(|w| w.hwnd() == hwnd)) else {
            return;
        };
        let result = match (started, &m.window) {
            (true, Some(window)) => match window.visible_rect() {
                Ok(rect) => {
                    m.drag_start = Some(rect);
                    Ok(())
                }
                Err(e) => Err(ActionError::from(e)),
            },
            (true, None) => Ok(()),
            (false, _) => {
                let start = m.drag_start.take();
                follow_window(m, &self.config_path, start)
            }
        };
        if let Err(e) = result {
            let name = m.cfg.name.clone();
            self.report(&name, &format!("could not keep the window's new size or place: {e}"));
        }
    }

    fn on_tray_menu(&mut self) {
        match self.tray.show_menu(self.updates.offered()) {
            Ok(Some(MenuCommand::Settings)) => self.on_open_settings(),
            Ok(Some(MenuCommand::ShowAll)) => self.show_all(),
            Ok(Some(MenuCommand::Reload)) => self.reload(),
            Ok(Some(MenuCommand::Update)) => self.restart_to_update(),
            Ok(Some(MenuCommand::Exit)) => unsafe { PostQuitMessage(0) },
            Ok(None) => {}
            Err(e) => self.report("tray", &e.to_string()),
        }
    }

    fn restart_to_update(&mut self) {
        // the new process exits on a config it can't load, and by then this one is gone
        if let Err(e) = config::load(&self.config_path) {
            self.report("update", &format!("not restarted, fix the config first. {e}"));
            return;
        }
        self.updates.restart = true;
        unsafe { PostQuitMessage(0) }
    }

    fn on_update_timer(&mut self) {
        if let Err(e) = start_timer(self.hwnd, UPDATE_TIMER, UPDATE_TICK_MS) {
            self.report("update", &e.to_string());
        }
        // an open tray menu swallows posted messages, so a result may still be waiting here
        self.on_update_checked();
        // by the first tick the version that was replaced has long exited
        match self.updates.updater.remove_old() {
            Ok(()) => self.updates.cleanup_failure.clear(),
            Err(e) => {
                let text = e.to_string();
                if self.updates.cleanup_failure.fail(&text) {
                    self.report("update", &text);
                }
            }
        }
        if !self.updates.due() {
            return;
        }
        self.updates.checking = true;
        let (updater, results, hwnd) = (self.updates.updater.clone(), self.updates.results.0.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let checked = updater.check(Version::current(), http::get);
            // both fail only when Airquake exited during the download
            let _ = results.send(checked);
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), ipc::WM_APP_UPDATE_CHECKED, WPARAM(0), LPARAM(0)) };
        });
    }

    fn on_update_checked(&mut self) {
        let Ok(checked) = self.updates.results.1.try_recv() else { return };
        self.updates.checking = false;
        if matches!(&checked, Err(e) if e.is_temporary()) {
            return;
        }
        self.updates.last_check = Some(Instant::now());
        match checked {
            Ok(ready) => {
                let before = std::mem::replace(&mut self.updates.ready, ready);
                if let Some(version) = self.updates.offered().filter(|v| before != Some(*v)) {
                    let text = "It is used the next time Airquake starts. To use it now, pick Restart to update in the tray menu.";
                    self.shell.info(&format!("Airquake {version} is ready"), text);
                }
            }
            Err(e) => self.report("update", &e.to_string()),
        }
    }

    fn on_open_settings(&mut self) {
        if let Err(e) = self.open_settings() {
            self.report("settings", &e.to_string());
        }
    }

    fn open_settings(&mut self) -> Result<(), ActionError> {
        if let Some(child) = &mut self.settings {
            if child.try_wait()?.is_none() {
                let pid = child.id();
                for hwnd in win::top_level_windows()? {
                    if win::is_candidate(hwnd) && win::window_pid(hwnd) == pid {
                        unsafe {
                            let _ = SetForegroundWindow(hwnd);
                        }
                    }
                }
                return Ok(());
            }
        }
        let exe = std::env::current_exe()?;
        let child = Command::new(exe).arg("--settings").spawn()?;
        // fails when Airquake itself may not take the foreground; the window then opens behind others
        let _ = unsafe { AllowSetForegroundWindow(child.id()) };
        self.settings = Some(child);
        Ok(())
    }

    /// Closes the settings window along with Airquake. It gets a normal close first, then is ended
    /// if it has not gone after a moment.
    fn close_settings(&mut self) -> Result<(), ActionError> {
        let Some(mut child) = self.settings.take() else { return Ok(()) };
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        let pid = child.id();
        for hwnd in win::top_level_windows()? {
            if win::is_candidate(hwnd) && win::window_pid(hwnd) == pid {
                unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))? };
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        child.kill()?;
        child.wait()?;
        Ok(())
    }

    fn show_all(&mut self) {
        let mut problems = Vec::new();
        let active = unsafe { GetForegroundWindow() };
        let active = (!active.is_invalid()).then_some(active);
        for m in &mut self.apps {
            let Some(window) = &mut m.window else { continue };
            if matches!(window.kind(), PhaseKind::Hidden | PhaseKind::SlidingOut) {
                let shown = screen_for(m.cfg.monitor, active).map_err(ActionError::from).and_then(|(screen, missing)| {
                    if let Some(text) = missing {
                        problems.push((m.cfg.name.clone(), text));
                    }
                    Ok(window.show(&m.cfg, &self.shell, screen, true)?)
                });
                if let Err(e) = shown {
                    problems.push((m.cfg.name.clone(), e.to_string()));
                }
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
        if let Err(e) = start_timer(self.hwnd, ANIM_TIMER, 10) {
            self.report("timer", &e.to_string());
        }
    }

    fn reload(&mut self) {
        match config::load(&self.config_path) {
            Ok(cfg) => self.apply(cfg),
            Err(e) => self.report("config", &format!("config not reloaded, old bindings stay active. {e}")),
        }
    }

    fn shutdown(&mut self) {
        let mut failures = Vec::new();
        if let Err(e) = self.close_settings() {
            failures.push(format!("settings window - {e}"));
        }
        for (index, m) in self.apps.iter().enumerate() {
            if m.registered {
                if let Err(e) = hotkey::unregister(Some(self.hwnd), index as i32 + 1) {
                    failures.push(format!("{} hotkey - {e}", m.cfg.name));
                }
            }
        }
        for m in self.apps.drain(..) {
            if let Some(window) = m.window {
                if let Err(e) = window.release(&self.shell, &m.cfg.name) {
                    failures.push(format!("{} - {e}", m.cfg.name));
                }
            }
        }
        failures.extend(quake_window::restore_all().into_iter().map(|e| e.to_string()));
        if let Err(e) = self.shell.finish() {
            failures.push(e.to_string());
        }
        if !failures.is_empty() {
            win::error_box("Airquake could not restore everything", &failures.join("\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{EVENT_SYSTEM_MOVESIZEEND, WM_LBUTTONUP};

    fn msg(hwnd: HWND, message: u32, wparam: usize) -> MSG {
        MSG { hwnd, message, wParam: WPARAM(wparam), ..Default::default() }
    }

    #[test]
    fn own_timers_are_routed() {
        let main = HWND(1 as *mut c_void);
        assert_eq!(route(&msg(main, WM_TIMER, ANIM_TIMER), main), Event::AnimTimer);
        assert_eq!(route(&msg(main, WM_TIMER, LAUNCH_TIMER), main), Event::LaunchTimer);
        assert_eq!(route(&msg(main, WM_TIMER, EDGE_TIMER), main), Event::EdgeTimer);
        assert_eq!(route(&msg(main, WM_TIMER, SETTLE_TIMER), main), Event::SettleTimer);
        let moved = MSG { lParam: LPARAM(42), ..msg(main, ipc::WM_APP_LOCATION, 0) };
        assert_eq!(route(&moved, main), Event::Location(HWND(42 as *mut c_void)));
    }

    #[test]
    fn a_failed_launch_is_explained_with_the_error_code() {
        let text = failed_launch_text("0.4.9".parse().unwrap(), &std::io::Error::from_raw_os_error(193));
        assert_eq!(
            text,
            "0.4.9 could not be started, so the old version stays in use. Airquake will try again with the next release. (Windows error 193)"
        );
    }

    #[test]
    fn tray_right_click_opens_the_menu_and_double_click_the_settings() {
        let main = HWND(1 as *mut c_void);
        let tray = |event: u32| route(&MSG { lParam: LPARAM(event as isize), ..msg(main, ipc::WM_APP_TRAY, 0) }, main);
        assert_eq!(tray(WM_RBUTTONUP), Event::TrayMenu);
        assert_eq!(tray(WM_LBUTTONDBLCLK), Event::OpenSettings);
        assert_eq!(tray(WM_LBUTTONUP), Event::Dispatch);
    }

    #[test]
    fn update_messages_are_routed() {
        let main = HWND(1 as *mut c_void);
        assert_eq!(route(&msg(main, WM_TIMER, UPDATE_TIMER), main), Event::UpdateTimer);
        assert_eq!(route(&msg(main, ipc::WM_APP_UPDATE_CHECKED, 0), main), Event::UpdateChecked);
    }

    #[test]
    fn updates_are_checked_once_a_day_and_offered_only_while_enabled() {
        let mut updates = Updates::new(Updater::new(Path::new("airquake.exe"), Path::new("config.json")));
        updates.ready = Some(Version::current());
        assert!(!updates.due() && updates.offered().is_none());
        updates.enabled = true;
        assert!(updates.due() && updates.offered().is_some());
        updates.checking = true;
        assert!(!updates.due());
        updates.checking = false;
        updates.last_check = Some(Instant::now());
        assert!(!updates.due());
    }

    #[test]
    fn other_windows_timers_with_same_id_are_dispatched() {
        let main = HWND(1 as *mut c_void);
        let other = HWND(2 as *mut c_void);
        assert_eq!(route(&msg(other, WM_TIMER, ANIM_TIMER), main), Event::Dispatch);
        assert_eq!(route(&msg(other, WM_TIMER, LAUNCH_TIMER), main), Event::Dispatch);
    }

    #[test]
    fn app_messages_for_other_windows_are_dispatched() {
        let main = HWND(1 as *mut c_void);
        let other = HWND(2 as *mut c_void);
        assert_eq!(route(&msg(other, ipc::WM_APP_RELOAD, 0), main), Event::Dispatch);
        assert_eq!(route(&msg(main, ipc::WM_APP_RELOAD, 0), main), Event::Reload);
    }

    #[test]
    fn open_settings_request_is_routed() {
        let main = HWND(1 as *mut c_void);
        let other = HWND(2 as *mut c_void);
        assert_eq!(route(&msg(main, ipc::WM_APP_OPEN_SETTINGS, 0), main), Event::OpenSettings);
        assert_eq!(route(&msg(other, ipc::WM_APP_OPEN_SETTINGS, 0), main), Event::Dispatch);
    }

    #[test]
    fn move_size_events_carry_the_window_and_whether_the_drag_started() {
        let main = HWND(1 as *mut c_void);
        let window = HWND(7 as *mut c_void);
        let mut start = msg(main, ipc::WM_APP_MOVE_SIZE, EVENT_SYSTEM_MOVESIZESTART as usize);
        start.lParam = LPARAM(7);
        assert_eq!(route(&start, main), Event::MoveSize { started: true, hwnd: window });
        let mut end = msg(main, ipc::WM_APP_MOVE_SIZE, EVENT_SYSTEM_MOVESIZEEND as usize);
        end.lParam = LPARAM(7);
        assert_eq!(route(&end, main), Event::MoveSize { started: false, hwnd: window });
    }

    #[test]
    fn hotkey_carries_its_id() {
        let main = HWND(1 as *mut c_void);
        assert_eq!(route(&msg(main, WM_HOTKEY, 3), main), Event::Hotkey(3));
    }
}
