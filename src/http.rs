use std::ffi::c_void;

use windows::core::{w, Error, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use crate::update::FetchError;
use crate::win::wide;

const MAX_BYTES: usize = 100 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Handle, FetchError> {
        if raw.is_null() {
            return Err(unreachable(Error::from_thread()));
        }
        Ok(Handle(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn unreachable(error: Error) -> FetchError {
    FetchError::Unreachable(error.to_string())
}

/// Reads an https address, following redirects, through the proxy Windows is set up with.
pub fn get(url: &str) -> Result<Vec<u8>, FetchError> {
    let (host, path) = split_https(url).ok_or_else(|| FetchError::Address(url.to_owned()))?;
    let (host, path) = (wide(host), wide(&path));
    unsafe {
        let session = Handle::new(WinHttpOpen(w!("airquake"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        let connection = Handle::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(unreachable)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(unreachable)?;
        let status = status(&request)?;
        if status != 200 {
            return Err(FetchError::Status(status));
        }
        read_body(&request)
    }
}

unsafe fn status(request: &Handle) -> Result<u32, FetchError> {
    let mut status = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
    }
    .map_err(unreachable)?;
    Ok(status)
}

unsafe fn read_body(request: &Handle) -> Result<Vec<u8>, FetchError> {
    let mut body = Vec::new();
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let mut read = 0u32;
        unsafe { WinHttpReadData(request.0, chunk.as_mut_ptr() as *mut c_void, CHUNK as u32, &mut read) }.map_err(unreachable)?;
        if read == 0 {
            return Ok(body);
        }
        body.extend_from_slice(&chunk[..read as usize]);
        if body.len() > MAX_BYTES {
            return Err(FetchError::TooLarge);
        }
    }
}

fn split_https(url: &str) -> Option<(&str, String)> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    Some((host, format!("/{path}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_addresses_are_split() {
        assert_eq!(split_https("https://a.com/b/c?d=e"), Some(("a.com", "/b/c?d=e".to_owned())));
        assert_eq!(split_https("http://a.com/b"), None);
        assert_eq!(split_https("https://a.com"), None);
    }

    #[test]
    fn a_host_that_does_not_exist_is_unreachable() {
        assert!(matches!(get("https://airquake.invalid/"), Err(FetchError::Unreachable(_))));
    }

    // needs the network: cargo test -- --ignored
    #[test]
    #[ignore]
    fn the_latest_release_downloads_and_matches_its_checksum() {
        let dir = std::env::temp_dir().join(format!("airquake-test-{}-http", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ready = crate::update::Updater::new(&dir.join("airquake.exe"), &dir.join("config.json")).check("0.0.1".parse().unwrap(), get);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(ready.unwrap().is_some());
    }
}
