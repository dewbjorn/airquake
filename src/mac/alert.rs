use std::process::Command;
use std::thread;

// osascript gets the text as arguments, so nothing in it needs AppleScript escaping
const ALERT: [&str; 3] = ["on run argv", "display alert (item 1 of argv) message (item 2 of argv) as critical", "end run"];
const NOTIFY: [&str; 3] = ["on run argv", "display notification (item 2 of argv) with title (item 1 of argv)", "end run"];

fn osascript(lines: [&str; 3], title: &str, text: &str) -> Command {
    let mut command = Command::new("/usr/bin/osascript");
    for line in lines {
        command.arg("-e").arg(line);
    }
    command.arg(title).arg(text);
    command
}

/// Blocks until the alert is dismissed. Works from any thread and from the panic hook, where
/// AppKit may be in a broken state.
pub fn error_box(title: &str, text: &str) {
    eprintln!("{title}: {text}");
    if let Err(e) = osascript(ALERT, title, text).status() {
        eprintln!("could not show the alert: {e}");
    }
}

/// A notification in the corner of the screen. Does not wait for it.
pub fn toast(title: &str, text: &str) {
    eprintln!("{title}: {text}");
    let mut command = osascript(NOTIFY, title, text);
    thread::spawn(move || match command.status() {
        Ok(_) => {}
        Err(e) => eprintln!("could not show the notification: {e}"),
    });
}
