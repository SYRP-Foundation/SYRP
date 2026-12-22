// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fallback for targets without a backend: every promotion is refused.

use syrp_thread::RealtimeOptions;

use crate::{Refusal, SchedulingGrant};

/// Has no values: nothing is ever changed, so nothing needs undoing.
#[derive(Debug)]
pub(crate) enum Restore {}

pub(crate) fn enter_realtime(
    _: &RealtimeOptions,
) -> Result<(SchedulingGrant, Option<Restore>), Refusal> {
    Err(Refusal::new(None))
}
