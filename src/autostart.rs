use std::ffi::c_void;
use std::path::Path;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

use crate::win::wide;

pub const VALUE_NAME: &str = "airquake";
pub const LABEL: &str = "Start with Windows";
pub type Error = windows::core::Error;
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

pub fn run_command(exe: &Path) -> String {
    format!("\"{}\" --background", exe.display())
}

/// The command written before `--background` existed. It opens settings at every login.
pub fn is_legacy_command(command: &str, exe: &Path) -> bool {
    command == format!("\"{}\"", exe.display())
}

pub fn current(value_name: &str) -> windows::core::Result<Option<String>> {
    let name = wide(value_name);
    let mut size = 0u32;
    let status = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, PCWSTR(name.as_ptr()), RRF_RT_REG_SZ, None, None, Some(&mut size))
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    status.ok()?;
    let mut buf = vec![0u16; size as usize / 2];
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .ok()?;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Ok(Some(String::from_utf16_lossy(&buf[..len]).to_string()))
}

pub fn enable(value_name: &str, command: &str) -> windows::core::Result<()> {
    let name = wide(value_name);
    let data = wide(command);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(data.as_ptr() as *const c_void),
            (data.len() * 2) as u32,
        )
    }
    .ok()
}

pub fn disable(value_name: &str) -> windows::core::Result<()> {
    let name = wide(value_name);
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, PCWSTR(name.as_ptr())) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    status.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn run_command_quotes_path_and_starts_in_background() {
        assert_eq!(
            run_command(Path::new(r"C:\Program Files\aq\airquake.exe")),
            r#""C:\Program Files\aq\airquake.exe" --background"#
        );
    }

    #[test]
    fn legacy_command_is_the_bare_quoted_path() {
        let exe = Path::new(r"C:\Program Files\aq\airquake.exe");
        assert!(is_legacy_command(r#""C:\Program Files\aq\airquake.exe""#, exe));
        assert!(!is_legacy_command(&run_command(exe), exe));
        assert!(!is_legacy_command(r#""C:\other\airquake.exe""#, exe));
    }

    #[test]
    fn registry_round_trip() {
        let name = format!("airquake-test-{}", std::process::id());
        let command = r#""C:\nonexistent\airquake-test.exe""#;
        assert_eq!(current(&name).unwrap(), None);
        enable(&name, command).unwrap();
        let read_back = current(&name);
        disable(&name).unwrap();
        assert_eq!(read_back.unwrap(), Some(command.to_string()));
        assert_eq!(current(&name).unwrap(), None);
        disable(&name).unwrap();
    }
}
