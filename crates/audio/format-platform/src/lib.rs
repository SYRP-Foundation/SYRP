// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio files decoded by the operating system, behind the `syrp-format-api` contract
//! (master plan §4.8).
//!
//! | Target | Format | Decoder |
//! |---|---|---|
//! | macOS, iOS | `CoreAudioFormat` (not built yet) | AudioToolbox |
//! | Windows | `WindowsMediaAudioFormat` (not built yet) | Media Foundation |
//! | others | nothing: this crate is empty | |
//!
//! So far this crate holds the parts both backends share: the error type, the bridge from a
//! seekable stream to the OS's read callbacks, and the mapping of channel labels.
//!
//! An error of the stream itself is reported as `SYRP-FORMAT-0001`, even though the OS call
//! that hit it fails with a status of its own.

// The backends that use these modules arrive with the next increments; the modules are
// compiled and tested on every OS.
#[allow(dead_code, reason = "used by the OS backends, which are not built yet")]
mod bridge;
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", windows)),
    allow(dead_code, reason = "exported only where there is a backend")
)]
mod error;
#[allow(dead_code, reason = "used by the OS backends, which are not built yet")]
mod layout;

#[cfg(any(target_os = "macos", target_os = "ios", windows))]
pub use error::PlatformError;
