// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio files decoded by the operating system, behind the `syrp-format-api` contract
//! (master plan §4.8).
//!
//! | Target | Format | Decoder |
//! |---|---|---|
//! | macOS, iOS | `CoreAudioFormat` | AudioToolbox (`AudioFile`, `ExtAudioFile`) |
//! | Windows | `WindowsMediaAudioFormat` | Media Foundation |
//! | others | nothing: this crate is empty | |
//!
//! Which files open depends on the OS version's codecs: typically AAC and Apple Lossless in
//! MPEG-4, MP3, CAF, WAV and AIFF on Apple systems. For the same result everywhere, use Syrp's
//! own codec crates.
//!
//! # Reading
//! - Samples reach the caller as the OS decodes them to 32-bit float. That is exact for
//!   integer PCM and Apple Lossless up to 24 bits and for 32-bit float PCM; 32-bit integer and
//!   64-bit float files are rounded to 32-bit float.
//! - The length is in frames without the codec's priming and remainder frames.
//! - Seeks are frame-exact. For codecs whose packets depend on earlier ones the reader starts
//!   a few packets early and discards, so a read after a seek equals the same part of one
//!   long read.
//! - An error of the stream itself is reported as `SYRP-FORMAT-0001`, even though the OS call
//!   that hit it fails with a status of its own.

#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", windows)),
    allow(dead_code, reason = "only the OS backends use it; tested everywhere")
)]
mod bridge;
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", windows)),
    allow(dead_code, reason = "only the OS backends use it; tested everywhere")
)]
mod error;
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios")),
    allow(
        dead_code,
        reason = "only the Core Audio backend uses it; tested everywhere"
    )
)]
mod info;
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", windows)),
    allow(dead_code, reason = "only the OS backends use it; tested everywhere")
)]
mod layout;

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use apple::{CoreAudioFormat, CoreAudioReader, StreamKind};
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use self::windows::{WindowsMediaAudioFormat, WindowsMediaReader};
#[cfg(any(target_os = "macos", target_os = "ios", windows))]
pub use error::PlatformError;
