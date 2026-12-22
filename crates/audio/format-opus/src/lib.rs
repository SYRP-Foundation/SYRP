// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Ogg Opus files for Syrp, behind the `syrp-format-api` contract (master plan §4.8).
//!
//! [`OpusAudioFormat`] reads and writes Ogg Opus streams (`.opus`): the Ogg pages (RFC 3533),
//! `OpusHead` and `OpusTags` (RFC 7845) are handled here, and the audio goes through libopus
//! by way of the `opus-codec` crate's multistream decoder and encoder, so stereo, 5.1 and other
//! layouts share one path. libopus is a C library, the documented exception in the master plan.
//!
//! # Reading
//! - The reader reports 48 kHz and 32-bit float, whatever the header's informational input
//!   rate says (Syrp's choice; the public documentation says an Opus stream always decodes at
//!   48000 Hz).
//! - Mapping families 0, 1 (Vorbis order, 1 to 8 channels) and 255 (discrete) are read; other
//!   families, such as ambisonics, are `SYRP-FORMAT-0302`.
//! - The header's output gain is applied and the pre-skip is removed from the start.
//! - `length()` is the last page's granule position less the stream's starting position and
//!   the pre-skip (RFC 7845 sections 4.4 and 4.5).
//! - Seeking bisects the pages by granule position and decodes at least 240 ms before the
//!   target (RFC 7845 section 4.6), so a seek result is close to, not bit-identical with, a
//!   read from the start.
//! - A lost page (a gap in the page sequence numbers) is concealed by libopus for up to 120 ms
//!   and filled with silence beyond that; the length does not change.
//! - Only the first logical stream is read (Syrp's choice).
//! - Tags: see the `AGENTS.md` table; `R128_*` gain tags are kept but not applied.
//! - Malformed input gives a coded error in `SYRP-FORMAT-0300` to `0349`, never a panic.
//!
//! # Writing
//! - 32-bit float input at 8, 12, 16, 24 or 48 kHz; any other rate is refused by
//!   [`check_spec`](AudioFormat::check_spec) (Syrp's choice: this crate does not resample,
//!   although JUCE's documentation says its writer resamples to 48 kHz). The file always
//!   decodes at 48 kHz, so a 24 kHz input of `n` frames reads back as `2 n` frames.
//! - 20 ms frames at the bitrate [`quality_options`](OpusAudioFormat::quality_options) picks.
//!   Each page of up to 50 packets is written as soon as the next packet shows it is full, so
//!   memory stays bounded. The pre-skip is the encoder's lookahead; `finish` pads the last
//!   frame and sets the final granule so the decoded length equals the frames written.
//! - Layouts Opus names (mono, stereo, LCR, quad, 5.0, 5.1, 6.1, 7.1) use family 0 or 1 in
//!   Vorbis order; any other layout is written as discrete (family 255).
//! - Tags go into `OpusTags` with the encoder's vendor string; the stream serial number is
//!   fixed (Syrp's choice), so the same input gives the same bytes.
//!
//! ```
//! use syrp_format_api::AudioFormat;
//! use syrp_format_opus::OpusAudioFormat;
//! let opus = OpusAudioFormat::new();
//! assert!(opus.matches_extension("take.OPUS"));
//! assert!(!opus.can_read(b"RIFF"));
//! ```

use syrp_format_api::WriterOptions;
use syrp_format_api::{AudioFormat, AudioReader, AudioWriter, FormatError, ReadSeek, WriteSeek};

mod error;
mod head;
mod ogg;
mod reader;
mod tags;
mod toc;
mod writer;

pub use error::OpusError;

/// Sample rates the encoder takes, in Hz: the rates libopus encodes (Syrp's choice, since the
/// public `OpusAudioFormat` documentation does not list them). This crate does not resample.
const SAMPLE_RATES: [u32; 5] = [8_000, 12_000, 16_000, 24_000, 48_000];

/// The only sample type the encoder takes: 32-bit float.
const BIT_DEPTHS: [u32; 1] = [32];

/// The Ogg Opus audio format: `.opus` files.
///
/// Readers come from [`create_reader`](AudioFormat::create_reader).
///
/// ```
/// use syrp_format_api::AudioFormat;
/// use syrp_format_opus::OpusAudioFormat;
/// let opus = OpusAudioFormat::new();
/// assert_eq!(opus.name(), "Opus");
/// assert_eq!(opus.file_extensions(), &["opus"]);
/// assert_eq!(opus.sample_rates(), &[8_000, 12_000, 16_000, 24_000, 48_000]);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpusAudioFormat {
    _private: (),
}

impl OpusAudioFormat {
    /// The Opus format.
    ///
    /// ```
    /// let opus = syrp_format_opus::OpusAudioFormat::new();
    /// # let _ = opus;
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }

    /// The encoder settings [`WriterOptions::with_quality`] picks from, by index: the target
    /// bitrate, lowest first. `None` means index 4 (96 kbps). The list and its order are Syrp's
    /// choice; the public documentation names no settings.
    ///
    /// Measured signal-to-noise ratio of a 440 Hz sine at amplitude 0.5, mono, 48 kHz, one
    /// second, written and read back (ignoring the first and last 2,000 samples):
    ///
    /// | Index | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
    /// |---|---|---|---|---|---|---|---|---|
    /// | kbps | 24 | 32 | 48 | 64 | 96 | 128 | 192 | 256 |
    /// | SNR dB | 21 | 21 | 41 | 43 | 44 | 44 | 45 | 44 |
    ///
    /// ```
    /// let q = syrp_format_opus::OpusAudioFormat::quality_options();
    /// assert_eq!((q.len(), q[0]), (8, "24 kbps"));
    /// ```
    #[doc(alias = "getQualityOptions")]
    #[must_use]
    pub const fn quality_options() -> &'static [&'static str] {
        &[
            "24 kbps", "32 kbps", "48 kbps", "64 kbps", "96 kbps", "128 kbps", "192 kbps",
            "256 kbps",
        ]
    }
}

impl AudioFormat for OpusAudioFormat {
    fn name(&self) -> &str {
        "Opus"
    }

    fn file_extensions(&self) -> &[&str] {
        &["opus"]
    }

    fn sample_rates(&self) -> &[u32] {
        &SAMPLE_RATES
    }

    fn bit_depths(&self) -> &[u32] {
        &BIT_DEPTHS
    }

    /// True for the start of an Ogg page whose first packet begins with `OpusHead`; `header`
    /// must reach into that packet (the first 27 + 255 + 8 bytes always do).
    fn can_read(&self, header: &[u8]) -> bool {
        let Some(&segments) = header.get(26) else {
            return false;
        };
        header.starts_with(b"OggS\0")
            && header
                .get(27 + usize::from(segments)..)
                .is_some_and(|rest| rest.starts_with(head::MAGIC))
    }

    fn create_reader(&self, input: Box<dyn ReadSeek>) -> Result<Box<dyn AudioReader>, FormatError> {
        Ok(Box::new(reader::OpusReader::open(input)?))
    }

    fn create_writer(
        &self,
        output: Box<dyn WriteSeek>,
        options: &WriterOptions,
    ) -> Result<Box<dyn AudioWriter>, FormatError> {
        self.check_spec(options.spec())?;
        if !options.spec().is_float() {
            return Err(FormatError::unsupported("Opus takes 32-bit float samples"));
        }
        Ok(Box::new(writer::OpusWriter::create(output, options)?))
    }
}
