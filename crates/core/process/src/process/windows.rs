// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Windows: priority classes, the foreground window, `IsDebuggerPresent` and `ShellExecuteW`.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::{io, ptr};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Diagnostics::Debug::IsDebuggerPresent;
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, HIGH_PRIORITY_CLASS,
    NORMAL_PRIORITY_CLASS, REALTIME_PRIORITY_CLASS, SetPriorityClass, TerminateProcess,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GW_HWNDNEXT, GW_OWNER, GetForegroundWindow, GetTopWindow, GetWindow, GetWindowThreadProcessId,
    IsWindowVisible, SW_SHOWNORMAL, SetForegroundWindow,
};

use super::ProcessPriority;
use crate::error::Refusal;

pub(super) fn set_priority(priority: ProcessPriority) -> Result<(), Refusal> {
    let class = match priority {
        ProcessPriority::Low => BELOW_NORMAL_PRIORITY_CLASS,
        ProcessPriority::Normal => NORMAL_PRIORITY_CLASS,
        ProcessPriority::High => HIGH_PRIORITY_CLASS,
        ProcessPriority::Realtime => REALTIME_PRIORITY_CLASS,
    };
    // SAFETY: `GetCurrentProcess` returns a handle that is always valid and needs no closing.
    if unsafe { SetPriorityClass(GetCurrentProcess(), class) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    // SAFETY: as above.
    match unsafe { GetPriorityClass(GetCurrentProcess()) } {
        granted if granted == class => Ok(()),
        _ => Err(Refusal::new("Windows granted a lower priority class")),
    }
}

pub(super) fn is_foreground_process() -> bool {
    // SAFETY: `GetForegroundWindow` has no preconditions. It may return null.
    is_ours(unsafe { GetForegroundWindow() })
}

/// Whether `window` belongs to this process. A window that is null or gone does not.
fn is_ours(window: HWND) -> bool {
    let mut owner = 0;
    // SAFETY: the call checks the window handle itself, and `owner` is writable.
    unsafe { GetWindowThreadProcessId(window, &mut owner) };
    owner == std::process::id()
}

pub(super) fn make_foreground_process() -> bool {
    // SAFETY: null asks for the topmost of all top-level windows.
    let mut window = unsafe { GetTopWindow(ptr::null_mut()) };
    while !window.is_null() {
        // SAFETY: these calls check the window handle themselves, so it does not matter if the
        // window has been closed since. A window without an owner is a main window.
        unsafe {
            if is_ours(window)
                && IsWindowVisible(window) != 0
                && GetWindow(window, GW_OWNER).is_null()
            {
                return SetForegroundWindow(window) != 0;
            }
            window = GetWindow(window, GW_HWNDNEXT);
        }
    }
    false
}

pub(super) fn is_running_under_debugger() -> bool {
    // SAFETY: `IsDebuggerPresent` has no preconditions.
    unsafe { IsDebuggerPresent() != 0 }
}

pub(super) fn terminate(code: u8) -> ! {
    // SAFETY: the handle of the current process is always valid, and may be used to end it.
    unsafe { TerminateProcess(GetCurrentProcess(), code.into()) };
    // Not reached, unless the call above was refused.
    std::process::abort()
}

pub(super) fn open_document(target: &OsStr, parameters: &str, _: &[String]) -> Result<(), Refusal> {
    let wide = |text: &OsStr| -> Result<Vec<u16>, Refusal> {
        let mut wide: Vec<u16> = text.encode_wide().collect();
        if wide.contains(&0) {
            return Err(Refusal::new("the text contains a NUL character"));
        }
        wide.push(0);
        Ok(wide)
    };
    let (target, parameters) = (wide(target)?, wide(parameters.as_ref())?);
    // SAFETY: both strings are NUL-terminated and outlive the call. The other pointers may be
    // null: no parent window, the default verb, and the current working directory.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            ptr::null(),
            target.as_ptr(),
            parameters.as_ptr(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Not a real handle: a value above 32 means success.
    if result as isize > 32 {
        Ok(())
    } else {
        Err(io::Error::last_os_error().into())
    }
}
