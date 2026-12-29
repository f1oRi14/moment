//! Gets FFmpeg the first time, for whoever downloaded only moment.exe.

use std::{fs, os::windows::process::CommandExt, path::PathBuf, process::Command};

use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::update::{UpdateError, download, hex, sha256};

/// A published ZIP that has FFmpeg inside. It is always this one, so it cannot
/// be deleted from GitHub while there are versions that use it.
const SOURCE: &str = "https://github.com/f1oRi14/moment/releases/download/v1.0.0/moment-1.0.0.zip";
const SIZE: u64 = 85_443_767;
const SHA256: &str = "28c58616bac4ee063f41009ababff076d547574ccaf78c1b3b1cd19a3b0067e0";

/// Not next to moment.exe, which may be among the downloads or be moved.
pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("moment-ffmpeg"))
}

pub fn install(progress: impl Fn(f32)) -> Result<(), UpdateError> {
    let zip = download(SOURCE, SIZE, |bytes| {
        progress((bytes as f64 / SIZE as f64) as f32);
        true
    })?;
    if hex(&sha256(&zip)) != SHA256 {
        return Err(UpdateError::NotGenuine);
    }
    unpack(&zip).ok_or(UpdateError::CannotWrite)
}

/// The folder gets its name when it is complete, so half of it is never used.
fn unpack(zip: &[u8]) -> Option<()> {
    let folder = folder()?;
    let partial = folder.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| {
        fs::create_dir_all(&partial).ok()?;
        let file = partial.join("moment.zip");
        fs::write(&file, zip).ok()?;
        // It comes with Windows 10 and 11, and knows ZIP files.
        let tar = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/tar.exe");
        let status = Command::new(tar)
            .arg("-xf")
            .arg(&file)
            .arg("-C")
            .arg(&partial)
            .arg("ffmpeg")
            .creation_flags(CREATE_NO_WINDOW.0)
            .status()
            .ok()?;
        let unpacked = partial.join("ffmpeg");
        if !status.success() || !unpacked.join("ffprobe.exe").is_file() {
            return None;
        }
        if folder.exists() {
            // Something is missing in it, or this would not be running.
            fs::remove_dir_all(&folder).ok()?;
        }
        fs::rename(unpacked, &folder).ok()
    })();
    let _ = fs::remove_dir_all(&partial);
    result
}
