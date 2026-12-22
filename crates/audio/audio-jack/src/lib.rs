//! The Syrp JACK audio backend.
//!
//! [`JackDeviceType`] implements [`syrp_device_api::AudioDeviceType`] over a JACK server: every
//! other client with audio ports is a device, and opening one creates a client of our own with
//! a port per active channel. libjack is loaded at run time, so programs start on machines
//! without JACK and simply find no devices. Only Linux has a real server; elsewhere the backend
//! builds and reports [`JackError::Unavailable`].
//!
//! ```
//! use syrp_audio_jack::{JackDeviceType, JackError};
//! let jack = JackDeviceType::new();
//! match jack.probe() {
//!     Ok(()) => println!("JACK is running"),
//!     Err(JackError::Unavailable) => println!("JACK is not installed"),
//!     Err(e) => println!("{e}"),
//! }
//! ```

// Without a server only the tests run cycles, make ports and send events.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "no server here"))]

mod device;
mod device_type;
mod engine;
mod error;
mod port;
mod server;
#[cfg(target_os = "linux")]
mod sys;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub use device::JackDevice;
pub use device_type::{JackDeviceType, JackOptions};
pub use error::JackError;
pub use port::{JackPort, PortDirection};
