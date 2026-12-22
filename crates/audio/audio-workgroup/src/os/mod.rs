// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Platform code. Each backend provides:
//!
//! - `enter_realtime`, which schedules the calling thread and returns the grant plus a
//!   `Restore` whose drop, on the same thread, undoes it (`None` when nothing changed);
//! - `RawWorkgroup` and `RawToken`. Systems without workgroups share `no_workgroup`, whose
//!   types have no values, so every workgroup there is empty by construction.

#[cfg(target_vendor = "apple")]
mod apple;
#[cfg(target_vendor = "apple")]
pub(crate) use apple::*;

#[cfg(not(target_vendor = "apple"))]
mod no_workgroup;
#[cfg(not(target_vendor = "apple"))]
pub(crate) use no_workgroup::*;

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) use linux::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
mod other;
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
pub(crate) use other::*;

// rtkit is a desktop Linux service. Its decisions are tested everywhere, against a mock.
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod rtkit;
#[cfg(target_os = "linux")]
mod rtkit_bus;

/// The last OS error code of the calling thread.
#[allow(dead_code)] // Apple and fallback backends return their codes directly
fn last_error() -> Option<i32> {
    std::io::Error::last_os_error().raw_os_error()
}
