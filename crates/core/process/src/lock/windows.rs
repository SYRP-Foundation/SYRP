// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Named mutexes.
//!
//! A Windows mutex belongs to the thread that took it: only that thread can release it, and it
//! can take it again at will. A guard may be dropped on any thread, and two lock objects used by
//! one thread must exclude each other, so every acquisition gets a thread of its own that takes
//! the mutex, keeps it until told otherwise, and releases it.

use std::io;
use std::ptr;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::error::Refusal;

/// The longest single wait. Longer ones are made of several.
const MAX_WAIT: Duration = Duration::from_secs(3600);

/// A mutex held by its own thread.
pub(super) struct Held {
    /// Dropped to tell the thread to release the mutex.
    release: Option<SyncSender<()>>,
    /// Disconnects once the thread has done so.
    released: Receiver<()>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.release = None;
        let _ = self.released.recv();
    }
}

/// Takes the lock called `name`, or returns `None` once `deadline` has passed.
pub(super) fn acquire(name: &str, deadline: Option<Instant>) -> Result<Option<Held>, Refusal> {
    let wide: Vec<u16> = format!("Local\\syrp-lock-{name}\0")
        .encode_utf16()
        .collect();
    let (outcome_tx, outcome) = mpsc::sync_channel(1);
    let (release, release_rx) = mpsc::sync_channel::<()>(0);
    let (released_tx, released) = mpsc::sync_channel::<()>(0);
    syrp_thread::Thread::launch(move || {
        let _released = released_tx;
        let mutex = match Mutex::open(&wide) {
            Ok(mutex) => mutex,
            Err(e) => return drop(outcome_tx.send(Err(e))),
        };
        let taken = mutex.take(deadline);
        let held = matches!(taken, Ok(true));
        let _ = outcome_tx.send(taken);
        if held {
            // Returns when the other end is dropped.
            let _ = release_rx.recv();
            mutex.release();
        }
    })
    .map_err(Refusal::new)?;
    let taken = outcome
        .recv()
        .unwrap_or_else(|_| Err(io::Error::other("the lock's thread ended early")))?;
    Ok(taken.then_some(Held {
        release: Some(release),
        released,
    }))
}

/// An open handle to a named mutex, used by one thread only.
struct Mutex(HANDLE);

impl Mutex {
    /// `name` ends with a NUL.
    fn open(name: &[u16]) -> io::Result<Self> {
        assert_eq!(name.last(), Some(&0));
        // SAFETY: a null security descriptor asks for the default, and `name` is a
        // NUL-terminated string (checked above) that outlives the call.
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    /// Waits for ownership. Returns whether this thread got it before `deadline`.
    fn take(&self, deadline: Option<Instant>) -> io::Result<bool> {
        loop {
            let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            let wait = left.unwrap_or(MAX_WAIT).min(MAX_WAIT);
            // Rounded up, so that the last wait does not end early. At most an hour, so it fits.
            let millis = wait.as_nanos().div_ceil(1_000_000) as u32;
            // SAFETY: `self.0` is an open mutex handle until `self` is dropped.
            match unsafe { WaitForSingleObject(self.0, millis) } {
                // Abandoned means that the last holder died, and that the mutex is now ours.
                WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(true),
                WAIT_TIMEOUT if left == Some(Duration::ZERO) => return Ok(false),
                WAIT_TIMEOUT => {}
                _ => return Err(io::Error::last_os_error()),
            }
        }
    }

    /// Gives up ownership, which the calling thread must have.
    fn release(&self) {
        // SAFETY: `self.0` is an open mutex handle. If the thread did not own it, the call would
        // fail without any other effect.
        unsafe { ReleaseMutex(self.0) };
    }
}

impl Drop for Mutex {
    fn drop(&mut self) {
        // SAFETY: `self.0` came from `CreateMutexW`, is closed only here, and is not used again.
        unsafe { CloseHandle(self.0) };
    }
}
