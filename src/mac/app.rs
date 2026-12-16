//! The Airquake process on macOS: a menu bar icon, global hotkeys and the windows it manages.
//!
//! AppKit wants its events handled on the main thread. Airquake pumps them itself and does its
//! own work between events, the way the Windows version runs timers from its message loop.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use objc2::rc::autoreleasepool;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSEventMask, NSEventType, NSRunningApplication,
    NSWorkspace,
};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode};
use thiserror::Error;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use super::alert;
use super::ax::{self, Element};
use super::finder::{self, PendingLaunch};
use super::ipc::{self, AcquireError, Instance, IpcError, Request};
use super::keys;
use super::proxy;
use super::quake::{self, PhaseKind, QuakeWindow, ToggleAction};
use super::screens;
use super::MacError;
use crate::config::{self, AppConfig, Config, ConfigError, Monitor};
use crate::edge_trigger::{EdgeDwell, FailureLatch, Leave};
use crate::geometry::{self, Rect, Screen};
use crate::hotkey::Hotkey;

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(10);
const FRAME: Duration = Duration::from_millis(8);
const POLL: Duration = Duration::from_millis(50);
const LAUNCH_POLL: Duration = Duration::from_millis(100);

// set from a signal handler, which may do nothing else; the loop sees it within one poll
static TERMINATE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_terminate(_signal: libc::c_int) {
    TERMINATE.store(true, Ordering::SeqCst);
}

/// kill, logout and Ctrl+C end Airquake the normal way, so the windows it hid come back.
fn handle_terminate_signals() -> Result<(), MacError> {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let handler = on_terminate as extern "C" fn(libc::c_int) as libc::sighandler_t;
        if unsafe { libc::signal(signal, handler) } == libc::SIG_ERR {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Airquake is already running")]
    AlreadyRunning,
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Mac(#[from] MacError),
    #[error(transparent)]
    Ipc(#[from] IpcError),
    #[error("cannot use global hotkeys: {0}")]
    Hotkeys(#[from] global_hotkey::Error),
    #[error("cannot add the menu bar icon: {0}")]
    Tray(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    OpenSettings,
    Background,
}

/// Where focus goes back to: the app, and the window in it that had focus.
struct FocusTarget {
    pid: i32,
    window: Option<Element>,
}

struct Managed {
    cfg: AppConfig,
    hotkey: Option<HotKey>,
    window: Option<QuakeWindow>,
    pending: Option<PendingLaunch>,
    return_to: Option<FocusTarget>,
    // given focus once the slide out ends: an app activated earlier comes to the front and
    // covers the window while it slides
    returning: Option<FocusTarget>,
    edge: EdgeDwell,
    // shown from the edge without focus; hides when the mouse leaves, until focus pins it
    peeking: bool,
    leave: Leave,
}

struct MenuIds {
    settings: MenuId,
    show_all: MenuId,
    reload: MenuId,
    quit: MenuId,
}

struct App {
    config_path: PathBuf,
    hotkeys: GlobalHotKeyManager,
    apps: Vec<Managed>,
    settings: Option<Child>,
    last_front: i32,
    own_pid: i32,
    edge_failure: FailureLatch,
    dim_failure: FailureLatch,
    next_poll: Instant,
    next_launch_poll: Instant,
    quit: bool,
}

pub fn run(startup: Startup) -> Result<(), AppError> {
    let instance = match Instance::acquire() {
        Ok(instance) => instance,
        Err(AcquireError::AlreadyRunning) if startup == Startup::OpenSettings => {
            return match ipc::post_open_settings() {
                Ok(()) => Ok(()),
                // the other instance holds the lock but has not opened its socket yet
                Err(IpcError::NotRunning) => Err(AppError::AlreadyRunning),
                Err(e) => Err(e.into()),
            };
        }
        Err(AcquireError::AlreadyRunning) => return Err(AppError::AlreadyRunning),
        Err(AcquireError::Ipc(e)) => return Err(e.into()),
    };
    let mtm = MainThreadMarker::new().ok_or(MacError::NotMainThread("Airquake"))?;
    let ns_app = NSApplication::sharedApplication(mtm);
    // a menu bar app: no Dock icon and no menu bar of its own
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    ns_app.finishLaunching();
    let config_path = config::config_path()?;
    let cfg = config::load(&config_path)?;
    let (_tray, menu) = add_tray()?;
    install_panic_hook();
    handle_terminate_signals()?;
    let hotkeys = GlobalHotKeyManager::new()?;
    let mut app = App {
        config_path,
        hotkeys,
        apps: Vec::new(),
        settings: None,
        last_front: frontmost_pid(),
        own_pid: std::process::id() as i32,
        edge_failure: FailureLatch::default(),
        dim_failure: FailureLatch::default(),
        next_poll: Instant::now(),
        next_launch_poll: Instant::now(),
        quit: false,
    };
    if !ax::is_trusted(true) {
        app.report("Airquake", &MacError::NotTrusted.to_string());
    } else if cfg.apps.iter().any(|a| a.enabled && a.smooth_slide) && !proxy::can_capture(true) {
        app.report(
            "Airquake",
            "Smooth slide needs Screen Recording permission. Until it is on, windows slide as far as macOS lets them. Turn it on in System Settings > Privacy & Security > Screen Recording, then start Airquake again",
        );
    }
    app.apply(cfg);
    if startup == Startup::OpenSettings {
        app.on_open_settings();
    }
    while !app.quit && !TERMINATE.load(Ordering::SeqCst) {
        pump(&ns_app, &mut app, mtm);
        app.tick(&instance, &menu);
    }
    app.shutdown();
    Ok(())
}

fn add_tray() -> Result<(TrayIcon, MenuIds), AppError> {
    let tray_err = |e: &dyn std::fmt::Display| AppError::Tray(e.to_string());
    let settings = MenuItem::new("Settings...", true, None);
    let show_all = MenuItem::new("Show all", true, None);
    let reload = MenuItem::new("Reload config", true, None);
    let quit = MenuItem::new("Quit Airquake", true, None);
    let menu = Menu::new();
    menu.append_items(&[&settings, &show_all, &reload, &PredefinedMenuItem::separator(), &quit]).map_err(|e| tray_err(&e))?;
    let png = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/airquake-menubar.png")).map_err(|e| tray_err(&e))?;
    let icon = Icon::from_rgba(png.rgba, png.width, png.height).map_err(|e| tray_err(&e))?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(true)
        .with_icon_templated(icon)
        .with_tooltip("Airquake")
        .build()
        .map_err(|e| tray_err(&e))?;
    let ids = MenuIds { settings: settings.id().clone(), show_all: show_all.id().clone(), reload: reload.id().clone(), quit: quit.id().clone() };
    Ok((tray, ids))
}

/// Handles the AppKit events that arrive within the wait, then returns for Airquake's own work.
fn pump(ns_app: &NSApplication, app: &mut App, mtm: MainThreadMarker) {
    let wait = if app.animating() { FRAME } else { app.next_poll.saturating_duration_since(Instant::now()).min(POLL) };
    autoreleasepool(|_| {
        let mut until = NSDate::dateWithTimeIntervalSinceNow(wait.as_secs_f64());
        let mode = unsafe { NSDefaultRunLoopMode };
        while let Some(event) = ns_app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), mode, true) {
            let dim_click = matches!(event.r#type(), NSEventType::LeftMouseDown | NSEventType::RightMouseDown)
                && app.on_dim_click(event.windowNumber());
            if !dim_click {
                ns_app.sendEvent(&event);
            }
            // take what is queued already, but do not wait again
            until = NSDate::distantPast();
        }
        ns_app.updateWindows();
    });
    let _ = mtm;
}

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        quake::restore_all();
        alert::error_box("Airquake crashed", &info.to_string());
        default(info);
    }));
}

fn frontmost_pid() -> i32 {
    NSWorkspace::sharedWorkspace().frontmostApplication().map_or(0, |a| a.processIdentifier())
}

fn focus_target_now(own_pid: i32) -> Option<FocusTarget> {
    let pid = frontmost_pid();
    if pid == 0 || pid == own_pid {
        return None;
    }
    let window = Element::application(pid).focused_window().ok().flatten();
    Some(FocusTarget { pid, window })
}

/// The apps whose windows Airquake has sent away or is sending away.
fn away_pids(apps: &[Managed]) -> Vec<i32> {
    apps.iter()
        .filter_map(|m| m.window.as_ref())
        .filter(|w| matches!(w.kind(), PhaseKind::Hidden | PhaseKind::SlidingOut))
        .map(QuakeWindow::pid)
        .collect()
}

/// `away` from `away_pids`: activating one of those apps would unhide its window behind
/// Airquake's back, so focus does not go back to them.
fn return_when_hidden(m: &mut Managed, away: &[i32]) -> Result<(), MacError> {
    match m.window.as_ref().map(QuakeWindow::kind) {
        Some(PhaseKind::SlidingOut) => Ok(()),
        Some(PhaseKind::Hidden) | None => match m.returning.take() {
            Some(target) if !away.contains(&target.pid) => return_focus(&target),
            _ => Ok(()),
        },
        // shown again before the slide out ended, so focus stays
        Some(PhaseKind::Shown | PhaseKind::SlidingIn) => {
            m.returning = None;
            Ok(())
        }
    }
}

fn front_is_full_screen(front: i32) -> Result<bool, MacError> {
    if front == 0 {
        return Ok(false);
    }
    Ok(Element::application(front).focused_window()?.map(|w| w.is_full_screen()).transpose()?.unwrap_or(false))
}

fn return_focus(target: &FocusTarget) -> Result<(), MacError> {
    let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid) else {
        return Ok(());
    };
    if running.isTerminated() {
        return Ok(());
    }
    // a request only, which macOS 14 and later may turn down; the AX calls below do the work
    running.activateWithOptions(NSApplicationActivationOptions::empty());
    let app = Element::application(target.pid);
    app.set_frontmost()?;
    if let Some(window) = target.window.as_ref().filter(|w| w.is_alive()) {
        window.raise()?;
    }
    Ok(())
}

fn active_screen(pid: i32) -> Result<Option<Screen>, MacError> {
    if pid == 0 {
        return Ok(None);
    }
    let Some(window) = Element::application(pid).focused_window()? else { return Ok(None) };
    Ok(geometry::screen_for_rect(window.frame()?, &screens::screens()?))
}

/// The screen to show on, plus a warning when the configured monitor is not connected.
fn screen_for(monitor: Monitor, active_pid: i32) -> Result<(Screen, Option<String>), MacError> {
    let fallback = match monitor {
        Monitor::Active => match active_screen(active_pid)? {
            Some(screen) => screen,
            None => screens::screen_at_cursor()?,
        },
        _ => screens::screen_at_cursor()?,
    };
    let choice = match monitor {
        Monitor::Mouse | Monitor::Active => None,
        Monitor::Number(n) => Some(n),
    };
    let (screen, missing) = geometry::choose_screen(choice, &screens::screens()?, fallback);
    let warning = missing.map(|n| format!("monitor {n} is not connected, showing on the monitor under the mouse"));
    Ok((screen, warning))
}

/// Before a slide out: take where the window is now as its shown place and save what the user
/// changed. macOS reports no drag start, so a size along the slide axis that differs from the
/// one the app settled at counts as the user's resize.
fn follow_window(m: &mut Managed, config_path: &Path) -> Result<(), ActionError> {
    let Some(window) = &mut m.window else { return Ok(()) };
    if window.kind() != PhaseKind::Shown {
        return Ok(());
    }
    let visible = window.visible_rect()?;
    let Some(screen) = geometry::screen_for_rect(visible, &screens::screens()?) else {
        return Ok(());
    };
    let edge = m.cfg.slide_from;
    let resized = window.resized_by_user(visible);
    window.rebase(screen)?;
    let mut next = quake::followed_config(&m.cfg, &screen, visible, resized);
    if resized {
        // followed_config measures against the Windows slide area; the Mac one starts below the menu bar
        let area = quake::slide_area(&screen, edge);
        match edge {
            geometry::Edge::Top | geometry::Edge::Bottom => next.height_pct = geometry::size_pct(visible.height, area.height),
            geometry::Edge::Left | geometry::Edge::Right => next.width_pct = geometry::size_pct(visible.width, area.width),
        }
    }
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

#[derive(Debug, Error)]
enum ActionError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Mac(#[from] MacError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Slides the window out and gives focus back to the window it came from. Returns a warning when
/// the window's new place could not be saved, which does not stop the slide.
fn hide_and_return(m: &mut Managed, away: &[i32], config_path: &Path) -> Result<Option<String>, ActionError> {
    let warning = follow_window(m, config_path).err().map(|e| format!("could not keep the window's new place: {e}"));
    m.returning = m.return_to.take();
    if let Some(window) = &mut m.window {
        window.hide(&m.cfg)?;
    }
    return_when_hidden(m, away)?;
    Ok(warning)
}

impl App {
    fn report(&self, name: &str, text: &str) {
        alert::toast(&format!("Airquake - {name}"), text);
    }

    fn animating(&self) -> bool {
        self.apps.iter().any(|m| m.window.as_ref().is_some_and(QuakeWindow::animating))
    }

    fn taken(&self) -> Vec<u32> {
        self.apps.iter().filter_map(|m| m.window.as_ref().map(QuakeWindow::id)).collect()
    }

    fn tick(&mut self, instance: &Instance, menu: &MenuIds) {
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            if event.state == HotKeyState::Pressed {
                self.on_hotkey(event.id);
            }
        }
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            self.on_menu(&event.id, menu);
        }
        match instance.requests() {
            Ok(requests) => {
                for request in requests {
                    match request {
                        Request::Reload => self.reload(),
                        Request::OpenSettings => self.on_open_settings(),
                    }
                }
            }
            Err(e) => self.report("Airquake", &format!("a request from the settings window failed: {e}")),
        }
        self.on_anim_frame();
        let now = Instant::now();
        if now >= self.next_launch_poll && self.apps.iter().any(|m| m.pending.is_some()) {
            self.next_launch_poll = now + LAUNCH_POLL;
            self.on_launch_poll();
        }
        if now >= self.next_poll {
            self.next_poll = now + POLL;
            self.drop_dead_windows();
            let front = frontmost_pid();
            if front != self.last_front {
                self.on_foreground(front);
            }
            self.move_dims();
            if self.apps.iter().any(|m| m.cfg.show_at_edge) {
                self.on_edge_poll(now);
            }
        }
    }

    fn move_dims(&mut self) {
        match self.try_move_dims() {
            Ok(()) => self.dim_failure.clear(),
            Err(e) => {
                let text = e.to_string();
                if self.dim_failure.fail(&text) {
                    self.report("dim", &text);
                }
            }
        }
    }

    /// Moves each dim layer to the monitor its shown window was dragged to.
    fn try_move_dims(&mut self) -> Result<(), MacError> {
        let all = screens::screens()?;
        for m in &mut self.apps {
            if let Some(window) = &mut m.window {
                window.follow_with_dim(&all)?;
            }
        }
        Ok(())
    }

    fn apply(&mut self, cfg: Config) {
        let mut old = std::mem::take(&mut self.apps);
        for m in &old {
            if let Some(hotkey) = m.hotkey {
                if let Err(e) = self.hotkeys.unregister(hotkey) {
                    self.report(&m.cfg.name, &format!("could not release hotkey {}: {e}", m.cfg.hotkey));
                }
            }
        }
        for app_cfg in cfg.apps.into_iter().filter(|a| a.enabled) {
            let parsed = Hotkey::parse(&app_cfg.hotkey).expect("load() validated every hotkey");
            let reused = old
                .iter()
                .position(|m| config::same_name(&m.cfg.name, &app_cfg.name) && config::same_path(&m.cfg.exe, &app_cfg.exe))
                .map(|i| old.remove(i));
            let (window, pending) = reused.map_or((None, None), |m| (m.window, m.pending));
            let hotkey = match keys::hotkey(parsed) {
                None => {
                    self.report(&app_cfg.name, &format!("hotkey {} uses a key macOS cannot use as a hotkey", app_cfg.hotkey));
                    None
                }
                Some(hotkey) => match self.hotkeys.register(hotkey) {
                    Ok(()) => Some(hotkey),
                    Err(e) => {
                        self.report(&app_cfg.name, &format!("hotkey {} is taken by another program: {e}", app_cfg.hotkey));
                        None
                    }
                },
            };
            self.apps.push(Managed {
                cfg: app_cfg,
                hotkey,
                window,
                pending,
                return_to: None,
                returning: None,
                edge: EdgeDwell::default(),
                peeking: false,
                leave: Leave::default(),
            });
        }
        for m in old {
            if let Some(window) = m.window {
                if let Err(e) = window.release() {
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
    }

    fn attach_existing(&mut self, index: usize) {
        let taken = self.taken();
        let cfg = &self.apps[index].cfg;
        let found = finder::find_existing(&cfg.exe, &cfg.title, &taken).and_then(|w| w.map(|w| QuakeWindow::adopt(w, cfg)).transpose());
        match found {
            Ok(window) => self.apps[index].window = window,
            Err(e) => {
                let name = self.apps[index].cfg.name.clone();
                self.report(&name, &e.to_string());
            }
        }
    }

    fn on_hotkey(&mut self, id: u32) {
        let Some(index) = self.apps.iter().position(|m| m.hotkey.is_some_and(|h| h.id() == id)) else { return };
        if let Err(e) = self.toggle(index) {
            let name = self.apps[index].cfg.name.clone();
            self.report(&name, &e.to_string());
        }
    }

    fn is_focused(window: &QuakeWindow) -> bool {
        frontmost_pid() == window.pid()
            && Element::application(window.pid()).focused_window().ok().flatten().is_some_and(|w| w.window_id().ok() == Some(window.id()))
    }

    fn toggle(&mut self, index: usize) -> Result<(), ActionError> {
        let taken = self.taken();
        let own_pid = self.own_pid;
        let front = frontmost_pid();
        let away = away_pids(&self.apps);
        let m = &mut self.apps[index];
        if m.pending.is_some() {
            return Ok(());
        }
        if m.window.as_ref().is_some_and(|w| !w.is_alive()) {
            if let Some(dead) = m.window.take() {
                dead.release()?;
            }
        }
        if m.window.is_none() {
            match finder::find_existing(&m.cfg.exe, &m.cfg.title, &taken)? {
                Some(found) => m.window = Some(QuakeWindow::adopt(found, &m.cfg)?),
                None => {
                    m.return_to = focus_target_now(own_pid);
                    m.pending = Some(finder::launch(&m.cfg.exe, &m.cfg.args)?);
                    return Ok(());
                }
            }
        }
        if let Some(window) = &mut m.window {
            window.notice_brought_back()?;
        }
        let Some(window) = &m.window else { return Ok(()) };
        let action = quake::toggle_action(window.kind(), App::is_focused(window));
        let mut warning = None;
        match action {
            ToggleAction::Show => {
                // turned around mid slide out: focus never left, so the earlier target still holds
                m.return_to = m.returning.take().or_else(|| focus_target_now(own_pid).filter(|t| t.pid != window.pid()));
                let (screen, missing) = screen_for(m.cfg.monitor, front)?;
                warning = missing;
                if let Some(window) = &mut m.window {
                    window.show(&m.cfg, screen, true)?;
                }
            }
            ToggleAction::Hide => warning = hide_and_return(m, &away, &self.config_path)?,
            ToggleAction::Focus => {
                // the window the user moved to while this one stayed shown is the one to go back to
                if let Some(target) = focus_target_now(own_pid).filter(|t| t.pid != window.pid()) {
                    m.return_to = Some(target);
                }
                window.focus()?;
                window.lift_dim()?;
            }
        }
        if let Some(text) = warning {
            let name = self.apps[index].cfg.name.clone();
            self.report(&name, &text);
        }
        Ok(())
    }

    fn on_launch_poll(&mut self) {
        let mut problems = Vec::new();
        let mut taken = self.taken();
        let front = frontmost_pid();
        for m in &mut self.apps {
            let Some(pending) = &m.pending else { continue };
            match finder::poll(pending, &taken) {
                Ok(Some(found)) => {
                    m.pending = None;
                    let shown = QuakeWindow::adopt(found, &m.cfg).and_then(|mut window| {
                        taken.push(window.id());
                        let result = screen_for(m.cfg.monitor, front).and_then(|(screen, missing)| {
                            if let Some(text) = missing {
                                problems.push((m.cfg.name.clone(), text));
                            }
                            window.show(&m.cfg, screen, true)
                        });
                        m.window = Some(window);
                        result
                    });
                    if let Err(e) = shown {
                        problems.push((m.cfg.name.clone(), e.to_string()));
                    }
                }
                Ok(None) if pending.started.elapsed() > LAUNCH_TIMEOUT => {
                    m.pending = None;
                    problems.push((m.cfg.name.clone(), format!("no window found within {}s", LAUNCH_TIMEOUT.as_secs())));
                }
                Ok(None) => {}
                Err(e) => {
                    m.pending = None;
                    problems.push((m.cfg.name.clone(), e.to_string()));
                }
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
    }

    /// Forgets windows that closed or whose app quit, so nothing acts on them.
    fn drop_dead_windows(&mut self) {
        let mut problems = Vec::new();
        for m in &mut self.apps {
            if m.window.as_ref().is_some_and(|w| !w.is_alive()) {
                m.peeking = false;
                if let Some(dead) = m.window.take() {
                    if let Err(e) = dead.release() {
                        problems.push((m.cfg.name.clone(), e.to_string()));
                    }
                }
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
    }

    fn on_anim_frame(&mut self) {
        let now = Instant::now();
        let away = away_pids(&self.apps);
        let mut problems = Vec::new();
        for m in &mut self.apps {
            let Some(window) = &mut m.window else { continue };
            if !window.animating() {
                continue;
            }
            if !window.is_alive() {
                if let Some(dead) = m.window.take() {
                    if let Err(e) = dead.release() {
                        problems.push((m.cfg.name.clone(), e.to_string()));
                    }
                }
                continue;
            }
            if let Err(e) = window.step(now) {
                problems.push((m.cfg.name.clone(), e.to_string()));
            }
            if let Err(e) = return_when_hidden(m, &away) {
                problems.push((m.cfg.name.clone(), e.to_string()));
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
    }

    fn on_foreground(&mut self, front: i32) {
        let previous = std::mem::replace(&mut self.last_front, front);
        let own_pid = self.own_pid;
        let mut problems = Vec::new();
        for m in &mut self.apps {
            if let Some(window) = m.window.as_mut().filter(|w| w.pid() == front) {
                if let Err(e) = window.notice_brought_back() {
                    problems.push((m.cfg.name.clone(), e.to_string()));
                }
            }
            let Some(window) = &m.window else { continue };
            let visible = matches!(window.kind(), PhaseKind::Shown | PhaseKind::SlidingIn);
            if !visible {
                continue;
            }
            // focus can come back by a click as well as by the hotkey; either way the app it came
            // from is the one to return to
            if front == window.pid() {
                if let Err(e) = window.lift_dim() {
                    problems.push((m.cfg.name.clone(), e.to_string()));
                }
                m.peeking = false;
                if previous != window.pid() && previous != 0 && previous != own_pid {
                    m.return_to = Some(FocusTarget { pid: previous, window: None });
                }
                continue;
            }
            let hides = m.cfg.hides_on_focus_loss() && front != 0 && front != own_pid;
            if !hides {
                continue;
            }
            if let Err(e) = follow_window(m, &self.config_path) {
                problems.push((m.cfg.name.clone(), format!("could not keep the window's new place: {e}")));
            }
            // focus already went where the user wanted, so none goes back
            m.return_to = None;
            if let Some(window) = &mut m.window {
                if let Err(e) = window.hide(&m.cfg) {
                    problems.push((m.cfg.name.clone(), e.to_string()));
                }
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
    }

    fn on_dim_click(&mut self, window_number: isize) -> bool {
        let away = away_pids(&self.apps);
        let Some(m) = self.apps.iter_mut().find(|m| m.window.as_ref().and_then(QuakeWindow::dim_window_number) == Some(window_number)) else {
            return false;
        };
        m.peeking = false;
        let name = m.cfg.name.clone();
        match hide_and_return(m, &away, &self.config_path) {
            Ok(Some(text)) => self.report(&name, &text),
            Ok(None) => {}
            Err(e) => self.report(&name, &e.to_string()),
        }
        true
    }

    fn on_edge_poll(&mut self, now: Instant) {
        match self.poll_edges(now) {
            Ok(()) => self.edge_failure.clear(),
            Err(e) => {
                let text = e.to_string();
                if self.edge_failure.fail(&text) {
                    self.report("edge trigger", &text);
                }
            }
        }
    }

    fn poll_edges(&mut self, now: Instant) -> Result<(), MacError> {
        let cursor = screens::cursor_pos()?;
        for index in self.edge_due(cursor, now)? {
            if let Err(e) = self.peek(index) {
                let name = self.apps[index].cfg.name.clone();
                self.report(&name, &e.to_string());
            }
        }
        self.end_peeks(cursor)
    }

    /// The apps whose edge the cursor has rested on long enough to slide them in.
    fn edge_due(&mut self, (x, y): (i32, i32), now: Instant) -> Result<Vec<usize>, MacError> {
        let all = screens::screens()?;
        let monitors: Vec<Rect> = all.iter().map(|s| s.monitor).collect();
        let front = frontmost_pid();
        let full_screen = match front_is_full_screen(front) {
            // a busy app does not answer in time; the next poll asks again
            Err(MacError::Ax { code: finder::CANNOT_COMPLETE, .. }) => return Ok(Vec::new()),
            other => other?,
        };
        let blocked = screens::mouse_button_down() || full_screen;
        let mut due = Vec::new();
        for (index, m) in self.apps.iter_mut().enumerate() {
            if !m.cfg.show_at_edge {
                continue;
            }
            let hidden = m.pending.is_none() && m.window.as_ref().is_none_or(|w| matches!(w.kind(), PhaseKind::Hidden | PhaseKind::SlidingOut));
            let touching = hidden && !blocked && {
                let (screen, _) = screen_for(m.cfg.monitor, front)?;
                let along = geometry::shown_rect(quake::slide_area(&screen, m.cfg.slide_from), m.cfg.width_pct, m.cfg.height_pct, m.cfg.slide_from);
                geometry::touches_edge(x, y, screen.monitor, along, m.cfg.slide_from, &monitors)
            };
            if m.edge.update(touching, now) {
                due.push(index);
            }
        }
        Ok(due)
    }

    /// Slides a window in from the edge without taking focus. A program that is not running yet
    /// opens the usual way: a new window takes focus anyway.
    fn peek(&mut self, index: usize) -> Result<(), ActionError> {
        let front = frontmost_pid();
        let m = &mut self.apps[index];
        let Some(window) = m.window.as_mut().filter(|w| w.is_alive()) else {
            return self.toggle(index);
        };
        let (screen, missing) = screen_for(m.cfg.monitor, front)?;
        window.show(&m.cfg, screen, false)?;
        m.peeking = true;
        m.leave = Leave::default();
        if let Some(text) = missing {
            let name = m.cfg.name.clone();
            self.report(&name, &text);
        }
        Ok(())
    }

    /// Hides peeked windows the mouse has left. Focus never moved to them, so none goes back.
    fn end_peeks(&mut self, (x, y): (i32, i32)) -> Result<(), MacError> {
        let now = Instant::now();
        let mut problems = Vec::new();
        for m in &mut self.apps {
            let Some(window) = &m.window else { continue };
            match window.kind() {
                PhaseKind::Hidden | PhaseKind::SlidingOut => m.peeking = false,
                PhaseKind::SlidingIn => {}
                PhaseKind::Shown if m.peeking => {
                    let frame = window.visible_rect()?;
                    if m.leave.update(frame.contains(x, y), now) {
                        m.peeking = false;
                        if let Err(e) = follow_window(m, &self.config_path) {
                            problems.push((m.cfg.name.clone(), format!("could not keep the window's new place: {e}")));
                        }
                        if let Some(window) = &mut m.window {
                            window.hide(&m.cfg)?;
                        }
                    }
                }
                PhaseKind::Shown => {}
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
        }
        Ok(())
    }

    fn on_menu(&mut self, id: &MenuId, menu: &MenuIds) {
        if *id == menu.settings {
            self.on_open_settings();
        } else if *id == menu.show_all {
            self.show_all();
        } else if *id == menu.reload {
            self.reload();
        } else if *id == menu.quit {
            self.quit = true;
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
                if let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(child.id() as i32) {
                    running.activateWithOptions(NSApplicationActivationOptions::empty());
                }
                return Ok(());
            }
        }
        let exe = std::env::current_exe()?;
        self.settings = Some(Command::new(exe).arg("--settings").spawn()?);
        Ok(())
    }

    /// Closes the settings window along with Airquake: asked to quit first, ended if it has not
    /// gone after a moment.
    fn close_settings(&mut self) -> Result<(), ActionError> {
        let Some(mut child) = self.settings.take() else { return Ok(()) };
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        if unsafe { libc::kill(child.id() as i32, libc::SIGTERM) } != 0 {
            return Err(std::io::Error::last_os_error().into());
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
        let front = frontmost_pid();
        let mut problems = Vec::new();
        for m in &mut self.apps {
            let Some(window) = &mut m.window else { continue };
            if matches!(window.kind(), PhaseKind::Hidden | PhaseKind::SlidingOut) {
                let shown = screen_for(m.cfg.monitor, front).and_then(|(screen, missing)| {
                    if let Some(text) = missing {
                        problems.push((m.cfg.name.clone(), text));
                    }
                    window.show(&m.cfg, screen, true)
                });
                if let Err(e) = shown {
                    problems.push((m.cfg.name.clone(), e.to_string()));
                }
            }
        }
        for (name, text) in problems {
            self.report(&name, &text);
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
        for m in &self.apps {
            if let Some(hotkey) = m.hotkey {
                if let Err(e) = self.hotkeys.unregister(hotkey) {
                    failures.push(format!("{} hotkey - {e}", m.cfg.name));
                }
            }
        }
        for m in self.apps.drain(..) {
            if let Some(window) = m.window {
                if let Err(e) = window.release() {
                    failures.push(format!("{} - {e}", m.cfg.name));
                }
            }
        }
        failures.extend(quake::restore_all().into_iter().map(|e| e.to_string()));
        if !failures.is_empty() {
            alert::error_box("Airquake could not restore everything", &failures.join("\n"));
        }
    }
}
