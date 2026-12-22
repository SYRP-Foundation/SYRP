// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio workgroups for audio threads (master plan §4.10 and §5.4).
//!
//! [`AudioWorkgroup`] is a handle to an OS workgroup: a set of threads that meet one audio
//! deadline together. Only Apple systems have them (macOS 11, iOS 14); everywhere else a
//! workgroup is empty, and joining an empty workgroup does nothing, so callers need no
//! platform branches. [`AudioWorkgroup::join`] returns a [`WorkgroupToken`] that leaves on
//! drop.
//!
//! Joining and leaving call into the OS: do them when a thread starts, ends or idles, never
//! inside an audio callback.
//!
//! ```
//! use syrp_audio_workgroup::AudioWorkgroup;
//!
//! let device_workgroup = AudioWorkgroup::default(); // from the device or the plugin host
//! std::thread::spawn(move || {
//!     let token = device_workgroup.join()?;
//!     // ... process blocks until told to stop ...
//!     drop(token);
//!     Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
//! })
//! .join()
//! .unwrap()
//! .unwrap();
//! ```

mod error;
mod os;
mod workgroup;

pub use error::WorkgroupError;
pub use syrp_error::Diagnostic;
pub use workgroup::{AudioWorkgroup, WorkgroupToken};
