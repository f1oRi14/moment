//! Makes the final video with FFmpeg.

use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use windows::{
    Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, MOVE_FILE_FLAGS, MoveFileExW},
    core::HSTRING,
};

use crate::{
    ffmpeg,
    project::{Piece, SECOND, Us},
    report,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Light, and always under this many millions of bytes.
    Discord { megabytes: u32 },
    /// Same size of picture as the source and about the same quality.
    Original,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rate {
    Kbps(u32),
    /// Each scene takes what it needs to look almost like the source.
    Quality,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    video_kbps: u32,
    audio_kbps: u32,
    pub duration: Us,
    /// If a fixed quality should fit, about how much it takes.
    quality_kbps: Option<u32>,
    limit_bytes: Option<u64>,
}

/// Lowest video rate that looks right for each size, at 60 images per second.
/// The 1080p and 720p values come from comparing real game clips with VMAF.
const LADDER: [(u32, u32); 4] = [(1080, 4_300), (720, 2_100), (540, 1_100), (480, 0)];
/// Under this rate, half the images with twice the detail look better.
const HALF_RATE_BELOW_KBPS: u32 = 1_300;
/// For a source that barely moves. With less, x264 starts with the wrong colors.
const LEAST_KBPS: f64 = 500.0;
/// Part of the limit to aim for. Encoders do not hit the size exactly.
const AIM: f64 = 0.965;
/// Encoders spend about this much more than asked, whatever the length. In a short
/// clip that went over the limit, and it had to be exported twice.
const EXTRA_SECONDS: f64 = 0.9;
const ORIGINAL_KBPS_1080P60: f64 = 30_000.0;
/// What `Rate::Quality` took on average in game clips.
const QUALITY_KBPS_1080P60: f64 = 10_000.0;

impl Plan {
    pub fn new(pieces: &[Piece], profile: Profile) -> Option<Self> {
        let duration: Us = pieces.iter().map(Piece::len).sum();
        let biggest = pieces
            .iter()
            .max_by_key(|p| u64::from(p.media.width) * u64::from(p.media.height))?;
        let (width, height) = (biggest.media.width, biggest.media.height);
        let mut fps = pieces
            .iter()
            .map(|piece| common_rate(piece.media.fps))
            .max()?;
        // More bits than the source has add size, not quality.
        let source_kbps = pieces.iter().map(|p| p.media.bit_rate / 1000).max()? as f64;
        let seconds = duration as f64 / SECOND as f64;
        let has_audio = pieces.iter().any(|piece| piece.media.has_audio);
        let short_side = width.min(height);
        let scale = relative_size(width, height, fps);

        let mut quality_kbps = None;
        let (video_kbps, audio_kbps, side, limit_bytes) = match profile {
            Profile::Discord { megabytes } => {
                let limit = u64::from(megabytes) * 1_000_000;
                let total_kbps = limit as f64 * AIM * 8.0 / 1000.0 / (seconds + EXTRA_SECONDS);
                let audio = if !has_audio {
                    0.0
                } else if total_kbps < 1_000.0 {
                    64.0
                } else {
                    128.0
                };
                let video = (total_kbps - audio)
                    .min(source_kbps.max(LEAST_KBPS))
                    .clamp(100.0, 16_000.0);
                let enough = QUALITY_KBPS_1080P60 * scale;
                if video >= enough && source_kbps > enough {
                    quality_kbps = Some(enough as u32);
                }
                // A light source is already compressed: keep its size and rate.
                let light = video >= source_kbps * 0.9;
                if !light && video < f64::from(HALF_RATE_BELOW_KBPS) {
                    fps = fps.min(30);
                }
                // Fewer images need less, but not half as much.
                let needed = if fps > 30 { 1.0 } else { 0.65 };
                let side = LADDER
                    .iter()
                    .find(|(_, kbps)| video >= f64::from(*kbps) * needed)
                    .map_or(480, |(side, _)| *side);
                let side = if light { short_side } else { side };
                (video, audio, side.min(short_side), Some(limit))
            }
            Profile::Original => {
                let enough = ORIGINAL_KBPS_1080P60 * scale;
                let video = source_kbps.min(enough.max(6_000.0)).max(LEAST_KBPS);
                (video, if has_audio { 192.0 } else { 0.0 }, short_side, None)
            }
        };
        let scale = f64::from(side) / f64::from(short_side);
        let even = |size: u32| ((f64::from(size) * scale / 2.0).round() as u32 * 2).max(2);
        Some(Self {
            width: even(width),
            height: even(height),
            fps,
            video_kbps: video_kbps as u32,
            audio_kbps: audio_kbps as u32,
            duration,
            quality_kbps,
            limit_bytes,
        })
    }

    pub fn estimated_bytes(&self) -> u64 {
        let video_kbps = self.quality_kbps.unwrap_or(self.video_kbps);
        let kbps = u64::from(video_kbps + self.audio_kbps);
        kbps * 1000 / 8 * self.duration as u64 / SECOND as u64
    }
}

/// Pixels per second, where 1 is 1080p at 60 images per second.
fn relative_size(width: u32, height: u32, fps: u32) -> f64 {
    f64::from(width) * f64::from(height) * f64::from(fps) / (1920.0 * 1080.0 * 60.0)
}

/// Recordings rarely have an exact rate, so 55.8 or 59.99 mean 60.
fn common_rate(fps: f64) -> u32 {
    match fps {
        f if f < 24.5 => 24,
        f if f < 27.0 => 25,
        f if f < 40.0 => 30,
        f if f > 49.5 && f < 50.5 => 50,
        _ => 60,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoder {
    Nvidia,
    Amd,
    Intel,
    Cpu,
}

static BEST: OnceLock<Encoder> = OnceLock::new();

impl Encoder {
    fn arguments(self, rate: Rate, fps: u32) -> Vec<String> {
        let options = match self {
            Self::Nvidia => {
                "h264_nvenc -preset p5 -tune hq -rc vbr -multipass fullres \
                 -spatial-aq 1 -temporal-aq 1 -rc-lookahead 32 -bf 3"
            }
            Self::Amd => "h264_amf -usage transcoding -quality quality",
            Self::Intel => "h264_qsv -preset slow",
            Self::Cpu => "libx264 -preset veryfast",
        };
        let rate = match rate {
            Rate::Kbps(kbps) => {
                let peak = if self == Self::Amd {
                    "-rc vbr_peak "
                } else {
                    ""
                };
                format!(
                    "{peak}-b:v {kbps}k -maxrate {}k -bufsize {}k",
                    kbps * 8 / 5,
                    kbps * 3
                )
            }
            Rate::Quality => match self {
                Self::Nvidia => "-b:v 0 -cq 30",
                Self::Amd => "-rc cqp -qp_i 26 -qp_p 28 -qp_b 30",
                Self::Intel => "-global_quality 28",
                Self::Cpu => "-crf 22",
            }
            .to_owned(),
        };
        format!("-c:v {options} {rate} -g {} -profile:v high", fps * 2)
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    /// The first graphics card encoder that really works here. A listed one can
    /// still fail, for example with an old driver, so each is tried for real.
    fn best() -> Self {
        *BEST.get_or_init(|| {
            [Self::Nvidia, Self::Amd, Self::Intel]
                .into_iter()
                .find(|encoder| encoder.works())
                .unwrap_or(Self::Cpu)
        })
    }

    fn works(self) -> bool {
        let mut command = ffmpeg::command();
        command
            .args(["-f", "lavfi", "-i", "color=s=1920x1080:r=60:d=0.2"])
            .args(["-pix_fmt", "yuv420p"])
            .args(self.arguments(Rate::Kbps(5_000), 60))
            .args(["-f", "null", "-"])
            .stderr(Stdio::null())
            .stdout(Stdio::null());
        ffmpeg::spawn(&mut command)
            .and_then(|mut child| child.wait())
            .is_ok_and(|status| status.success())
    }
}

/// Checks the graphics card ahead of time, so the first export starts at once.
pub fn prepare() {
    thread::spawn(Encoder::best);
}

/// Does not wait for the answer.
pub fn encoder_name() -> &'static str {
    match BEST.get() {
        Some(Encoder::Nvidia) => "NVIDIA",
        Some(Encoder::Amd) => "AMD",
        Some(Encoder::Intel) => "Intel",
        Some(Encoder::Cpu) => "the processor",
        None => "not checked yet",
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ExportError {
    Cancelled,
    DiskFull,
    CannotWrite,
    Failed(String),
}

impl ExportError {
    pub fn message(&self) -> String {
        match self {
            Self::Cancelled => "Export cancelled".into(),
            Self::DiskFull => "The disk is full".into(),
            Self::CannotWrite => "Cannot save in that folder".into(),
            Self::Failed(_) => "Could not export this video".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Progress {
    /// From 0 to 1.
    pub done: f32,
    pub bytes: u64,
}

/// Exports to a new file and returns its path. An existing file is never replaced.
pub fn export(
    pieces: &[Piece],
    profile: Profile,
    folder: &Path,
    name: &str,
    cancel: &AtomicBool,
    progress: impl Fn(Progress),
) -> Result<PathBuf, ExportError> {
    let plan = Plan::new(pieces, profile)
        .ok_or_else(|| ExportError::Failed("there is nothing to export".into()))?;
    if !folder.is_dir() {
        return Err(ExportError::CannotWrite);
    }
    if free_space(folder).is_some_and(|free| free < plan.estimated_bytes() * 11 / 10) {
        return Err(ExportError::DiskFull);
    }
    let partial = Partial::create(folder)?;

    let mut encoder = Encoder::best();
    let mut rate = match plan.quality_kbps {
        Some(_) => Rate::Quality,
        None => Rate::Kbps(plan.video_kbps),
    };
    let mut attempts = 0;
    loop {
        attempts += 1;
        match encode(pieces, &plan, encoder, rate, &partial.0, cancel, &progress) {
            Ok(()) => {}
            Err(ExportError::Failed(reason)) if encoder != Encoder::Cpu => {
                report::note(&format!("{encoder:?} cannot export: {reason}"));
                encoder = Encoder::Cpu;
                continue;
            }
            Err(error) => return Err(error),
        }
        let size = fs::metadata(&partial.0).map_or(0, |file| file.len());
        match plan.limit_bytes {
            Some(limit) if size > limit && attempts < 4 => {
                rate = Rate::Kbps(match rate {
                    Rate::Quality => plan.video_kbps,
                    Rate::Kbps(kbps) => {
                        let excess = limit as f64 * AIM / size as f64;
                        ((f64::from(kbps) * excess * 0.98) as u32).max(60)
                    }
                });
            }
            Some(limit) if size > limit => {
                return Err(ExportError::Failed(format!("{size} bytes, over the limit")));
            }
            _ => break,
        }
    }
    verify(&partial.0, plan.duration)?;
    partial.publish(folder, name)
}

fn encode(
    pieces: &[Piece],
    plan: &Plan,
    encoder: Encoder,
    rate: Rate,
    output: &Path,
    cancel: &AtomicBool,
    progress: &impl Fn(Progress),
) -> Result<(), ExportError> {
    let mut command = ffmpeg::command();
    command.args(["-y", "-progress", "pipe:1", "-nostats"]);
    for piece in pieces {
        // Each input decodes at the same time, and the card has a limit.
        if pieces.len() <= 4 {
            command.args(["-hwaccel", "auto"]);
        }
        command
            .args(["-ss", &seconds(piece.start), "-t", &seconds(piece.len())])
            .arg("-i")
            .arg(&piece.media.path);
    }
    command
        .args(["-filter_complex", &filters(pieces, plan), "-map", "[v]"])
        .args(encoder.arguments(rate, plan.fps));
    if plan.audio_kbps > 0 {
        command
            .args(["-map", "[a]", "-c:a", "aac", "-ar", "48000", "-b:a"])
            .arg(format!("{}k", plan.audio_kbps));
    }
    command
        .args([
            "-map_metadata",
            "-1",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(output)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let failed = |error: std::io::Error| ExportError::Failed(error.to_string());
    let mut child = ffmpeg::spawn(&mut command).map_err(failed)?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    // Read apart: a full pipe would stop FFmpeg.
    let errors = thread::spawn(move || last_lines(stderr));

    let mut state = Progress::default();
    // FFmpeg reports about twice a second, which is also how often this can stop.
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            break;
        }
        match line.split_once('=') {
            Some(("out_time_us", time)) => {
                if let Ok(time) = time.trim().parse::<Us>() {
                    state.done = (time as f64 / plan.duration as f64).clamp(0.0, 1.0) as f32;
                }
            }
            Some(("total_size", size)) => state.bytes = size.trim().parse().unwrap_or(state.bytes),
            Some(("progress", _)) => progress(state),
            _ => {}
        }
    }
    let status = child.wait().map_err(failed)?;
    let errors = errors.join().unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        Err(ExportError::Cancelled)
    } else if status.success() {
        Ok(())
    } else if errors.contains("No space left on device") {
        Err(ExportError::DiskFull)
    } else {
        Err(ExportError::Failed(errors))
    }
}

fn last_lines(stream: impl Read) -> String {
    let mut lines = VecDeque::new();
    for line in BufReader::new(stream).split(b'\n').map_while(Result::ok) {
        if lines.len() == 20 {
            lines.pop_front();
        }
        lines.push_back(String::from_utf8_lossy(&line).trim().to_owned());
    }
    Vec::from(lines).join("\n")
}

fn seconds(time: Us) -> String {
    format!("{}.{:06}", time / SECOND, time % SECOND)
}

/// Brings every piece to one size, rate and sound format, then joins them.
fn filters(pieces: &[Piece], plan: &Plan) -> String {
    let Plan {
        width, height, fps, ..
    } = plan;
    let has_audio = plan.audio_kbps > 0;
    let mut graph = String::new();
    for (index, piece) in pieces.iter().enumerate() {
        let length = seconds(piece.len());
        graph += &format!(
            "[{index}:v:0]fps={fps}:start_time=0,\
             scale={width}:{height}:force_original_aspect_ratio=decrease:flags=bicubic,\
             pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p,\
             tpad=stop_mode=clone:stop_duration=1,trim=duration={length},\
             setpts=PTS-STARTPTS[v{index}];"
        );
        if has_audio {
            graph += &if piece.media.has_audio {
                format!(
                    "[{index}:a:0]aresample=48000:async=1:first_pts=0,\
                     aformat=sample_fmts=fltp:channel_layouts=stereo,\
                     apad=whole_dur={length},atrim=duration={length},\
                     asetpts=PTS-STARTPTS[a{index}];"
                )
            } else {
                format!(
                    "anullsrc=r=48000:cl=stereo,atrim=duration={length},\
                     aformat=sample_fmts=fltp:channel_layouts=stereo[a{index}];"
                )
            };
        }
    }
    for index in 0..pieces.len() {
        graph += &format!("[v{index}]");
        if has_audio {
            graph += &format!("[a{index}]");
        }
    }
    graph += &format!("concat=n={}:v=1:a={}[v]", pieces.len(), u8::from(has_audio));
    if has_audio {
        graph += "[a]";
    }
    graph
}

/// The file being written. Unless it is published, it is deleted.
struct Partial(PathBuf);

impl Partial {
    fn create(folder: &Path) -> Result<Self, ExportError> {
        for number in 0..1000 {
            let path = folder.join(format!(".moment-{}-{number}.tmp", std::process::id()));
            match fs::File::create_new(&path) {
                Ok(_) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => break,
            }
        }
        Err(ExportError::CannotWrite)
    }

    /// Gives the file its final name, or the next free one: "name (2).mp4".
    fn publish(self, folder: &Path, name: &str) -> Result<PathBuf, ExportError> {
        for number in 1..10_000 {
            let path = folder.join(if number == 1 {
                format!("{name}.mp4")
            } else {
                format!("{name} ({number}).mp4")
            });
            // Unlike fs::rename, this fails if the name is taken.
            let moved = unsafe {
                MoveFileExW(
                    &HSTRING::from(self.0.as_os_str()),
                    &HSTRING::from(path.as_os_str()),
                    MOVE_FILE_FLAGS(0),
                )
            };
            match moved {
                Ok(()) => return Ok(path),
                Err(_) if path.exists() => {}
                Err(_) => break,
            }
        }
        Err(ExportError::CannotWrite)
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn verify(path: &Path, expected: Us) -> Result<(), ExportError> {
    let media = ffmpeg::probe(path).map_err(ExportError::Failed)?;
    if (media.duration - expected).abs() > SECOND / 2 {
        return Err(ExportError::Failed(format!(
            "it lasts {} instead of {expected}",
            media.duration
        )));
    }
    Ok(())
}

fn free_space(folder: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(folder.as_os_str()),
            Some(&raw mut free),
            None,
            None,
        )
    }
    .ok()?;
    Some(free)
}

/// Takes out what Windows does not allow in a file name.
pub fn clean_name(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c))
        .take(150)
        .collect();
    let name = name.trim().trim_end_matches('.').trim_end();
    let base = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let is_device = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.ends_with(|c: char| c.is_ascii_digit()));
    if name.is_empty() || is_device {
        "clip - moment".to_owned()
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Media;
    use std::{process::Command, sync::Arc};

    fn piece(seconds: i64, width: u32, height: u32, bit_rate: u64) -> Piece {
        Piece {
            media: Arc::new(Media {
                path: "a.mp4".into(),
                duration: seconds * SECOND,
                width,
                height,
                fps: 59.9,
                codec: "h264".into(),
                has_audio: true,
                bit_rate,
            }),
            start: 0,
            end: seconds * SECOND,
            kept: true,
            block: 0,
        }
    }

    const DISCORD: Profile = Profile::Discord { megabytes: 20 };

    #[test]
    fn longer_clips_get_a_smaller_picture() {
        let size = |seconds| {
            let plan = Plan::new(&[piece(seconds, 1920, 1080, 40_000_000)], DISCORD).unwrap();
            assert!(plan.estimated_bytes() < 20_000_000, "{plan:?}");
            (plan.height, plan.fps)
        };
        assert_eq!(size(10), (1080, 60));
        assert_eq!(size(30), (1080, 60));
        assert_eq!(size(60), (720, 60));
        assert_eq!(size(120), (540, 30));
        assert_eq!(size(600), (480, 30));
    }

    #[test]
    fn never_enlarges_nor_wastes_bits() {
        let plan = Plan::new(&[piece(10, 1280, 720, 5_000_000)], DISCORD).unwrap();
        assert_eq!((plan.width, plan.height), (1280, 720));
        assert!(plan.video_kbps <= 6_000);
        // An already light video keeps its size.
        let plan = Plan::new(&[piece(100, 1920, 1080, 1_000_000)], DISCORD).unwrap();
        assert_eq!(plan.height, 1080);
        let vertical = Plan::new(&[piece(60, 1080, 1920, 40_000_000)], DISCORD).unwrap();
        assert_eq!((vertical.width, vertical.height), (720, 1280));
    }

    #[test]
    fn discord_uses_less_than_the_limit_when_that_is_enough() {
        let plan = |seconds, fps, bit_rate| {
            let mut piece = piece(seconds, 1920, 1080, bit_rate);
            Arc::make_mut(&mut piece.media).fps = fps;
            Plan::new(&[piece], DISCORD).unwrap()
        };
        let short = plan(11, 59.9, 40_000_000);
        assert!(short.quality_kbps.is_some());
        assert_eq!(short.height, 1080);
        assert!((13_000_000..15_000_000).contains(&short.estimated_bytes()));
        let slow = plan(25, 29.9, 24_000_000);
        assert!(slow.quality_kbps.is_some());
        assert!((15_000_000..17_000_000).contains(&slow.estimated_bytes()));
        // This one needs all the room there is.
        let long = plan(30, 59.9, 40_000_000);
        assert_eq!(long.quality_kbps, None);
        assert!(long.estimated_bytes() > 18_000_000);
    }

    #[test]
    fn discord_never_weighs_more_than_original() {
        for (width, height) in [(3840, 2160), (1920, 1080), (1280, 720), (640, 360)] {
            for bit_rate in [1_000_000, 5_000_000, 12_000_000, 60_000_000] {
                for seconds in [2, 10, 30, 90] {
                    let pieces = [piece(seconds, width, height, bit_rate)];
                    let weight = |profile| Plan::new(&pieces, profile).unwrap().estimated_bytes();
                    assert!(
                        weight(DISCORD) <= weight(Profile::Original),
                        "{height}p, {bit_rate}, {seconds} s"
                    );
                }
            }
        }
    }

    #[test]
    fn a_heavy_scene_still_fits() {
        let folder = tempfile::tempdir().unwrap();
        // Noise needs far more than the limit, so the quality has to give in.
        let path = folder.path().join("noise.mp4");
        run(ffmpeg::command()
            .args(["-f", "lavfi", "-i", "testsrc2=s=640x360:r=60:d=3"])
            .args(["-vf", "noise=alls=35:allf=t,format=yuv420p"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "20"])
            .arg(&path));
        let media = Arc::new(ffmpeg::probe(&path).unwrap());
        let piece = Piece {
            start: 0,
            end: media.duration,
            media,
            kept: true,
            block: 0,
        };
        let pieces = std::slice::from_ref(&piece);
        let profile = Profile::Discord { megabytes: 1 };
        let plan = Plan::new(pieces, profile).unwrap();
        assert!(plan.quality_kbps.is_some());
        let output = folder.path().join("quality.mp4");
        let cancel = AtomicBool::new(false);
        let encoder = Encoder::best();
        encode(
            pieces,
            &plan,
            encoder,
            Rate::Quality,
            &output,
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert!(fs::metadata(output).unwrap().len() > 1_000_000);
        let result = export(pieces, profile, folder.path(), "fits", &cancel, |_| {}).unwrap();
        assert!(fs::metadata(result).unwrap().len() <= 1_000_000);
    }

    #[test]
    fn names_are_valid_in_windows() {
        assert_eq!(clean_name(r#" a<b>:c/d\e|f?g*"h". "#), "abcdefgh");
        assert_eq!(clean_name("???"), "clip - moment");
        assert_eq!(clean_name("con.mp4"), "clip - moment");
        assert_eq!(
            clean_name("clipzy 2026.12.28 - moment"),
            "clipzy 2026.12.28 - moment"
        );
    }

    /// A video where the picture and the sound change every second, so a wrong
    /// cut shows: second N has brightness 16 + N * 20 and a tone of (N + 1) * 300 Hz.
    fn sample(folder: &Path, name: &str, size: &str, rate: u32, audio: bool) -> Piece {
        let path = folder.join(name);
        let mut command = ffmpeg::command();
        command.args(["-f", "lavfi", "-i"]).arg(format!(
            "color=black:s={size}:r={rate}:d=8,format=yuv420p,geq=lum='16+20*floor(T)':cb=128:cr=128"
        ));
        if audio {
            command.args([
                "-f",
                "lavfi",
                "-i",
                "aevalsrc='0.3*sin(2*PI*300*(floor(t)+1)*t)':s=44100:d=8",
            ]);
        }
        let status = command
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "12",
                "-g",
                "250",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let media = Arc::new(ffmpeg::probe(&path).unwrap());
        Piece {
            start: 0,
            end: media.duration,
            media,
            kept: true,
            block: 0,
        }
    }

    fn part(piece: &Piece, start: f64, end: f64) -> Piece {
        Piece {
            start: (start * SECOND as f64) as Us,
            end: (end * SECOND as f64) as Us,
            ..piece.clone()
        }
    }

    fn run(command: &mut Command) -> Vec<u8> {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    /// Average brightness of each image, as the second of the sample it shows.
    fn shown_seconds(path: &Path) -> Vec<i32> {
        run(ffmpeg::command()
            .arg("-i")
            .arg(path)
            // The middle of the picture, away from the bars of smaller videos.
            .args([
                "-vf",
                "crop=iw/4:ih/4,scale=1:1:flags=area,format=yuv420p,extractplanes=y",
            ])
            .args(["-f", "rawvideo", "-"]))
        .iter()
        .map(|level| ((f32::from(*level) - 16.0) / 20.0).round() as i32)
        .collect()
    }

    fn tone_at(path: &Path, second: f64) -> f64 {
        let sound = run(ffmpeg::command()
            .args(["-ss", &second.to_string(), "-t", "0.2", "-i"])
            .arg(path)
            .args(["-ac", "1", "-ar", "48000", "-f", "s16le", "-"]));
        let samples: Vec<i16> = sound
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| i16::from_le_bytes(*bytes))
            .collect();
        let rises = samples
            .windows(2)
            .filter(|pair| pair[0] < 0 && pair[1] >= 0)
            .count();
        rises as f64 / (samples.len() as f64 / 48_000.0)
    }

    #[test]
    fn joins_exact_parts_of_different_videos_in_order() {
        let folder = tempfile::tempdir().unwrap();
        let (big, small, silent) = thread::scope(|scope| {
            let big = scope.spawn(|| sample(folder.path(), "big.mp4", "640x360", 60, true));
            let small = scope.spawn(|| sample(folder.path(), "small.mp4", "320x240", 30, true));
            let silent =
                scope.spawn(|| sample(folder.path(), "ñ silent.mkv", "640x360", 60, false));
            (
                big.join().unwrap(),
                small.join().unwrap(),
                silent.join().unwrap(),
            )
        });
        let before = fs::read(&big.media.path).unwrap();
        let pieces = [
            part(&big, 5.0, 7.0),
            part(&small, 1.0, 2.0),
            part(&silent, 3.0, 4.0),
            part(&big, 0.5, 2.5),
        ];
        let calls = AtomicBool::new(false);
        let path = export(
            &pieces,
            DISCORD,
            folder.path(),
            "union",
            &AtomicBool::new(false),
            |_| calls.store(true, Ordering::Relaxed),
        )
        .unwrap();
        assert!(calls.load(Ordering::Relaxed));

        // Not every PC has a graphics card that encodes.
        let by_processor = folder.path().join("processor.mp4");
        let plan = Plan::new(&pieces, DISCORD).unwrap();
        let rate = Rate::Kbps(plan.video_kbps);
        let cancel = AtomicBool::new(false);
        encode(
            &pieces,
            &plan,
            Encoder::Cpu,
            rate,
            &by_processor,
            &cancel,
            &|_| {},
        )
        .unwrap();

        let mut expected = Vec::new();
        for (second, images) in [
            (5, 60),
            (6, 60),
            (1, 60),
            (3, 60),
            (0, 30),
            (1, 60),
            (2, 30),
        ] {
            expected.extend(std::iter::repeat_n(second, images));
        }
        for path in [&path, &by_processor] {
            let shown = shown_seconds(path);
            assert_eq!(shown.len(), 360);
            let wrong: Vec<usize> = (0..360).filter(|i| shown[*i] != expected[*i]).collect();
            assert!(
                wrong.is_empty(),
                "{}: wrong images {wrong:?}",
                path.display()
            );
        }

        for (second, tone) in [
            (0.4, 1800.0),
            (1.4, 2100.0),
            (2.4, 600.0),
            (3.4, 0.0),
            (5.0, 600.0),
        ] {
            let heard = tone_at(&path, second);
            assert!((heard - tone).abs() < 30.0, "{heard} Hz at {second}");
        }
        assert_eq!(fs::read(&big.media.path).unwrap(), before);
    }

    #[test]
    fn keeps_existing_files_and_cleans_up_when_cancelled() {
        let folder = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let piece = sample(source.path(), "a.mp4", "320x240", 30, true);
        fs::write(folder.path().join("clip.mp4"), b"mine").unwrap();
        let go = |cancel: bool| {
            export(
                std::slice::from_ref(&piece),
                Profile::Original,
                folder.path(),
                "clip",
                &AtomicBool::new(cancel),
                |_| {},
            )
        };
        assert_eq!(go(true), Err(ExportError::Cancelled));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        assert_eq!(go(false).unwrap(), folder.path().join("clip (2).mp4"));
        assert_eq!(fs::read(folder.path().join("clip.mp4")).unwrap(), b"mine");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_missing_source_is_an_error_without_leftovers() {
        let folder = tempfile::tempdir().unwrap();
        let mut piece = piece(5, 640, 360, 5_000_000);
        Arc::make_mut(&mut piece.media).path = folder.path().join("gone.mp4");
        let result = export(
            &[piece],
            DISCORD,
            folder.path(),
            "x",
            &AtomicBool::new(false),
            |_| {},
        );
        assert!(matches!(result, Err(ExportError::Failed(_))));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    /// How close the weight shown before is to the real one, for a few lengths.
    #[test]
    #[ignore = "needs a real clip"]
    fn a_real_clip_weighs_about_what_it_says() {
        let path = PathBuf::from(std::env::var_os("MOMENT_TEST_CLIP").unwrap());
        let media = Arc::new(ffmpeg::probe(&path).unwrap());
        let folder = tempfile::tempdir().unwrap();
        for (seconds, profile) in [
            (5, DISCORD),
            (11, DISCORD),
            (14, DISCORD),
            (25, DISCORD),
            (11, Profile::Original),
        ] {
            let pieces = [Piece {
                start: 4 * SECOND,
                end: (4 + seconds) * SECOND,
                media: media.clone(),
                kept: true,
                block: 0,
            }];
            let plan = Plan::new(&pieces, profile).unwrap();
            let started = std::time::Instant::now();
            let cancel = AtomicBool::new(false);
            let result = export(&pieces, profile, folder.path(), "x", &cancel, |_| {}).unwrap();
            println!(
                "{seconds} s, {profile:?}: {} bytes, estimated {}, by quality {}, {:.1} s",
                fs::metadata(result).unwrap().len(),
                plan.estimated_bytes(),
                plan.quality_kbps.is_some(),
                started.elapsed().as_secs_f32()
            );
        }
    }

    /// Set MOMENT_TEST_CLIP to a real clip. It is only read.
    #[test]
    #[ignore = "needs a real clip"]
    fn a_real_clip_fits_with_every_encoder() {
        let path = PathBuf::from(std::env::var_os("MOMENT_TEST_CLIP").unwrap());
        let media = Arc::new(ffmpeg::probe(&path).unwrap());
        let folder = tempfile::tempdir().unwrap();
        let all = Piece {
            start: 0,
            end: media.duration,
            media,
            kept: true,
            block: 0,
        };
        for megabytes in [20, 10] {
            let profile = Profile::Discord { megabytes };
            let started = std::time::Instant::now();
            let result = export(
                std::slice::from_ref(&all),
                profile,
                folder.path(),
                "real",
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
            let size = fs::metadata(&result).unwrap().len();
            println!(
                "{:?} {megabytes} MB: {size} bytes in {:.1} s, {:?}",
                Encoder::best(),
                started.elapsed().as_secs_f32(),
                Plan::new(std::slice::from_ref(&all), profile)
            );
            assert!(size <= u64::from(megabytes) * 1_000_000);
        }
        let short = [part(&all, 3.0, 9.0)];
        let plan = Plan::new(&short, DISCORD).unwrap();
        let output = folder.path().join("cpu.mp4");
        encode(
            &short,
            &plan,
            Encoder::Cpu,
            Rate::Kbps(plan.video_kbps),
            &output,
            &AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
        let size = fs::metadata(&output).unwrap().len();
        println!(
            "processor: {size} bytes, estimated {}",
            plan.estimated_bytes()
        );
    }
}
