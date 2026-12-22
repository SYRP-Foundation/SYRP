//! The Syrp JACK audio backend.
//!
//! libjack is loaded at run time, so programs start on machines without JACK. Only Linux has a
//! real server; elsewhere the backend builds and reports [`JackError::Unavailable`]. This
//! first increment has the error type, the port description and the libjack binding; the device
//! type that uses them comes next.
//!
//! ```
//! use syrp_audio_jack::JackError;
//! use syrp_error::Diagnostic;
//! let e = JackError::Unavailable;
//! assert_eq!(e.code().as_str(), "SYRP-DEVICE-0500");
//! assert_eq!(e.to_string(), "JACK is not available on this machine");
//! ```

mod error;
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "used by the next increment")
)]
mod port;
#[allow(dead_code, reason = "the device type of the next increment uses it")]
mod server;
#[cfg(target_os = "linux")]
#[allow(dead_code, reason = "the device type of the next increment uses it")]
mod sys;

#[cfg(test)]
mod tests;

pub use error::JackError;
pub use port::{JackPort, PortDirection};
