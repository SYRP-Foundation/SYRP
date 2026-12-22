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
//! - [`zone`]: [`MpeZone`] and [`MpeZoneLayout`], which follows configuration messages.
//! - [`instrument`]: [`MpeInstrument`], which turns MIDI into notes with expression.
//! - [`messages`]: [`MpeMessages`], the messages that configure a device's zones.
//! - [`channels`]: [`MpeChannelAssigner`] and [`MpeChannelRemapper`], which choose channels.
//!
//! ```
//! use syrp_mpe::MpeZoneLayout;
//! let mut layout = MpeZoneLayout::new();
//! layout.set_lower_zone(8, 48, 2)?;
//! assert!(layout.is_active());
//! assert_eq!(layout.lower_zone().member_channels().collect::<Vec<_>>(), [2, 3, 4, 5, 6, 7, 8, 9]);
//! # Ok::<(), syrp_mpe::MpeError>(())
//! ```

pub mod channels;
mod error;
pub mod instrument;
pub mod messages;
pub mod note;
pub mod value;
pub mod zone;

pub use channels::{MpeChannelAssigner, MpeChannelRemapper};
pub use error::MpeError;
pub use instrument::{MpeInstrument, MpeInstrumentListener, MpeTrackingMode};
pub use messages::MpeMessages;
pub use note::{MpeKeyState, MpeNote};
pub use value::MpeValue;
pub use zone::{MpeZone, MpeZoneKind, MpeZoneLayout, MpeZoneLayoutListener};
