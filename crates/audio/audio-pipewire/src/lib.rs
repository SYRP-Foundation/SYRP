//! The Syrp PipeWire audio backend.
//!
//! Audio sinks and sources of a PipeWire daemon become audio devices behind
//! [`syrp_device_api::AudioDeviceType`]. JUCE has no PipeWire device type; this backend is
//! Syrp's own. This first part has the errors, the model of the daemon's graph and the process
//! engine; the binding to libpipewire and the public device type follow.
//!
//! ```
//! use syrp_audio_pipewire::PipeWireError;
//! assert_eq!(PipeWireError::Unavailable.to_string(), "PipeWire is not available on this machine");
//! ```

#[allow(dead_code, reason = "the device type that uses it follows")]
mod engine;
mod error;
#[allow(dead_code, reason = "the device type that uses it follows")]
mod graph;
#[allow(dead_code, reason = "the device type that uses it follows")]
mod seam;

#[cfg(test)]
mod tests;

pub use error::PipeWireError;
