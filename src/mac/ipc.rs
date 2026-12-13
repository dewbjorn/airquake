//! One Airquake per user: a lock file says who runs, a Unix socket next to it takes requests.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::config;

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("Airquake is not running")]
    NotRunning,
    #[error("cannot reach Airquake: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Config(#[from] config::ConfigError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Reload,
    OpenSettings,
}

impl Request {
    fn word(self) -> &'static str {
        match self {
            Request::Reload => "reload",
            Request::OpenSettings => "settings",
        }
    }

    fn parse(word: &str) -> Option<Request> {
        [Request::Reload, Request::OpenSettings].into_iter().find(|r| r.word() == word)
    }
}

// next to the config, so AIRQUAKE_CONFIG in tests gives each run its own instance
fn dir() -> Result<PathBuf, IpcError> {
    let config = config::config_path()?;
    Ok(config.parent().map(PathBuf::from).unwrap_or_default())
}

fn socket_path() -> Result<PathBuf, IpcError> {
    Ok(dir()?.join("airquake.sock"))
}

pub fn post_reload() -> Result<(), IpcError> {
    post(Request::Reload)
}

pub fn post_open_settings() -> Result<(), IpcError> {
    post(Request::OpenSettings)
}

fn post(request: Request) -> Result<(), IpcError> {
    let mut stream = match UnixStream::connect(socket_path()?) {
        Ok(stream) => stream,
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {
            return Err(IpcError::NotRunning)
        }
        Err(e) => return Err(e.into()),
    };
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    writeln!(stream, "{}", request.word())?;
    Ok(())
}

/// Held for as long as this process is the running Airquake.
pub struct Instance {
    _lock: File,
    listener: UnixListener,
    path: PathBuf,
}

#[derive(Debug, Error)]
pub enum AcquireError {
    #[error("Airquake is already running")]
    AlreadyRunning,
    #[error(transparent)]
    Ipc(#[from] IpcError),
}

impl Instance {
    pub fn acquire() -> Result<Instance, AcquireError> {
        let dir = dir()?;
        fs::create_dir_all(&dir).map_err(IpcError::from)?;
        let lock = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("airquake.lock")).map_err(IpcError::from)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(AcquireError::AlreadyRunning),
            Err(fs::TryLockError::Error(e)) => return Err(IpcError::from(e).into()),
        }
        let path = socket_path()?;
        // the lock is ours, so a socket file left here belongs to an Airquake that crashed
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(IpcError::from(e).into()),
        }
        let listener = UnixListener::bind(&path).map_err(IpcError::from)?;
        listener.set_nonblocking(true).map_err(IpcError::from)?;
        Ok(Instance { _lock: lock, listener, path })
    }

    /// The requests that arrived since the last call. Never waits.
    pub fn requests(&self) -> io::Result<Vec<Request>> {
        let mut requests = Vec::new();
        loop {
            let stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(requests),
                Err(e) => return Err(e),
            };
            let line = read_request(stream)?;
            match Request::parse(line.trim()) {
                Some(request) => requests.push(request),
                None => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("unknown request '{}'", line.trim()))),
            }
        }
    }
}

/// A client writes one short line and closes. The stream stays nonblocking (macOS refuses a
/// read timeout on a socket whose client has already closed), so a stuck client gets a short,
/// bounded wait instead of stalling the app.
fn read_request(mut stream: UnixStream) -> io::Result<String> {
    stream.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_millis(200);
    let mut bytes = Vec::new();
    let mut buf = [0u8; 64];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                bytes.extend_from_slice(&buf[..n]);
                if bytes.contains(&b'\n') {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => thread::sleep(Duration::from_millis(2)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(io::Error::new(io::ErrorKind::TimedOut, "a request did not arrive in time")),
            Err(e) => return Err(e),
        }
    }
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_read_after_its_client_has_closed() {
        let (mut client, server) = UnixStream::pair().unwrap();
        writeln!(client, "reload").unwrap();
        drop(client);
        assert_eq!(read_request(server).unwrap(), "reload\n");
    }

    #[test]
    fn a_silent_client_times_out() {
        let (_client, server) = UnixStream::pair().unwrap();
        assert_eq!(read_request(server).unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn requests_round_trip_through_their_words() {
        for request in [Request::Reload, Request::OpenSettings] {
            assert_eq!(Request::parse(request.word()), Some(request));
        }
        assert_eq!(Request::parse("quit"), None);
    }
}
