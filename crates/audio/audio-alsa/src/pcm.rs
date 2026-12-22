// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The seam between the device logic and alsa-lib: the [`Backend`] and [`Pcm`] traits.
//!
//! Everything outside `linux/` is written against these, so `mock.rs` can run it on any OS.

use std::time::Duration;

use syrp_audio_basics::convert::SampleFormat;
use syrp_device_api::DeviceId;

use crate::AlsaError;
use crate::watch::CardWatch;

/// A negative errno, exactly as alsa-lib returned it. The named values are Linux's generic
/// ones, so scripted errors mean the same thing on every OS the mock tests run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Errno(pub i32);

impl Errno {
    pub const NOENT: Errno = Errno(-2);
    pub const INTR: Errno = Errno(-4);
    pub const NXIO: Errno = Errno(-6);
    pub const AGAIN: Errno = Errno(-11);
    pub const BUSY: Errno = Errno(-16);
    pub const NODEV: Errno = Errno(-19);
    pub const INVAL: Errno = Errno(-22);
    /// An underrun or overrun.
    #[cfg(test)]
    pub const PIPE: Errno = Errno(-32);
    /// The system suspended while the stream ran.
    pub const STRPIPE: Errno = Errno(-86);
    pub const SHUTDOWN: Errno = Errno(-108);
    pub const TIMEDOUT: Errno = Errno(-110);

    /// Whether the hardware has gone, so that no recovery can work.
    pub fn is_gone(self) -> bool {
        matches!(self, Errno::NODEV | Errno::NXIO | Errno::SHUTDOWN)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Capture,
    Playback,
}

/// The sample formats this backend can run, best first.
pub(crate) const FORMATS: [SampleFormat; 5] = [
    SampleFormat::Float32,
    SampleFormat::Int32,
    SampleFormat::Int24In32,
    SampleFormat::Int24,
    SampleFormat::Int16,
];

/// The rates offered to users when the hardware accepts them, in Hz.
pub(crate) const RATES: [u32; 15] = [
    8_000, 11_025, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000, 88_200, 96_000, 176_400,
    192_000, 352_800, 384_000,
];

/// What a PCM's hardware parameters allow. Every range is inclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HwCaps {
    pub channels: (u32, u32),
    /// The entries of [`RATES`] the PCM accepts.
    pub rates: Vec<u32>,
    pub rate: (u32, u32),
    pub period: (u32, u32),
    /// The entries of [`FORMATS`] the PCM accepts, in that order.
    pub formats: Vec<SampleFormat>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HwRequest {
    pub format: SampleFormat,
    pub channels: u32,
    pub rate: u32,
    pub period: u32,
    pub periods: u32,
}

/// What the driver settled on for an [`HwRequest`]: rate in Hz, sizes in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HwActual {
    pub rate: u32,
    pub period: u32,
    pub buffer: u32,
}

/// One direction of one PCM. The methods from `prepare` on run on the audio thread, so
/// implementations must not allocate or lock in them.
pub(crate) trait Pcm: Send + 'static {
    fn caps(&mut self) -> Result<HwCaps, Errno>;
    /// Installs the nearest configuration to `request` and says what it is.
    fn set_hw(&mut self, request: &HwRequest) -> Result<HwActual, Errno>;
    /// Wakes waits at `avail_min` frames, starts only on `start`, and stops on a full (capture)
    /// or empty (playback) buffer.
    fn set_sw(&mut self, avail_min: u32, buffer: u32) -> Result<(), Errno>;
    /// Makes both PCMs start and stop together.
    fn link(&mut self, other: &mut Self) -> Result<(), Errno>;

    fn prepare(&mut self) -> Result<(), Errno>;
    fn start(&mut self) -> Result<(), Errno>;
    /// Stops at once and discards what is buffered.
    fn halt(&mut self) -> Result<(), Errno>;
    fn resume(&mut self) -> Result<(), Errno>;
    /// Blocks until the PCM is ready for a period; `false` when `timeout` passed first.
    fn wait(&mut self, timeout: Duration) -> Result<bool, Errno>;
    /// Frames that can be read or written now.
    fn avail(&mut self) -> Result<u32, Errno>;
    /// Frames between the application and the converter.
    fn delay(&mut self) -> Result<i64, Errno>;
    /// Reads whole interleaved frames into `buf` without blocking; returns the frame count.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Errno>;
    /// Writes whole interleaved frames from `buf` without blocking; returns the frame count.
    fn write(&mut self, buf: &[u8]) -> Result<usize, Errno>;
}

/// Which PCM to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PcmSource {
    /// A name from the system's alsa-lib configuration, such as `hw:CARD=PCH,DEV=0`.
    Name(String),
    /// The PCM called `name` in the alsa-lib configuration text `config`.
    Config { config: String, name: String },
}

/// One PCM device of one sound card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CardPcm {
    /// The card's persistent id, such as `PCH`.
    pub card_id: String,
    pub card_name: String,
    pub device: u32,
    pub pcm_name: String,
    /// Whether it has a playback direction.
    pub playback: bool,
}

/// One entry of alsa-lib's PCM name hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hint {
    pub name: String,
    pub description: String,
}

/// The system: which PCMs exist, and how to open them.
pub(crate) trait Backend: Send + Sync + 'static {
    type Pcm: Pcm;
    fn cards(&self) -> Result<Vec<CardPcm>, AlsaError>;
    fn hints(&self) -> Result<Vec<Hint>, AlsaError>;
    fn open(&self, source: &PcmSource, direction: Direction) -> Result<Self::Pcm, Errno>;
    /// Starts noticing cards that come and go.
    fn watch(&self) -> Result<Box<dyn CardWatch>, Errno>;
}

/// The card part of an id such as `hw:CARD=PCH,DEV=0`, if it names one.
pub(crate) fn card_of(id: &DeviceId) -> Option<&str> {
    let (_, arguments) = id.as_str().split_once(':')?;
    arguments.split(',').find_map(|a| a.strip_prefix("CARD="))
}
