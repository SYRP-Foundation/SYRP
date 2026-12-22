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
//! - Malformed input is a coded error in `SYRP-FORMAT-0100` to `0111`, never a panic. Each page
//!   is checksum-checked, and buffers grow only with bytes the input holds (`try_reserve`).
//!
//! - Metadata: Vorbis comment fields become [`Tag`](syrp_format_api::Tag)s in file order (names
//!   compared case-insensitively, others kept as written); the vendor string is
//!   `MetadataItem::Other("vendor", bytes)`, first.
//!
//! # Writing
//! Float blocks of 1 to 8 channels (canonical order, reordered to Vorbis's) go to libvorbis in
//! 4,096-frame chunks at a VBR quality from [`quality_options`](OggVorbisAudioFormat::quality_options),
//! so memory stays at the encoder's own buffering. Tags are written as the comment header;
//! `finish` flushes the last packet and the end-of-stream page. The stream serial is fixed, so
//! equal input gives equal bytes. Unsupported rates or channel counts are refused by
//! `check_spec` before any byte is written.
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
    AudioFormat, AudioReader, AudioSpec, AudioWriter, FormatError, ReadSeek, WriteSeek,
    WriterOptions,
};

mod error;
mod page;
mod reader;
mod setup_check;
mod tags;
mod writer;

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

    /// The encoder qualities [`WriterOptions::with_quality`] picks from, by index, lowest first.
    /// They are libvorbis's variable-bit-rate qualities -1 to 10 with their usual bit rate for
    /// 44.1 kHz stereo; `None` picks index 5 (quality 4). The list, its order and the default
    /// are Syrp's choice: the public `OggVorbisAudioFormat` documentation gives none.
    ///
    /// Signal-to-noise ratio of a decoded 1 s mono 44.1 kHz stream against its source, measured
    /// on Linux x86-64 (`tests/quality.rs` asserts these, 1 dB lower, on every platform). The
    /// sine is 1 kHz at amplitude 0.5; the noise burst is white noise after 4,000 silent frames,
    /// which a perceptual codec does not try to reproduce sample by sample.
    ///
    /// | Index | Quality | Sine (dB) | Noise burst (dB) |
    /// |---|---|---|---|
    /// | 0 | -1 | 28.7 | 1.8 |
    /// | 1 | 0 | 31.7 | 2.4 |
    /// | 2 | 1 | 34.9 | 3.3 |
    /// | 3 | 2 | 36.5 | 4.0 |
    /// | 4 | 3 | 36.3 | 4.4 |
    /// | 5 (default) | 4 | 38.6 | 5.0 |
    /// | 6 | 5 | 41.1 | 6.6 |
    /// | 7 | 6 | 41.3 | 13.2 |
    /// | 8 | 7 | 41.1 | 14.2 |
    /// | 9 | 8 | 41.0 | 15.9 |
    /// | 10 | 9 | 41.1 | 19.3 |
    /// | 11 | 10 | 39.9 | 29.4 |
    ///
    /// ```
    /// use syrp_audio_api::ChannelSet;
    /// use syrp_format_api::{AudioFormat, AudioSpec, SampleKind, WriterOptions};
    /// use syrp_format_ogg::OggVorbisAudioFormat;
    /// let qualities = OggVorbisAudioFormat::quality_options();
    /// assert_eq!(qualities.len(), 12);
    /// let spec = AudioSpec::new(44_100.0, ChannelSet::stereo(), 32, SampleKind::Float)?;
    /// let out = Box::new(std::io::Cursor::new(Vec::new()));
    /// let ogg = OggVorbisAudioFormat::new();
    /// assert!(ogg.create_writer(out, &WriterOptions::new(spec).with_quality(11)).is_ok());
    /// let out = Box::new(std::io::Cursor::new(Vec::new()));
    /// assert!(ogg.create_writer(out, &WriterOptions::new(spec).with_quality(12)).is_err());
    /// # Ok::<(), syrp_format_api::FormatError>(())
    /// ```
    #[doc(alias = "getQualityOptions")]
    #[must_use]
    pub const fn quality_options() -> &'static [&'static str] {
        &[
            "-1 (about 45 kbps)",
            "0 (about 64 kbps)",
            "1 (about 80 kbps)",
            "2 (about 96 kbps)",
            "3 (about 112 kbps)",
            "4 (about 128 kbps, default)",
            "5 (about 160 kbps)",
            "6 (about 192 kbps)",
            "7 (about 224 kbps)",
            "8 (about 256 kbps)",
            "9 (about 320 kbps)",
            "10 (about 500 kbps)",
        ]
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
        output: Box<dyn WriteSeek>,
        options: &WriterOptions,
    ) -> Result<Box<dyn AudioWriter>, FormatError> {
        self.check_spec(options.spec())?;
        Ok(Box::new(writer::OggWriter::create(output, options)?))
    }

    /// Like the default, plus: the format takes 1 to 8 channels (Vorbis I defines no layout
    /// beyond 8; Syrp's choice).
    fn check_spec(&self, spec: &AudioSpec) -> Result<(), FormatError> {
        let unsupported = if spec.channel_count() > 8 {
            "more than 8 channels"
        } else if !SAMPLE_RATES
            .iter()
            .any(|&r| f64::from(r) == spec.sample_rate())
        {
            "this sample rate"
        } else if !BIT_DEPTHS.contains(&spec.bits_per_sample()) {
            "this bit depth"
        } else {
            return Ok(());
        };
        Err(OggError::unsupported(unsupported).into())
    }
}

#[cfg(test)]
mod tests;
