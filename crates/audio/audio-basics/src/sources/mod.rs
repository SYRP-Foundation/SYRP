// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Pull-based audio sources (WP-2.1-04), in the role of JUCE's `AudioSource` family.
//!
//! An [`AudioSource`] fills the active region of an [`AudioSourceChannelInfo`] each time it is
//! asked. Sources compose: [`ChannelRemappingAudioSource`], [`IirFilterAudioSource`],
//! [`ReverbAudioSource`] and [`ResamplingAudioSource`] each own an input source and change what
//! it produces, and [`MixerAudioSource`] adds up any number of them.
//!
//! Setters take `&mut self`. To steer a source that already plays on the audio thread, wrap it
//! in your own source and apply values from [`syrp_rt::RtHandoff`] or an atomic at the start of
//! each block.
//!
//! ```
//! use syrp_audio_basics::AudioBuffer;
//! use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo, ToneGeneratorAudioSource};
//! let mut tone = ToneGeneratorAudioSource::new();
//! tone.set_frequency(1_000.0);
//! tone.prepare_to_play(64, 48_000.0);
//! let mut buffer = AudioBuffer::new(2, 64)?;
//! tone.get_next_audio_block(&mut AudioSourceChannelInfo::whole(buffer.as_block_mut()));
//! assert_eq!(buffer.channel(0), buffer.channel(1));
//! # Ok::<(), syrp_audio_basics::BufferError>(())
//! ```

use core::fmt;
use core::ops::Range;

use syrp_audio_api::AudioBlockMut;
use syrp_error::{Diagnostic, ErrorCode};

mod iir;
mod memory;
mod mixer;
mod remap;
mod resampling;
mod reverb;
mod tone;

pub use iir::IirFilterAudioSource;
pub use memory::MemoryAudioSource;
pub use mixer::{MixerAudioSource, MixerInputId, MixerInputs};
pub use remap::ChannelRemappingAudioSource;
pub use resampling::{MAX_RESAMPLING_RATIO, RESAMPLING_LOOK_AHEAD, ResamplingAudioSource};
pub use reverb::ReverbAudioSource;
pub use tone::{DEFAULT_AMPLITUDE, DEFAULT_FREQUENCY, ToneGeneratorAudioSource};

/// The most channels a source keeps state or scratch space for.
///
/// ```
/// assert_eq!(syrp_audio_basics::sources::MAX_CHANNELS, 256);
/// ```
pub const MAX_CHANNELS: usize = 256;

/// Scratch buffers hold at most this many frames; longer blocks are processed in pieces.
const MAX_CHUNK: usize = 8192;

/// Errors from configuring a source, catalogued in `errors/audio.toml`.
///
/// ```
/// use syrp_audio_basics::sources::{ChannelRemappingAudioSource, ToneGeneratorAudioSource};
/// use syrp_error::Diagnostic;
/// let mut source = ChannelRemappingAudioSource::new(ToneGeneratorAudioSource::new());
/// let error = source.set_number_of_channels_to_produce(257).unwrap_err();
/// assert_eq!(error.code().as_str(), "SYRP-AUDIO-0016");
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum SourceError {
    /// More than [`MAX_CHANNELS`] channels were asked for (`SYRP-AUDIO-0016`).
    #[non_exhaustive]
    TooManyChannels {
        /// The requested channel count.
        channels: usize,
    },
    /// A resampling ratio that is not above 0 and at most [`MAX_RESAMPLING_RATIO`]
    /// (`SYRP-AUDIO-0017`).
    #[non_exhaustive]
    InvalidRatio {
        /// The requested ratio.
        ratio: f64,
    },
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyChannels { channels } => write!(
                f,
                "an audio source cannot process {channels} channels (the limit is {MAX_CHANNELS})"
            ),
            Self::InvalidRatio { ratio } => write!(
                f,
                "a resampling ratio must be above 0 and at most {MAX_RESAMPLING_RATIO}, not {ratio}"
            ),
        }
    }
}

impl core::error::Error for SourceError {}

impl Diagnostic for SourceError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::TooManyChannels { .. } => "SYRP-AUDIO-0016",
            Self::InvalidRatio { .. } => "SYRP-AUDIO-0017",
        })
    }
}

/// The block an [`AudioSource`] is asked to fill: a mutable view plus the active region, a
/// range of frames. Only the active region may be read or written, and only it is reachable
/// through this type.
///
/// On entry the region holds whatever the caller put there. A source that filters may treat it
/// as its input; every other source overwrites it. The channel count can be anything.
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::sources::AudioSourceChannelInfo;
/// let mut buffer = AudioBuffer::<f32>::new(1, 4)?;
/// buffer.channel_mut(0).fill(1.0);
/// AudioSourceChannelInfo::new(buffer.as_block_mut(), 1, 2).clear_active_region();
/// assert_eq!(buffer.channel(0), &[1.0, 0.0, 0.0, 1.0]);
/// # Ok::<(), syrp_audio_basics::BufferError>(())
/// ```
#[derive(Debug)]
pub struct AudioSourceChannelInfo<'a> {
    block: AudioBlockMut<'a, f32>,
    start_frame: usize,
    frames: usize,
}

impl<'a> AudioSourceChannelInfo<'a> {
    /// Makes `frames` frames of `block`, starting at `start_frame`, the active region.
    ///
    /// # Panics
    /// When the region does not lie inside the block.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(2, 64)?;
    /// let info = AudioSourceChannelInfo::new(buffer.as_block_mut(), 16, 32);
    /// assert_eq!((info.start_frame(), info.frames()), (16, 32));
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[must_use]
    pub fn new(block: AudioBlockMut<'a, f32>, start_frame: usize, frames: usize) -> Self {
        assert!(
            start_frame <= block.frames() && frames <= block.frames() - start_frame,
            "an active region of {frames} frames from {start_frame} does not fit a block of {}",
            block.frames()
        );
        Self {
            block,
            start_frame,
            frames,
        }
    }

    /// Makes the whole of `block` the active region.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(2, 64)?;
    /// assert_eq!(AudioSourceChannelInfo::whole(buffer.as_block_mut()).frames(), 64);
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[must_use]
    pub fn whole(block: AudioBlockMut<'a, f32>) -> Self {
        let frames = block.frames();
        Self::new(block, 0, frames)
    }

    /// Where the active region starts in the underlying block.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(1, 8)?;
    /// assert_eq!(AudioSourceChannelInfo::new(buffer.as_block_mut(), 3, 5).start_frame(), 3);
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[doc(alias = "startSample")]
    #[must_use]
    pub fn start_frame(&self) -> usize {
        self.start_frame
    }

    /// How many frames the active region has.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(1, 8)?;
    /// assert_eq!(AudioSourceChannelInfo::new(buffer.as_block_mut(), 3, 5).frames(), 5);
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[doc(alias = "numSamples")]
    #[must_use]
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// How many channels the block has.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(6, 8)?;
    /// assert_eq!(AudioSourceChannelInfo::whole(buffer.as_block_mut()).channels(), 6);
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[must_use]
    pub fn channels(&self) -> usize {
        self.block.channels()
    }

    /// The active region of channel `ch`.
    ///
    /// # Panics
    /// When `ch >= channels()`.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(1, 8)?;
    /// let info = AudioSourceChannelInfo::new(buffer.as_block_mut(), 3, 5);
    /// assert_eq!(info.channel(0), &[0.0; 5]);
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[must_use]
    pub fn channel(&self, ch: usize) -> &[f32] {
        &self.block.channel(ch)[self.range()]
    }

    /// The active region of channel `ch`, for writing.
    ///
    /// # Panics
    /// When `ch >= channels()`.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(1, 3)?;
    /// AudioSourceChannelInfo::new(buffer.as_block_mut(), 1, 1).channel_mut(0).fill(0.5);
    /// assert_eq!(buffer.channel(0), &[0.0, 0.5, 0.0]);
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[must_use]
    pub fn channel_mut(&mut self, ch: usize) -> &mut [f32] {
        let range = self.range();
        &mut self.block.channel_mut(ch)[range]
    }

    /// The active region as a block of its own, for code that takes views.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(2, 3)?;
    /// AudioSourceChannelInfo::new(buffer.as_block_mut(), 2, 1).active_region().fill(0.5);
    /// assert_eq!(buffer.channel(1), &[0.0, 0.0, 0.5]);
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[must_use]
    pub fn active_region(&mut self) -> AudioBlockMut<'_, f32> {
        let range = self.range();
        self.block.slice_frames_mut(range)
    }

    /// A smaller request: the frames in `range`, counted from the start of this active region.
    ///
    /// # Panics
    /// When `range` does not lie inside the active region.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(1, 8)?;
    /// let mut info = AudioSourceChannelInfo::new(buffer.as_block_mut(), 2, 6);
    /// let half = info.slice(3..6);
    /// assert_eq!((half.start_frame(), half.frames()), (5, 3));
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[must_use]
    pub fn slice(&mut self, range: Range<usize>) -> AudioSourceChannelInfo<'_> {
        assert!(
            range.start <= range.end && range.end <= self.frames,
            "frame range {range:?} is outside an active region of {} frames",
            self.frames
        );
        AudioSourceChannelInfo {
            block: self.block.reborrow(),
            start_frame: self.start_frame + range.start,
            frames: range.len(),
        }
    }

    /// Silences the active region of every channel, for a source with nothing to play.
    ///
    /// ```
    /// # use syrp_audio_basics::{AudioBuffer, sources::AudioSourceChannelInfo};
    /// let mut buffer = AudioBuffer::new(2, 2)?;
    /// buffer.as_block_mut().fill(1.0);
    /// AudioSourceChannelInfo::whole(buffer.as_block_mut()).clear_active_region();
    /// assert_eq!(buffer.channel(1), &[0.0; 2]);
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[doc(alias = "clearActiveBufferRegion")]
    pub fn clear_active_region(&mut self) {
        self.active_region().fill(0.0);
    }

    fn range(&self) -> Range<usize> {
        self.start_frame..self.start_frame + self.frames
    }
}

/// Something that produces a continuous stream of audio on request.
///
/// A source is *unprepared* until [`prepare_to_play`](Self::prepare_to_play), then repeatedly
/// asked for blocks, and unprepared again after [`release_resources`](Self::release_resources).
/// The first two run off the audio thread and may allocate;
/// [`get_next_audio_block`](Self::get_next_audio_block) runs on it and must not allocate, lock
/// or block. The trait is object-safe, and a `Box` of a source is a source.
///
/// ```
/// use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo};
/// struct Constant(f32);
/// impl AudioSource for Constant {
///     fn prepare_to_play(&mut self, _: usize, _: f64) {}
///     fn release_resources(&mut self) {}
///     fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
///         info.active_region().fill(self.0);
///     }
/// }
/// let _boxed: Box<dyn AudioSource> = Box::new(Constant(0.25));
/// ```
pub trait AudioSource: Send {
    /// Gets ready to play blocks of about `samples_per_block_expected` frames at `sample_rate`
    /// Hz. Later blocks may be shorter or longer. Can be called again without a release.
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64);

    /// Playback has stopped: frees what is no longer needed. Can be called repeatedly, and
    /// without an earlier [`prepare_to_play`](Self::prepare_to_play).
    fn release_resources(&mut self);

    /// Fills the active region of every channel of `info` with the next frames of the stream.
    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>);
}

impl<S: AudioSource + ?Sized> AudioSource for Box<S> {
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        (**self).prepare_to_play(samples_per_block_expected, sample_rate);
    }

    fn release_resources(&mut self) {
        (**self).release_resources();
    }

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        (**self).get_next_audio_block(info);
    }
}

/// A finite [`AudioSource`] with a read position, counted in frames.
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::sources::{MemoryAudioSource, PositionableAudioSource};
/// let clip = MemoryAudioSource::new(AudioBuffer::new(2, 480)?, false);
/// let mut source: Box<dyn PositionableAudioSource> = Box::new(clip);
/// source.set_next_read_position(240);
/// assert_eq!((source.next_read_position(), source.total_length()), (240, 480));
/// # Ok::<(), syrp_audio_basics::BufferError>(())
/// ```
pub trait PositionableAudioSource: AudioSource {
    /// Makes the next block start at `position`.
    fn set_next_read_position(&mut self, position: i64);

    /// The position the next block starts at.
    fn next_read_position(&self) -> i64;

    /// The length of the stream in frames.
    fn total_length(&self) -> i64;

    /// Whether the source is playing in a loop.
    fn is_looping(&self) -> bool;

    /// Asks the source to play in a loop, or to stop looping. A source that cannot loop
    /// ignores this, which is what the default implementation does.
    fn set_looping(&mut self, _should_loop: bool) {}
}

impl<S: PositionableAudioSource + ?Sized> PositionableAudioSource for Box<S> {
    fn set_next_read_position(&mut self, position: i64) {
        (**self).set_next_read_position(position);
    }

    fn next_read_position(&self) -> i64 {
        (**self).next_read_position()
    }

    fn total_length(&self) -> i64 {
        (**self).total_length()
    }

    fn is_looping(&self) -> bool {
        (**self).is_looping()
    }

    fn set_looping(&mut self, should_loop: bool) {
        (**self).set_looping(should_loop);
    }
}
