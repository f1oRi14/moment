//! Shows the preview: still images while the user looks for a moment, and video
//! with sound while it plays. Playback skips the removed pieces, as the export does.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient,
        IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
    },
    System::Com::{CLSCTX_ALL, CoCreateInstance},
};

use crate::{
    project::{Media, Piece, Place, SECOND, Us},
    reader::{self, Graphics, Image, SOUND_RATE, SoundReader, VideoReader},
};

/// Images decoded ahead of time.
const QUEUE: usize = 10;
/// Playback starts once this many are ready.
const READY: usize = 4;
const OPEN_READERS: usize = 3;

pub enum Command {
    /// Shows the image at a place.
    Show(Place),
    /// Moves one image forward or back.
    Step {
        from: Place,
        forward: bool,
    },
    Play(Place),
    Pause,
}

pub enum Event {
    Frame {
        place: Place,
        image: Image,
    },
    /// Playback reached the end.
    Ended,
    Unreadable,
}

/// `turn` goes up with every order, so answers to older ones can be ignored.
struct Order {
    turn: u64,
    pieces: Arc<Vec<Piece>>,
    command: Command,
}

/// How loud the preview is, from 0 to 1. It can change while it plays.
struct Volume(AtomicU32);

impl Volume {
    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

pub struct Player {
    orders: Sender<Order>,
    turn: u64,
    volume: Arc<Volume>,
}

impl Player {
    pub fn new(notify: impl Fn(u64, Event) + Send + 'static) -> Self {
        let (orders, receiver) = mpsc::channel();
        let volume = Arc::new(Volume(AtomicU32::new(1.0_f32.to_bits())));
        thread::Builder::new()
            .name("moment-player".into())
            .spawn({
                let volume = volume.clone();
                move || Worker::new(receiver, notify, volume).run()
            })
            .expect("Windows can start a thread");
        Self {
            orders,
            turn: 0,
            volume,
        }
    }

    /// Only for listening here: the videos and the exports stay as they are.
    pub fn set_volume(&self, volume: f32) {
        let bits = volume.clamp(0.0, 1.0).to_bits();
        self.volume.0.store(bits, Ordering::Relaxed);
    }

    pub fn send(&mut self, pieces: Arc<Vec<Piece>>, command: Command) {
        self.turn += 1;
        let _ = self.orders.send(Order {
            turn: self.turn,
            pieces,
            command,
        });
    }

    pub fn turn(&self) -> u64 {
        self.turn
    }
}

struct Worker<N> {
    orders: Receiver<Order>,
    notify: N,
    volume: Arc<Volume>,
    graphics: Graphics,
    /// Readers for still images, the last used at the end.
    readers: Vec<(PathBuf, VideoReader)>,
}

impl<N: Fn(u64, Event)> Worker<N> {
    fn new(orders: Receiver<Order>, notify: N, volume: Arc<Volume>) -> Self {
        reader::start_thread();
        Self {
            orders,
            notify,
            volume,
            graphics: Graphics::new(),
            readers: Vec::new(),
        }
    }

    fn run(mut self) {
        let mut waiting = None;
        while let Some(mut order) = waiting.take().or_else(|| self.orders.recv().ok()) {
            // Dragging sends places faster than they can be shown: only the last counts.
            while matches!(order.command, Command::Show(_)) {
                match self.orders.try_recv() {
                    Ok(newer) => order = newer,
                    Err(_) => break,
                }
            }
            let Order {
                turn,
                pieces,
                command,
            } = order;
            match command {
                Command::Show(place) => self.show(turn, &pieces, place),
                Command::Step { from, forward } => self.step(turn, &pieces, from, forward),
                Command::Play(place) => waiting = self.play(turn, &pieces, place),
                Command::Pause => {}
            }
        }
    }

    fn reader(&mut self, media: &Media) -> Option<&mut VideoReader> {
        let index = self
            .readers
            .iter()
            .position(|(path, _)| *path == media.path);
        let entry = match index {
            Some(index) => self.readers.remove(index),
            None => {
                let reader = VideoReader::open(media, &self.graphics).ok()?;
                if self.readers.len() == OPEN_READERS {
                    self.readers.remove(0);
                }
                (media.path.clone(), reader)
            }
        };
        self.readers.push(entry);
        self.readers.last_mut().map(|(_, reader)| reader)
    }

    fn show(&mut self, turn: u64, pieces: &[Piece], place: Place) {
        let Some(piece) = pieces.get(place.piece) else {
            return;
        };
        let image = self.reader(&piece.media).and_then(|reader| {
            reader.go_to(place.time).ok()?;
            reader.image().ok()
        });
        match image {
            Some(image) => (self.notify)(turn, Event::Frame { place, image }),
            None => {
                self.readers.pop();
                (self.notify)(turn, Event::Unreadable);
            }
        }
    }

    fn step(&mut self, turn: u64, pieces: &[Piece], from: Place, forward: bool) {
        let Some(piece) = pieces.get(from.piece) else {
            return;
        };
        let Some(reader) = self.reader(&piece.media) else {
            return;
        };
        let Ok(Some(shown)) = reader.go_to(from.time) else {
            return;
        };
        let target = if forward {
            reader.advance().ok().flatten()
        } else if shown > 0 {
            reader.go_to(shown - 1).ok().flatten()
        } else {
            None
        };
        let inside = target.filter(|time| (piece.start..piece.end).contains(time));
        let place = match inside {
            Some(time) => Place {
                piece: from.piece,
                time,
            },
            // The image before the first whole one starts before the piece does.
            None if !forward && from.time > piece.start => Place {
                piece: from.piece,
                time: piece.start,
            },
            None if forward && from.piece + 1 < pieces.len() => Place {
                piece: from.piece + 1,
                time: pieces[from.piece + 1].start,
            },
            None if !forward && from.piece > 0 => Place {
                piece: from.piece - 1,
                time: pieces[from.piece - 1].end - 1,
            },
            None => from,
        };
        self.show(turn, pieces, place);
    }

    /// Plays until the end or the next order, which it returns.
    fn play(&mut self, turn: u64, pieces: &[Piece], from: Place) -> Option<Order> {
        let parts = parts_from(pieces, from);
        let Some(last) = parts.last() else {
            (self.notify)(turn, Event::Ended);
            return None;
        };
        let total = last.at + last.end - last.start;
        let stop = Stop(Arc::new(AtomicBool::new(false)));
        let clock = Arc::new(Clock::default());
        let (sender, frames) = mpsc::sync_channel(QUEUE);
        let (go, wait) = mpsc::channel();

        thread::spawn({
            let (parts, graphics) = (parts.clone(), self.graphics.clone());
            let stop = stop.0.clone();
            move || {
                let graphics = graphics;
                decode(&parts, &graphics, &sender, &stop);
            }
        });
        thread::spawn({
            let (clock, stop) = (clock.clone(), stop.0.clone());
            let volume = self.volume.clone();
            move || {
                if wait.recv().is_ok() {
                    sound(&parts, &volume, &clock, &stop);
                }
            }
        });

        let mut queue: VecDeque<Frame> = VecDeque::new();
        let mut decoding = true;
        let mut started = false;
        loop {
            while decoding && queue.len() < READY {
                match frames.try_recv() {
                    Ok(frame) => queue.push_back(frame),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => decoding = false,
                }
            }
            if !started && (queue.len() >= READY || !decoding) {
                if queue.is_empty() {
                    (self.notify)(turn, Event::Unreadable);
                    return None;
                }
                started = true;
                let _ = go.send(());
            }

            let now = clock.now();
            if let Some(now) = now {
                let mut due = None;
                while queue.front().is_some_and(|frame| frame.at <= now) {
                    due = queue.pop_front();
                }
                if let Some(Frame { place, image, .. }) = due {
                    (self.notify)(turn, Event::Frame { place, image });
                    continue;
                }
                if now >= total && queue.is_empty() && !decoding {
                    (self.notify)(turn, Event::Ended);
                    return None;
                }
            }
            let until_next = match (now, queue.front()) {
                (Some(now), Some(frame)) => Duration::from_micros((frame.at - now).max(0) as u64),
                _ => Duration::from_millis(4),
            };
            // Not recv_timeout: it can wake up 15 ms late, which skips images.
            thread::sleep(until_next.clamp(Duration::from_micros(500), Duration::from_millis(4)));
            match self.orders.try_recv() {
                Ok(order) => return Some(order),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => return None,
            }
        }
    }
}

/// Stops the playback threads however `play` ends.
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A stretch to play. `at` is when it starts, counted from the start of playback.
#[derive(Clone)]
struct Part {
    piece: usize,
    media: Arc<Media>,
    start: Us,
    end: Us,
    at: Us,
}

/// What is left to play. From a removed piece it goes on to the next kept one.
fn parts_from(pieces: &[Piece], from: Place) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut at = 0;
    for (index, piece) in pieces.iter().enumerate().skip(from.piece) {
        if !piece.kept {
            continue;
        }
        let start = if index == from.piece {
            from.time.clamp(piece.start, piece.end)
        } else {
            piece.start
        };
        if start < piece.end {
            parts.push(Part {
                piece: index,
                media: piece.media.clone(),
                start,
                end: piece.end,
                at,
            });
            at += piece.end - start;
        }
    }
    parts
}

struct Frame {
    at: Us,
    place: Place,
    image: Image,
}

fn decode(parts: &[Part], graphics: &Graphics, frames: &SyncSender<Frame>, stop: &AtomicBool) {
    reader::start_thread();
    // Opening a file can take longer than the images in the queue last, so it is
    // done apart, while the part before it plays.
    let prepare = |part: &Part| {
        let (part, graphics) = (part.clone(), graphics.clone());
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let graphics = graphics;
            reader::start_thread();
            let reader = VideoReader::open(&part.media, &graphics).and_then(|mut reader| {
                reader.go_to(part.start)?;
                Ok(reader)
            });
            let _ = sender.send(reader);
        });
        receiver
    };
    let mut upcoming = parts.first().map(prepare);
    for (index, part) in parts.iter().enumerate() {
        let ready = upcoming.take().and_then(|reader| reader.recv().ok());
        upcoming = parts.get(index + 1).map(prepare);
        let Some(Ok(mut reader)) = ready else {
            continue;
        };
        let mut time = part.start;
        while time < part.end {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let Ok(image) = reader.image() else { break };
            let frame = Frame {
                at: part.at + time - part.start,
                place: Place {
                    piece: part.piece,
                    time,
                },
                image,
            };
            if frames.send(frame).is_err() {
                return;
            }
            match reader.advance() {
                Ok(Some(next)) => time = next.max(time + 1),
                _ => break,
            }
        }
    }
}

/// Time since playback started, as heard.
#[derive(Default)]
struct Clock(Mutex<Option<(Instant, Us)>>);

impl Clock {
    fn set(&self, time: Us) {
        *self.0.lock().unwrap() = Some((Instant::now(), time));
    }

    fn now(&self) -> Option<Us> {
        let (when, time) = (*self.0.lock().unwrap())?;
        Some(time + when.elapsed().as_micros() as Us)
    }
}

/// Plays the sound and drives the clock. Without a sound device, or if it goes
/// away, the clock runs by itself and the video goes on in silence.
fn sound(parts: &[Part], volume: &Volume, clock: &Clock, stop: &AtomicBool) {
    reader::start_thread();
    if play_sound(parts, volume, clock, stop).is_err() && clock.now().is_none() {
        clock.set(0);
    }
}

fn play_sound(
    parts: &[Part],
    volume: &Volume,
    clock: &Clock,
    stop: &AtomicBool,
) -> windows::core::Result<()> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: 2,
            nSamplesPerSec: SOUND_RATE,
            nAvgBytesPerSec: SOUND_RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            1_200_000, // 120 ms
            0,
            &raw const format,
            None,
        )?;
        let size = client.GetBufferSize()?;
        let output: IAudioRenderClient = client.GetService()?;
        let mut mix = Mix::new(parts);
        let mut gain = gain_of(volume.get());
        let mut written: u64 = 0;
        let mut playing = false;
        while !stop.load(Ordering::Relaxed) {
            let queued = client.GetCurrentPadding()?;
            if playing {
                clock
                    .set(((written - u64::from(queued)) * 1_000_000 / u64::from(SOUND_RATE)) as Us);
            }
            if mix.finished() && queued == 0 {
                break;
            }
            let room = size - queued;
            if room > 0 && !mix.finished() {
                let data = output.GetBuffer(room)?;
                let samples =
                    std::slice::from_raw_parts_mut(data.cast::<[f32; 2]>(), room as usize);
                let count = mix.fill(samples) as u32;
                let target = gain_of(volume.get());
                apply_gain(&mut samples[..count as usize], gain, target);
                gain = target;
                output.ReleaseBuffer(count, 0)?;
                written += u64::from(count);
            }
            if !playing {
                client.Start()?;
                playing = true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let _ = client.Stop();
        Ok(())
    }
}

/// The ear hears half the volume well below half the wave.
fn gain_of(volume: f32) -> f32 {
    volume * volume
}

/// Goes little by little from one gain to the other: a jump would click.
fn apply_gain(samples: &mut [[f32; 2]], from: f32, to: f32) {
    if from == 1.0 && to == 1.0 {
        return;
    }
    let count = samples.len() as f32;
    for (index, sample) in samples.iter_mut().enumerate() {
        let gain = from + (to - from) * (index + 1) as f32 / count;
        *sample = sample.map(|side| side * gain);
    }
}

/// The sound of all the parts in a row. Each one lasts exactly what its images do.
struct Mix<'a> {
    parts: &'a [Part],
    index: usize,
    reader: Option<SoundReader>,
    position: u64,
}

impl<'a> Mix<'a> {
    fn new(parts: &'a [Part]) -> Self {
        let mut mix = Self {
            parts,
            index: 0,
            reader: None,
            position: 0,
        };
        mix.open();
        mix
    }

    fn finished(&self) -> bool {
        self.index >= self.parts.len()
    }

    fn open(&mut self) {
        self.reader = self
            .parts
            .get(self.index)
            .filter(|part| part.media.has_audio)
            .and_then(|part| SoundReader::open(&part.media.path, part.start).ok());
    }

    fn fill(&mut self, output: &mut [[f32; 2]]) -> usize {
        let mut done = 0;
        while done < output.len() && !self.finished() {
            let part = &self.parts[self.index];
            let end =
                (part.at + part.end - part.start) as u64 * u64::from(SOUND_RATE) / SECOND as u64;
            let count = (end.saturating_sub(self.position) as usize).min(output.len() - done);
            let slice = &mut output[done..done + count];
            match &mut self.reader {
                Some(reader) => reader.fill(slice),
                None => slice.fill([0.0; 2]),
            }
            done += count;
            self.position += count as u64;
            if self.position >= end {
                self.index += 1;
                self.open();
            }
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg;
    use std::path::Path;

    /// Second N has brightness 16 + N * 20 and a tone of (N + 1) * 300 Hz.
    fn sample(folder: &Path, name: &str) -> Arc<Media> {
        let path = folder.join(name);
        let status = ffmpeg::command()
            .args(["-f", "lavfi", "-i"])
            .arg("color=black:s=640x360:r=60:d=8,format=yuv420p,geq=lum='16+20*floor(T)':cb=128:cr=128")
            .args(["-f", "lavfi", "-i"])
            .arg("aevalsrc='0.01*sin(2*PI*300*(floor(t)+1)*t)':s=44100:d=8")
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "12", "-g", "250"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Arc::new(ffmpeg::probe(&path).unwrap())
    }

    fn piece(media: &Arc<Media>, start: f64, end: f64, kept: bool) -> Piece {
        Piece {
            media: media.clone(),
            start: (start * SECOND as f64) as Us,
            end: (end * SECOND as f64) as Us,
            kept,
            block: 0,
        }
    }

    fn second_shown(image: &Image) -> i32 {
        let pixel = image.as_slice()[image.as_slice().len() / 2 + image.width() as usize / 2];
        // The file has limited range, the screen has full range.
        (f32::from(pixel.g) * 219.0 / 255.0 / 20.0).round() as i32
    }

    #[test]
    fn stills_and_steps_land_on_the_exact_image() {
        reader::start_thread();
        let folder = tempfile::tempdir().unwrap();
        let media = sample(folder.path(), "a.mp4");
        let (sender, events) = mpsc::channel();
        let mut player = Player::new(move |turn, event| {
            let _ = sender.send((turn, event));
        });
        let pieces = Arc::new(vec![
            piece(&media, 0.0, 3.0, true),
            piece(&media, 5.0, 8.0, true),
        ]);
        let mut ask = |command| {
            player.send(pieces.clone(), command);
            match events.recv_timeout(Duration::from_secs(10)).unwrap() {
                (turn, Event::Frame { place, image }) => {
                    assert_eq!(turn, player.turn());
                    (place, second_shown(&image))
                }
                _ => panic!("no image"),
            }
        };
        let at = |piece, time| Place { piece, time };
        for time in [0, 1_500_000, 2_999_000, 500_000, 1_000_000, 999_000] {
            let (place, second) = ask(Command::Show(at(0, time)));
            assert_eq!(place.time, time);
            assert_eq!(i64::from(second), time / SECOND, "at {time}");
        }
        // Across a cut, in both directions.
        let last = Command::Step {
            from: at(0, 2_990_000),
            forward: true,
        };
        assert_eq!(ask(last), (at(1, 5 * SECOND), 5));
        let back = Command::Step {
            from: at(1, 5 * SECOND),
            forward: false,
        };
        let (place, second) = ask(back);
        assert_eq!((place.piece, second), (0, 2));
        let (place, second) = ask(Command::Step {
            from: at(0, SECOND),
            forward: false,
        });
        assert_eq!(second, 0);
        assert!((place.time - 983_333).abs() < 1_000, "{place:?}");
    }

    #[test]
    fn plays_in_time_and_skips_removed_pieces() {
        let folder = tempfile::tempdir().unwrap();
        let media = sample(folder.path(), "a.mp4");
        let (sender, events) = mpsc::channel();
        let mut player = Player::new(move |_, event| {
            let _ = sender.send((Instant::now(), event));
        });
        let pieces = Arc::new(vec![
            piece(&media, 0.0, 1.0, false),
            piece(&media, 1.0, 2.0, true),
            piece(&media, 2.0, 5.0, false),
            piece(&media, 5.0, 6.0, true),
        ]);
        player.send(pieces, Command::Play(Place { piece: 0, time: 0 }));
        let mut shown = Vec::new();
        loop {
            match events.recv_timeout(Duration::from_secs(10)).unwrap() {
                (when, Event::Frame { place, image }) => {
                    let played = if place.piece == 1 {
                        place.time - SECOND
                    } else {
                        SECOND + place.time - 5 * SECOND
                    };
                    assert_eq!(second_shown(&image) as i64, place.time / SECOND);
                    shown.push((when, played));
                }
                (_, Event::Ended) => break,
                (_, Event::Unreadable) => panic!("unreadable"),
            }
        }
        // A busy PC can miss a few images, but not fall behind.
        assert!(shown.len() >= 115, "{} of 120 images", shown.len());
        let (first, start) = shown[0];
        let (last, end) = shown[shown.len() - 1];
        let real = (last - first).as_micros() as Us;
        assert!((real - (end - start)).abs() < 80_000, "{real} µs");
        let longest = shown
            .windows(2)
            .map(|pair| (pair[1].0 - pair[0].0).as_millis())
            .max();
        println!("{} images, longest wait {longest:?} ms", shown.len());
    }

    #[test]
    fn sound_starts_where_the_piece_does() {
        reader::start_thread();
        let folder = tempfile::tempdir().unwrap();
        let media = sample(folder.path(), "a.mp4");
        let pieces = [piece(&media, 4.0, 5.0, true), piece(&media, 1.0, 2.0, true)];
        let parts = parts_from(&pieces, Place { piece: 0, time: 0 });
        let mut mix = Mix::new(&parts);
        let mut samples = vec![[0.0; 2]; 200_000];
        assert_eq!(mix.fill(&mut samples), 96_000);
        for (from, tone) in [(2_400, 1500), (40_000, 1500), (50_400, 600), (88_000, 600)] {
            let part = &samples[from..from + 4_800];
            let rises = part
                .windows(2)
                .filter(|pair| pair[0][0] < 0.0 && pair[1][0] >= 0.0)
                .count() as i32;
            assert!((rises * 10 - tone).abs() <= 20, "{} Hz", rises * 10);
        }
    }

    #[test]
    fn volume_changes_little_by_little() {
        let mut samples = vec![[0.5, -0.5]; 100];
        apply_gain(&mut samples, 1.0, 1.0);
        assert_eq!(samples, vec![[0.5, -0.5]; 100]);
        apply_gain(&mut samples, 1.0, gain_of(0.0));
        assert!(samples.windows(2).all(|pair| {
            let step = pair[0][0] - pair[1][0];
            step > 0.0 && step < 0.01 && pair[0][1] == -pair[0][0]
        }));
        assert_eq!(samples[99], [0.0, 0.0]);
    }

    /// Set MOMENT_TEST_CLIP to a real clip. It is only read.
    #[test]
    #[ignore = "needs a real clip"]
    fn a_real_clip_is_quick_to_browse() {
        reader::start_thread();
        let path = PathBuf::from(std::env::var_os("MOMENT_TEST_CLIP").unwrap());
        let media = ffmpeg::probe(&path).unwrap();
        let started = Instant::now();
        let mut reader = VideoReader::open(&media, &Graphics::new()).unwrap();
        println!("open {:?}", started.elapsed());
        for time in [20.0, 5.0, 5.5, 12.3, 12.2, 29.0] {
            let started = Instant::now();
            let found = reader.go_to((time * SECOND as f64) as Us).unwrap();
            let decoded = started.elapsed();
            let image = reader.image().unwrap();
            println!(
                "go to {time}: {found:?} {decoded:?}, image {}x{} {:?}",
                image.width(),
                image.height(),
                started.elapsed() - decoded
            );
        }
        let started = Instant::now();
        reader.go_to(0).unwrap();
        for _ in 0..240 {
            reader.advance().unwrap();
            reader.image().unwrap();
        }
        println!("240 images in {:?}", started.elapsed());
    }
}
