//! One opened device's run, shared between its owner and the HAL's notification thread.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use syrp_device_api::AudioCallback;

use crate::hal::Subscription;
use crate::io::IoGate;

/// A running callback.
pub(crate) struct Run {
    pub(crate) io: Subscription,
    pub(crate) gate: Arc<IoGate>,
}

impl Run {
    /// Stops the IO procedure, then takes the callback back and tells it. Not on the IO thread.
    pub(crate) fn end(self) -> Option<Box<dyn AudioCallback>> {
        drop(self.io);
        let mut callback = self.gate.close()?;
        // A panic here must not take down a HAL thread or leave `stop` waiting.
        let _ = catch_unwind(AssertUnwindSafe(|| callback.stopped()));
        Some(callback)
    }
}

#[derive(Default)]
struct State {
    run: Option<Run>,
    /// The device died or changed its rate: nothing runs in this session again.
    lost: bool,
    /// Another thread is about to end `run`, or is doing so.
    ending: bool,
    /// The callback of a run that was ended because the device was lost.
    ended: Option<Box<dyn AudioCallback>>,
}

/// Made by every `open`, so that a late notification about an earlier one cannot reach it.
///
/// No HAL call and no callback runs while the lock is held: both may wait for a thread that
/// wants the lock.
#[derive(Default)]
pub(crate) struct Session {
    state: Mutex<State>,
    ended: Condvar,
}

impl Session {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.state().lost
    }

    pub(crate) fn is_running(&self) -> bool {
        let st = self.state();
        st.run.is_some() && !st.lost
    }

    /// Keeps a run that has started; gives it back if the device was lost meanwhile.
    pub(crate) fn begin(&self, run: Run) -> Result<(), Run> {
        let mut st = self.state();
        if st.lost {
            return Err(run);
        }
        st.run = Some(run);
        Ok(())
    }

    /// Ends the run and returns its callback, also when losing the device ended it already.
    pub(crate) fn stop(&self) -> Option<Box<dyn AudioCallback>> {
        let run = {
            let st = self.state();
            let mut st = self
                .ended
                .wait_while(st, |st| st.ending)
                .unwrap_or_else(PoisonError::into_inner);
            match st.run.take() {
                Some(run) => run,
                None => return st.ended.take(),
            }
        };
        run.end()
    }

    /// Marks the device as lost and ends the run on a thread of its own: this is called from a
    /// HAL listener, where stopping the device or running the callback's code could deadlock.
    pub(crate) fn lose(self: &Arc<Self>) {
        {
            let mut st = self.state();
            if st.lost {
                return;
            }
            st.lost = true;
            if st.run.is_none() {
                return;
            }
            st.ending = true;
        }
        let session = Arc::clone(self);
        let name = "syrp-coreaudio-stop".to_owned();
        let ender = thread::Builder::new().name(name);
        if ender.spawn(move || session.finish()).is_err() {
            self.finish();
        }
    }

    fn finish(&self) {
        let run = self.state().run.take();
        let callback = run.and_then(Run::end);
        let mut st = self.state();
        st.ended = callback;
        st.ending = false;
        self.ended.notify_all();
    }
}
