//! Counting the HAL's processor-overload notifications.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::hal::{Hal, HalResult, ObjectId, Subscription};

/// Counters no device is using. The HAL may report an overload on the IO thread, where a lock
/// is not allowed, so its listener gets a counter directly; counters are recycled and never
/// freed, so that a late report cannot touch freed memory.
static SPARE: Mutex<Vec<&'static AtomicU64>> = Mutex::new(Vec::new());

/// Overloads of one device since this was made.
pub(crate) struct Xruns {
    counter: &'static AtomicU64,
    start: u64,
    /// `Some` until dropped.
    subscription: Option<Subscription>,
}

impl Xruns {
    pub(crate) fn watch(hal: &dyn Hal, device: ObjectId) -> HalResult<Self> {
        let spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner).pop();
        let counter = spare.unwrap_or_else(|| Box::leak(Box::default()));
        let mut xruns = Xruns {
            counter,
            start: counter.load(Ordering::Relaxed),
            subscription: None,
        };
        xruns.subscription = Some(hal.watch_overloads(device, counter)?);
        Ok(xruns)
    }

    pub(crate) fn count(&self) -> u64 {
        self.counter
            .load(Ordering::Relaxed)
            .wrapping_sub(self.start)
    }
}

impl Drop for Xruns {
    fn drop(&mut self) {
        self.subscription = None;
        let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
        spare.push(self.counter);
    }
}
