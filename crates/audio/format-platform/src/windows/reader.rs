// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `WindowsMediaReader`: frame-exact reading over a Media Foundation source reader.

use std::fmt;

use syrp_format_api::{
    AnyBlockMut, AudioReader, AudioSpec, FormatError, Metadata, ReadSeek, SampleKind,
};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFSample, IMFSourceReader, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_CHANNEL_MASK, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_FIRST_AUDIO_STREAM, MF_SOURCE_READER_MEDIASOURCE,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM, MFAudioFormat_Float,
    MFAudioFormat_PCM, MFMediaType_Audio,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{GUID, Result as OsResult};

use super::api::Session;
use super::stream::SharedBridge;
use super::tags;
use crate::PlatformError;
use crate::bridge::StreamBridge;
use crate::layout::{self, Layout};

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// More channels than any real file has; it bounds the decode buffer (Syrp's choice).
const MAX_CHANNELS: u32 = 1024;
/// Media Foundation counts time in units of 100 ns.
const UNITS_PER_SECOND: f64 = 1e7;
/// How far before a seek target decoding starts, for codecs whose packets depend on earlier
/// ones (in 100 ns units: 0.25 s).
const PREROLL: i64 = 2_500_000;

/// Frames in `time` 100 ns units, rounded to the nearest frame (Syrp's choice).
fn frames_in(time: i64, rate: u32) -> i64 {
    (time as f64 * f64::from(rate) / UNITS_PER_SECOND).round() as i64
}

/// Reads one file through Media Foundation. Made by
/// [`WindowsMediaAudioFormat::open`](crate::WindowsMediaAudioFormat::open).
///
/// ```
/// use syrp_format_api::AudioReader;
/// use syrp_format_platform::{PlatformError, WindowsMediaAudioFormat};
/// fn seconds(path: &str) -> Result<f64, PlatformError> {
///     let file = std::fs::File::open(path).map_err(PlatformError::Io)?;
///     let reader = WindowsMediaAudioFormat::new().open(Box::new(file))?;
///     Ok(reader.length() as f64 / reader.spec().sample_rate())
/// }
/// assert!(seconds("no such file.wma").is_err());
/// ```
pub struct WindowsMediaReader {
    // Fields drop in order: the reader releases the stream before the session may stop
    // Media Foundation.
    source: IMFSourceReader,
    bridge: SharedBridge,
    _session: Session,
    spec: AudioSpec,
    rate: u32,
    /// The contract channel each file channel feeds.
    dest: Vec<usize>,
    length: u64,
    metadata: Metadata,
    /// Whether packets depend on earlier ones, so that a seek has to start early.
    preroll: bool,
    /// The last decoded block, interleaved.
    block: Vec<f32>,
    block_start: i64,
    /// Where the next block should begin, or `None` when only its timestamp can tell.
    next: Option<i64>,
}

// SAFETY: the reader exclusively owns its COM objects and uses them only through `&mut self`.
// Media Foundation objects are free-threaded, so they are not tied to the thread (or the COM
// apartment) that made them; everything else in the struct is `Send`.
unsafe impl Send for WindowsMediaReader {}

impl fmt::Debug for WindowsMediaReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowsMediaReader")
            .field("spec", &self.spec)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

/// The stream's own error first: whatever the OS made of it, that is the cause.
fn check<T>(
    bridge: &SharedBridge,
    call: &'static str,
    result: OsResult<T>,
) -> Result<T, PlatformError> {
    if let Some(e) = bridge.take_error() {
        return Err(PlatformError::Io(e));
    }
    result.map_err(|e| PlatformError::Os {
        call,
        status: e.code().0,
    })
}

fn number(attributes: &IMFAttributes, key: &GUID) -> Option<u32> {
    // SAFETY: a live interface and key.
    unsafe { attributes.GetUINT32(key) }.ok()
}

impl WindowsMediaReader {
    pub(super) fn open(input: Box<dyn ReadSeek>) -> Result<Self, PlatformError> {
        let mut bridge = StreamBridge::new(input).map_err(PlatformError::Io)?;
        let mut header = [0; 16];
        let read = bridge.read_at(0, &mut header).unwrap_or(0);
        let extension = super::kind_of(&header[..read]);
        let bridge = SharedBridge::new(bridge);
        let session = Session::start()?;
        let source = session
            .byte_stream(&bridge.stream())
            .and_then(|s| session.source_reader(&s));
        let source = match (bridge.take_error(), source) {
            (Some(e), _) => return Err(PlatformError::Io(e)),
            (None, Err(e)) => {
                return Err(PlatformError::NotRecognised { status: e.code().0 });
            }
            (None, Ok(source)) => source,
        };

        // SAFETY: a live source reader; the media type is live for the call it is passed to.
        let types = unsafe {
            (|| {
                source.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
                source.SetStreamSelection(AUDIO, true)?;
                let native = source.GetNativeMediaType(AUDIO, 0)?;
                let wanted = session.media_type()?;
                wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                source.SetCurrentMediaType(AUDIO, None, &wanted)?;
                let subtype = native.GetGUID(&MF_MT_SUBTYPE)?;
                Ok((native, subtype, source.GetCurrentMediaType(AUDIO)?))
            })()
        };
        let (native, subtype, decoded) = check(&bridge, "IMFSourceReader setup", types)?;

        let shape = |reason| PlatformError::Unsupported { reason };
        let count = number(&decoded, &MF_MT_AUDIO_NUM_CHANNELS)
            .filter(|n| (1..=MAX_CHANNELS).contains(n))
            .ok_or(shape("its channel count is outside 1 to 1,024"))?;
        let rate = number(&decoded, &MF_MT_AUDIO_SAMPLES_PER_SECOND)
            .filter(|&r| r > 0)
            .ok_or(shape("its sample rate is unknown"))?;
        let labels = number(&decoded, &MF_MT_AUDIO_CHANNEL_MASK).map(layout::labels_of_mask);
        let Layout { channels, dest } = match labels {
            Some(l) if l.len() == count as usize => layout::from_labels(&l),
            _ => layout::unlabelled(count as usize),
        };
        // PCM reports the file's own depth. A codec has none it states reliably, so it reports
        // what it is decoded to, 32-bit float (Syrp's choice).
        let (bits, kind) = if subtype == MFAudioFormat_PCM {
            let bits = number(&native, &MF_MT_AUDIO_BITS_PER_SAMPLE).unwrap_or(0);
            (bits, SampleKind::Int)
        } else {
            (32, SampleKind::Float)
        };
        let spec = AudioSpec::new(f64::from(rate), channels, bits, kind)
            .map_err(|_| shape("its bit depth is out of range"))?;

        // SAFETY: a live source reader and key.
        let duration = unsafe {
            source.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
        };
        let duration = check(
            &bridge,
            "IMFSourceReader::GetPresentationAttribute",
            duration,
        )?;
        let duration = u64::try_from(&duration)
            .ok()
            .and_then(|d| i64::try_from(d).ok())
            .ok_or(shape("its length is unknown"))?;
        let metadata = extension.map_or_else(Metadata::new, |e| tags::read(&bridge.stream(), e));
        if let Some(e) = bridge.take_error() {
            return Err(PlatformError::Io(e));
        }
        Ok(Self {
            metadata,
            source,
            bridge,
            _session: session,
            spec,
            rate,
            dest,
            length: frames_in(duration, rate) as u64,
            preroll: subtype != MFAudioFormat_PCM && subtype != MFAudioFormat_Float,
            block: Vec::new(),
            block_start: 0,
            next: None,
        })
    }

    fn block_frames(&self) -> i64 {
        (self.block.len() / self.dest.len()) as i64
    }

    /// Moves the source to a sync point at or before `frame`.
    fn seek(&mut self, frame: i64) -> Result<(), PlatformError> {
        let time = (frame as f64 * UNITS_PER_SECOND / f64::from(self.rate)).floor() as i64;
        let time = if self.preroll { time - PREROLL } else { time };
        self.block.clear();
        self.next = None;
        let position = PROPVARIANT::from(time.max(0));
        // SAFETY: a live source reader; the null GUID means 100 ns units, which `position` has.
        let result = unsafe { self.source.SetCurrentPosition(&GUID::zeroed(), &position) };
        check(&self.bridge, "IMFSourceReader::SetCurrentPosition", result)
    }

    /// Decodes the next block into `block`; false at the end of the stream.
    fn decode(&mut self) -> Result<bool, PlatformError> {
        loop {
            let (mut flags, mut time) = (0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            // SAFETY: a live source reader and out-pointers to live locals.
            let result = unsafe {
                self.source.ReadSample(
                    AUDIO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )
            };
            check(&self.bridge, "IMFSourceReader::ReadSample", result)?;
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                return Err(PlatformError::Unsupported {
                    reason: "its sample rate or channel count changes part-way",
                });
            }
            if let Some(sample) = sample {
                let result = self.copy_sample(&sample);
                check(&self.bridge, "IMFSample::ConvertToContiguousBuffer", result)??;
                self.block_start = self.next.unwrap_or_else(|| frames_in(time, self.rate));
                self.next = Some(self.block_start + self.block_frames());
                if !self.block.is_empty() {
                    return Ok(true);
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(false);
            }
        }
    }

    /// Copies a sample's bytes into `block`. The outer error is the OS's.
    fn copy_sample(&mut self, sample: &IMFSample) -> OsResult<Result<(), PlatformError>> {
        self.block.clear();
        // SAFETY: the buffer stays locked while `bytes`, its documented extent, is read.
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let len = if data.is_null() { 0 } else { len as usize };
            let frame = 4 * self.dest.len();
            let samples = len / frame * self.dest.len();
            let reserved = self.block.try_reserve_exact(samples);
            if reserved.is_ok() && samples > 0 {
                let bytes = std::slice::from_raw_parts(data, samples * 4);
                let (words, _) = bytes.as_chunks::<4>();
                self.block
                    .extend(words.iter().map(|&b| f32::from_le_bytes(b)));
            }
            buffer.Unlock()?;
            Ok(reserved.map_err(|_| PlatformError::OutOfMemory))
        }
    }

    /// Makes `block` hold frame `s`.
    fn load(&mut self, s: i64) -> Result<(), PlatformError> {
        // Going on is cheaper than seeking when the target is close ahead.
        let near = i64::from(self.rate);
        if !self.next.is_some_and(|n| n <= s && s - n < near) {
            self.seek(s)?;
        }
        loop {
            if !self.decode()? {
                self.next = None;
                return Err(PlatformError::EndsEarly { frame: s as u64 });
            }
            if s < self.block_start {
                // The source landed past the target.
                return Err(PlatformError::Unsupported {
                    reason: "Media Foundation cannot seek in it exactly",
                });
            }
            if s < self.block_start + self.block_frames() {
                return Ok(());
            }
        }
    }

    /// Copies `n` frames from `from` in the block to `dest[at..]`, reordering channels.
    fn copy(
        &self,
        dest: &mut AnyBlockMut<'_>,
        at: usize,
        from: usize,
        n: usize,
    ) -> Result<(), FormatError> {
        let stride = self.dest.len();
        for (file_ch, &ch) in self.dest.iter().enumerate() {
            if ch >= dest.channels() {
                continue;
            }
            let samples = self.block[from * stride + file_ch..].iter().step_by(stride);
            match dest {
                AnyBlockMut::F32(b) => {
                    for (d, &s) in b.channel_mut(ch)[at..at + n].iter_mut().zip(samples) {
                        *d = s;
                    }
                }
                AnyBlockMut::F64(b) => {
                    for (d, &s) in b.channel_mut(ch)[at..at + n].iter_mut().zip(samples) {
                        *d = f64::from(s);
                    }
                }
                _ => {
                    return Err(FormatError::unsupported(
                        "Media Foundation: this sample type",
                    ));
                }
            }
        }
        Ok(())
    }
}

impl AudioReader for WindowsMediaReader {
    fn spec(&self) -> &AudioSpec {
        &self.spec
    }

    fn length(&self) -> u64 {
        self.length
    }

    fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    fn read_samples(&mut self, mut dest: AnyBlockMut<'_>, start: u64) -> Result<(), FormatError> {
        let frames = dest.frames();
        let start = i64::try_from(start).map_err(|_| PlatformError::EndsEarly { frame: start })?;
        let mut done = 0;
        while done < frames {
            let s = start + done as i64;
            let end = self.block_start + self.block_frames();
            if !(self.block_start..end).contains(&s) {
                if let Err(e) = self.load(s) {
                    self.block.clear();
                    self.next = None;
                    return Err(e.into());
                }
                continue;
            }
            let from = (s - self.block_start) as usize;
            let n = ((end - s) as usize).min(frames - done);
            self.copy(&mut dest, done, from, n)?;
            done += n;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b4_durations_round_to_the_nearest_frame_syrp_choice() {
        assert_eq!(frames_in(10_000_000, 44_100), 44_100);
        // One frame at 48 kHz is 208.33 units.
        for (time, frames) in [(0, 0), (104, 0), (105, 1), (208, 1), (209, 1), (416, 2)] {
            assert_eq!(frames_in(time, 48_000), frames, "{time}");
        }
        // A frame count survives the trip through truncated 100 ns units.
        for frames in [1, 1023, 50_001, 123_456_789] {
            for rate in [8_000, 44_100, 48_000, 192_000] {
                let time = (frames as f64 * UNITS_PER_SECOND / f64::from(rate)) as i64;
                assert_eq!(frames_in(time, rate), frames);
            }
        }
    }

    #[test]
    fn b4_sessions_are_counted_and_media_foundation_restarts() {
        for _ in 0..2 {
            let Ok(first) = Session::start() else {
                println!("skipped: Media Foundation is not installed");
                return;
            };
            assert!(Session::users() >= 1);
            let second = Session::start().unwrap();
            drop(first);
            assert!(second.media_type().is_ok());
        }
    }
}
