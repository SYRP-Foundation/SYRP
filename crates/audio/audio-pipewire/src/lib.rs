//! The Syrp PipeWire audio backend.
//!
//! Audio sinks and sources of a PipeWire daemon become audio devices behind
//! [`syrp_device_api::AudioDeviceType`]. JUCE has no PipeWire device type; this backend is
//! Syrp's own. So far it has the errors, the model of the daemon's graph, the process
//! engine and the binding to libpipewire; the public device type follows.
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
#[cfg(target_os = "linux")]
#[allow(dead_code, reason = "the device type that uses it follows")]
mod sys;

#[cfg(test)]
mod tests;

pub use error::PipeWireError;
