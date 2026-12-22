// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Other targets. The functions that can fail return before they get here.

use std::ffi::OsStr;

use super::ProcessPriority;
use crate::error::Refusal;

pub(super) fn set_priority(_: ProcessPriority) -> Result<(), Refusal> {
    Err(Refusal::new("unsupported"))
}

pub(super) fn is_foreground_process() -> bool {
    true
}

pub(super) fn make_foreground_process() -> bool {
    false
}

pub(super) fn is_running_under_debugger() -> bool {
    false
}

pub(super) fn terminate(code: u8) -> ! {
    std::process::exit(code.into())
}

pub(super) fn open_document(_: &OsStr, _: &str, _: &[String]) -> Result<(), Refusal> {
    Err(Refusal::new("unsupported"))
}
