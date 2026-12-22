// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Platform code. Each backend provides `RawWorkgroup` and `RawToken`. Systems without
//! workgroups share `no_workgroup`, whose types have no values, so every workgroup there is
//! empty by construction.

#[cfg(target_vendor = "apple")]
mod apple;
#[cfg(target_vendor = "apple")]
pub(crate) use apple::*;

#[cfg(not(target_vendor = "apple"))]
mod no_workgroup;
#[cfg(not(target_vendor = "apple"))]
pub(crate) use no_workgroup::*;
