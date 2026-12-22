// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`SubsectionReader`].

use std::fmt;

use syrp_format_api::{AnyBlockMut, AudioReader, AudioSpec, FormatError, Metadata};

/// A window of another reader: frame 0 of this reader is frame `start` of the source, and
/// frames past the window read as zero, even where the source has audio.
///
/// A window that reaches past the end of the source is cut to what the source has, so
/// [`length`](AudioReader::length) is the number of frames that hold audio. The stream
/// description and metadata are the source's own; cue and loop positions in the metadata still
/// count from the start of the source (Syrp's choice).
///
/// ```
/// use syrp_audio_api::AudioBlockMut;
/// use syrp_format_api::{AudioReader, FormatError};
/// use syrp_formats::SubsectionReader;
/// /// Frames 100 to 200 of `file`.
/// fn chorus(file: Box<dyn AudioReader>, out: &mut [f32; 100]) -> Result<(), FormatError> {
///     let mut part = SubsectionReader::new(file, 100, 100);
///     part.read(AudioBlockMut::new(out, 1, 100, 100).expect("mono").into(), 0)
/// }
/// ```
#[doc(alias = "AudioSubsectionReader")]
pub struct SubsectionReader {
    source: Box<dyn AudioReader>,
    start: u64,
    length: u64,
}

impl fmt::Debug for SubsectionReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubsectionReader")
            .field("start", &self.start)
            .field("length", &self.length)
            .finish_non_exhaustive()
    }
}

impl SubsectionReader {
    /// The `length` frames of `source` from frame `start`, cut to the end of the source. A
    /// window that starts past the end is empty.
    ///
    /// ```
    /// use syrp_format_api::AudioReader;
    /// use syrp_formats::SubsectionReader;
    /// fn without_first_second(file: Box<dyn AudioReader>) -> SubsectionReader {
    ///     let start = file.spec().sample_rate() as u64;
    ///     SubsectionReader::new(file, start, u64::MAX)
    /// }
    /// ```
    #[must_use]
    pub fn new(source: Box<dyn AudioReader>, start: u64, length: u64) -> Self {
        let length = length.min(source.length().saturating_sub(start));
        Self {
            source,
            start,
            length,
        }
    }

    /// Gives the wrapped reader back.
    ///
    /// ```
    /// use syrp_format_api::AudioReader;
    /// use syrp_formats::SubsectionReader;
    /// fn whole(part: SubsectionReader) -> Box<dyn AudioReader> { part.into_inner() }
    /// ```
    #[must_use]
    pub fn into_inner(self) -> Box<dyn AudioReader> {
        self.source
    }
}

impl AudioReader for SubsectionReader {
    fn spec(&self) -> &AudioSpec {
        self.source.spec()
    }

    fn length(&self) -> u64 {
        self.length
    }

    fn metadata(&self) -> &Metadata {
        self.source.metadata()
    }

    fn read_samples(&mut self, dest: AnyBlockMut<'_>, start: u64) -> Result<(), FormatError> {
        // `read` keeps the range inside `0..length`, which `new` put inside the source, so the
        // source's own guarantees hold.
        self.source.read_samples(dest, self.start + start)
    }
}
