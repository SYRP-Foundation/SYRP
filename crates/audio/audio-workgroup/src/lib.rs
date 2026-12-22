// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Audio workgroups and real-time scheduling for audio threads (master plan §4.10 and §5.4).
//!
//! - [`AudioWorkgroup`] is a handle to an OS workgroup: a set of threads that meet one audio
//!   deadline together. Only Apple systems have them (macOS 11, iOS 14); everywhere else a
//!   workgroup is empty, and joining an empty workgroup does nothing, so callers need no
//!   platform branches. [`AudioWorkgroup::join`] returns a [`WorkgroupToken`] that leaves on
//!   drop.
//! - [`promote_current_thread`] gives real-time scheduling to a thread that already runs, such
//!   as a backend's callback thread or a host's worker, and undoes it when the returned
//!   [`RtPromotion`] drops.
//! - [`spawn_audio_worker`] spawns a thread that is promoted before its body runs, and
//!   [`AudioWorkgroupContext`] keeps workers in the device's workgroup when it changes.
//!
//! Joining, leaving, promoting and undoing a promotion call into the OS: do them when a thread
//! starts, ends or idles, never inside an audio callback.
//!
//! ```
//! use syrp_audio_workgroup::{AudioWorkgroup, RealtimeRequest, promote_current_thread};
//!
//! let device_workgroup = AudioWorkgroup::default(); // from the device or the plugin host
//! std::thread::spawn(move || {
//!     let request = RealtimeRequest::for_audio(48_000.0, 128)?.with_workgroup(device_workgroup);
//!     let promotion = promote_current_thread(&request)?;
//!     println!("scheduling: {}", promotion.grant());
//!     // ... process blocks until told to stop ...
//!     Ok::<(), syrp_audio_workgroup::WorkgroupError>(())
//! })
//! .join()
//! .unwrap()
//! .unwrap();
//! ```

mod error;
mod os;
mod promote;
mod worker;
mod workgroup;

pub use error::WorkgroupError;
pub use promote::{
    RealtimeRequest, Refusal, RtKitFailure, RtPromotion, SchedulingGrant, promote_current_thread,
};
pub use syrp_error::Diagnostic;
pub use worker::{
    AudioWorkgroupContext, WorkgroupMembership, WorkgroupSubscription, spawn_audio_worker,
};
pub use workgroup::{AudioWorkgroup, WorkgroupToken};
