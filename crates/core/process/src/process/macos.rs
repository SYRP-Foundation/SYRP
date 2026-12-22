// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! macOS: nice values, `NSRunningApplication`, `proc_pidinfo` and `open`.

use std::ffi::OsStr;
use std::io;

use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

use super::{ProcessPriority, run_opener};
use crate::error::Refusal;

/// `PROC_FLAG_TRACED` from the SDK's `sys/proc_info.h`: the process is being traced.
const PROC_FLAG_TRACED: u32 = 2;

pub(super) fn set_priority(priority: ProcessPriority) -> Result<(), Refusal> {
    let nice = match priority {
        ProcessPriority::Low => 10,
        ProcessPriority::Normal => 0,
        ProcessPriority::High => -10,
        ProcessPriority::Realtime => -20,
    };
    // SAFETY: `setpriority` takes only integers; process 0 is the calling process.
    match unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error().into()),
    }
}

pub(super) fn is_foreground_process() -> bool {
    NSRunningApplication::currentApplication().isActive()
}

pub(super) fn make_foreground_process() -> bool {
    NSRunningApplication::currentApplication()
        .activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows)
}

pub(super) fn is_running_under_debugger() -> bool {
    // SAFETY: `proc_bsdinfo` is a C struct of integers, for which zeros are valid.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of_val(&info) as libc::c_int;
    // SAFETY: the buffer is `size` writable bytes and has the type that `PROC_PIDTBSDINFO` fills
    // in. `getpid` has no preconditions.
    let filled = unsafe {
        let info = (&raw mut info).cast();
        libc::proc_pidinfo(libc::getpid(), libc::PROC_PIDTBSDINFO, 0, info, size)
    };
    filled == size && info.pbi_flags & PROC_FLAG_TRACED != 0
}

pub(super) fn terminate(code: u8) -> ! {
    // SAFETY: `_exit` has no preconditions. It ends the process without running any handler.
    unsafe { libc::_exit(code.into()) }
}

pub(super) fn open_document(target: &OsStr, _: &str, split: &[String]) -> Result<(), Refusal> {
    let mut args: Vec<&OsStr> = vec!["/usr/bin/open".as_ref(), target];
    if !split.is_empty() {
        args.push("--args".as_ref());
        args.extend(split.iter().map(OsStr::new));
    }
    run_opener(&args)
}
