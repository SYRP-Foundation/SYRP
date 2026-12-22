// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! How the message thread and the audio thread share something that only one may use at a time.
//!
//! [`Exclusive`] is a lock that the audio thread only ever tries. [`Swap`] replaces what the
//! audio thread uses: it publishes the new value first, so the audio thread moves on to it, and
//! then the message thread takes the old one apart.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use syrp_rt::{Collector, HandoffReader, RtHandoff};

/// Every change empties the collector first, and the audio thread retires at most one value per
/// change, so this never fills up.
pub(crate) const RETIRED: usize = 4;

/// A value for one thread at a time.
///
/// `busy` gives whoever set it sole use of the value. The audio thread only ever tries once,
/// and does without the value if that fails; the message thread waits, which takes one block at
/// the most.
#[derive(Default)]
pub(crate) struct Exclusive<T> {
    busy: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: a shared `Exclusive` gives access to `value` in one place only, `try_with`, which lets
// one thread in at a time and orders their accesses with the Acquire and Release of `busy`. The
// value thus only moves between threads, for which `T: Send` is enough.
unsafe impl<T: Send> Sync for Exclusive<T> {}

impl<T> Exclusive<T> {
    pub(crate) fn new(value: T) -> Self {
        Exclusive {
            busy: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// Runs `f` on the value, or returns `None` if another thread is using it. Wait-free apart
    /// from `f`.
    pub(crate) fn try_with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        /// Clears the flag, also when `f` panics.
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if self.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        let _release = Release(&self.busy);
        // SAFETY: `busy` was clear and is now set, and every access goes through here, so no
        // other reference to the value exists until `_release` clears it again. A nested call
        // for the same value finds the flag set and does not get here.
        Some(f(unsafe { &mut *self.value.get() }))
    }

    /// As `try_with`, but waits for the other thread. Not for the audio thread.
    pub(crate) fn with<R>(&self, mut f: impl FnMut(&mut T) -> R) -> R {
        loop {
            if let Some(result) = self.try_with(&mut f) {
                return result;
            }
            thread::yield_now();
        }
    }
}

/// Runs `f` on the audio thread's current value until it succeeds, but no more than once for
/// each value, and returns whether it did.
///
/// `f` fails for a value that has just been replaced and taken apart. Its successor is there by
/// then, so only another change in that short time makes this take one more turn.
pub(crate) fn use_latest<T: Send + Sync + 'static>(
    reader: &mut HandoffReader<Arc<T>>,
    mut f: impl FnMut(&T) -> bool,
) -> bool {
    let mut last = std::ptr::null();
    loop {
        let value = reader.latest();
        if std::ptr::eq(last, Arc::as_ptr(value)) {
            return false;
        }
        if f(value) {
            return true;
        }
        last = Arc::as_ptr(value);
    }
}

/// The message thread's side of a value that the audio thread uses through a [`HandoffReader`].
pub(crate) struct Swap<T: Send + Sync + 'static> {
    current: Arc<T>,
    writer: RtHandoff<Arc<T>>,
    collector: Collector,
}

impl<T: Send + Sync + 'static> Swap<T> {
    pub(crate) fn new(value: T) -> (Self, HandoffReader<Arc<T>>) {
        let mut collector = Collector::new();
        let current = Arc::new(value);
        let first = Box::new(Arc::clone(&current));
        let (writer, reader) = RtHandoff::new(first, collector.handle(RETIRED));
        let swap = Swap {
            current,
            writer,
            collector,
        };
        (swap, reader)
    }

    /// The current value. Use what the audio thread may be using only through atomics: a
    /// successful `Exclusive::with` makes it miss a block.
    pub(crate) fn current(&self) -> &Arc<T> {
        &self.current
    }

    /// Makes `value` the current one and returns the last, which the audio thread may be using
    /// until the end of its block.
    pub(crate) fn replace(&mut self, value: T) -> Arc<T> {
        self.collector.collect();
        let new = Arc::new(value);
        self.writer.publish(Box::new(Arc::clone(&new)));
        std::mem::replace(&mut self.current, new)
    }
}
