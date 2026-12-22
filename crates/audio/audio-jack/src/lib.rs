//! The Syrp JACK audio backend.
//!
//! libjack is loaded at run time, so programs start on machines without JACK. Only Linux has a
//! real server; elsewhere the backend builds and reports [`JackError::Unavailable`].
//! [`JackDeviceType`] lists and connects a server's ports; playing audio comes next.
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

mod device_type;
mod error;
#[cfg_attr(
    not(target_os = "linux"),
    allow(dead_code, reason = "no server makes ports here")
)]
mod port;
#[allow(dead_code, reason = "the devices of the next increment use the rest")]
mod server;
#[cfg(target_os = "linux")]
#[allow(dead_code, reason = "the devices of the next increment use the rest")]
mod sys;

#[cfg(test)]
#[allow(dead_code, reason = "the devices of the next increment use the rest")]
mod mock;
#[cfg(test)]
mod tests;

pub use device_type::{JackDeviceType, JackOptions};
pub use error::JackError;
pub use port::{JackPort, PortDirection};
