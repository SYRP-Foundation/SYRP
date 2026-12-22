// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Ogg Opus files for Syrp, behind the `syrp-format-api` contract (master plan §4.8).
//!
//! [`OpusAudioFormat`] reads Ogg Opus streams (`.opus`): the Ogg pages (RFC 3533) and the
//! `OpusHead` packet (RFC 7845) are parsed here, and the audio is decoded by libopus through
//! the `opus-codec` crate's multistream decoder, so stereo, 5.1 and other layouts share one
//! path. libopus is a C library, the documented exception in the master plan. The encoder
//! arrives in a later increment of WP-2.2-03.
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
//! - Seeking bisects the pages by granule position and decodes at least 80 ms before the
//!   target (RFC 7845 section 4.6), so a seek result is close to, not bit-identical with, a
//!   read from the start.
//! - A lost page (a gap in the page sequence numbers) is concealed by libopus for up to 120 ms
//!   and filled with silence beyond that; the length does not change.
//! - Only the first logical stream is read (Syrp's choice).
//! - Malformed input gives a coded error in `SYRP-FORMAT-0300` to `0349`, never a panic.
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
mod toc;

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
        _output: Box<dyn WriteSeek>,
        options: &WriterOptions,
    ) -> Result<Box<dyn AudioWriter>, FormatError> {
        self.check_spec(options.spec())?;
        Err(FormatError::unsupported(
            "Ogg Opus writing is not implemented yet (WP-2.2-03, increment 4)",
        ))
    }
}
