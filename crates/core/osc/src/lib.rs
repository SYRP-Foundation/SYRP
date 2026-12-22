// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Open Sound Control 1.0: addresses, patterns and argument values. Messages, bundles, the
//! wire format and the sockets arrive in later increments of WP-1.2-10.
//!
//! ```
//! use syrp_osc::{OscAddress, OscAddressPattern, OscArgument};
//! let pattern = OscAddressPattern::new("/mixer/*/gain")?;
//! assert!(pattern.matches(&OscAddress::new("/mixer/1/gain")?));
//! assert!(OscArgument::from(0.5).is_float32());
//! # Ok::<(), syrp_osc::OscError>(())
//! ```
#![forbid(unsafe_code)]

mod address;
mod error;
mod types;

pub use address::{OscAddress, OscAddressPattern};
pub use error::OscError;
pub use syrp_error::Diagnostic;
pub use types::{OscArgument, OscColour, OscTimeTag, OscType};
