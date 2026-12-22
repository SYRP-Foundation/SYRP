// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fallback for targets without a backend: every request is refused.

use std::time::Instant;

use crate::{Priority, RealtimeOptions, ThreadError};

/// Never constructed.
pub(crate) struct RealtimeToken;

pub(crate) fn set_priority(_: Priority) -> Result<(), Option<i32>> {
    Err(None)
}

pub(crate) fn enter_realtime(_: &RealtimeOptions) -> Result<RealtimeToken, Option<i32>> {
    Err(None)
}

pub(crate) fn set_affinity(_: u64) -> Result<(), ThreadError> {
    Err(ThreadError::AffinityUnsupported)
}

/// Precise waits fall back to `std::thread::sleep`.
pub(crate) struct PreciseSleeper;

impl PreciseSleeper {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn sleep_until(&mut self, deadline: Instant) {
        if let Some(left) = deadline.checked_duration_since(Instant::now()) {
            std::thread::sleep(left);
        }
    }
}
