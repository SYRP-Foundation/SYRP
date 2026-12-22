// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FormatsError`].

use std::fmt;
use std::io;
use std::ops::Range;
use std::path::PathBuf;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_format_api::FormatError;

/// Errors from opening and buffering audio files, catalogued in `errors/format.toml`.
///
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_formats::AudioFormatManager;
/// let missing = std::path::Path::new("no/such/file.wav");
/// let error = AudioFormatManager::new().create_reader_for_path(missing).err().unwrap();
/// assert_eq!(error.code().as_str(), "SYRP-FORMAT-0500");
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum FormatsError {
    /// An audio file could not be opened (`SYRP-FORMAT-0500`).
    #[non_exhaustive]
    OpenFile {
        /// The file that was asked for.
        path: PathBuf,
        /// What the operating system said.
        source: io::Error,
    },
    /// The stream failed while its format was being looked for (`SYRP-FORMAT-0501`).
    Stream(io::Error),
    /// A format recognised the content, but no format could open it (`SYRP-FORMAT-0502`).
    #[non_exhaustive]
    Unreadable {
        /// Name of the first format that recognised the content.
        format: String,
        /// Why that format could not open it.
        source: FormatError,
    },
    /// The memory for a read-ahead buffer could not be allocated (`SYRP-FORMAT-0503`).
    #[non_exhaustive]
    BufferTooLarge {
        /// The number of channels to buffer.
        channels: usize,
        /// The number of frames to buffer.
        frames: usize,
    },
    /// A file could not be mapped into memory (`SYRP-FORMAT-0504`).
    #[non_exhaustive]
    Map {
        /// The file that was asked for.
        path: PathBuf,
        /// Why it could not be mapped.
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// Frames outside the mapped section were asked for (`SYRP-FORMAT-0505`). Readers return
    /// this as the text of a [`FormatError`], because the reader contract fixes the type.
    #[non_exhaustive]
    NotMapped {
        /// The frames asked for.
        wanted: Range<u64>,
        /// The frames that are mapped.
        mapped: Range<u64>,
    },
    /// The memory for a sampler sound could not be allocated (`SYRP-FORMAT-0506`).
    #[non_exhaustive]
    SoundTooLarge {
        /// The number of channels to load.
        channels: usize,
        /// The number of frames to load.
        frames: u64,
    },
    /// A format could not open or read the content; carries the format's own code.
    Format(FormatError),
}

impl fmt::Display for FormatsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenFile { path, source } => {
                write!(f, "cannot open the audio file {}: {source}", path.display())
            }
            Self::Stream(source) => write!(f, "cannot read the audio stream: {source}"),
            Self::Unreadable { format, source } => {
                write!(
                    f,
                    "this looks like a {format} but cannot be opened: {source}"
                )
            }
            Self::BufferTooLarge { channels, frames } => write!(
                f,
                "cannot allocate a read-ahead buffer of {channels} channels and {frames} frames"
            ),
            Self::Map { path, source } => {
                write!(f, "cannot map the audio file {}: {source}", path.display())
            }
            Self::NotMapped { wanted, mapped } => write!(
                f,
                "frames {wanted:?} were asked for, but only {mapped:?} are mapped"
            ),
            Self::SoundTooLarge { channels, frames } => write!(
                f,
                "cannot allocate a sampler sound of {channels} channels and {frames} frames"
            ),
            Self::Format(source) => write!(f, "cannot read the audio file: {source}"),
        }
    }
}

impl std::error::Error for FormatsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::OpenFile { source, .. } | Self::Stream(source) => Some(source),
            Self::Unreadable { source, .. } | Self::Format(source) => Some(source),
            Self::Map { source, .. } => Some(&**source),
            Self::BufferTooLarge { .. } | Self::NotMapped { .. } | Self::SoundTooLarge { .. } => {
                None
            }
        }
    }
}

impl Diagnostic for FormatsError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::OpenFile { .. } => "SYRP-FORMAT-0500",
            Self::Stream(_) => "SYRP-FORMAT-0501",
            Self::Unreadable { .. } => "SYRP-FORMAT-0502",
            Self::BufferTooLarge { .. } => "SYRP-FORMAT-0503",
            Self::Map { .. } => "SYRP-FORMAT-0504",
            Self::NotMapped { .. } => "SYRP-FORMAT-0505",
            Self::SoundTooLarge { .. } => "SYRP-FORMAT-0506",
            Self::Format(source) => return source.code(),
        })
    }
}
