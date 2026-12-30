//! Runs the FFmpeg programs that come with moment.

use std::{
    ffi::OsStr,
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::OnceLock,
};

use serde::Deserialize;
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::CREATE_NO_WINDOW,
    },
};

use crate::{
    project::{Media, SECOND, Us},
    report,
};

/// Next to moment.exe, in the project folder while developing, or where moment
/// leaves it when it had to download it.
fn folder() -> Option<PathBuf> {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    if let Some(folder) = FOLDER.get() {
        return Some(folder.clone());
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let folder = exe
        .ancestors()
        .skip(1)
        .map(|folder| folder.join("ffmpeg"))
        .chain(crate::setup::folder())
        .find(|folder| {
            folder.join("ffmpeg.exe").is_file() && folder.join("ffprobe.exe").is_file()
        })?;
    Some(FOLDER.get_or_init(|| folder).clone())
}

pub fn is_ready() -> bool {
    folder().is_some()
}

fn program(name: &str) -> PathBuf {
    folder().unwrap_or_default().join(name)
}

pub fn command() -> Command {
    let mut command = Command::new(program("ffmpeg.exe"));
    command
        .args(["-hide_banner", "-nostdin", "-v", "error"])
        .creation_flags(CREATE_NO_WINDOW.0);
    command
}

/// Starts a program that Windows closes if moment closes for any reason.
pub fn spawn(command: &mut Command) -> std::io::Result<Child> {
    let child = command.spawn()?;
    if let Some(job) = job() {
        // Without it the program still works, it just could outlive moment.
        let _ = unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) };
    }
    Ok(child)
}

fn job() -> Option<HANDLE> {
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(None, None).ok()?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
        .ok()?;
        // Never closed on purpose: Windows closes it when moment ends.
        Some(job.0 as usize)
    })
    .map(|job| HANDLE(job as *mut _))
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
    #[serde(default)]
    disposition: Disposition,
}

#[derive(Deserialize)]
struct SideData {
    rotation: Option<f64>,
}

#[derive(Deserialize, Default)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    size: Option<String>,
}

/// Reads what a file really contains.
pub fn probe(path: &Path) -> Result<Media, String> {
    let output = Command::new(program("ffprobe.exe"))
        .args([
            "-v",
            "error",
            "-of",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("FFmpeg is missing: {error}"))?;
    parse_probe(path, &output.stdout).inspect_err(|_| {
        let reason = String::from_utf8_lossy(&output.stderr);
        report::note(&format!("cannot read a video: {reason}"));
    })
}

fn parse_probe(path: &Path, json: &[u8]) -> Result<Media, String> {
    let unreadable = || "Cannot read this video".to_owned();
    let probe: Probe = serde_json::from_slice(json).map_err(|_| unreadable())?;
    let video = probe
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video") && s.disposition.attached_pic == 0)
        .ok_or_else(unreadable)?;
    let format = probe.format.as_ref().ok_or_else(unreadable)?;

    // The picture can end before the sound. Past that there is nothing to show.
    let seconds = |text: &Option<String>| text.as_ref().and_then(|t| t.parse::<f64>().ok());
    let duration = seconds(&video.duration)
        .or_else(|| seconds(&format.duration))
        .filter(|duration| *duration > 0.0)
        .ok_or_else(unreadable)?;
    let (mut width, mut height) = (
        video.width.filter(|w| *w > 0).ok_or_else(unreadable)?,
        video.height.filter(|h| *h > 0).ok_or_else(unreadable)?,
    );
    let rotation = video.side_data_list.iter().find_map(|data| data.rotation);
    if rotation.is_some_and(|degrees| (degrees.abs() as i64) % 180 == 90) {
        std::mem::swap(&mut width, &mut height);
    }
    let fps = [&video.avg_frame_rate, &video.r_frame_rate]
        .into_iter()
        .filter_map(|text| ratio(text.as_deref()?))
        .find(|fps| (1.0..1000.0).contains(fps))
        .unwrap_or(30.0);
    let size = seconds(&format.size).unwrap_or(0.0);
    Ok(Media {
        path: path.to_owned(),
        duration: (duration * SECOND as f64) as Us,
        width,
        height,
        fps,
        codec: video.codec_name.clone().unwrap_or_default(),
        has_audio: probe
            .streams
            .iter()
            .any(|s| s.codec_type.as_deref() == Some("audio")),
        bit_rate: (size * 8.0 / duration) as u64,
    })
}

fn ratio(text: &str) -> Option<f64> {
    let (top, bottom) = text.split_once('/')?;
    let (top, bottom): (f64, f64) = (top.parse().ok()?, bottom.parse().ok()?);
    (bottom != 0.0).then(|| top / bottom)
}

pub const THUMB_WIDTH: u32 = 224;
pub const THUMB_HEIGHT: u32 = 126;

/// One small image from the middle of the video, as RGBA.
pub fn thumbnail(media: &Media) -> Option<Vec<u8>> {
    let middle = media.duration as f64 / 2.0 / SECOND as f64;
    picture(
        media,
        &["-ss", &format!("{middle:.3}")],
        &fill(THUMB_WIDTH, THUMB_HEIGHT),
        THUMB_WIDTH * THUMB_HEIGHT,
    )
}

/// Images along a video, side by side in a single one.
pub const STRIP_IMAGES: u32 = 24;
pub const STRIP_WIDTH: u32 = 160;
pub const STRIP_HEIGHT: u32 = 90;
/// Reading a longer video whole takes more than going to each image.
const READ_WHOLE_UP_TO: Us = 60 * SECOND;

/// Takes the closest complete images, which are much faster to get than exact ones.
pub fn strip(media: &Media) -> Option<Vec<u8>> {
    let seconds = media.duration as f64 / SECOND as f64;
    let size = fill(STRIP_WIDTH, STRIP_HEIGHT);
    let pixels = STRIP_WIDTH * STRIP_HEIGHT;
    if media.duration <= READ_WHOLE_UP_TO {
        let filters = format!(
            "fps={STRIP_IMAGES}/{seconds:.6}:start_time=0:eof_action=pass,{size},\
             tpad=stop_mode=clone:stop={STRIP_IMAGES},tile={STRIP_IMAGES}x1"
        );
        let keyframes = ["-skip_frame", "nokey"];
        return picture(media, &keyframes, &filters, STRIP_IMAGES * pixels);
    }
    let row = STRIP_WIDTH as usize * 4;
    let mut strip = vec![0; (STRIP_IMAGES * pixels * 4) as usize];
    for index in 0..STRIP_IMAGES {
        let time = (f64::from(index) + 0.5) * seconds / f64::from(STRIP_IMAGES);
        let place = ["-noaccurate_seek", "-ss", &format!("{time:.3}")];
        let image = picture(media, &place, &size, pixels)?;
        for (line, from) in image.chunks_exact(row).enumerate() {
            let start = line * row * STRIP_IMAGES as usize + index as usize * row;
            strip[start..start + row].copy_from_slice(from);
        }
    }
    Some(strip)
}

fn fill(width: u32, height: u32) -> String {
    format!(
        "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height},setsar=1"
    )
}

/// The first image that comes out of some filters, as RGBA.
fn picture(media: &Media, input: &[&str], filters: &str, pixels: u32) -> Option<Vec<u8>> {
    let mut child = spawn(
        command()
            .args(input)
            .arg("-i")
            .arg(&media.path)
            .args(["-frames:v", "1", "-an", "-vf", filters])
            .args(["-pix_fmt", "rgba", "-f", "rawvideo", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .ok()?;
    let mut data = Vec::new();
    child.stdout.take()?.read_to_end(&mut data).ok()?;
    let _ = child.wait();
    (data.len() == (pixels * 4) as usize).then_some(data)
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

pub const EXTENSIONS: [&str; 9] = [
    "mp4", "mkv", "mov", "avi", "webm", "m4v", "ts", "wmv", "flv",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_variable_rate_and_rotated_videos() {
        let json = br#"{"streams":[
            {"codec_type":"audio"},
            {"codec_type":"video","codec_name":"hevc","width":1920,"height":1080,"avg_frame_rate":"55800000/930127",
             "r_frame_rate":"120/1","duration":"30.0","side_data_list":[{"rotation":-90}]}],
            "format":{"duration":"30.5","size":"150000000"}}"#;
        let media = parse_probe(Path::new("a.mp4"), json).unwrap();
        assert_eq!((media.width, media.height), (1080, 1920));
        assert_eq!(media.duration, 30 * SECOND);
        assert!((media.fps - 60.0).abs() < 0.1);
        assert_eq!(media.codec, "hevc");
        assert!(media.has_audio);
        assert_eq!(media.bit_rate, 40_000_000);
    }

    /// The brightness goes up with time, so it has to go up along the strip.
    #[test]
    fn the_strip_follows_the_video() {
        let folder = tempfile::tempdir().unwrap();
        for seconds in [6, 72] {
            let path = folder.path().join(format!("{seconds}.mp4"));
            let status = command()
                .args(["-f", "lavfi", "-i"])
                .arg(format!(
                    "color=black:s=160x90:r=10:d={seconds},format=yuv420p,\
                     geq=lum='16+200*T/{seconds}':cb=128:cr=128"
                ))
                .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "5"])
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success());
            let media = probe(&path).unwrap();
            let strip = strip(&media).unwrap();
            for index in 0..STRIP_IMAGES as usize {
                let middle = (45 * STRIP_IMAGES as usize * 160 + index * 160 + 80) * 4;
                let time = (index as f64 + 0.5) / f64::from(STRIP_IMAGES);
                let expected = 200.0 * time * 255.0 / 219.0;
                let found = f64::from(strip[middle]);
                assert!(
                    (found - expected).abs() < 22.0,
                    "{seconds} s, {index}: {found}, {expected}"
                );
            }
        }
    }

    #[test]
    fn rejects_files_without_picture() {
        for json in [
            &b"{}"[..],
            b"",
            br#"{"streams":[{"codec_type":"audio"}],"format":{"duration":"3"}}"#,
            br#"{"streams":[{"codec_type":"video","width":500,"height":500,
                "disposition":{"attached_pic":1}}],"format":{"duration":"3"}}"#,
        ] {
            assert!(parse_probe(Path::new("a.mp3"), json).is_err());
        }
    }
}
