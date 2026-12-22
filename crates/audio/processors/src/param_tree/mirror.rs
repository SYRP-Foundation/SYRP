// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Mirror`]: how one parameter's shared value and its copy in the store are kept the same.
//!
//! The audio thread only ever stores into the shared atomic. It leaves no mark: the message
//! thread finds a change by comparing the atomic with what it last saw there. A value that
//! arrives between that load and the next one is found the next time, so the last value written
//! always gets through, and because one atomic has one order of writes, never an older one after
//! a newer one. This needs no ordering stronger than `Relaxed`. `Mirror` is generic over the
//! atomic so that the loom models below run this very code.

use std::cell::Cell;

use syrp_plugin_api::{ParamHandles, ParamIndex, ParamRange};

/// The value that both threads write.
pub(super) trait Shared {
    fn load(&self) -> f32;
    fn store(&self, value: f32);
}

/// A parameter of a runtime. Storing also marks the change for the runtime's own notifier.
pub(super) struct Live<'a> {
    pub(super) handles: &'a ParamHandles,
    pub(super) index: ParamIndex,
}

impl Shared for Live<'_> {
    fn load(&self) -> f32 {
        self.handles.get(self.index)
    }

    fn store(&self, value: f32) {
        self.handles.set(self.index, f64::from(value));
    }
}

/// The nearest value the parameter can have; the start of the range for NaN.
pub(super) fn legal(range: &ParamRange, value: f64) -> f32 {
    range.snap(value) as f32
}

/// The message thread's side of one parameter.
#[derive(Debug)]
pub(super) struct Mirror {
    /// The bits last read from or written to the shared value.
    seen: Cell<u32>,
    /// The number in the store, or `None` if the store has to be written again.
    stored: Cell<Option<f64>>,
}

impl Mirror {
    /// Starts with `value` in both places.
    pub(super) fn new(shared: &impl Shared, range: &ParamRange) -> (Self, f32) {
        let raw = shared.load();
        let value = legal(range, f64::from(raw));
        let mirror = Self {
            seen: Cell::new(raw.to_bits()),
            stored: Cell::new(Some(f64::from(value))),
        };
        (mirror, value)
    }

    /// The last value seen in or written to the shared place, as a legal one.
    pub(super) fn known(&self, range: &ParamRange) -> f32 {
        legal(range, f64::from(f32::from_bits(self.seen.get())))
    }

    /// Looks for a change of the shared value. Returns the value to write to the store, if any;
    /// it counts as written.
    pub(super) fn pull(&self, shared: &impl Shared, range: &ParamRange) -> Option<f32> {
        let raw = shared.load();
        if self.seen.replace(raw.to_bits()) == raw.to_bits() && self.stored.get().is_some() {
            return None;
        }
        let value = legal(range, f64::from(raw));
        let new = Some(f64::from(value));
        (self.stored.replace(new) != new).then_some(value)
    }

    /// Notes that the store did not take the value from `pull`, so that the next one returns it.
    pub(super) fn unwritten(&self) {
        self.stored.set(None);
    }

    /// Writes a legal value to the shared place. The caller writes it to the store next.
    pub(super) fn push(&self, shared: &impl Shared, value: f32) {
        shared.store(value);
        self.seen.set(value.to_bits());
        self.stored.set(Some(f64::from(value)));
    }

    /// Takes over the number that is in the store now, if someone else wrote it. One that is not
    /// legal, or no number at all, is put right by the next `pull`.
    pub(super) fn adopt(&self, shared: &impl Shared, range: &ParamRange, number: Option<f64>) {
        if number.is_some() && number == self.stored.get() {
            return;
        }
        if let Some(number) = number {
            let value = legal(range, number);
            self.push(shared, value);
        }
        if number != self.stored.get() {
            self.stored.set(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Shared for Cell<f32> {
        fn load(&self) -> f32 {
            self.get()
        }

        fn store(&self, value: f32) {
            self.set(value);
        }
    }

    #[test]
    fn b2_a_value_the_store_refused_is_offered_again() {
        let (range, shared) = (ParamRange::new(0.0, 10.0), Cell::new(0.0f32));
        let (mirror, _) = Mirror::new(&shared, &range);
        shared.set(3.0);
        assert_eq!(mirror.pull(&shared, &range), Some(3.0));
        mirror.unwritten();
        assert_eq!(mirror.pull(&shared, &range), Some(3.0));
        assert_eq!(mirror.pull(&shared, &range), None);
    }
}

/// Run by every `cargo test`: the models use loom's atomics directly and need no `--cfg loom`.
#[cfg(test)]
mod loom_models {
    use loom::sync::Arc;
    use loom::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use loom::thread;

    use super::*;

    impl Shared for AtomicU32 {
        fn load(&self) -> f32 {
            f32::from_bits(self.load(Relaxed))
        }

        fn store(&self, value: f32) {
            self.store(value.to_bits(), Relaxed);
        }
    }

    const RANGE: ParamRange = ParamRange::new(0.0, 10.0);

    /// Runs `message` while another thread writes 1 and then 2. Checks what reached the store.
    fn model(message: fn(&Mirror, &AtomicU32, &mut Vec<f32>)) {
        loom::model(move || {
            let shared = Arc::new(AtomicU32::new(0f32.to_bits()));
            let (mirror, first) = Mirror::new(&*shared, &RANGE);
            assert_eq!(first, 0.0);
            let audio = Arc::clone(&shared);
            let audio = thread::spawn(move || {
                Shared::store(&*audio, 1.0);
                Shared::store(&*audio, 2.0);
            });
            let mut store = vec![first];
            message(&mirror, &shared, &mut store);
            audio.join().unwrap();
            store.extend(mirror.pull(&*shared, &RANGE));

            let last = *store.last().unwrap();
            assert_eq!(last, Shared::load(&*shared), "the last value got lost");
            let from_audio: Vec<f32> = store.iter().copied().filter(|v| *v < 3.0).collect();
            assert!(from_audio.is_sorted(), "out of order: {store:?}");
            assert_eq!(mirror.pull(&*shared, &RANGE), None);
        });
    }

    #[test]
    fn b2_loom_published_values_are_in_order_and_end_with_the_last() {
        model(|mirror, shared, store| {
            store.extend(mirror.pull(shared, &RANGE));
            store.extend(mirror.pull(shared, &RANGE));
        });
    }

    #[test]
    fn b2_loom_set_and_automation_agree_in_the_end() {
        model(|mirror, shared, store| {
            store.extend(mirror.pull(shared, &RANGE));
            mirror.push(shared, 5.0);
            store.push(5.0);
            store.extend(mirror.pull(shared, &RANGE));
        });
    }

    #[test]
    fn b2_loom_store_edits_and_automation_agree_in_the_end() {
        model(|mirror, shared, store| {
            store.push(7.0);
            mirror.adopt(shared, &RANGE, Some(7.0));
            store.extend(mirror.pull(shared, &RANGE));
        });
    }
}
