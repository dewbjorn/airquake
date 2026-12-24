use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

const LATEST_RELEASE: &str = "https://api.github.com/repos/dewbjorn/airquake/releases/latest";
const DOWNLOADS: &str = "https://github.com/dewbjorn/airquake/releases/download/";
const STAGED_SUFFIX: &str = ".update";
// not ".old", which people use for their own backups
const REPLACED_SUFFIX: &str = ".replaced-by-update";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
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

impl TryFrom<String> for Version {
    type Error = UpdateError;

    fn try_from(text: String) -> Result<Version, UpdateError> {
        text.parse()
    }
}

impl From<Version> for String {
    fn from(version: Version) -> String {
        version.to_string()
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
    #[error("{0} can't be saved next to the exe. Move Airquake to a folder you can write to, or turn off Update automatically. {1}")]
    Folder(Version, io::Error),
    #[error("the downloaded {0} was changed on disk, so it was deleted and not installed")]
    Changed(Version),
    #[error("cannot read {}: {source}", .path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("{} is not valid, delete it: {source}", .path.display())]
    State { path: PathBuf, source: serde_json::Error },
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

#[derive(Default, Serialize, Deserialize)]
struct State {
    staged: Option<Staged>,
    /// The version that could not be started here. Only a newer one is tried after it.
    failed: Option<Version>,
    /// The version already reported as impossible to save next to the exe.
    unwritable: Option<Version>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Staged {
    version: Version,
    sha256: String,
}

/// Keeps its state next to the config and not next to the exe: that is often the Downloads folder,
/// where anything can drop a file that looks like an update.
#[derive(Clone)]
pub struct Updater {
    exe: PathBuf,
    state: PathBuf,
}

impl Updater {
    pub fn new(exe: &Path, config: &Path) -> Updater {
        Updater { exe: exe.to_owned(), state: config.with_file_name("update.json") }
    }

    /// Downloads the latest release next to the exe if it is newer than `current`. Returns the
    /// version that is ready to be applied, also when an earlier check already downloaded it.
    pub fn check(&self, current: Version, fetch: impl Fn(&str) -> Result<Vec<u8>, FetchError>) -> Result<Option<Version>, UpdateError> {
        let release: Release = serde_json::from_slice(&fetch(LATEST_RELEASE)?)?;
        let latest: Version = release.tag_name.strip_prefix('v').unwrap_or(&release.tag_name).parse()?;
        if latest <= current {
            // a newer version that was downloaded before is no longer released
            self.discard_staged()?;
            return Ok(None);
        }
        if self.read_state()?.failed == Some(latest) {
            return Ok(None);
        }
        let name = format!("airquake-v{latest}.exe");
        let (url, expected) = release
            .assets
            .iter()
            .find(|a| a.name == name && a.browser_download_url.starts_with(DOWNLOADS))
            .and_then(|a| Some((&a.browser_download_url, a.digest.as_deref()?.strip_prefix("sha256:")?)))
            .ok_or(UpdateError::NoExe(latest))?;
        let wanted = Staged { version: latest, sha256: expected.to_ascii_lowercase() };
        if self.read_state()?.staged.as_ref() == Some(&wanted) && self.staged_sha256()?.as_ref() == Some(&wanted.sha256) {
            return Ok(Some(latest));
        }
        // written under another name first, so a crash halfway never leaves half an exe to apply
        let partial = with_suffix(&self.exe, ".partial");
        // tried before the download, which would be for nothing in a read-only folder
        if let Err(source) = fs::File::create(&partial) {
            let state = self.read_state()?;
            if state.unwritable == Some(latest) {
                return Ok(None);
            }
            self.write_state(&State { unwritable: Some(latest), ..state })?;
            return Err(UpdateError::Folder(latest, source));
        }
        if let Err(e) = download(&fetch, url, &wanted, &partial) {
            remove_if_there(&partial)?;
            return Err(e);
        }
        // forgotten before the file changes, so a crash in between doesn't look like tampering
        self.discard_staged()?;
        let path = self.staged_path();
        fs::rename(&partial, &path).map_err(|source| UpdateError::Write { path, source })?;
        self.write_state(&State { staged: Some(wanted), ..self.read_state()? })?;
        Ok(Some(latest))
    }

    /// Puts the downloaded version in place of the exe, which may be running: Windows lets a
    /// running exe be renamed but not overwritten. Returns the version the exe is now, if it changed.
    pub fn apply_staged(&self, current: Version) -> Result<Option<Version>, UpdateError> {
        let Some(staged) = self.read_state()?.staged else { return Ok(None) };
        if staged.version <= current {
            self.discard_staged()?;
            return Ok(None);
        }
        // missing when another copy of Airquake with the same config downloaded it
        let Some(found) = self.staged_sha256()? else { return Ok(None) };
        if found != staged.sha256 {
            self.discard_staged()?;
            return Err(UpdateError::Changed(staged.version));
        }
        let old = self.old_path();
        fs::rename(&self.exe, &old).map_err(|source| UpdateError::Write { path: old, source })?;
        if let Err(source) = fs::rename(self.staged_path(), &self.exe) {
            self.roll_back()?;
            return Err(UpdateError::Write { path: self.exe.clone(), source });
        }
        Ok(Some(staged.version))
    }

    /// Keeps `version` from being downloaded again, after it was rolled back.
    pub fn skip(&self, version: Version) -> Result<(), UpdateError> {
        self.write_state(&State { staged: None, failed: Some(version), ..self.read_state()? })
    }

    /// Undoes `apply_staged`.
    pub fn roll_back(&self) -> Result<(), UpdateError> {
        let old = self.old_path();
        fs::rename(&old, &self.exe).map_err(|source| UpdateError::RollBack { old, exe: self.exe.clone(), source })
    }

    /// Deletes the version that `apply_staged` replaced, once it no longer runs.
    pub fn remove_old(&self) -> Result<(), UpdateError> {
        remove_if_there(&self.old_path())
    }

    fn discard_staged(&self) -> Result<(), UpdateError> {
        let state = self.read_state()?;
        if state.staged.is_some() {
            self.write_state(&State { staged: None, ..state })?;
        }
        remove_if_there(&self.staged_path())
    }

    fn staged_sha256(&self) -> Result<Option<String>, UpdateError> {
        Ok(read_if_there(&self.staged_path())?.map(|bytes| sha256(&bytes)))
    }

    fn read_state(&self) -> Result<State, UpdateError> {
        let Some(bytes) = read_if_there(&self.state)? else { return Ok(State::default()) };
        serde_json::from_slice(&bytes).map_err(|source| UpdateError::State { path: self.state.clone(), source })
    }

    fn write_state(&self, state: &State) -> Result<(), UpdateError> {
        let bytes = serde_json::to_vec_pretty(state).expect("state always serializes");
        let tmp = with_suffix(&self.state, ".tmp");
        write_synced(&tmp, &bytes)
            .and_then(|()| fs::rename(&tmp, &self.state))
            .map_err(|source| UpdateError::Write { path: self.state.clone(), source })
    }

    fn staged_path(&self) -> PathBuf {
        with_suffix(&self.exe, STAGED_SUFFIX)
    }

    fn old_path(&self) -> PathBuf {
        with_suffix(&self.exe, REPLACED_SUFFIX)
    }
}

fn download(fetch: impl Fn(&str) -> Result<Vec<u8>, FetchError>, url: &str, wanted: &Staged, to: &Path) -> Result<(), UpdateError> {
    let bytes = fetch(url)?;
    if sha256(&bytes) != wanted.sha256 {
        return Err(UpdateError::Checksum(wanted.version));
    }
    write_synced(to, &bytes).map_err(|source| UpdateError::Write { path: to.to_owned(), source })
}

fn read_if_there(path: &Path) -> Result<Option<Vec<u8>>, UpdateError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(UpdateError::Read { path: path.to_owned(), source }),
    }
}

fn remove_if_there(path: &Path) -> Result<(), UpdateError> {
    match fs::remove_file(path) {
        Err(source) if source.kind() != io::ErrorKind::NotFound => Err(UpdateError::Write { path: path.to_owned(), source }),
        _ => Ok(()),
    }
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
        root: PathBuf,
        dir: PathBuf,
        exe: PathBuf,
        updater: Updater,
    }

    impl Folder {
        fn new(name: &str) -> Folder {
            let root = std::env::temp_dir().join(format!("airquake-test-{}-update-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let (dir, config) = (root.join("exe"), root.join("config"));
            fs::create_dir_all(&dir).unwrap();
            fs::create_dir_all(&config).unwrap();
            let exe = dir.join("airquake-v0.4.3.exe");
            fs::write(&exe, "old exe").unwrap();
            let updater = Updater::new(&exe, &config.join("config.json"));
            Folder { root, dir, exe, updater }
        }

        fn files(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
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
        let result = folder.updater.check(CURRENT, |url| {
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
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe", "airquake-v0.4.3.exe.update"]);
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
    fn a_folder_that_cannot_be_written_is_reported_once_and_nothing_is_downloaded() {
        let folder = Folder::new("read-only");
        fs::remove_dir_all(&folder.dir).unwrap();
        let (result, urls) = check_with(&folder, &good_release());
        let error = result.unwrap_err();
        assert!(matches!(error, UpdateError::Folder(..)) && !error.is_temporary());
        assert_eq!(urls, [LATEST_RELEASE]);
        let (result, urls) = check_with(&folder, &good_release());
        assert_eq!(result.unwrap(), None);
        assert_eq!(urls, [LATEST_RELEASE]);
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
        assert_eq!(folder.updater.apply_staged(CURRENT).unwrap(), Some(Version(0, 4, 10)));
        assert_eq!(fs::read(&folder.exe).unwrap(), NEW_EXE);
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe", "airquake-v0.4.3.exe.replaced-by-update"]);
        assert_eq!(folder.updater.apply_staged(Version(0, 4, 10)).unwrap(), None);
        assert!(folder.updater.read_state().unwrap().staged.is_none());
        folder.updater.remove_old().unwrap();
        folder.updater.remove_old().unwrap();
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
    }

    #[test]
    fn a_backup_made_by_the_user_is_left_alone() {
        let folder = Folder::new("backup");
        fs::write(folder.dir.join("airquake-v0.4.3.exe.old"), "backup").unwrap();
        folder.updater.remove_old().unwrap();
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe", "airquake-v0.4.3.exe.old"]);
    }

    #[test]
    fn a_downloaded_release_that_is_withdrawn_is_not_applied() {
        let folder = Folder::new("withdrawn");
        check_with(&folder, &good_release()).0.unwrap();
        assert_eq!(check_with(&folder, &release("v0.4.3", "x", None)).0.unwrap(), None);
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
        assert_eq!(folder.updater.apply_staged(CURRENT).unwrap(), None);
    }

    #[test]
    fn a_version_that_could_not_be_started_is_skipped_until_a_newer_one() {
        let folder = Folder::new("skip");
        check_with(&folder, &good_release()).0.unwrap();
        folder.updater.apply_staged(CURRENT).unwrap();
        folder.updater.roll_back().unwrap();
        folder.updater.skip(Version(0, 4, 10)).unwrap();
        let (result, urls) = check_with(&folder, &good_release());
        assert_eq!(result.unwrap(), None);
        assert_eq!(urls, [LATEST_RELEASE]);
        assert_eq!(folder.updater.apply_staged(CURRENT).unwrap(), None);
        let newer = release("v0.4.11", "airquake-v0.4.11.exe", Some(&format!("sha256:{}", sha256(NEW_EXE))));
        assert_eq!(check_with(&folder, &newer).0.unwrap(), Some(Version(0, 4, 11)));
    }

    #[test]
    fn a_file_that_airquake_did_not_download_is_not_applied() {
        let folder = Folder::new("planted");
        for name in ["airquake-v0.4.3.exe.update", "airquake-v0.4.3.exe.99.0.0.update"] {
            fs::write(folder.dir.join(name), "planted").unwrap();
        }
        assert_eq!(folder.updater.apply_staged(CURRENT).unwrap(), None);
        assert_eq!(fs::read(&folder.exe).unwrap(), b"old exe");
    }

    #[test]
    fn a_download_changed_on_disk_is_deleted_and_not_applied() {
        let folder = Folder::new("changed");
        check_with(&folder, &good_release()).0.unwrap();
        fs::write(folder.updater.staged_path(), "changed").unwrap();
        assert!(matches!(folder.updater.apply_staged(CURRENT), Err(UpdateError::Changed(Version(0, 4, 10)))));
        assert_eq!(fs::read(&folder.exe).unwrap(), b"old exe");
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
        assert_eq!(folder.updater.apply_staged(CURRENT).unwrap(), None);
    }

    #[test]
    fn a_download_changed_on_disk_is_downloaded_again() {
        let folder = Folder::new("changed-again");
        check_with(&folder, &good_release()).0.unwrap();
        fs::write(folder.updater.staged_path(), "changed").unwrap();
        assert_eq!(check_with(&folder, &good_release()).1.len(), 2);
        assert_eq!(fs::read(folder.updater.staged_path()).unwrap(), NEW_EXE);
    }

    #[test]
    fn a_download_no_newer_than_the_running_version_is_deleted() {
        let folder = Folder::new("stale");
        check_with(&folder, &good_release()).0.unwrap();
        assert_eq!(folder.updater.apply_staged(Version(0, 4, 10)).unwrap(), None);
        assert_eq!(fs::read(&folder.exe).unwrap(), b"old exe");
        assert_eq!(folder.files(), ["airquake-v0.4.3.exe"]);
    }

    // Windows reports the exe path in the case it was started with
    #[cfg(windows)]
    #[test]
    fn a_download_is_applied_when_the_exe_is_started_in_another_case() {
        let folder = Folder::new("case");
        check_with(&folder, &good_release()).0.unwrap();
        let updater = Updater { exe: folder.dir.join("AIRQUAKE-V0.4.3.EXE"), ..folder.updater.clone() };
        assert_eq!(updater.apply_staged(CURRENT).unwrap(), Some(Version(0, 4, 10)));
        assert_eq!(fs::read(&folder.exe).unwrap(), NEW_EXE);
    }

    #[test]
    fn rolling_back_restores_the_old_exe() {
        let folder = Folder::new("roll-back");
        check_with(&folder, &good_release()).0.unwrap();
        folder.updater.apply_staged(CURRENT).unwrap();
        folder.updater.roll_back().unwrap();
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
        check_with(&folder, &good_release()).0.unwrap();
        let applied = folder.updater.apply_staged(CURRENT);
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(applied.unwrap(), Some(Version(0, 4, 10)));
        assert_eq!(fs::read(&folder.exe).unwrap(), NEW_EXE);
    }
}
