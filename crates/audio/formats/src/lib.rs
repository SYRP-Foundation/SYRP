// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio file playback for Syrp (WP-2.2-05): from a file on disk to something an app plays.
//!
//! [`AudioFormatManager`] holds the known [`AudioFormat`](syrp_format_api::AudioFormat)s and opens a
//! file with whichever one recognises its content.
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

mod error;
mod manager;

pub use error::FormatsError;
pub use manager::{AudioFormatManager, HEADER_PREFIX};
