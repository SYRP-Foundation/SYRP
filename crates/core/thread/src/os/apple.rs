// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! macOS and iOS: QoS classes, the Mach time-constraint policy and `mach_wait_until`. No
//! thread affinity.

use std::ffi::c_int;
use std::time::{Duration, Instant};

use crate::{Priority, RealtimeOptions, ThreadError};

/// Nothing to undo when a realtime thread ends on Apple platforms.
pub(crate) struct RealtimeToken;

/// `mach_timebase_info_data_t`: Mach absolute time units are `numer / denom` nanoseconds.
#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

// QoS class values from <sys/qos.h>.
const QOS_USER_INTERACTIVE: u32 = 0x21;
const QOS_USER_INITIATED: u32 = 0x19;
const QOS_DEFAULT: u32 = 0x15;
const QOS_UTILITY: u32 = 0x11;
const QOS_BACKGROUND: u32 = 0x09;

// SAFETY: these declarations match the C prototypes in <pthread/qos.h> and
// <mach/mach_time.h> (`qos_class_t` is an unsigned int enum, `kern_return_t` an int).
unsafe extern "C" {
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: c_int) -> c_int;
    fn mach_timebase_info(info: *mut Timebase) -> c_int;
    fn mach_absolute_time() -> u64;
    fn mach_wait_until(deadline: u64) -> c_int;
}

pub(crate) fn set_priority(priority: Priority) -> Result<(), Option<i32>> {
    let class = match priority {
        Priority::Lowest => QOS_BACKGROUND,
        Priority::Low => QOS_UTILITY,
        Priority::Normal => QOS_DEFAULT,
        Priority::High => QOS_USER_INITIATED,
        Priority::Highest => QOS_USER_INTERACTIVE,
    };
    // SAFETY: takes a valid QoS class constant and a relative priority of 0 (the allowed
    // range is -15..=0); it only changes the calling thread.
    let r = unsafe { pthread_set_qos_class_self_np(class, 0) };
    if r == 0 { Ok(()) } else { Err(Some(r)) }
}

pub(crate) fn enter_realtime(opts: &RealtimeOptions) -> Result<RealtimeToken, Option<i32>> {
    let mut tb = Timebase { numer: 0, denom: 0 };
    // SAFETY: `tb` is a valid, aligned, writable Timebase that outlives the call.
    if unsafe { mach_timebase_info(&mut tb) } != 0 || tb.numer == 0 {
        return Err(None);
    }
    let abs = |d: Duration| {
        let ticks = d.as_nanos() * u128::from(tb.denom) / u128::from(tb.numer);
        u32::try_from(ticks).unwrap_or(u32::MAX)
    };
    let period = opts.processing_period().unwrap_or(Duration::ZERO);
    let work = opts
        .expected_work_time()
        .or(opts.processing_period().map(|p| p / 2))
        .unwrap_or(Duration::from_millis(5))
        .clamp(Duration::from_micros(50), Duration::from_millis(50));
    let constraint = if period.is_zero() {
        work * 2
    } else {
        period.max(work)
    };
    let mut policy = libc::thread_time_constraint_policy {
        period: abs(period),
        computation: abs(work),
        constraint: abs(constraint),
        preemptible: 1,
    };
    // SAFETY: pthread_self() names the calling thread and pthread_mach_thread_np returns its
    // Mach port without adding a reference. `policy` is a valid, aligned
    // thread_time_constraint_policy that outlives the call, and the count is its size in
    // natural_t words, as the flavour requires.
    let r = unsafe {
        libc::thread_policy_set(
            libc::pthread_mach_thread_np(libc::pthread_self()),
            libc::THREAD_TIME_CONSTRAINT_POLICY as _,
            (&raw mut policy).cast(),
            libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    if r == 0 {
        Ok(RealtimeToken)
    } else {
        Err(Some(r))
    }
}

pub(crate) fn set_affinity(_: u64) -> Result<(), ThreadError> {
    Err(ThreadError::AffinityUnsupported)
}

/// Precise waits for [`HighResolutionTimer`](crate::HighResolutionTimer): `mach_wait_until` on
/// Mach absolute time, which timer coalescing leaves alone (unlike ordinary timed waits).
pub(crate) struct PreciseSleeper {
    /// Mach absolute time units are `numer / denom` nanoseconds; `numer == 0` means the
    /// timebase was unavailable and `std::thread::sleep` is used instead.
    numer: u64,
    denom: u64,
}

impl PreciseSleeper {
    pub(crate) fn new() -> Self {
        let mut tb = Timebase { numer: 0, denom: 0 };
        // SAFETY: `tb` is a valid, aligned, writable Timebase that outlives the call.
        let ok = unsafe { mach_timebase_info(&mut tb) } == 0 && tb.numer != 0 && tb.denom != 0;
        Self {
            numer: if ok { u64::from(tb.numer) } else { 0 },
            denom: u64::from(tb.denom),
        }
    }

    /// Blocks the calling thread until `deadline`, or returns at once if it has passed.
    pub(crate) fn sleep_until(&mut self, deadline: Instant) {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return;
        };
        if self.numer == 0 {
            std::thread::sleep(left);
            return;
        }
        let ticks = left.as_nanos() * u128::from(self.denom) / u128::from(self.numer);
        let ticks = u64::try_from(ticks).unwrap_or(u64::MAX / 2);
        // SAFETY: mach_absolute_time takes no arguments and cannot fail.
        let target = unsafe { mach_absolute_time() }.saturating_add(ticks);
        loop {
            // SAFETY: mach_wait_until takes a plain integer deadline and only blocks the
            // calling thread.
            let r = unsafe { mach_wait_until(target) };
            // SAFETY: as above, mach_absolute_time has no preconditions.
            if r == 0 || unsafe { mach_absolute_time() } >= target {
                break;
            }
        }
    }
}
