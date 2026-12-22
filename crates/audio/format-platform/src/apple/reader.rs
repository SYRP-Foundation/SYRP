// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `CoreAudioReader`: frame-exact reading over an `ExtAudioFile`.

use std::fmt;

use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatAppleLossless, kAudioFormatFlagIsFloat,
    kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagsNativeFloatPacked, kAudioFormatLinearPCM,
};
use syrp_audio_api::ChannelSet;
use syrp_format_api::{
    AnyBlockMut, AudioReader, AudioSpec, FormatError, Metadata, ReadSeek, SampleKind,
};

use super::sys::{Decoder, Planes};
use crate::PlatformError;
use crate::bridge::StreamBridge;
use crate::layout::{self, Layout};

/// Frames decoded per OS call.
const CHUNK: usize = 4096;
/// More channels than any real file has; it bounds the decode buffer (Syrp's choice).
const MAX_CHANNELS: u32 = 1024;
/// Packets decoded and discarded before a seek target, for codecs whose packets depend on
/// earlier ones: AAC overlaps by one or two, MP3's bit reservoir reaches back several.
const PREROLL_PACKETS: u64 = 10;
/// The preroll when the file does not say how long its packets are.
const DEFAULT_PACKET_FRAMES: u64 = 1024;

/// Reads one file through AudioToolbox. Made by
/// [`CoreAudioFormat::open`](crate::CoreAudioFormat::open).
///
/// ```
/// use syrp_format_api::AudioReader;
/// use syrp_format_platform::{CoreAudioFormat, PlatformError};
/// fn seconds(path: &str) -> Result<f64, PlatformError> {
///     let file = std::fs::File::open(path).map_err(PlatformError::Io)?;
///     let reader = CoreAudioFormat::new().open(Box::new(file))?;
///     Ok(reader.length() as f64 / reader.spec().sample_rate())
/// }
/// assert!(seconds("/no/such/file.m4a").is_err());
/// ```
pub struct CoreAudioReader {
    decoder: Decoder,
    planes: Planes,
    spec: AudioSpec,
    /// The contract channel each file channel feeds.
    dest: Vec<usize>,
    length: u64,
    metadata: Metadata,
    /// Frames to decode before a seek target; 0 when packets are independent.
    preroll: u64,
    /// The next frame the decoder returns, or `None` when a failure made it unknown.
    next: Option<u64>,
}

impl fmt::Debug for CoreAudioReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CoreAudioReader")
            .field("spec", &self.spec)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

/// The depth and kind to report. PCM and Apple Lossless report the file's own; a lossy codec
/// has none, so it reports what it is decoded to, 32-bit float (Syrp's choice).
fn sample_shape(format: &AudioStreamBasicDescription) -> (u32, SampleKind) {
    if format.mFormatID == kAudioFormatLinearPCM {
        let float = format.mFormatFlags & kAudioFormatFlagIsFloat != 0;
        let kind = if float {
            SampleKind::Float
        } else {
            SampleKind::Int
        };
        return (format.mBitsPerChannel, kind);
    }
    if format.mFormatID == kAudioFormatAppleLossless {
        // `kAppleLosslessFormatFlag_*`: the values 1 to 4 name the source depth.
        if let Some(&bits) = [16, 20, 24, 32].get(format.mFormatFlags.wrapping_sub(1) as usize) {
            return (bits, SampleKind::Int);
        }
    }
    (32, SampleKind::Float)
}

impl CoreAudioReader {
    pub(super) fn open(input: Box<dyn ReadSeek>, hint: u32) -> Result<Self, PlatformError> {
        let bridge = StreamBridge::new(input).map_err(PlatformError::Io)?;
        let mut decoder = Decoder::open(bridge, hint)?;
        let format = decoder.file_format()?;
        let count = format.mChannelsPerFrame;
        if count == 0 || count > MAX_CHANNELS {
            return Err(PlatformError::Unsupported {
                reason: "its channel count is outside 1 to 1,024",
            });
        }
        let Layout { channels, dest } = match decoder.labels() {
            Some(labels) if labels.len() == count as usize => layout::from_labels(&labels),
            _ => layout::unlabelled(count as usize),
        };
        let spec = spec_of(&format, channels)?;
        let length = u64::try_from(decoder.length()?).map_err(|_| PlatformError::Unsupported {
            reason: "its length is unknown",
        })?;
        let metadata = decoder.metadata()?;
        decoder.set_client_format(AudioStreamBasicDescription {
            mSampleRate: format.mSampleRate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagsNativeFloatPacked | kAudioFormatFlagIsNonInterleaved,
            // Non-interleaved: sizes are per channel.
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: count,
            mBitsPerChannel: 32,
            mReserved: 0,
        })?;
        let independent =
            [kAudioFormatLinearPCM, kAudioFormatAppleLossless].contains(&format.mFormatID);
        let packet = match format.mFramesPerPacket {
            0 => DEFAULT_PACKET_FRAMES,
            n => u64::from(n),
        };
        Ok(Self {
            decoder,
            planes: Planes::new(count as usize, CHUNK)?,
            spec,
            dest,
            length,
            metadata,
            preroll: if independent {
                0
            } else {
                packet.saturating_mul(PREROLL_PACKETS)
            },
            next: Some(0),
        })
    }

    /// Decodes up to `frames` frames, tracking the position.
    fn decode(&mut self, frames: usize) -> Result<usize, PlatformError> {
        let at = self.next.take().unwrap_or(0);
        let n = self.decoder.read(&mut self.planes, frames)?;
        if n == 0 {
            return Err(PlatformError::EndsEarly { frame: at });
        }
        self.next = Some(at + n as u64);
        Ok(n)
    }

    /// Makes `start` the next frame decoded.
    fn position(&mut self, start: u64) -> Result<(), PlatformError> {
        if self.next == Some(start) {
            return Ok(());
        }
        let from = start.saturating_sub(self.preroll);
        self.next = None;
        self.decoder
            .seek(i64::try_from(from).map_err(|_| PlatformError::EndsEarly { frame: from })?)?;
        self.next = Some(from);
        let mut left = start - from;
        while left > 0 {
            let want = left.min(self.planes.capacity() as u64) as usize;
            left -= self.decode(want)? as u64;
        }
        Ok(())
    }

    /// Copies the first `n` decoded frames to `dest[at..]`, reordering channels.
    fn copy(&self, dest: &mut AnyBlockMut<'_>, at: usize, n: usize) -> Result<(), FormatError> {
        for (file_ch, &ch) in self.dest.iter().enumerate() {
            if ch >= dest.channels() {
                continue;
            }
            let from = &self.planes.plane(file_ch)[..n];
            match dest {
                AnyBlockMut::F32(b) => b.channel_mut(ch)[at..at + n].copy_from_slice(from),
                AnyBlockMut::F64(b) => {
                    for (d, &s) in b.channel_mut(ch)[at..at + n].iter_mut().zip(from) {
                        *d = f64::from(s);
                    }
                }
                _ => return Err(FormatError::unsupported("Core Audio: this sample type")),
            }
        }
        Ok(())
    }
}

fn spec_of(
    format: &AudioStreamBasicDescription,
    channels: ChannelSet,
) -> Result<AudioSpec, PlatformError> {
    let (bits, kind) = sample_shape(format);
    AudioSpec::new(format.mSampleRate, channels, bits, kind).map_err(|_| {
        PlatformError::Unsupported {
            reason: "its sample rate or bit depth is out of range",
        }
    })
}

impl AudioReader for CoreAudioReader {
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
        if frames == 0 {
            return Ok(());
        }
        self.position(start)?;
        let mut done = 0;
        while done < frames {
            let n = self.decode((frames - done).min(self.planes.capacity()))?;
            self.copy(&mut dest, done, n)?;
            done += n;
        }
        Ok(())
    }
}
