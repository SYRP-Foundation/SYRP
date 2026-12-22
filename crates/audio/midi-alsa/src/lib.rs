// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The ALSA MIDI backend for Syrp (master plan §6): MIDI devices on Linux.
//!
//! The device type itself arrives with a later increment. This one has [`AlsaMidiError`] and
//! the parts that need no alsa-lib: event conversion, device ids, and the backend over a mock.

// Only tests use the OS-neutral modules until the Linux part arrives.
#[cfg(test)]
mod backend;
mod error;
#[cfg(test)]
mod event;
#[cfg(test)]
mod ports;
#[cfg(test)]
mod tests;

pub use error::AlsaMidiError;
