use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;

use thiserror::Error;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};

use crate::tray::Toaster;
use crate::win;

#[derive(Debug, Error)]
pub enum ShellWorkerError {
    #[error("the taskbar and tray thread crashed")]
    Crashed,
}

enum Job {
    DeleteTab { hwnd: isize, name: String },
    AddTab { hwnd: isize, name: String },
    Toast { title: String, text: String },
    Info { title: String, text: String },
    ReaddIcon,
}

/// Taskbar and tray calls wait for Explorer to answer, for seconds or minutes while it hangs.
/// They run on this thread, in the order sent, so the main thread never waits on Explorer and
/// a button added back on release cannot be deleted again by a call still queued from a show.
pub struct ShellWorker {
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl ShellWorker {
    pub fn start(toaster: Toaster) -> ShellWorker {
        let (jobs, queue) = channel();
        let thread = std::thread::spawn(move || run(queue, toaster));
        ShellWorker { jobs: Some(jobs), thread: Some(thread) }
    }

    pub fn delete_tab(&self, hwnd: HWND, name: &str) {
        self.send(Job::DeleteTab { hwnd: hwnd.0 as isize, name: name.to_owned() });
    }

    pub fn add_tab(&self, hwnd: HWND, name: &str) {
        self.send(Job::AddTab { hwnd: hwnd.0 as isize, name: name.to_owned() });
    }

    pub fn toast(&self, title: &str, text: &str) {
        self.send(Job::Toast { title: title.to_owned(), text: text.to_owned() });
    }

    pub fn info(&self, title: &str, text: &str) {
        self.send(Job::Info { title: title.to_owned(), text: text.to_owned() });
    }

    pub fn readd_icon(&self) {
        self.send(Job::ReaddIcon);
    }

    /// Waits for every queued call, so taskbar buttons are back before Airquake exits.
    pub fn finish(&mut self) -> Result<(), ShellWorkerError> {
        drop(self.jobs.take());
        match self.thread.take() {
            Some(thread) => thread.join().map_err(|_| ShellWorkerError::Crashed),
            None => Ok(()),
        }
    }

    fn send(&self, job: Job) {
        let jobs = self.jobs.as_ref().expect("shell worker used after finish");
        jobs.send(job).expect("the taskbar and tray thread crashed");
    }
}

fn run(queue: Receiver<Job>, toaster: Toaster) {
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok();
    let com_ready = initialized.is_ok();
    let taskbar = initialized.and_then(|()| unsafe {
        let taskbar: ITaskbarList = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        taskbar.HrInit()?;
        Ok(taskbar)
    });
    let mut boxes = Vec::new();
    for job in queue {
        let failure = match job {
            Job::DeleteTab { hwnd, name } => with_taskbar(&taskbar, |t| unsafe { t.DeleteTab(HWND(hwnd as _)) })
                .err()
                .map(|e| (name, format!("could not hide the taskbar button: {e}"))),
            Job::AddTab { hwnd, name } => with_taskbar(&taskbar, |t| unsafe { t.AddTab(HWND(hwnd as _)) })
                .err()
                .map(|e| (name, format!("could not bring back the taskbar button: {e}"))),
            Job::Toast { title, text } => {
                boxes.extend(box_on_failure(toaster.error(&title, &text), &title, &text));
                None
            }
            Job::Info { title, text } => {
                boxes.extend(box_on_failure(toaster.info(&title, &text), &title, &text));
                None
            }
            Job::ReaddIcon => toaster.readd().err().map(|e| ("tray".to_owned(), format!("could not re-add the tray icon: {e}"))),
        };
        if let Some((name, text)) = failure {
            let title = format!("Airquake - {name}");
            boxes.extend(box_on_failure(toaster.error(&title, &text), &title, &text));
        }
    }
    // an error shown at exit must stay up until it is read, not vanish with the process
    for error_box in boxes {
        error_box.join().expect("error box thread panicked");
    }
    drop(taskbar);
    if com_ready {
        unsafe { CoUninitialize() };
    }
}

fn with_taskbar(
    taskbar: &windows::core::Result<ITaskbarList>,
    call: impl FnOnce(&ITaskbarList) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    match taskbar {
        Ok(taskbar) => call(taskbar),
        Err(e) => Err(e.clone()),
    }
}

/// The error box when the toast fails, open until the user closes it.
fn box_on_failure(shown: windows::core::Result<()>, title: &str, text: &str) -> Option<JoinHandle<()>> {
    shown
        .err()
        .map(|e| win::error_box_detached(title.to_owned(), format!("{text}\n(tray notification failed: {e})")))
}
