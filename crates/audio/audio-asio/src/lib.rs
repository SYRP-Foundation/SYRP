// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The ASIO audio backend for Windows (master plan §6), implementing the `syrp-device-api`
//! contract.
//!
//! So far it has the error type, the seam to a driver, the list of installed
//! drivers, the rules for sample rates and buffer sizes, sample conversion, and
//! the host side that drivers call. The device type follows. Syrp does not contain or download any part of Steinberg's ASIO SDK; see the
//! crate's `AGENTS.md`.
//!
//! ```
//! use syrp_audio_asio::AsioErrorKind;
//! assert_ne!(AsioErrorKind::BuiltWithoutSdk, AsioErrorKind::DeviceInUse);
//! ```

// The device type that uses these modules is the next increment of WP-2.2-09.
#![allow(dead_code)]

mod caps;
mod catalog;
mod driver;
mod error;
mod host;
mod sample;
#[cfg(test)]
mod tests;

pub use error::{AsioError, AsioErrorKind};
