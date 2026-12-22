// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Ogg Vorbis files for Syrp, behind the `syrp-format-api` contract (master plan §4.8).
//!
//! [`OggVorbisAudioFormat`] parses Ogg pages itself (RFC 3533) and hands each audio packet to
//! [`lewton`] 0.10, so `lewton` stays behind this crate's own types. Writing through `vorbis_rs`
//! and the Vorbis comment tags arrive in later increments of WP-2.2-01 (B3 to B6).
//!
//! # Reading
//! - The shape comes from the identification header: the rate, and 1 to 8 channels in Vorbis I's
//!   order mapped to Syrp's canonical [`ChannelSet`] order (more is a discrete layout). Samples
//!   are floats, reported as 32-bit float (Syrp's choice).
//! - [`length`](AudioReader::length) is the last page's granule position less the position the
//!   first audio page starts at (a stream may start above zero). The last page is found by
//!   bisecting the file, so opening costs a few page reads. A last page without the
//!   end-of-stream flag still gives the length; none at all is `SYRP-FORMAT-0105`.
//! - Chained streams: only the first logical stream is read (Syrp's choice).
//! - Malformed input is a coded error in `SYRP-FORMAT-0100` to `0109`, never a panic. Each page
//!   is checksum-checked, and buffers grow only with bytes the input holds (`try_reserve`).
//!
//! # Random access and its cost
//! Forward reads decode every packet once. A read that starts after the decoded page by less than
//! 65,536 frames decodes forward. Any other start (backwards, or further ahead) bisects the file
//! by granule position for the last page that ends before the target, decodes that page (its first
//! packet only primes the decoder) and the pages after it, and discards frames before the exact
//! one. A seek costs about 30 page probes (each scans at most one page) plus the decoding of one
//! or two pages, usually well under a second of audio. Memory is one decoded page.
//!
//! [`ChannelSet`]: syrp_audio_api::ChannelSet
//!
//! ```
//! use syrp_format_api::AudioFormat;
//! use syrp_format_ogg::OggVorbisAudioFormat;
//! let ogg = OggVorbisAudioFormat::new();
//! assert!(ogg.matches_extension("take.OGG"));
//! assert!(!ogg.can_read(b"RIFF"));
//! ```

use syrp_format_api::{
    AudioFormat, AudioReader, AudioWriter, FormatError, ReadSeek, WriteSeek, WriterOptions,
};

mod error;
mod page;
mod reader;

pub use error::OggError;

/// Sample rates the writer will accept, in Hz (Syrp's choice: the public
/// `OggVorbisAudioFormat` documentation lists none).
const SAMPLE_RATES: [u32; 9] = [
    8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000,
];

/// Bit depths accepted for the source stream (Syrp's choice: the encoder takes floats).
const BIT_DEPTHS: [u32; 3] = [16, 24, 32];

/// The Ogg Vorbis lossy audio format: `.ogg` and `.oga` files.
///
/// ```
/// use syrp_format_api::AudioFormat;
/// use syrp_format_ogg::OggVorbisAudioFormat;
/// let ogg = OggVorbisAudioFormat::new();
/// assert_eq!(ogg.name(), "Ogg-Vorbis file");
/// assert_eq!(ogg.file_extensions(), &["ogg", "oga"]);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OggVorbisAudioFormat {
    _private: (),
}

impl OggVorbisAudioFormat {
    /// The Ogg Vorbis format.
    ///
    /// ```
    /// let ogg = syrp_format_ogg::OggVorbisAudioFormat::new();
    /// # let _ = ogg;
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl AudioFormat for OggVorbisAudioFormat {
    fn name(&self) -> &str {
        "Ogg-Vorbis file"
    }

    fn file_extensions(&self) -> &[&str] {
        &["ogg", "oga"]
    }

    fn sample_rates(&self) -> &[u32] {
        &SAMPLE_RATES
    }

    fn bit_depths(&self) -> &[u32] {
        &BIT_DEPTHS
    }

    /// True only for a first page that starts a stream (`OggS`, version 0, beginning-of-stream
    /// flag) whose first packet is a Vorbis identification header (type 1, then `vorbis`).
    /// Opus, FLAC and any other Ogg payload give false.
    fn can_read(&self, header: &[u8]) -> bool {
        let Some(&nsegs) = header.get(26) else {
            return false;
        };
        let body = 27 + usize::from(nsegs);
        header.starts_with(b"OggS\0")
            && header[5] & page::FLAG_BOS != 0
            && header
                .get(body..body + 7)
                .is_some_and(|p| p == b"\x01vorbis")
    }

    fn create_reader(&self, input: Box<dyn ReadSeek>) -> Result<Box<dyn AudioReader>, FormatError> {
        Ok(Box::new(reader::OggReader::open(input)?))
    }

    fn create_writer(
        &self,
        _output: Box<dyn WriteSeek>,
        options: &WriterOptions,
    ) -> Result<Box<dyn AudioWriter>, FormatError> {
        self.check_spec(options.spec())?;
        Err(FormatError::unsupported(
            "Ogg Vorbis writing arrives with WP-2.2-01 B4",
        ))
    }
}

#[cfg(test)]
mod tests;
