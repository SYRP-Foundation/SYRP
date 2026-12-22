// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Windows: `SetThreadPriority`, MMCSS "Pro Audio", `SetThreadAffinityMask`, and
//! high-resolution waitable timers (or `timeBeginPeriod(1)`) for the high-resolution timer.

use std::time::Instant;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Media::{TIMERR_NOERROR, timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::Threading as w;

use super::last_error;
use crate::{Priority, RealtimeOptions, ThreadError};

/// The MMCSS task handle; dropping it on the registered thread reverts the registration.
pub(crate) struct RealtimeToken(HANDLE);

impl Drop for RealtimeToken {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful AvSetMmThreadCharacteristicsW on this
        // thread (the token is not Send) and is reverted exactly once, here.
        unsafe { w::AvRevertMmThreadCharacteristics(self.0) };
    }
}

pub(crate) fn set_priority(priority: Priority) -> Result<(), Option<i32>> {
    let level = match priority {
        Priority::Lowest => w::THREAD_PRIORITY_LOWEST,
        Priority::Low => w::THREAD_PRIORITY_BELOW_NORMAL,
        Priority::Normal => w::THREAD_PRIORITY_NORMAL,
        Priority::High => w::THREAD_PRIORITY_ABOVE_NORMAL,
        Priority::Highest => w::THREAD_PRIORITY_HIGHEST,
    };
    // SAFETY: GetCurrentThread returns a pseudo-handle that is always valid on the calling
    // thread, and `level` is one of the documented priority constants.
    let ok = unsafe { w::SetThreadPriority(w::GetCurrentThread(), level) };
    if ok != 0 { Ok(()) } else { Err(last_error()) }
}

pub(crate) fn enter_realtime(opts: &RealtimeOptions) -> Result<RealtimeToken, Option<i32>> {
    let task: [u16; 10] = {
        let mut buf = [0u16; 10];
        for (dst, src) in buf.iter_mut().zip("Pro Audio".encode_utf16()) {
            *dst = src;
        }
        buf
    };
    let mut index = 0u32;
    // SAFETY: `task` is a NUL-terminated UTF-16 string and `index` a valid, aligned, writable
    // u32 (0 asks MMCSS to pick a task index); both outlive the call.
    let handle = unsafe { w::AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index) };
    if handle.is_null() {
        return Err(last_error());
    }
    let token = RealtimeToken(handle);
    let level = match opts.priority() {
        0..=2 => w::AVRT_PRIORITY_LOW,
        3..=6 => w::AVRT_PRIORITY_NORMAL,
        7..=8 => w::AVRT_PRIORITY_HIGH,
        _ => w::AVRT_PRIORITY_CRITICAL,
    };
    // SAFETY: `token.0` is the live MMCSS handle registered just above on this thread.
    if unsafe { w::AvSetMmThreadPriority(token.0, level) } == 0 {
        return Err(last_error());
    }
    Ok(token)
}

pub(crate) fn set_affinity(mask: u64) -> Result<(), ThreadError> {
    let mask =
        usize::try_from(mask).map_err(|_| ThreadError::AffinityRefused { os_error: None })?;
    // SAFETY: GetCurrentThread returns a pseudo-handle that is always valid on the calling
    // thread; the mask is a plain integer.
    let previous = unsafe { w::SetThreadAffinityMask(w::GetCurrentThread(), mask) };
    if previous != 0 {
        Ok(())
    } else {
        Err(ThreadError::AffinityRefused {
            os_error: last_error(),
        })
    }
}

/// Precise waits for [`HighResolutionTimer`](crate::HighResolutionTimer): a waitable timer
/// made with `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` (Windows 10 1803 and later). On older
/// systems, which refuse that flag, the system timer period is raised to 1 ms with
/// `timeBeginPeriod(1)` for the sleeper's lifetime and `Sleep` is used.
pub(crate) struct PreciseSleeper {
    /// The waitable timer, or null when the fallback is in use.
    timer: HANDLE,
    /// Whether `timeBeginPeriod(1)` succeeded and must be undone.
    period_raised: bool,
}

impl PreciseSleeper {
    pub(crate) fn new() -> Self {
        // SAFETY: null attributes and a null name ask for an unnamed timer with default
        // security; the flag and access mask are documented constants.
        let timer = unsafe {
            w::CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                w::CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                w::TIMER_ALL_ACCESS,
            )
        };
        let period_raised = timer.is_null() && {
            // SAFETY: timeBeginPeriod takes a plain integer; a success is undone in Drop.
            unsafe { timeBeginPeriod(1) == TIMERR_NOERROR }
        };
        Self {
            timer,
            period_raised,
        }
    }

    /// Blocks the calling thread until `deadline`, or returns at once if it has passed.
    pub(crate) fn sleep_until(&mut self, deadline: Instant) {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return;
        };
        if !self.timer.is_null() {
            // A negative due time is relative, in 100 ns units.
            let units = i64::try_from(left.as_nanos() / 100).unwrap_or(i64::MAX);
            let due = -units.max(1);
            // SAFETY: `self.timer` is the live waitable timer made in `new`, `due` is a
            // valid i64 that outlives the call, and no completion routine is passed.
            let set =
                unsafe { w::SetWaitableTimer(self.timer, &due, 0, None, std::ptr::null(), 0) };
            if set != 0 {
                // SAFETY: `self.timer` is a live handle with SYNCHRONIZE access.
                let woke = unsafe { w::WaitForSingleObject(self.timer, w::INFINITE) };
                if woke == WAIT_OBJECT_0 {
                    return;
                }
            }
        }
        let millis = u32::try_from(left.as_micros().div_ceil(1000)).unwrap_or(u32::MAX - 1);
        // SAFETY: Sleep takes a plain integer and only blocks the calling thread.
        unsafe { w::Sleep(millis) };
    }
}

impl Drop for PreciseSleeper {
    fn drop(&mut self) {
        if !self.timer.is_null() {
            // SAFETY: the handle came from CreateWaitableTimerExW and is closed exactly once.
            unsafe { CloseHandle(self.timer) };
        }
        if self.period_raised {
            // SAFETY: undoes the timeBeginPeriod(1) that succeeded in `new`.
            unsafe { timeEndPeriod(1) };
        }
    }
}
