// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The thread a driver lives on.
//!
//! ASIO drivers are single-threaded COM objects with windows: they must be loaded, called and
//! released on one thread that dispatches messages. Each loaded driver gets such a thread, so
//! an [`AsioDevice`](crate::AsioDevice) can be used from any thread.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use super::ffi;
use crate::error::{AsioError, AsioErrorKind};
use crate::host::lock;

type Job = Box<dyn FnOnce() + Send>;

/// A thread in a single-threaded COM apartment that runs jobs in order. Dropping it ends the
/// thread once its jobs are done.
pub(super) struct DriverThread {
    queue: Arc<Queue>,
    thread: Option<JoinHandle<()>>,
}

struct Queue {
    /// `None` tells the thread to end.
    jobs: Mutex<VecDeque<Option<Job>>>,
    wake: Event,
}

/// A Win32 auto-reset event.
struct Event(ffi::RawEvent);

// SAFETY: Win32 event handles may be used from any thread.
unsafe impl Send for Event {}
// SAFETY: as for `Send`; setting and waiting are thread-safe system calls.
unsafe impl Sync for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle came from `syrp_asio_event_new` and is freed once, here.
        unsafe { ffi::syrp_asio_event_free(self.0) }
    }
}

const FAILED: AsioError = AsioError::new(AsioErrorKind::ThreadFailed, "call driver thread");

impl DriverThread {
    pub(super) fn spawn() -> Result<Self, AsioError> {
        // SAFETY: no requirements; a null result is checked next.
        let event = unsafe { ffi::syrp_asio_event_new() };
        if event.is_null() {
            return Err(FAILED);
        }
        let queue = Arc::new(Queue {
            jobs: Mutex::default(),
            wake: Event(event),
        });
        let shared = Arc::clone(&queue);
        let (entered, result) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("syrp-asio-driver".into())
            .spawn(move || {
                // SAFETY: a new thread, so it has no apartment yet.
                let hresult = unsafe { ffi::syrp_asio_thread_enter() };
                let _receiver_waits = entered.send(hresult);
                if hresult < 0 {
                    return;
                }
                run(&shared);
                // SAFETY: matches the successful `syrp_asio_thread_enter` above.
                unsafe { ffi::syrp_asio_thread_leave() };
            })
            .map_err(|_| FAILED)?;
        let thread = DriverThread {
            queue,
            thread: Some(thread),
        };
        match result.recv() {
            Ok(0..) => Ok(thread),
            _ => Err(FAILED),
        }
    }

    /// Runs `f` on the thread and waits for its result.
    pub(super) fn call<R: Send + 'static>(
        &self,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> Result<R, AsioError> {
        let (reply, result) = mpsc::channel();
        self.queue.push(Some(Box::new(move || {
            let _receiver_waits = reply.send(f());
        })));
        // Fails if the thread has died, because that drops the queued job's sender.
        result.recv().map_err(|_| FAILED)
    }
}

impl Queue {
    fn push(&self, job: Option<Job>) {
        lock(&self.jobs).push_back(job);
        // SAFETY: `wake` holds a live event until the queue is dropped.
        unsafe { ffi::syrp_asio_event_set(self.wake.0) }
    }
}

fn run(queue: &Queue) {
    loop {
        let job = lock(&queue.jobs).pop_front();
        match job {
            Some(Some(job)) => job(),
            Some(None) => return,
            // SAFETY: `wake` holds a live event for as long as `queue` is borrowed.
            None => unsafe { ffi::syrp_asio_wait(queue.wake.0) },
        }
    }
}

impl Drop for DriverThread {
    fn drop(&mut self) {
        self.queue.push(None);
        if let Some(thread) = self.thread.take() {
            let _panicked = thread.join();
        }
    }
}
