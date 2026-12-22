// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Delay lines, which make paths of different latency meet.

use std::collections::HashMap;
use std::ops::AddAssign;
use std::sync::Arc;

use syrp_audio_basics::BufferSample;
use syrp_midi::{MidiBuffer, MidiData};
use syrp_thread::SpinLock;

use super::GraphError;
use super::plan::Delay;

/// What each of the graph's MIDI buffers can hold; more events are dropped, as making room
/// would allocate on the audio thread.
const EVENTS: usize = 1024;
const EVENT_BYTES: usize = 16 * 1024;

/// The longest audio delay in samples, some minutes. More is a node that reports nonsense.
const MAX_DELAY: usize = 1 << 24;

pub(super) fn midi_buffer() -> MidiBuffer {
    MidiBuffer::with_capacity(EVENTS, EVENT_BYTES)
}

/// Adds the events of `from` that lie in `frames`, moved to start at 0 and then by `later`.
/// Those that do not fit are dropped.
pub(super) fn add_events(
    from: &MidiBuffer,
    frames: std::ops::Range<u32>,
    later: u32,
    to: &mut MidiBuffer,
) {
    let start = frames.start;
    for event in from.range(frames) {
        let at = (event.sample_offset() - start).saturating_add(later);
        let _ = to.try_add_event(event.bytes(), at);
    }
}

/// A delay of a fixed number of samples for one channel.
#[derive(Debug)]
pub(super) struct AudioDelay<T> {
    /// As long as the delay, never empty.
    ring: Vec<T>,
    at: usize,
}

impl<T: BufferSample + AddAssign> AudioDelay<T> {
    fn new(samples: u32) -> Result<Self, GraphError> {
        let len = usize::try_from(samples)
            .ok()
            .filter(|len| *len <= MAX_DELAY);
        let len = len.ok_or(GraphError::OutOfMemory)?;
        let mut ring = Vec::new();
        ring.try_reserve_exact(len)
            .map_err(|_| GraphError::OutOfMemory)?;
        ring.resize(len, T::default());
        Ok(Self { ring, at: 0 })
    }

    /// Copies `from` to `to`, or adds it there, delayed.
    pub(super) fn run(&mut self, from: &[T], to: &mut [T], add: bool) {
        let (mut from, mut to) = (from, to);
        while !from.is_empty() {
            // Up to the end of the ring at most, so each of its samples is read, then written.
            let count = from.len().min(self.ring.len() - self.at);
            let (new, more) = from.split_at(count);
            let (out, rest) = to.split_at_mut(count);
            let ring = &mut self.ring[self.at..self.at + count];
            for ((ring, new), out) in ring.iter_mut().zip(new).zip(out) {
                let old = std::mem::replace(ring, *new);
                if add {
                    *out += old;
                } else {
                    *out = old;
                }
            }
            self.at = (self.at + count) % self.ring.len();
            (from, to) = (more, rest);
        }
    }

    pub(super) fn clear(&mut self) {
        self.ring.fill(T::default());
    }
}

/// A delay of a fixed number of samples for MIDI.
#[derive(Debug)]
pub(super) struct MidiDelay {
    samples: u32,
    /// Events on their way, timed from the start of the next block.
    waiting: MidiBuffer,
    spare: MidiBuffer,
}

impl MidiDelay {
    fn new(samples: u32) -> Self {
        Self {
            samples,
            waiting: midi_buffer(),
            spare: midi_buffer(),
        }
    }

    /// Adds the events of `from` to `to`, delayed. `frames` is the length of the block.
    pub(super) fn run(&mut self, from: &MidiBuffer, to: &mut MidiBuffer, frames: u32) {
        add_events(from, 0..u32::MAX, self.samples, &mut self.waiting);
        add_events(&self.waiting, 0..frames, 0, to);
        self.spare.clear();
        add_events(&self.waiting, frames..u32::MAX, 0, &mut self.spare);
        std::mem::swap(&mut self.waiting, &mut self.spare);
    }

    pub(super) fn clear(&mut self) {
        self.waiting.clear();
    }
}

/// A delay line that plans share: one that is in the next plan too goes on without a gap. Only
/// the audio thread locks it, for one plan at a time.
pub(super) type Line<D> = Arc<SpinLock<D>>;

/// The delay lines of the last plan.
#[derive(Debug)]
pub(super) struct Lines<T> {
    audio: HashMap<Delay, Line<AudioDelay<T>>>,
    midi: HashMap<Delay, Line<MidiDelay>>,
}

impl<T> Default for Lines<T> {
    fn default() -> Self {
        Self {
            audio: HashMap::new(),
            midi: HashMap::new(),
        }
    }
}

impl<T: BufferSample + AddAssign> Lines<T> {
    /// The lines for a new plan, in its order. Forgets those the plan does not have.
    pub(super) fn audio(
        &mut self,
        delays: &[Delay],
    ) -> Result<Vec<Line<AudioDelay<T>>>, GraphError> {
        pick(&mut self.audio, delays, AudioDelay::new)
    }

    pub(super) fn midi(&mut self, delays: &[Delay]) -> Result<Vec<Line<MidiDelay>>, GraphError> {
        pick(&mut self.midi, delays, |samples| {
            Ok(MidiDelay::new(samples))
        })
    }
}

fn pick<D>(
    lines: &mut HashMap<Delay, Line<D>>,
    delays: &[Delay],
    make: impl Fn(u32) -> Result<D, GraphError>,
) -> Result<Vec<Line<D>>, GraphError> {
    let picked: Vec<Line<D>> = delays
        .iter()
        .map(|delay| match lines.get(delay) {
            Some(line) => Ok(Arc::clone(line)),
            None => Ok(Arc::new(SpinLock::new(make(delay.samples)?))),
        })
        .collect::<Result<_, GraphError>>()?;
    *lines = delays.iter().copied().zip(picked.iter().cloned()).collect();
    Ok(picked)
}
