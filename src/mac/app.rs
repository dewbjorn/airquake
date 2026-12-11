use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSApplicationDelegate, NSImage, NSMenu,
    NSMenuItem, NSRunningApplication, NSStatusBar, NSStatusItem, NSVariableStatusItemLength, NSWorkspace,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{NSData, NSNotification, NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer};
use thiserror::Error;

use crate::config::{self, AppConfig, Config, ConfigError, Monitor};
use crate::geometry::{self, Screen};
use crate::hotkey::Hotkey;
use crate::mac::apps::{self, FindError, PendingLaunch};
use crate::mac::ax::{self, AxError};
use crate::mac::hotkeys::{self, Registration};
use crate::mac::ipc::{self, IpcError, Request};
use crate::mac::quake_window::{self, PhaseKind, QuakeError, QuakeWindow, ToggleAction};
use crate::mac::sys::{self, MacError};
use crate::quake;

const LAUNCH_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Airquake is already running")]
    AlreadyRunning,
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Ipc(#[from] IpcError),
    #[error(transparent)]
    Mac(#[from] MacError),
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
    Ax(#[from] AxError),
    #[error(transparent)]
    Mac(#[from] MacError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    OpenSettings,
    Background,
}

define_class!(
    // receives menu clicks, timer ticks and notifications, and hands them to the App
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AirquakeHandler"]
    struct Handler;

    impl Handler {
        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            with_app(App::on_open_settings);
        }

        #[unsafe(method(showAll:))]
        fn show_all(&self, _sender: Option<&AnyObject>) {
            with_app(App::show_all);
        }

        #[unsafe(method(reload:))]
        fn reload(&self, _sender: Option<&AnyObject>) {
            with_app(App::reload);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }

        #[unsafe(method(animTick:))]
        fn anim_tick(&self, _timer: &NSTimer) {
            with_app(App::on_anim_timer);
        }

        #[unsafe(method(launchTick:))]
        fn launch_tick(&self, _timer: &NSTimer) {
            with_app(App::on_launch_timer);
        }

        #[unsafe(method(appActivated:))]
        fn app_activated(&self, _notification: &NSNotification) {
            let pid = sys::frontmost_pid();
            with_app(|app| app.on_foreground(pid));
        }
    }

    unsafe impl NSObjectProtocol for Handler {}

    unsafe impl NSApplicationDelegate for Handler {
        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            with_app(App::shutdown);
        }
    }
);

impl Handler {
    fn new(mtm: MainThreadMarker) -> Retained<Handler> {
        let this = Handler::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }

    fn target(&self) -> &AnyObject {
        self.as_ref()
    }
}

struct Managed {
    cfg: AppConfig,
    registration: Option<Registration>,
    window: Option<QuakeWindow>,
    pending: Option<PendingLaunch>,
    return_to: Option<i32>,
}

struct App {
    handler: Retained<Handler>,
    _status: Retained<NSStatusItem>,
    _instance: ipc::Instance,
    config_path: PathBuf,
    trusted: bool,
    apps: Vec<Managed>,
    settings: Option<Child>,
    anim: Option<Retained<NSTimer>>,
    launch: Option<Retained<NSTimer>>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static REPORTS: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    static ALERTING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` on the app, then shows the problems it reported. The alerts run their own event
/// loop, so they must come after the app is no longer borrowed.
fn with_app(f: impl FnOnce(&mut App)) {
    APP.with(|cell| {
        if let Some(app) = cell.borrow_mut().as_mut() {
            f(app);
        }
    });
    flush_reports();
}

fn report(name: &str, text: &str) {
    REPORTS.with(|r| r.borrow_mut().push((format!("Airquake - {name}"), text.to_string())));
}

fn flush_reports() {
    if ALERTING.get() {
        return;
    }
    ALERTING.set(true);
    while let Some((title, text)) = REPORTS.with(|r| {
        let mut list = r.borrow_mut();
        (!list.is_empty()).then(|| list.remove(0))
    }) {
        sys::error_box(&title, &text);
    }
    ALERTING.set(false);
}

fn on_hotkey(id: u32) {
    with_app(|app| app.on_hotkey(id));
}

fn on_request(request: Request) {
    DispatchQueue::main().exec_async(move || match request {
        Request::Reload => with_app(App::reload),
        Request::OpenSettings => with_app(App::on_open_settings),
    });
}

pub fn run(startup: Startup) -> Result<(), AppError> {
    let mtm = sys::main_thread()?;
    let instance = match ipc::acquire()? {
        Some(instance) => instance,
        None if startup == Startup::OpenSettings => {
            return match ipc::post_open_settings() {
                Ok(()) => Ok(()),
                // the other instance holds the lock but does not listen yet
                Err(IpcError::NotRunning) => Err(AppError::AlreadyRunning),
                Err(e) => Err(e.into()),
            };
        }
        None => return Err(AppError::AlreadyRunning),
    };
    let config_path = config::config_path()?;
    let cfg = config::load(&config_path)?;
    let ns_app = NSApplication::sharedApplication(mtm);
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let handler = Handler::new(mtm);
    ns_app.setDelegate(Some(ProtocolObject::from_ref(&*handler)));
    let status = status_item(mtm, &handler);
    hotkeys::install_handler(on_hotkey).map_err(MacError::from)?;
    unsafe {
        NSWorkspace::sharedWorkspace().notificationCenter().addObserver_selector_name_object(
            handler.target(),
            sel!(appActivated:),
            Some(NSWorkspaceDidActivateApplicationNotification),
            None,
        );
    }
    instance.serve(on_request)?;
    install_panic_hook();
    // without the permission no window can be moved; the prompt adds Airquake to the list in System Settings
    let trusted = ax::is_trusted() || ax::request_trust();
    let app = App {
        handler,
        _status: status,
        _instance: instance,
        config_path,
        trusted,
        apps: Vec::new(),
        settings: None,
        anim: None,
        launch: None,
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    with_app(|app| {
        app.apply(cfg);
        if startup == Startup::OpenSettings {
            app.on_open_settings();
        }
    });
    ns_app.run();
    Ok(())
}

fn menu_item(mtm: MainThreadMarker, title: &str, action: Sel, handler: &Handler) -> Retained<NSMenuItem> {
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::new())
    };
    unsafe { item.setTarget(Some(handler.target())) };
    item
}

fn status_item(mtm: MainThreadMarker, handler: &Handler) -> Retained<NSStatusItem> {
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        let data = NSData::with_bytes(include_bytes!("../../assets/airquake.png"));
        match NSImage::initWithData(NSImage::alloc(), &data) {
            Some(icon) => {
                icon.setSize(NSSize { width: 18.0, height: 18.0 });
                button.setImage(Some(&icon));
            }
            None => button.setTitle(&NSString::from_str("Airquake")),
        }
        button.setToolTip(Some(&NSString::from_str("Airquake")));
    }
    let menu = NSMenu::new(mtm);
    menu.addItem(&menu_item(mtm, "Settings", sel!(openSettings:), handler));
    menu.addItem(&menu_item(mtm, "Show all", sel!(showAll:), handler));
    menu.addItem(&menu_item(mtm, "Reload config", sel!(reload:), handler));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, "Quit Airquake", sel!(quit:), handler));
    item.setMenu(Some(&menu));
    item
}

/// Starts a repeating timer unless it already runs. Common modes keep it ticking while a menu is open.
fn start_timer(slot: &mut Option<Retained<NSTimer>>, handler: &Handler, seconds: f64, action: Sel) {
    if slot.is_some() {
        return;
    }
    let timer = unsafe { NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(seconds, handler.target(), action, None, true) };
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
    *slot = Some(timer);
}

fn stop_timer(slot: &mut Option<Retained<NSTimer>>) {
    if let Some(timer) = slot.take() {
        timer.invalidate();
    }
}

fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        quake_window::restore_all();
        sys::error_box("Airquake crashed", &info.to_string());
        default(info);
    }));
}

/// The screen to show on, plus a warning when the configured monitor is not connected.
fn screen_for(monitor: Monitor) -> Result<(Screen, Option<String>), MacError> {
    let choice = match monitor {
        Monitor::Mouse => None,
        Monitor::Number(n) => Some(n),
    };
    let (screen, missing) = geometry::choose_screen(choice, &sys::screens()?, sys::screen_at_cursor()?);
    let warning = missing.map(|n| format!("monitor {n} is not connected, showing on the monitor under the mouse"));
    Ok((screen, warning))
}

/// Before a slide out: take where the window is now as its shown place and save what the user
/// changed. Only a resize made by dragging the window's edge changes the saved size, since apps
/// such as terminals adjust their own size to whole rows.
fn follow_window(m: &mut Managed, config_path: &Path) -> Result<(), ActionError> {
    let Some(window) = &mut m.window else { return Ok(()) };
    if window.kind() != PhaseKind::Shown {
        return Ok(());
    }
    let resized = window.take_user_resized();
    let visible = window.visible_rect()?;
    let Some(screen) = geometry::screen_for_rect(visible, &sys::screens()?) else {
        return Ok(());
    };
    window.rebase(screen)?;
    let next = quake_window::followed_config(&m.cfg, &screen, visible, resized);
    if next != m.cfg {
        config::update_app(config_path, &m.cfg.exe, |app| {
            app.monitor = next.monitor;
            app.width_pct = next.width_pct;
            app.height_pct = next.height_pct;
        })?;
        m.cfg = next;
    }
    Ok(())
}

impl App {
    fn apply(&mut self, cfg: Config) {
        let mut old = std::mem::take(&mut self.apps);
        for m in &mut old {
            if let Some(registration) = m.registration.take() {
                if let Err(e) = hotkeys::unregister(registration) {
                    report(&m.cfg.name, &format!("could not release hotkey {}: {e}", m.cfg.hotkey));
                }
            }
        }
        for app_cfg in cfg.apps.into_iter().filter(|a| a.enabled) {
            let index = self.apps.len();
            let hotkey = Hotkey::parse(&app_cfg.hotkey).expect("load() validated every hotkey");
            let reused = old
                .iter()
                .position(|m| config::same_path(&m.cfg.exe, &app_cfg.exe))
                .map(|i| old.remove(i));
            let (window, pending) = reused.map_or((None, None), |m| (m.window, m.pending));
            let registration = match hotkeys::register(index as u32 + 1, hotkey) {
                Ok(registration) => Some(registration),
                Err(e) => {
                    report(&app_cfg.name, &format!("hotkey {} cannot be used: {e}", app_cfg.hotkey));
                    None
                }
            };
            let mut managed = Managed { cfg: app_cfg, registration, window, pending, return_to: None };
            if self.trusted && managed.window.is_none() && managed.pending.is_none() {
                attach_existing(&mut managed);
            }
            self.apps.push(managed);
        }
        for m in old {
            if let Some(window) = m.window {
                if let Err(e) = window.release() {
                    report(&m.cfg.name, &format!("could not restore window: {e}"));
                }
            }
        }
    }

    fn on_hotkey(&mut self, id: u32) {
        let Some(index) = usize::try_from(id).ok().and_then(|id| id.checked_sub(1)).filter(|&i| i < self.apps.len()) else {
            return;
        };
        if let Err(e) = self.toggle(index) {
            report(&self.apps[index].cfg.name.clone(), &e.to_string());
        }
    }

    fn toggle(&mut self, index: usize) -> Result<(), ActionError> {
        let foreground = sys::frontmost_pid();
        let App { apps, handler, anim, launch, config_path, .. } = self;
        let m = &mut apps[index];
        if m.pending.is_some() {
            return Ok(());
        }
        if m.window.as_ref().is_some_and(|w| !w.is_alive()) {
            if let Some(dead) = m.window.take() {
                dead.release()?;
            }
        }
        if m.window.is_none() {
            match apps::find_existing(&m.cfg.exe)? {
                Some((pid, window)) => m.window = Some(QuakeWindow::adopt(pid, window)?),
                None => {
                    m.pending = Some(apps::launch(&m.cfg.exe, &m.cfg.args)?);
                    m.return_to = quake_window::focus_target(foreground, None);
                    start_timer(launch, handler, 0.1, sel!(launchTick:));
                    return Ok(());
                }
            }
        }
        let Some(window) = &mut m.window else {
            return Ok(());
        };
        let action = quake_window::toggle_action(window.kind(), window.is_focused());
        start_timer(anim, handler, 0.01, sel!(animTick:));
        match action {
            ToggleAction::Show => {
                let (screen, missing) = screen_for(m.cfg.monitor)?;
                if let Some(text) = missing {
                    report(&m.cfg.name, &text);
                }
                m.return_to = quake_window::focus_target(foreground, Some(window.pid()));
                window.show(&m.cfg, screen)?;
            }
            ToggleAction::Hide => {
                if let Err(e) = follow_window(m, config_path) {
                    report(&m.cfg.name, &format!("could not keep the window's new place: {e}"));
                }
                if let Some(window) = &mut m.window {
                    window.hide(&m.cfg)?;
                }
                if let Some(target) = m.return_to.take() {
                    quake_window::return_focus(target)?;
                }
            }
            ToggleAction::Focus => window.focus()?,
        }
        Ok(())
    }

    fn on_launch_timer(&mut self) {
        let mut waiting = false;
        for m in &mut self.apps {
            let Some(pending) = &m.pending else { continue };
            match apps::poll(pending) {
                Ok(Some((pid, found))) => {
                    m.pending = None;
                    let shown = screen_for(m.cfg.monitor).map_err(ActionError::from).and_then(|(screen, missing)| {
                        if let Some(text) = missing {
                            report(&m.cfg.name, &text);
                        }
                        let mut window = QuakeWindow::adopt(pid, found)?;
                        let result = window.show(&m.cfg, screen);
                        m.window = Some(window);
                        Ok(result?)
                    });
                    if let Err(e) = shown {
                        report(&m.cfg.name, &e.to_string());
                    }
                }
                Ok(None) if pending.started.elapsed() > LAUNCH_TIMEOUT => {
                    m.pending = None;
                    report(&m.cfg.name, &format!("no window found within {}s", LAUNCH_TIMEOUT.as_secs()));
                }
                Ok(None) => waiting = true,
                Err(e) => {
                    m.pending = None;
                    report(&m.cfg.name, &e.to_string());
                }
            }
        }
        if !waiting {
            stop_timer(&mut self.launch);
        }
        start_timer(&mut self.anim, &self.handler, 0.01, sel!(animTick:));
    }

    fn on_anim_timer(&mut self) {
        let now = Instant::now();
        let mut animating = false;
        for m in &mut self.apps {
            if m.window.as_ref().is_some_and(|w| !w.is_alive()) {
                if let Some(dead) = m.window.take() {
                    if let Err(e) = dead.release() {
                        report(&m.cfg.name, &e.to_string());
                    }
                }
                continue;
            }
            if let Some(window) = &mut m.window {
                match window.step(now) {
                    Ok(still) => animating |= still,
                    Err(e) => report(&m.cfg.name, &e.to_string()),
                }
            }
        }
        if !animating {
            stop_timer(&mut self.anim);
        }
    }

    fn on_foreground(&mut self, foreground_pid: i32) {
        // the status menu and alerts belong to Airquake itself
        if foreground_pid == std::process::id() as i32 {
            return;
        }
        for m in &mut self.apps {
            let Some(window) = &m.window else { continue };
            let visible = matches!(window.kind(), PhaseKind::Shown | PhaseKind::SlidingIn);
            if !visible || !quake::should_hide(window.pid() as u32, foreground_pid as u32, m.cfg.hide_on_focus_loss) {
                continue;
            }
            if let Err(e) = follow_window(m, &self.config_path) {
                report(&m.cfg.name, &format!("could not keep the window's new place: {e}"));
            }
            if let Some(window) = &mut m.window {
                if let Err(e) = window.hide(&m.cfg) {
                    report(&m.cfg.name, &e.to_string());
                }
            }
        }
        start_timer(&mut self.anim, &self.handler, 0.01, sel!(animTick:));
    }

    fn on_open_settings(&mut self) {
        if let Err(e) = self.open_settings() {
            report("settings", &e.to_string());
        }
    }

    fn open_settings(&mut self) -> Result<(), ActionError> {
        if let Some(child) = &mut self.settings {
            if child.try_wait()?.is_none() {
                if let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(child.id() as i32) {
                    // macOS may refuse a background app this; the window then stays behind others
                    running.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
                }
                return Ok(());
            }
        }
        let exe = std::env::current_exe()?;
        self.settings = Some(Command::new(exe).arg("--settings").spawn()?);
        Ok(())
    }

    fn show_all(&mut self) {
        for m in &mut self.apps {
            let Some(window) = &mut m.window else { continue };
            if matches!(window.kind(), PhaseKind::Hidden | PhaseKind::SlidingOut) {
                let shown = screen_for(m.cfg.monitor).map_err(ActionError::from).and_then(|(screen, missing)| {
                    if let Some(text) = missing {
                        report(&m.cfg.name, &text);
                    }
                    Ok(window.show(&m.cfg, screen)?)
                });
                if let Err(e) = shown {
                    report(&m.cfg.name, &e.to_string());
                }
            }
        }
        start_timer(&mut self.anim, &self.handler, 0.01, sel!(animTick:));
    }

    fn reload(&mut self) {
        match config::load(&self.config_path) {
            Ok(cfg) => self.apply(cfg),
            Err(e) => report("config", &format!("config not reloaded, old bindings stay active. {e}")),
        }
    }

    fn shutdown(&mut self) {
        stop_timer(&mut self.anim);
        stop_timer(&mut self.launch);
        let mut failures = Vec::new();
        for m in &mut self.apps {
            if let Some(registration) = m.registration.take() {
                if let Err(e) = hotkeys::unregister(registration) {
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
        failures.extend(quake_window::restore_all().into_iter().map(|e| e.to_string()));
        if !failures.is_empty() {
            report("could not restore everything", &failures.join("\n"));
        }
    }
}

fn attach_existing(managed: &mut Managed) {
    let found = apps::find_existing(&managed.cfg.exe)
        .map_err(ActionError::from)
        .and_then(|found| found.map(|(pid, window)| QuakeWindow::adopt(pid, window)).transpose().map_err(ActionError::from));
    match found {
        Ok(window) => managed.window = window,
        Err(e) => report(&managed.cfg.name, &e.to_string()),
    }
}
