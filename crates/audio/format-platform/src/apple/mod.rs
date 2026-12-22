// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `CoreAudioFormat`: AudioToolbox behind the `AudioFormat` contract.

use objc2_audio_toolbox as at;
use syrp_format_api::{
    AudioFormat, AudioReader, AudioWriter, FormatError, ReadSeek, WriteSeek, WriterOptions,
};

use crate::PlatformError;

mod meta;
mod reader;
mod sys;

pub use reader::CoreAudioReader;

/// A hint about what kind of file a stream holds.
///
/// AudioToolbox identifies most files from their contents. The hint helps with streams it
/// cannot identify that way, such as raw AAC (ADTS) and AC-3.
///
/// ```
/// use syrp_format_platform::{CoreAudioFormat, StreamKind};
/// let adts = CoreAudioFormat::with_hint(StreamKind::AacAdts);
/// # let _ = adts;
/// ```
#[doc(alias = "CoreAudioFormat::StreamKind")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StreamKind {
    /// No hint: AudioToolbox identifies the stream.
    #[default]
    Unknown,
    /// AIFF.
    Aiff,
    /// AIFF-C.
    Aifc,
    /// WAV.
    Wave,
    /// Sound Designer II.
    SoundDesigner2,
    /// NeXT or Sun audio (`.au`, `.snd`).
    Next,
    /// MPEG audio layer 3.
    Mp3,
    /// MPEG audio layer 2.
    Mp2,
    /// MPEG audio layer 1.
    Mp1,
    /// AC-3.
    Ac3,
    /// AAC in an ADTS stream.
    AacAdts,
    /// MPEG-4 (`.mp4`).
    Mpeg4,
    /// MPEG-4 audio (`.m4a`).
    M4a,
    /// MPEG-4 audiobook (`.m4b`).
    M4b,
    /// Core Audio Format.
    Caf,
    /// 3GPP.
    ThreeGp,
    /// 3GPP2.
    ThreeGp2,
    /// AMR.
    Amr,
}

impl StreamKind {
    /// AudioToolbox's file type id; 0 means "no hint".
    fn file_type(self) -> u32 {
        match self {
            Self::Unknown => 0,
            Self::Aiff => at::kAudioFileAIFFType,
            Self::Aifc => at::kAudioFileAIFCType,
            Self::Wave => at::kAudioFileWAVEType,
            Self::SoundDesigner2 => at::kAudioFileSoundDesigner2Type,
            Self::Next => at::kAudioFileNextType,
            Self::Mp3 => at::kAudioFileMP3Type,
            Self::Mp2 => at::kAudioFileMP2Type,
            Self::Mp1 => at::kAudioFileMP1Type,
            Self::Ac3 => at::kAudioFileAC3Type,
            Self::AacAdts => at::kAudioFileAAC_ADTSType,
            Self::Mpeg4 => at::kAudioFileMPEG4Type,
            Self::M4a => at::kAudioFileM4AType,
            Self::M4b => at::kAudioFileM4BType,
            Self::Caf => at::kAudioFileCAFType,
            Self::ThreeGp => at::kAudioFile3GPType,
            Self::ThreeGp2 => at::kAudioFile3GP2Type,
            Self::Amr => at::kAudioFileAMRType,
        }
    }
}

/// Every audio file AudioToolbox has a codec for, such as `.m4a`, `.mp3` and `.caf`.
/// Read-only; macOS and iOS only.
///
/// The name and the extension list are Syrp's choice, because the public `CoreAudioFormat`
/// documentation gives neither; the extensions cover the kinds in [`StreamKind`].
///
/// PCM and Apple Lossless decode exactly. The tests hold AAC that AudioToolbox encodes at its
/// default bit rate to a signal-to-noise ratio above 30 dB against the original.
///
/// ```
/// use syrp_format_api::AudioFormat;
/// use syrp_format_platform::CoreAudioFormat;
/// let format = CoreAudioFormat::new();
/// assert!(format.matches_extension("take.M4A"));
/// assert!(!format.can_read(b"not an audio file, just some words that go on for a while...."));
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CoreAudioFormat {
    hint: StreamKind,
}

impl CoreAudioFormat {
    /// The format, identifying each stream from its contents.
    ///
    /// ```
    /// let format = syrp_format_platform::CoreAudioFormat::new();
    /// # let _ = format;
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self {
            hint: StreamKind::Unknown,
        }
    }

    /// The format, telling AudioToolbox what kind of file to expect.
    ///
    /// ```
    /// use syrp_format_platform::{CoreAudioFormat, StreamKind};
    /// assert_eq!(CoreAudioFormat::with_hint(StreamKind::Unknown), CoreAudioFormat::new());
    /// ```
    #[must_use]
    pub const fn with_hint(hint: StreamKind) -> Self {
        Self { hint }
    }

    /// Opens `input`, keeping the typed error that
    /// [`create_reader`](AudioFormat::create_reader) turns into a [`FormatError`].
    ///
    /// # Errors
    /// Any [`PlatformError`] except `ReadOnly` and `EndsEarly`.
    ///
    /// ```
    /// use syrp_format_platform::{CoreAudioFormat, PlatformError};
    /// let input = Box::new(std::io::Cursor::new(vec![0u8; 256]));
    /// let err = CoreAudioFormat::new().open(input).unwrap_err();
    /// assert!(err.status().is_some());
    /// ```
    pub fn open(&self, input: Box<dyn ReadSeek>) -> Result<CoreAudioReader, PlatformError> {
        CoreAudioReader::open(input, self.hint.file_type())
    }
}

impl AudioFormat for CoreAudioFormat {
    fn name(&self) -> &str {
        "Core Audio file"
    }

    fn file_extensions(&self) -> &[&str] {
        &[
            "m4a", "mp3", "aac", "caf", "mp4", "m4b", "wav", "aif", "aiff", "aifc", "au", "snd",
            "sd2", "mp2", "mp1", "ac3", "3gp", "3g2", "amr",
        ]
    }

    /// Empty: this format does not write.
    fn sample_rates(&self) -> &[u32] {
        &[]
    }

    /// Empty: this format does not write.
    fn bit_depths(&self) -> &[u32] {
        &[]
    }

    /// Asks AudioToolbox to open `header` as if it were the whole file. A header it recognises
    /// but finds cut short counts as readable, and so does any MPEG-4 header (`ftyp`), because
    /// AudioToolbox cannot identify one whose index lies further on.
    fn can_read(&self, header: &[u8]) -> bool {
        header.get(4..8) == Some(b"ftyp") || sys::recognises(header, self.hint.file_type())
    }

    fn create_reader(&self, input: Box<dyn ReadSeek>) -> Result<Box<dyn AudioReader>, FormatError> {
        Ok(Box::new(self.open(input)?))
    }

    /// Always `SYRP-FORMAT-0003`, with `SYRP-FORMAT-0404` in the reason: read-only.
    fn create_writer(
        &self,
        _output: Box<dyn WriteSeek>,
        _options: &WriterOptions,
    ) -> Result<Box<dyn AudioWriter>, FormatError> {
        Err(PlatformError::ReadOnly.into())
    }
}
