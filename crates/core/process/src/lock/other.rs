// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Targets without locks between processes. `lock` returns before it gets here.

use std::time::Instant;

use crate::error::Refusal;

/// Never made here.
pub(super) enum Held {}

pub(super) fn acquire(_: &str, _: Option<Instant>) -> Result<Option<Held>, Refusal> {
    Err(Refusal::new("unsupported"))
}
