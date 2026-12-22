// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MP3 files behind the `syrp-format-api` contract: [`Mp3AudioFormat`] (JUCE's
//! `MP3AudioFormat`). Reading only: Layer III decoding wraps `symphonia`, and the frame
//! scan that gives the length and exact seeking is this crate's own code.

use syrp_format_api::{
    AudioFormat, AudioReader, AudioWriter, FormatError, ReadSeek, WriteSeek, WriterOptions,
};

mod error;
mod header;
mod id3;
mod reader;
mod scan;

pub use error::Mp3Error;

/// The MP3 format. Stateless, read-only.
///
/// ```
/// use syrp_format_api::AudioFormat;
/// use syrp_format_mp3::Mp3AudioFormat;
/// let fmt = Mp3AudioFormat::new();
/// assert_eq!(fmt.file_extensions(), &["mp3"]);
/// assert!(fmt.sample_rates().is_empty());
/// ```
#[doc(alias = "MP3AudioFormat")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mp3AudioFormat {
    _private: (),
}

impl Mp3AudioFormat {
    /// A new format value.
    ///
    /// ```
    /// let _ = syrp_format_mp3::Mp3AudioFormat::new();
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl AudioFormat for Mp3AudioFormat {
    fn name(&self) -> &str {
        "MP3 file"
    }

    fn file_extensions(&self) -> &[&str] {
        &["mp3"]
    }

    fn sample_rates(&self) -> &[u32] {
        &[]
    }

    fn bit_depths(&self) -> &[u32] {
        &[]
    }

    /// True for a stream that starts with an ID3v2 tag, or with a Layer III frame header
    /// followed, when `header` is long enough to show it, by a second header that agrees on
    /// version, sample rate and channel mode. When `header` ends inside the first frame the
    /// first header alone decides (Syrp's choice): hand over at least one frame length
    /// (up to 1,441 bytes) for the strict check.
    fn can_read(&self, header: &[u8]) -> bool {
        if header::id3v2_len(header).is_some() {
            return true;
        }
        let Some(first) = header::header_at(header, 0) else {
            return false;
        };
        let Some(len) = first.frame_len().filter(|_| first.layer3) else {
            return false;
        };
        if header.len() < len + 4 {
            return true;
        }
        header::header_at(header, len).is_some_and(|n| n.layer3 && n.consistent_with(&first))
    }

    fn create_reader(&self, input: Box<dyn ReadSeek>) -> Result<Box<dyn AudioReader>, FormatError> {
        Ok(Box::new(reader::Mp3Reader::open(input)?))
    }

    fn create_writer(
        &self,
        _output: Box<dyn WriteSeek>,
        _options: &WriterOptions,
    ) -> Result<Box<dyn AudioWriter>, FormatError> {
        Err(Mp3Error::ReadOnly.into())
    }
}
