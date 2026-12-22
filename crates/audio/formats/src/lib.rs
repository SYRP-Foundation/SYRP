// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio file playback for Syrp (WP-2.2-05): from a file on disk to something an app plays.
//!
//! - [`AudioFormatManager`] holds the known [`AudioFormat`](syrp_format_api::AudioFormat)s and
//!   opens a file with whichever one recognises its content.
//! - [`SubsectionReader`] exposes a window of another reader.
//! - [`BufferingReader`] reads ahead on a background [`TimeSliceThread`](syrp_thread::TimeSliceThread).
//! - [`MemoryMappedReader`] reads a file through a memory mapping.
//! - [`ReaderSource`] plays a reader, and [`BufferingAudioSource`] makes it (or any other
//!   positionable source) fit for the audio thread.
//! - [`Sampler`] plays [`SamplerSound`]s from a
//!   [`VoicePool`](syrp_audio_basics::voice::VoicePool) of [`SamplerVoice`]s.
//!
//! ```
//! use syrp_formats::AudioFormatManager;
//! let mut formats = AudioFormatManager::new();
//! formats.register_basic_formats();
//! # #[cfg(feature = "wav")]
//! assert_eq!(formats.default_format().map(|f| f.name()), Some("WAV file"));
//! // Bytes no format recognises are not an error.
//! let reader = formats.create_reader_for_stream(Box::new(std::io::Cursor::new(b"not audio")))?;
//! assert!(reader.is_none());
//! # Ok::<(), syrp_formats::FormatsError>(())
//! ```

mod buffering_reader;
mod buffering_source;
mod error;
mod manager;
mod mapped;
mod reader_source;
mod sampler;
mod subsection;

pub use buffering_reader::BufferingReader;
pub use buffering_source::BufferingAudioSource;
pub use error::FormatsError;
pub use manager::{AudioFormatManager, HEADER_PREFIX};
pub use mapped::MemoryMappedReader;
pub use reader_source::ReaderSource;
pub use sampler::{NoteSet, Sampler, SamplerSound, SamplerVoice};
pub use subsection::SubsectionReader;
