use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::config;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("Airquake is not running")]
    NotRunning,
    #[error("cannot reach Airquake at {}: {source}", .path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Config(#[from] config::ConfigError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Reload,
    OpenSettings,
}

impl Request {
    fn line(self) -> &'static str {
        match self {
            Request::Reload => "reload",
            Request::OpenSettings => "open-settings",
        }
    }

    fn parse(line: &str) -> Option<Request> {
        [Request::Reload, Request::OpenSettings].into_iter().find(|r| r.line() == line)
    }
}

fn runtime_dir() -> Result<PathBuf, IpcError> {
    Ok(config::data_dir()?)
}

fn socket_path() -> Result<PathBuf, IpcError> {
    Ok(runtime_dir()?.join("airquake.sock"))
}

/// Proof that this is the only running Airquake, plus the socket the others talk to it through.
pub struct Instance {
    _lock: File,
    listener: UnixListener,
}

/// `None` when another Airquake already runs.
pub fn acquire() -> Result<Option<Instance>, IpcError> {
    let dir = runtime_dir()?;
    let io_err = |path: &Path| {
        let path = path.to_owned();
        move |source| IpcError::Io { path, source }
    };
    fs::create_dir_all(&dir).map_err(io_err(&dir))?;
    let lock_path = dir.join("airquake.lock");
    let lock = File::create(&lock_path).map_err(io_err(&lock_path))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(source)) => return Err(IpcError::Io { path: lock_path, source }),
    }
    let socket = socket_path()?;
    // left behind by an Airquake that crashed; the lock shows nobody uses it now
    match fs::remove_file(&socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(IpcError::Io { path: socket, source: e }),
        _ => {}
    }
    let listener = UnixListener::bind(&socket).map_err(io_err(&socket))?;
    Ok(Some(Instance { _lock: lock, listener }))
}

impl Instance {
    /// Hands each request that arrives to `deliver`, on a background thread.
    pub fn serve(&self, deliver: fn(Request)) -> Result<(), IpcError> {
        let listener = self.listener.try_clone().map_err(|source| IpcError::Io { path: PathBuf::from("socket"), source })?;
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_ok() {
                    if let Some(request) = Request::parse(line.trim_end()) {
                        deliver(request);
                    }
                }
            }
        });
        Ok(())
    }
}

pub fn post_reload() -> Result<(), IpcError> {
    post_to(&socket_path()?, Request::Reload)
}

pub fn post_open_settings() -> Result<(), IpcError> {
    post_to(&socket_path()?, Request::OpenSettings)
}

fn post_to(socket: &Path, request: Request) -> Result<(), IpcError> {
    let mut stream = match UnixStream::connect(socket) {
        Ok(stream) => stream,
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
            return Err(IpcError::NotRunning)
        }
        Err(source) => return Err(IpcError::Io { path: socket.to_owned(), source }),
    };
    writeln!(stream, "{}", request.line()).map_err(|source| IpcError::Io { path: socket.to_owned(), source })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip() {
        for r in [Request::Reload, Request::OpenSettings] {
            assert_eq!(Request::parse(r.line()), Some(r));
        }
        assert_eq!(Request::parse("nope"), None);
    }

    #[test]
    fn posting_without_a_listener_is_not_running() {
        let path = std::env::temp_dir().join(format!("aq-{}-none.sock", std::process::id()));
        assert!(matches!(post_to(&path, Request::Reload), Err(IpcError::NotRunning)));
    }

    #[test]
    fn a_posted_request_arrives() {
        let path = std::env::temp_dir().join(format!("aq-{}-live.sock", std::process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        post_to(&path, Request::OpenSettings).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(Request::parse(line.trim_end()), Some(Request::OpenSettings));
    }
}
