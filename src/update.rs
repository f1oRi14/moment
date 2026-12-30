//! Looks for a newer moment, downloads it and puts it in place of this one.
//!
//! What is published says its version, size and SHA-256, signed with a key that
//! only the author has. Nothing is saved to disk before all of that is checked.

use std::{
    ffi::c_void,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use serde::Deserialize;
use windows::{
    Win32::{Networking::WinHttp::*, Security::Cryptography::*},
    core::{HSTRING, PCWSTR, w},
};

use crate::report;

/// The folder of the last published version.
const SOURCE: &str = "https://github.com/f1oRi14/moment/releases/latest/download/";
/// The public half of the key, as two numbers of 32 bytes.
const KEY: &str = "30170631e9bde033f2a78e5d53c490e6cefc3f98f2a1e20cc492c264a74f150e3417040b479381be9bc87ed3b4b43f56cc6c9a1eac51a8bcd2e0db8c18b631ea";

/// Far above the real size, so a broken answer cannot fill the memory.
const LARGEST_PROGRAM: u64 = 300_000_000;
const LARGEST_NOTICE: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Update {
    pub version: String,
    size: u64,
    sha256: String,
    signature: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateError {
    Cancelled,
    NoConnection,
    NotGenuine,
    CannotWrite,
    DoesNotOpen,
}

impl UpdateError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Cancelled => "Update cancelled",
            Self::NoConnection => "Could not download it. Try later",
            Self::NotGenuine => "The download is not valid. Try later",
            Self::CannotWrite => "Cannot write in the folder of moment",
            Self::DoesNotOpen => "The new version does not open. You keep this one",
        }
    }
}

fn source() -> String {
    #[cfg(debug_assertions)]
    if let Ok(source) = std::env::var("MOMENT_UPDATE_SOURCE") {
        return source;
    }
    SOURCE.to_owned()
}

fn key() -> String {
    #[cfg(debug_assertions)]
    if let Ok(key) = std::env::var("MOMENT_UPDATE_KEY") {
        return key;
    }
    KEY.to_owned()
}

/// The published version, if it is newer than this one.
pub fn find() -> Option<Update> {
    let url = source() + "update.json";
    // The internet may not be ready yet, or GitHub may be slow to answer.
    for wait in [0, 3, 15, 60] {
        thread::sleep(Duration::from_secs(wait));
        if let Ok(json) = download(&url, LARGEST_NOTICE, |_| true) {
            let update = parse(&json, &key())?;
            return is_newer(&update.version, env!("CARGO_PKG_VERSION")).then_some(update);
        }
    }
    None
}

/// Downloads the new version and leaves it in place of the running one, which
/// keeps working until it is closed.
pub fn install(
    update: &Update,
    cancel: &AtomicBool,
    progress: impl Fn(f32),
) -> Result<(), UpdateError> {
    let url = source() + "moment.exe";
    let program = download(&url, update.size, |bytes| {
        progress((bytes as f64 / update.size as f64) as f32);
        !cancel.load(Ordering::Relaxed)
    })?;
    if program.len() as u64 != update.size || hex(&sha256(&program)) != update.sha256 {
        return Err(UpdateError::NotGenuine);
    }
    let exe = std::env::current_exe().map_err(|_| UpdateError::CannotWrite)?;
    replace(&exe, &program).map_err(|error| {
        report::note(&format!("cannot replace {}: {error}", exe.display()));
        UpdateError::CannotWrite
    })
}

/// Opens the version just installed. If it does not work, the previous one goes
/// back to its place.
pub fn restart(files: &[PathBuf]) -> Result<(), UpdateError> {
    let exe = std::env::current_exe().map_err(|_| UpdateError::DoesNotOpen)?;
    // Windows may give the new name of the running program.
    let exe = with_suffix(&exe, "", ".old");
    let works = Command::new(&exe).args(files).spawn().is_ok_and(|mut new| {
        for _ in 0..15 {
            thread::sleep(Duration::from_millis(100));
            if let Ok(Some(status)) = new.try_wait() {
                return status.success();
            }
        }
        true
    });
    if works {
        return Ok(());
    }
    let _ = go_back(&exe);
    Err(UpdateError::DoesNotOpen)
}

/// Deletes the previous version, which may still be closing.
pub fn clean_up() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = fs::remove_file(new_name(&exe));
    let old = old_name(&exe);
    for _ in 0..40 {
        if !old.exists() || fs::remove_file(&old).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn old_name(exe: &Path) -> PathBuf {
    with_suffix(exe, ".old", "")
}

fn new_name(exe: &Path) -> PathBuf {
    with_suffix(exe, ".new", "")
}

fn with_suffix(path: &Path, add: &str, remove: &str) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = name.strip_suffix(remove).unwrap_or(&name);
    path.with_file_name(format!("{name}{add}"))
}

/// Windows does not let a running program be overwritten, but it can be renamed.
fn replace(exe: &Path, program: &[u8]) -> io::Result<()> {
    let (new, old) = (new_name(exe), old_name(exe));
    let written = fs::write(&new, program).and_then(|()| fs::File::open(&new)?.sync_all());
    // Some systems do not let a file opened only to read be flushed.
    if let Err(error) = written
        && fs::metadata(&new).map_or(0, |file| file.len()) != program.len() as u64
    {
        let _ = fs::remove_file(&new);
        return Err(error);
    }
    let result = fs::rename(exe, &old).and_then(|()| {
        fs::rename(&new, exe).inspect_err(|_| {
            let _ = fs::rename(&old, exe);
        })
    });
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result
}

fn go_back(exe: &Path) -> io::Result<()> {
    fs::rename(exe, new_name(exe))?;
    fs::rename(old_name(exe), exe)?;
    let _ = fs::remove_file(new_name(exe));
    Ok(())
}

fn parse(json: &[u8], key: &str) -> Option<Update> {
    let update: Update = serde_json::from_slice(json).ok()?;
    let signed = format!(
        "moment {} {} {}",
        update.version, update.size, update.sha256
    );
    let genuine = update.size <= LARGEST_PROGRAM
        && is_signed(signed.as_bytes(), &unhex(&update.signature)?, &unhex(key)?);
    genuine.then_some(update)
}

fn is_newer(version: &str, current: &str) -> bool {
    let numbers = |text: &str| -> Option<Vec<u32>> {
        let numbers: Vec<u32> = text
            .split('.')
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?;
        (numbers.len() == 3).then_some(numbers)
    };
    match (numbers(version), numbers(current)) {
        (Some(version), Some(current)) => version > current,
        _ => false,
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hash = [0; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    assert!(status.is_ok(), "Windows always has SHA-256");
    hash
}

/// ECDSA with the P-256 curve and SHA-256.
fn is_signed(text: &[u8], signature: &[u8], key: &[u8]) -> bool {
    if key.len() != 64 || signature.len() != 64 {
        return false;
    }
    let mut blob = Vec::with_capacity(72);
    blob.extend(BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend(32_u32.to_le_bytes());
    blob.extend(key);
    unsafe {
        let mut handle = BCRYPT_KEY_HANDLE::default();
        let algorithm = BCRYPT_ECDSA_P256_ALG_HANDLE;
        let kind = BCRYPT_ECCPUBLIC_BLOB;
        if BCryptImportKeyPair(algorithm, None, kind, &mut handle, &blob, 0).is_err() {
            return false;
        }
        let status = BCryptVerifySignature(handle, None, &sha256(text), signature, BCRYPT_FLAGS(0));
        let _ = BCryptDestroyKey(handle);
        status.is_ok()
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

struct Internet(*mut c_void);

impl Internet {
    fn new(handle: *mut c_void) -> Result<Self, UpdateError> {
        if handle.is_null() {
            Err(UpdateError::NoConnection)
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for Internet {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Gets a file whole, up to a size. `go_on` hears how much has arrived.
pub fn download(
    url: &str,
    limit: u64,
    go_on: impl Fn(u64) -> bool,
) -> Result<Vec<u8>, UpdateError> {
    let failed = |_| UpdateError::NoConnection;
    let (secure, rest) = match url.split_once("://") {
        Some(("https", rest)) => (true, rest),
        // Only to try updates out on this PC.
        Some(("http", rest)) if cfg!(debug_assertions) => (false, rest),
        _ => return Err(UpdateError::NoConnection),
    };
    let (host, path) = rest.split_once('/').ok_or(UpdateError::NoConnection)?;
    let (host, port) = match host.split_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| UpdateError::NoConnection)?),
        None => (host, if secure { 443 } else { 80 }),
    };
    let flags = if secure {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    unsafe {
        let session = Internet::new(WinHttpOpen(
            w!("moment"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 15_000).map_err(failed)?;
        let host = HSTRING::from(host);
        let connection = Internet::new(WinHttpConnect(session.0, &host, port, 0))?;
        let path = HSTRING::from(format!("/{path}"));
        // It follows the redirections of GitHub by itself, never to plain HTTP.
        let request = Internet::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &path,
            PCWSTR::null(),
            PCWSTR::null(),
            null(),
            flags,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(failed)?;
        WinHttpReceiveResponse(request.0, null_mut()).map_err(failed)?;

        let mut status = 0_u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            null_mut(),
        )
        .map_err(failed)?;
        if status != 200 {
            return Err(UpdateError::NoConnection);
        }

        let mut data = Vec::new();
        let mut part = vec![0_u8; 64 * 1024];
        loop {
            let mut read = 0;
            let room = part.len() as u32;
            WinHttpReadData(request.0, part.as_mut_ptr().cast(), room, &mut read)
                .map_err(failed)?;
            if read == 0 {
                return Ok(data);
            }
            data.extend(&part[..read as usize]);
            if data.len() as u64 > limit {
                return Err(UpdateError::NotGenuine);
            }
            if !go_on(data.len() as u64) {
                return Err(UpdateError::Cancelled);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with a key only for this test, by another program (Node).
    const TEST_KEY: &str = "795ae399efcbbb7a4f0e807475d28952e9fc3ed5a2d8fc25e7f7401fa769305d48d3358c8d80d7c2b741cc239f856d58f0516877ab0819ae6c1f4974289af218";
    const TEST_NOTICE: &str = r#"{"version":"9.9.9","size":3,"sha256":"11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437","signature":"dc21be93b627599763c7001cb53b75127d540c0cf52b8ff69cd2cd65af2a44c5c4b21dd8cd6cb8793c30740fc6e1c3540cfa0a253dc83b3c2984822003bdd731"}"#;

    #[test]
    fn only_accepts_what_the_author_signed() {
        let update = parse(TEST_NOTICE.as_bytes(), TEST_KEY).unwrap();
        assert_eq!((update.version.as_str(), update.size), ("9.9.9", 3));
        assert_eq!(update.sha256, hex(&sha256(b"new")));

        for (from, to) in [
            ("9.9.9", "9.9.8"),
            (":3,", ":4,"),
            ("\"sha256\":\"1", "\"sha256\":\"2"),
        ] {
            let changed = TEST_NOTICE.replace(from, to);
            assert_ne!(changed, TEST_NOTICE);
            assert_eq!(parse(changed.as_bytes(), TEST_KEY), None, "{changed}");
        }
        let other_key = format!("{}{}", &TEST_KEY[64..], &TEST_KEY[..64]);
        assert_eq!(parse(TEST_NOTICE.as_bytes(), &other_key), None);
        assert_eq!(parse(TEST_NOTICE.as_bytes(), ""), None);
        assert_eq!(parse(b"<html>", TEST_KEY), None);
    }

    /// A small public file of another project, which GitHub gives in the same way.
    #[test]
    #[ignore = "needs the internet"]
    fn downloads_from_github() {
        let latest = "https://github.com/BtbN/FFmpeg-Builds/releases/latest/download/";
        let file = download(&format!("{latest}checksums.sha256"), 100_000, |_| true).unwrap();
        assert!(String::from_utf8(file).unwrap().contains("ffmpeg"));
        let missing = download(&format!("{latest}not-there.json"), 100_000, |_| true);
        assert_eq!(missing, Err(UpdateError::NoConnection));
    }
    #[test]
    fn only_newer_versions_count() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        for version in ["0.1.9", "0.1.8", "", "0.2", "v0.2.0", "0.2.0.1", "0.2.x"] {
            assert!(!is_newer(version, "0.1.9"), "{version}");
        }
    }

    #[test]
    fn replaces_the_program_and_can_go_back() {
        let folder = tempfile::tempdir().unwrap();
        let exe = folder.path().join("moment.exe");
        let names = || {
            let mut names: Vec<_> = fs::read_dir(folder.path())
                .unwrap()
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        fs::write(&exe, b"one").unwrap();
        // Something left from another time does not get in the way.
        fs::write(old_name(&exe), b"zero").unwrap();
        replace(&exe, b"two").unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"two");
        assert_eq!(fs::read(old_name(&exe)).unwrap(), b"one");
        assert_eq!(names(), ["moment.exe", "moment.exe.old"]);

        go_back(&exe).unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"one");
        assert_eq!(names(), ["moment.exe"]);

        assert!(replace(&folder.path().join("no/moment.exe"), b"two").is_err());
        assert_eq!(with_suffix(&old_name(&exe), "", ".old"), exe);
    }
}
