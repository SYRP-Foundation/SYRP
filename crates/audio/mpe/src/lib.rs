// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI Polyphonic Expression for Syrp (master plan §5.2, layer L3), in the role of the MPE
//! classes of JUCE's `juce_audio_basics`.
//!
//! MPE gives every sounding note its own MIDI channel, so pitch bend, pressure and timbre
//! (controller 74) act on single notes. Channels are grouped in at most two zones, each with
//! a master channel whose messages act on the whole zone.
//!
//! - [`value`]: [`MpeValue`], a 14-bit controller value.
//! - [`note`]: [`MpeNote`], the expression state of one note.
//!
//! ```
//! use syrp_mpe::{MpeNote, MpeValue};
//! let note = MpeNote::new(1, 2, 60, MpeValue::from_7bit(100)?)?
//!     .with_total_pitchbend_semitones(0.5)?;
//! assert!(note.frequency_hz(440.0) > 261.63);
//! # Ok::<(), syrp_mpe::MpeError>(())
//! ```

mod error;
pub mod note;
pub mod value;

pub use error::MpeError;
pub use note::{MpeKeyState, MpeNote};
pub use value::MpeValue;
