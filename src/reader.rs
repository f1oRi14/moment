//! Reads images and sound from video files with Media Foundation, the decoder
//! that comes with Windows. The graphics card does the work when it can.

use std::{collections::VecDeque, path::Path};

use slint::{Rgba8Pixel, SharedPixelBuffer};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11Multithread,
            },
        },
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, StructuredStorage::PROPVARIANT},
    },
    core::{GUID, HSTRING, Interface, Result},
};

use crate::project::{Media, SECOND, Us};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// Decoding forward this far is faster than looking for a key image again.
const NEAR: Us = SECOND;

/// Largest preview image. Bigger videos are reduced by the graphics card.
const PREVIEW_WIDTH: f64 = 1600.0;
const PREVIEW_HEIGHT: f64 = 900.0;

/// Call it at the start of every thread that reads or plays media.
pub fn start_thread() {
    unsafe {
        // Both can be repeated. They stay on until the program ends.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    }
}

/// The graphics card, shared by all the readers.
#[derive(Clone)]
pub struct Graphics(Option<IMFDXGIDeviceManager>);

// The device is protected for use from several threads, and so is its manager.
unsafe impl Send for Graphics {}

impl Graphics {
    pub fn new() -> Self {
        Self(Self::open().ok())
    }

    fn open() -> Result<IMFDXGIDeviceManager> {
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                None,
            )?;
            let device = device.expect("a successful call returns a device");
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.expect("a successful call returns it");
            manager.ResetDevice(&device, token)?;
            Ok(manager)
        }
    }
}

fn media_type(major: &GUID, subtype: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        Ok(kind)
    }
}

fn open(path: &Path, stream: u32, attributes: Option<&IMFAttributes>) -> Result<IMFSourceReader> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), attributes)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(stream, true)?;
        Ok(reader)
    }
}

fn seek(reader: &IMFSourceReader, time: Us) -> Result<()> {
    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time.max(0) * 10)) }
}

fn read(reader: &IMFSourceReader, stream: u32) -> Result<Option<(Us, IMFSample)>> {
    loop {
        let (mut flags, mut time, mut sample) = (0, 0, None);
        unsafe {
            reader.ReadSample(
                stream,
                0,
                None,
                Some(&raw mut flags),
                Some(&raw mut time),
                Some(&raw mut sample),
            )?;
        }
        if let Some(sample) = sample {
            // Rounded: cutting 5.9999999 would put an image before a cut at 6.
            return Ok(Some(((time + 5) / 10, sample)));
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(None);
        }
    }
}

pub type Image = SharedPixelBuffer<Rgba8Pixel>;

pub struct VideoReader {
    reader: IMFSourceReader,
    width: u32,
    height: u32,
    /// The image being shown and the one after it.
    current: Option<(Us, IMFSample)>,
    next: Option<(Us, IMFSample)>,
}

// Media Foundation readers can move between threads that share the MTA, and all
// the ones here do (see `start_thread`).
unsafe impl Send for VideoReader {}

impl VideoReader {
    pub fn open(media: &Media, graphics: &Graphics) -> Result<Self> {
        match Self::open_with(media, graphics) {
            Err(_) if graphics.0.is_some() => Self::open_with(media, &Graphics(None)),
            result => result,
        }
    }

    fn open_with(media: &Media, graphics: &Graphics) -> Result<Self> {
        let (width, height) = preview_size(media.width, media.height);
        unsafe {
            let mut attributes = None;
            MFCreateAttributes(&raw mut attributes, 3)?;
            let attributes: IMFAttributes = attributes.expect("a successful call returns it");
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            if let Some(manager) = &graphics.0 {
                attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, manager)?;
                attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            }
            let reader = open(&media.path, VIDEO, Some(&attributes))?;
            let kind = media_type(&MFMediaType_Video, &MFVideoFormat_ARGB32)?;
            kind.SetUINT64(
                &MF_MT_FRAME_SIZE,
                u64::from(width) << 32 | u64::from(height),
            )?;
            reader.SetCurrentMediaType(VIDEO, None, &kind)?;
            let size = reader
                .GetCurrentMediaType(VIDEO)?
                .GetUINT64(&MF_MT_FRAME_SIZE)?;
            let mut video = Self {
                reader,
                width: (size >> 32) as u32,
                height: size as u32,
                current: None,
                next: None,
            };
            // Some formats are only refused when the first image is decoded.
            video.next = read(&video.reader, VIDEO)?;
            if video.next.is_none() {
                return Err(MF_E_END_OF_STREAM.into());
            }
            Ok(video)
        }
    }

    /// Goes to the image that is on screen at this time and returns its own time.
    pub fn go_to(&mut self, time: Us) -> Result<Option<Us>> {
        let near = self
            .current
            .as_ref()
            .is_some_and(|(at, _)| (0..NEAR).contains(&(time - at)));
        if !near {
            seek(&self.reader, time)?;
            self.current = None;
            self.next = read(&self.reader, VIDEO)?;
        }
        while self.current.is_none() || self.next.as_ref().is_some_and(|(at, _)| *at <= time) {
            if self.advance()?.is_none() {
                break;
            }
        }
        Ok(self.time())
    }

    /// Moves to the next image. At the end it returns nothing and stays there.
    pub fn advance(&mut self) -> Result<Option<Us>> {
        let Some(next) = self.next.take() else {
            return Ok(None);
        };
        self.current = Some(next);
        self.next = read(&self.reader, VIDEO)?;
        Ok(self.time())
    }

    fn time(&self) -> Option<Us> {
        self.current.as_ref().map(|(time, _)| *time)
    }

    pub fn image(&self) -> Result<Image> {
        let mut image = Image::new(self.width, self.height);
        let Some((_, sample)) = &self.current else {
            return Ok(image);
        };
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&raw mut data, None, Some(&raw mut length))?;
            let bytes = std::slice::from_raw_parts(data, length as usize);
            let stride = length as usize / self.height as usize;
            let row_bytes = self.width as usize * 4;
            if stride >= row_bytes {
                let rows = bytes.chunks_exact(stride);
                let output = image.make_mut_slice().chunks_exact_mut(self.width as usize);
                for (from, to) in rows.zip(output) {
                    for (from, to) in from.as_chunks::<4>().0.iter().zip(to) {
                        *to = Rgba8Pixel::new(from[2], from[1], from[0], 255);
                    }
                }
            }
            buffer.Unlock()?;
        }
        Ok(image)
    }
}

fn preview_size(width: u32, height: u32) -> (u32, u32) {
    let (width, height) = (f64::from(width), f64::from(height));
    let scale = (PREVIEW_WIDTH / width)
        .min(PREVIEW_HEIGHT / height)
        .min(1.0);
    let even = |size: f64| ((size * scale / 2.0).round() as u32 * 2).max(2);
    (even(width), even(height))
}

pub const SOUND_RATE: u32 = 48_000;

/// Sound of one piece, always as 48 kHz stereo, starting exactly at its start.
pub struct SoundReader {
    reader: IMFSourceReader,
    channels: usize,
    rate: f64,
    samples: VecDeque<[f32; 2]>,
    /// Number, counted from the start of the file, of the first one in `samples`.
    first: i64,
    /// Where the next output sample falls, in samples of the file.
    cursor: f64,
    ended: bool,
}

impl SoundReader {
    pub fn open(path: &Path, start: Us) -> Result<Self> {
        unsafe {
            let reader = open(path, AUDIO, None)?;
            let kind = media_type(&MFMediaType_Audio, &MFAudioFormat_Float)?;
            reader.SetCurrentMediaType(AUDIO, None, &kind)?;
            let kind = reader.GetCurrentMediaType(AUDIO)?;
            let rate = f64::from(kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?);
            let channels = kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize;
            // A little earlier, so the decoder has settled when the piece starts.
            seek(&reader, start - SECOND / 10)?;
            Ok(Self {
                reader,
                channels: channels.max(1),
                rate,
                samples: VecDeque::new(),
                first: 0,
                cursor: start as f64 / SECOND as f64 * rate,
                ended: false,
            })
        }
    }

    /// Fills the output. Where the file has no sound there is silence.
    pub fn fill(&mut self, output: &mut [[f32; 2]]) {
        let step = self.rate / f64::from(SOUND_RATE);
        for sample in output {
            let place = self.cursor.floor() as i64;
            while !self.ended && self.first + self.samples.len() as i64 <= place + 1 {
                self.ended = !self.decode().unwrap_or(false);
            }
            let skip = (place - self.first).clamp(0, self.samples.len() as i64);
            self.samples.drain(..skip as usize);
            self.first += skip;
            let get = |index: i64| {
                usize::try_from(index - self.first)
                    .ok()
                    .and_then(|index| self.samples.get(index))
                    .copied()
                    .unwrap_or_default()
            };
            let (a, b) = (get(place), get(place + 1));
            let part = self.cursor.fract() as f32;
            *sample = [a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part];
            self.cursor += step;
        }
    }

    fn decode(&mut self) -> Result<bool> {
        let Some((time, sample)) = read(&self.reader, AUDIO)? else {
            return Ok(false);
        };
        let start = (time as f64 / SECOND as f64 * self.rate).round() as i64;
        let expected = self.first + self.samples.len() as i64;
        if self.samples.is_empty() {
            self.first = start;
        } else if start - expected > self.rate as i64 / 50 {
            // The file has a real hole. Small differences are only rounding.
            let hole = (start - expected).min(self.rate as i64 * 600);
            self.samples
                .extend(std::iter::repeat_n([0.0; 2], hole as usize));
        }
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&raw mut data, None, Some(&raw mut length))?;
            let bytes = std::slice::from_raw_parts(data, length as usize);
            let (values, _) = bytes.as_chunks::<4>();
            for frame in values.chunks_exact(self.channels) {
                let value = |index: usize| f32::from_le_bytes(frame[index]);
                self.samples.push_back(match self.channels {
                    1 => [value(0); 2],
                    2 => [value(0), value(1)],
                    // Front, center and one pair at the back.
                    count => {
                        let center = value(2) * 0.7;
                        let back = |side: usize| {
                            if count >= 6 {
                                value(4 + side) * 0.7
                            } else {
                                0.0
                            }
                        };
                        [value(0) + center + back(0), value(1) + center + back(1)]
                    }
                });
            }
            buffer.Unlock()?;
        }
        Ok(true)
    }
}
