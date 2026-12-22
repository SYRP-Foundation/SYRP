//! The Syrp PipeWire audio backend.
//!
//! [`PipeWireDeviceType`] implements [`syrp_device_api::AudioDeviceType`] over a PipeWire
//! daemon: audio sinks and sources are devices, and opening one creates a node of our own with a
//! port per active channel, linked to the device's ports. JUCE has no PipeWire device type; this
//! backend is Syrp's own. libpipewire is loaded at run time, so programs start on machines
//! without PipeWire and simply find no devices. Only Linux has a real daemon; elsewhere the
//! backend builds and reports [`PipeWireError::Unavailable`].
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

mod device;
mod device_type;
// Only the Linux build has a data thread; elsewhere just the tests run cycles and events.
#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "no daemon here"))]
mod engine;
mod error;
#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "no daemon here"))]
mod graph;
#[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "no daemon here"))]
mod seam;
#[cfg(target_os = "linux")]
mod sys;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use device::PipeWireDevice;
pub use device_type::{PipeWireDeviceType, PipeWireOptions};
pub use error::PipeWireError;
