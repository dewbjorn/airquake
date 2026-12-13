//! The macOS side: AppKit for the app, Accessibility for other apps' windows.

pub mod alert;
pub mod app;
pub mod autostart;
pub mod ax;
pub mod dim;
pub mod finder;
pub mod ipc;
pub mod keys;
pub mod proxy;
pub mod quake;
pub mod recorder;
pub mod screens;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MacError {
    #[error(
        "Airquake needs Accessibility permission to move other apps' windows. Turn it on in System Settings > Privacy & Security > Accessibility, then start Airquake again"
    )]
    NotTrusted,
    #[error("{call} failed with accessibility error {code}")]
    Ax { call: String, code: i32 },
    #[error("{0} must run on the main thread")]
    NotMainThread(&'static str),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}
