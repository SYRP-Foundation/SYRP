// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Linux: nice values, `/proc` and `xdg-open`.

use std::ffi::OsStr;
use std::{fs, io};

use super::{ProcessPriority, run_opener};
use crate::error::Refusal;

pub(super) fn set_priority(priority: ProcessPriority) -> Result<(), Refusal> {
    let nice = match priority {
        ProcessPriority::Low => 10,
        ProcessPriority::Normal => 0,
        ProcessPriority::High => -10,
        ProcessPriority::Realtime => -20,
    };
    let mut result = Ok(());
    for task in fs::read_dir("/proc/self/task")? {
        let Some(thread) = task?.file_name().to_str().and_then(|id| id.parse().ok()) else {
            continue;
        };
        // SAFETY: `setpriority` takes only integers. On Linux, `PRIO_PROCESS` with a thread id
        // sets the nice value of that one thread.
        if unsafe { libc::setpriority(libc::PRIO_PROCESS, thread, nice) } != 0 {
            let e = io::Error::last_os_error();
            // A thread that has ended since the listing does not matter.
            if e.raw_os_error() != Some(libc::ESRCH) {
                result = Err(e.into());
            }
        }
    }
    result
}

pub(super) fn is_foreground_process() -> bool {
    true
}

pub(super) fn make_foreground_process() -> bool {
    false
}

pub(super) fn is_running_under_debugger() -> bool {
    fs::read_to_string("/proc/self/status").is_ok_and(|status| has_tracer(&status))
}

/// Whether the text of `/proc/<pid>/status` names a tracer. Its `TracerPid` is 0 without one.
fn has_tracer(status: &str) -> bool {
    let tracer = status.lines().find_map(|l| l.strip_prefix("TracerPid:"));
    tracer.is_some_and(|id| id.trim() != "0")
}

pub(super) fn terminate(code: u8) -> ! {
    // SAFETY: `_exit` has no preconditions. It ends the process without running any handler.
    unsafe { libc::_exit(code.into()) }
}

pub(super) fn open_document(target: &OsStr, _: &str, _: &[String]) -> Result<(), Refusal> {
    run_opener(&["xdg-open".as_ref(), target])
}

#[cfg(test)]
mod tests {
    use super::has_tracer;

    #[test]
    fn b4_a_tracer_is_seen_as_a_debugger() {
        assert!(has_tracer("Name:\ta\nTracerPid:\t123\nUid:\t0\n"));
        assert!(!has_tracer("Name:\ta\nTracerPid:\t0\nUid:\t0\n"));
        assert!(!has_tracer("Name:\ta\n"));
    }
}
