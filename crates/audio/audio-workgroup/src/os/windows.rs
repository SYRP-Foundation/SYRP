// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Windows: the multimedia class scheduler's "Pro Audio" task.
//!
//! Calls MMCSS itself because `syrp_thread::promote_current_thread` does not give the task index.

use syrp_thread::RealtimeOptions;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Threading as w;

use super::last_error;
use crate::{Refusal, SchedulingGrant};

/// The MMCSS registration of the calling thread, reverted on drop.
#[derive(Debug)]
pub(crate) struct Restore(HANDLE);

impl Drop for Restore {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful AvSetMmThreadCharacteristicsW on this
        // thread (an `RtPromotion` is not Send) and is reverted exactly once, here.
        unsafe { w::AvRevertMmThreadCharacteristics(self.0) };
    }
}

/// The MMCSS priority for a request, by the bands `syrp_thread::priority` documents.
fn mmcss_priority(options: &RealtimeOptions) -> w::AVRT_PRIORITY {
    match options.priority() {
        0..=2 => w::AVRT_PRIORITY_LOW,
        3..=6 => w::AVRT_PRIORITY_NORMAL,
        7..=8 => w::AVRT_PRIORITY_HIGH,
        _ => w::AVRT_PRIORITY_CRITICAL,
    }
}

pub(crate) fn enter_realtime(
    options: &RealtimeOptions,
) -> Result<(SchedulingGrant, Option<Restore>), Refusal> {
    let task = windows_sys::w!("Pro Audio");
    let mut task_index = 0u32;
    // SAFETY: `task` is a static NUL-terminated UTF-16 string, and `task_index` a valid,
    // aligned, writable u32 that outlives the call; 0 asks MMCSS to pick an index.
    let handle = unsafe { w::AvSetMmThreadCharacteristicsW(task, &mut task_index) };
    if handle.is_null() {
        return Err(Refusal::new(last_error()));
    }
    let restore = Restore(handle);
    // SAFETY: `restore.0` is the live MMCSS handle registered just above on this thread.
    if unsafe { w::AvSetMmThreadPriority(restore.0, mmcss_priority(options)) } == 0 {
        return Err(Refusal::new(last_error()));
    }
    Ok((SchedulingGrant::Mmcss { task_index }, Some(restore)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RealtimeRequest, promote_current_thread};

    #[test]
    fn b5_priority_bands_match_syrp_thread() {
        let p = |n| mmcss_priority(&RealtimeOptions::new().with_priority(n));
        assert_eq!((p(0), p(2)), (w::AVRT_PRIORITY_LOW, w::AVRT_PRIORITY_LOW));
        assert_eq!(p(3), w::AVRT_PRIORITY_NORMAL);
        assert_eq!(p(6), w::AVRT_PRIORITY_NORMAL);
        assert_eq!((p(7), p(8)), (w::AVRT_PRIORITY_HIGH, w::AVRT_PRIORITY_HIGH));
        assert_eq!(p(10), w::AVRT_PRIORITY_CRITICAL);
    }

    /// MMCSS refuses a thread that is already registered, so a second promotion succeeds only
    /// if dropping the first one reverted it.
    #[test]
    fn b5_dropping_a_promotion_leaves_mmcss() {
        let request = RealtimeRequest::for_audio(48_000.0, 480).unwrap();
        std::thread::spawn(move || {
            let first = promote_current_thread(&request).unwrap();
            if let SchedulingGrant::Refused(why) = first.grant() {
                eprintln!("skipped: MMCSS refused the thread ({why})");
                return;
            }
            let while_registered = promote_current_thread(&request).unwrap();
            assert!(!while_registered.grant().is_realtime());
            drop(while_registered);
            drop(first);
            let again = promote_current_thread(&request).unwrap();
            assert!(matches!(again.grant(), SchedulingGrant::Mmcss { .. }));
        })
        .join()
        .unwrap();
    }
}
