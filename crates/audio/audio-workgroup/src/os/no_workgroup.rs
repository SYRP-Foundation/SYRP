// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Workgroup types for systems that have none.

use crate::WorkgroupError;

/// Has no values: no workgroup can exist here.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum RawWorkgroup {}

/// Has no values either.
pub(crate) enum RawToken {}

impl RawWorkgroup {
    pub(crate) fn as_ptr(&self) -> *const () {
        match *self {}
    }

    pub(crate) fn max_parallel_threads(&self) -> usize {
        match *self {}
    }

    pub(crate) fn join(&self) -> Result<RawToken, WorkgroupError> {
        match *self {}
    }
}
