use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

const LATEST_RELEASE: &str = "https://api.github.com/repos/dewbjorn/airquake/releases/latest";
const DOWNLOADS: &str = "https://github.com/dewbjorn/airquake/releases/download/";
const STAGED_SUFFIX: &str = ".update";
// not ".old", which people use for their own backups
const REPLACED_SUFFIX: &str = ".replaced-by-update";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    pub fn current() -> Version {
        env!("CARGO_PKG_VERSION").parse().expect("Cargo.toml holds a plain x.y.z version")
    }
}

impl FromStr for Version {
    type Err = UpdateError;

    fn from_str(text: &str) -> Result<Version, UpdateError> {
        let parts: Result<Vec<u32>, _> = text.split('.').map(str::parse).collect();
        match parts.as_deref() {
            Ok(&[major, minor, patch]) => Ok(Version(major, minor, patch)),
            _ => Err(UpdateError::Version(text.to_owned())),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Debug, Error)]
pub enum FetchError {
    #[error("no connection: {0}")]
    Unreachable(String),
    #[error("the server answered with status {0}")]
    Status(u32),
    #[error("{0} is not an https address")]
    Address(String),
    #[error("the download is larger than expected")]
    TooLarge,
}

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("cannot reach GitHub - {0}")]
    Fetch(#[from] FetchError),
    #[error("cannot read GitHub's answer: {0}")]
    Answer(#[from] serde_json::Error),
    #[error("'{0}' is not a version number")]
    Version(String),
    #[error("release {0} has no Windows exe with a checksum")]
    NoExe(Version),
    #[error("the download of {0} does not match its checksum, so it was thrown away")]
    Checksum(Version),
    #[error("cannot write {}: {source}", .path.display())]
    Write { path: PathBuf, source: io::Error },
    #[error("cannot put the old version back, rename {} to {} yourself: {source}", .old.display(), .exe.display())]
    RollBack { old: PathBuf, exe: PathBuf, source: io::Error },
}

impl UpdateError {
    /// Being offline or GitHub being busy, which the next check gets past without the user.
    pub fn is_temporary(&self) -> bool {
        matches!(self, UpdateError::Fetch(FetchError::Unreachable(_) | FetchError::Status(403 | 429 | 500..=599)))
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

/// Downloads the latest release next to `exe` if it is newer than `current`. Returns the version
/// that is ready to be applied, also when an earlier check already downloaded it.
pub fn check(
    exe: &Path,
    current: Version,
    fetch: impl Fn(&str) -> Result<Vec<u8>, FetchError>,
) -> Result<Option<Version>, UpdateError> {
    let release: Release = serde_json::from_slice(&fetch(LATEST_RELEASE)?)?;
    let latest: Version = release.tag_name.strip_prefix('v').unwrap_or(&release.tag_name).parse()?;
    if latest <= current {
        return Ok(None);
    }
    let staged = staged_path(exe, latest);
    if staged.exists() {
        return Ok(Some(latest));
    }
    let name = format!("airquake-v{latest}.exe");
    let (url, expected) = release
        .assets
        .iter()
        .find(|a| a.name == name && a.browser_download_url.starts_with(DOWNLOADS))
        .and_then(|a| Some((&a.browser_download_url, a.digest.as_deref()?.strip_prefix("sha256:")?)))
        .ok_or(UpdateError::NoExe(latest))?;
    let bytes = fetch(url)?;
    if !sha256(&bytes).eq_ignore_ascii_case(expected) {
        return Err(UpdateError::Checksum(latest));
    }
    // written under another name first, so a crash halfway never leaves half an exe to apply
    let partial = with_suffix(exe, ".partial");
    write_synced(&partial, &bytes).map_err(|source| UpdateError::Write { path: partial.clone(), source })?;
    fs::rename(&partial, &staged).map_err(|source| UpdateError::Write { path: staged, source })?;
    Ok(Some(latest))
}

/// Puts the newest downloaded version in place of `exe`, which may be running: Windows lets a
/// running exe be renamed but not overwritten. Returns whether `exe` is now another version.
pub fn apply_staged(exe: &Path, current: Version) -> Result<bool, UpdateError> {
    let mut newest = None;
    for (version, path) in staged(exe)? {
        if version > current && newest.as_ref().is_none_or(|(v, _)| version > *v) {
            newest = Some((version, path));
        }
    }
    if let Some((_, path)) = newest {
        let old = old_path(exe);
        fs::rename(exe, &old).map_err(|source| UpdateError::Write { path: old, source })?;
        if let Err(source) = fs::rename(&path, exe) {
            roll_back(exe)?;
            return Err(UpdateError::Write { path: exe.to_owned(), source });
        }
        // older downloads are left for the new version's own start to delete
        return Ok(true);
    }
    for (_, path) in staged(exe)? {
        fs::remove_file(&path).map_err(|source| UpdateError::Write { path, source })?;
    }
    Ok(false)
}

/// Undoes `apply_staged`.
pub fn roll_back(exe: &Path) -> Result<(), UpdateError> {
    let old = old_path(exe);
    fs::rename(&old, exe).map_err(|source| UpdateError::RollBack { old, exe: exe.to_owned(), source })
}

/// Deletes the version that `apply_staged` replaced, once it no longer runs.
pub fn remove_old(exe: &Path) -> Result<(), UpdateError> {
    let old = old_path(exe);
    match fs::remove_file(&old) {
        Err(source) if source.kind() != io::ErrorKind::NotFound => Err(UpdateError::Write { path: old, source }),
        _ => Ok(()),
    }
}

fn staged(exe: &Path) -> Result<Vec<(Version, PathBuf)>, UpdateError> {
    let dir = exe.parent().expect("an exe path has a folder");
    let read_err = |source| UpdateError::Write { path: dir.to_owned(), source };
    let prefix = format!("{}.", file_name(exe));
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).map_err(read_err)? {
        let path = entry.map_err(read_err)?.path();
        let version = file_name(&path)
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(STAGED_SUFFIX))
            .and_then(|version| version.parse().ok());
        if let Some(version) = version {
            found.push((version, path));
        }
    }
    Ok(found)
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn staged_path(exe: &Path, version: Version) -> PathBuf {
    with_suffix(exe, &format!(".{version}{STAGED_SUFFIX}"))
}

fn old_path(exe: &Path) -> PathBuf {
    with_suffix(exe, REPLACED_SUFFIX)
}

fn with_suffix(exe: &Path, suffix: &str) -> PathBuf {
    let mut path = OsString::from(exe);
    path.push(suffix);
    PathBuf::from(path)
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const CURRENT: Version = Version(0, 4, 3);
    const NEW_EXE: &[u8] = b"new exe";

    struct Folder {
        dir: PathBuf,
        exe: PathBuf,
    }

    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("airquake-test-{}-update-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let exe = dir.join("airquake-v0.4.3.exe");
            fs::write(&exe, "old exe").unwrap();
            Folder { dir, exe }
        }

        fn files(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.dir).unwrap().map(|e| file_name(&e.unwrap().path())).collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn release(tag: &str, asset: &str, digest: Option<&str>) -> String {
        serde_json::json!({
            "tag_name": tag,
            "assets": [
                { "name": format!("airquake-{tag}-macos.zip"), "browser_download_url": format!("{DOWNLOADS}{tag}/mac"), "digest": "sha256:00" },
                { "name": asset, "browser_download_url": format!("{DOWNLOADS}{tag}/{asset}"), "digest": digest },
            ],
        })
        .to_string()
    }

    fn good_release() -> String {
        release("v0.4.10", "airquake-v0.4.10.exe", Some(&format!("sha256:{}", sha256(NEW_EXE))))
    }

    fn check_with(folder: &Folder, release: &str) -> (Result<Option<Version>, UpdateError>, Vec<String>) {
        let urls = RefCell::new(Vec::new());
        let result = check(&folder.exe, CURRENT, |url| {
            urls.borrow_mut().push(url.to_owned());
            Ok(if url == LATEST_RELEASE { release.as_bytes().to_vec() } else { NEW_EXE.to_vec() })
        });
        (result, urls.into_inner())
    }

    #[test]
    fn versions_compare_by_number_not_text() {
        assert!("0.4.10".parse::<Version>().unwrap() > "0.4.9".parse().unwrap());
        assert_eq!("1.20.3".parse::<Version>().unwrap().to_string(), "1.20.3");
        for bad in ["", "1.2", "1.2.3.4", "1.2.x", "0.4.3-experimental.1"] {
            assert!(bad.parse::<Version>().is_err(), "{bad}");
        }
        Version::current();
    }

    #[test]
    fn sha256_matches_a_known_value() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn a_newer_release_is_downloaded_next_to_the_exe_without_touching_it() {
        let folder = Folder::new("download");
        let (result, urls) = check_with(&folder, &good_release());
        assert_eq!(result.unwrap(), Some(Version(0, 4, 10)));
        assert_eq!(urls[1], format!("{DOWNLOADS}v0.4.10/airquake-v0.4.10.exe"));
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe", "airquake-v0.4.3.exe.0.4.10.update"]);
        assert_eq!(fs::read(&folder.exe).unwrap(), b"old exe");
    }

    #[test]
    fn a_downloaded_release_is_not_downloaded_again() {
        let folder = Folder::new("again");
        check_with(&folder, &good_release()).0.unwrap();
        let (result, urls) = check_with(&folder, &good_release());
        assert_eq!(result.unwrap(), Some(Version(0, 4, 10)));
        assert_eq!(urls, [LATEST_RELEASE]);
    }

    #[test]
    fn the_same_or_an_older_release_is_ignored() {
        let folder = Folder::new("same");
        for tag in ["v0.4.3", "v0.4.2"] {
            assert_eq!(check_with(&folder, &release(tag, "x", None)).0.unwrap(), None);
        }
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
    }

    #[test]
    fn a_wrong_checksum_leaves_no_file() {
        let folder = Folder::new("checksum");
        let bad = release("v0.4.4", "airquake-v0.4.4.exe", Some(&format!("sha256:{}", sha256(b"other"))));
        let error = check_with(&folder, &bad).0.unwrap_err();
        assert!(matches!(error, UpdateError::Checksum(_)) && !error.is_temporary());
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
    }

    #[test]
    fn a_release_without_the_exe_or_its_checksum_is_an_error() {
        let folder = Folder::new("no-exe");
        for bad in [release("v0.4.4", "other.exe", Some("sha256:00")), release("v0.4.4", "airquake-v0.4.4.exe", None)] {
            assert!(matches!(check_with(&folder, &bad).0, Err(UpdateError::NoExe(_))));
        }
    }

    #[test]
    fn a_download_from_anywhere_else_is_refused() {
        let folder = Folder::new("elsewhere");
        let bad = good_release().replace(DOWNLOADS, "https://example.com/");
        let (result, urls) = check_with(&folder, &bad);
        assert!(matches!(result, Err(UpdateError::NoExe(_))));
        assert_eq!(urls, [LATEST_RELEASE]);
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_a_lasting_error() {
        let folder = Folder::new("read-only");
        let gone = folder.dir.join("gone").join("airquake.exe");
        let error = check(&gone, CURRENT, |url| Ok(if url == LATEST_RELEASE { good_release().into_bytes() } else { NEW_EXE.to_vec() }));
        let error = error.unwrap_err();
        assert!(matches!(error, UpdateError::Write { .. }) && !error.is_temporary());
    }

    #[test]
    fn only_connection_problems_are_temporary() {
        for (error, temporary) in [
            (FetchError::Unreachable("offline".into()), true),
            (FetchError::Status(403), true),
            (FetchError::Status(503), true),
            (FetchError::Status(404), false),
            (FetchError::TooLarge, false),
        ] {
            assert_eq!(UpdateError::from(error).is_temporary(), temporary);
        }
    }

    #[test]
    fn applying_swaps_the_exe_under_the_same_name() {
        let folder = Folder::new("apply");
        check_with(&folder, &good_release()).0.unwrap();
        assert!(apply_staged(&folder.exe, CURRENT).unwrap());
        assert_eq!(fs::read(&folder.exe).unwrap(), NEW_EXE);
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe", "airquake-v0.4.3.exe.replaced-by-update"]);
        assert!(!apply_staged(&folder.exe, Version(0, 4, 10)).unwrap());
        remove_old(&folder.exe).unwrap();
        remove_old(&folder.exe).unwrap();
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
    }

    #[test]
    fn a_backup_made_by_the_user_is_left_alone() {
        let folder = Folder::new("backup");
        fs::write(folder.dir.join("airquake-v0.4.3.exe.old"), "backup").unwrap();
        remove_old(&folder.exe).unwrap();
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe", "airquake-v0.4.3.exe.old"]);
    }

    #[test]
    fn applying_takes_the_newest_and_the_next_start_deletes_the_rest() {
        let folder = Folder::new("newest");
        for version in [Version(0, 4, 2), Version(0, 4, 9), Version(0, 4, 10)] {
            fs::write(staged_path(&folder.exe, version), version.to_string()).unwrap();
        }
        assert!(apply_staged(&folder.exe, CURRENT).unwrap());
        assert_eq!(fs::read(&folder.exe).unwrap(), b"0.4.10");
        assert!(!apply_staged(&folder.exe, Version(0, 4, 10)).unwrap());
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe", "airquake-v0.4.3.exe.replaced-by-update"]);
    }

    #[test]
    fn a_download_no_newer_than_the_running_version_is_deleted() {
        let folder = Folder::new("stale");
        fs::write(staged_path(&folder.exe, CURRENT), "stale").unwrap();
        assert!(!apply_staged(&folder.exe, CURRENT).unwrap());
        assert_eq!(fs::read(&folder.exe).unwrap(), b"old exe");
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
    }

    #[test]
    fn rolling_back_restores_the_old_exe() {
        let folder = Folder::new("roll-back");
        check_with(&folder, &good_release()).0.unwrap();
        apply_staged(&folder.exe, CURRENT).unwrap();
        roll_back(&folder.exe).unwrap();
        assert_eq!(fs::read(&folder.exe).unwrap(), b"old exe");
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
    }

    // the swap rests on this: Windows must let a running exe be renamed
    #[cfg(windows)]
    #[test]
    fn a_running_exe_can_be_swapped() {
        let folder = Folder::new("running");
        fs::copy(r"C:\Windows\System32\PING.EXE", &folder.exe).unwrap();
        let mut child = std::process::Command::new(&folder.exe).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        fs::write(staged_path(&folder.exe, Version(0, 4, 10)), NEW_EXE).unwrap();
        let applied = apply_staged(&folder.exe, CURRENT);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(applied.unwrap());
        assert_eq!(fs::read(&folder.exe).unwrap(), NEW_EXE);
    }
}
