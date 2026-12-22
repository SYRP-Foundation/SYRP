// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `WindowsMediaAudioFormat`: Media Foundation behind the `AudioFormat` contract.

use syrp_format_api::{
    AudioFormat, AudioReader, AudioWriter, FormatError, ReadSeek, WriteSeek, WriterOptions,
};

use crate::PlatformError;

mod api;
mod reader;
mod stream;
mod tags;

pub use reader::WindowsMediaReader;

/// Every audio file Media Foundation has a codec for, such as `.wma`, `.mp3` and `.m4a`.
/// Read-only; Windows only.
///
/// The name, the extension list and the signatures
/// [`can_read`](AudioFormat::can_read) looks for are Syrp's choice, because the public
/// `WindowsMediaAudioFormat` documentation gives none of them. They follow Microsoft's list of
/// media formats Media Foundation supports.
///
/// 16-bit PCM decodes exactly. The tests hold AAC that Media Foundation encodes at 192 kbit/s
/// to a signal-to-noise ratio above 15 dB against the original (19.8 dB when measured on
/// Windows Server 2025; the encoder's silent first frames account for most of the noise).
///
/// ```
/// use syrp_format_api::AudioFormat;
/// use syrp_format_platform::WindowsMediaAudioFormat;
/// let format = WindowsMediaAudioFormat::new();
/// assert!(format.matches_extension("take.WMA"));
/// assert!(format.can_read(b"\0\0\0\x20ftypM4A "));
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowsMediaAudioFormat {
    _private: (),
}

impl WindowsMediaAudioFormat {
    /// The format.
    ///
    /// ```
    /// let format = syrp_format_platform::WindowsMediaAudioFormat::new();
    /// # let _ = format;
    /// ```
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }

    /// Opens `input`, keeping the typed error that
    /// [`create_reader`](AudioFormat::create_reader) turns into a [`FormatError`].
    ///
    /// # Errors
    /// Any [`PlatformError`] except `ReadOnly` and `EndsEarly`.
    ///
    /// ```
    /// use syrp_format_platform::WindowsMediaAudioFormat;
    /// let input = Box::new(std::io::Cursor::new(vec![0u8; 256]));
    /// let err = WindowsMediaAudioFormat::new().open(input).unwrap_err();
    /// assert!(err.status().is_some());
    /// ```
    pub fn open(&self, input: Box<dyn ReadSeek>) -> Result<WindowsMediaReader, PlatformError> {
        WindowsMediaReader::open(input)
    }
}

/// The first bytes of an ASF file: its header object's GUID.
const ASF: [u8; 16] = [
    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];

/// The usual extension for a file that starts with `header`, or `None` when the bytes match no
/// signature this crate knows.
fn kind_of(header: &[u8]) -> Option<&'static str> {
    match header {
        h if h.starts_with(&ASF) => Some("wma"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'A',
            b'V',
            b'E',
            ..,
        ] => Some("wav"),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some("m4a"),
        [b'I', b'D', b'3', ..] => Some("mp3"),
        // The MPEG frame sync; layer bits of 0 mean ADTS.
        [0xFF, b, ..] if b & 0xF6 == 0xF0 => Some("aac"),
        [0xFF, b, ..] if b & 0xE0 == 0xE0 && *b != 0xFF => Some("mp3"),
        _ => None,
    }
}

impl AudioFormat for WindowsMediaAudioFormat {
    fn name(&self) -> &str {
        "Windows Media audio file"
    }

    fn file_extensions(&self) -> &[&str] {
        &[
            "wma", "mp3", "m4a", "aac", "mp4", "wav", "asf", "adts", "3gp", "3g2",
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

    /// True for the signatures of ASF, WAV, MPEG-4 (`ftyp`), an ID3v2 tag, or an MPEG audio or
    /// ADTS frame. It does not start Media Foundation.
    fn can_read(&self, header: &[u8]) -> bool {
        kind_of(header).is_some()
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
