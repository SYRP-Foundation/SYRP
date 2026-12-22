//! The Syrp PipeWire audio backend.
//!
//! [`PipeWireDeviceType`] lists the audio sinks and sources of a PipeWire daemon and reports
//! changes; opening them follows. JUCE has no PipeWire device type; this backend is Syrp's own.
//! libpipewire is loaded at run time, so programs start on machines without PipeWire and simply
//! find no devices. Only Linux has a real daemon; elsewhere the backend builds and reports
//! [`PipeWireError::Unavailable`].
//!
//! ```
//! use syrp_audio_pipewire::{PipeWireDeviceType, PipeWireError};
//! let pipewire = PipeWireDeviceType::new();
//! match pipewire.probe() {
//!     Ok(()) => println!("PipeWire is running"),
//!     Err(PipeWireError::Unavailable) => println!("PipeWire is not installed"),
//!     Err(e) => println!("{e}"),
//! }
//! ```

#![allow(dead_code, reason = "opening devices, which uses the rest, follows")]

mod device_type;
mod engine;
mod error;
mod graph;
mod seam;
#[cfg(target_os = "linux")]
mod sys;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use device_type::{PipeWireDeviceType, PipeWireOptions};
pub use error::PipeWireError;
