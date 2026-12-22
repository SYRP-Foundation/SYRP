// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The input FIFO for duplex across two clocks, with its drift rule.

use std::ops::Range;

use syrp_audio_basics::{AudioBuffer, BufferError};

/// What [`DriftFifo::take`] delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taken {
    /// A block, possibly with a few frames dropped or repeated.
    Block,
    /// Silence: the FIFO is still filling to its target after a start or an overrun.
    Filling,
    /// Silence: input ran dry. The FIFO fills to its target again.
    Dry,
}

/// Input frames captured on one clock and consumed in blocks on another.
///
/// The aim is to have one period left after each block. The capture pointer may move in whole
/// periods, so what is left swings by up to a period around that. Only outside half a period
/// to one and a half does a block drop or repeat [`step`](Self::step) frames, which bounds the
/// correction to about 1 frame in 1024 (and never less than 1 per block).
pub(crate) struct DriftFifo {
    frames: AudioBuffer<f32>,
    read: usize,
    len: usize,
    period: usize,
    filled: bool,
}

impl DriftFifo {
    /// A FIFO for blocks of `period` frames that can also absorb one whole device `buffer`.
    pub fn new(channels: usize, period: usize, buffer: usize) -> Result<Self, BufferError> {
        Ok(DriftFifo {
            frames: AudioBuffer::new(channels, 4 * period + buffer)?,
            read: 0,
            len: 0,
            period,
            filled: false,
        })
    }

    /// The most frames one block drops or repeats.
    pub const fn step(&self) -> usize {
        1 + self.period / 1024
    }

    pub fn reset(&mut self) {
        (self.read, self.len, self.filled) = (0, 0, false);
    }

    fn capacity(&self) -> usize {
        self.frames.frames()
    }

    fn discard(&mut self, frames: usize) {
        self.read = (self.read + frames) % self.capacity();
        self.len -= frames;
    }

    /// The ring positions of `count` frames from logical position `at`, as two runs.
    fn runs(&self, at: usize, count: usize) -> [Range<usize>; 2] {
        let start = (self.read + at) % self.capacity();
        let first = count.min(self.capacity() - start);
        [start..start + first, 0..count - first]
    }

    /// Appends the first `count` frames of `src`. Returns `false` if older frames had to go
    /// to make room. `count` must not exceed the capacity.
    pub fn push(&mut self, src: &AudioBuffer<f32>, count: usize) -> bool {
        debug_assert!(count <= self.capacity());
        let excess = (self.len + count).saturating_sub(self.capacity());
        self.discard(excess);
        let [a, b] = self.runs(self.len, count);
        for c in 0..self.frames.channels() {
            let (head, tail) = src.channel(c)[..count].split_at(a.len());
            let ring = self.frames.channel_mut(c);
            ring[a.clone()].copy_from_slice(head);
            ring[b.clone()].copy_from_slice(tail);
        }
        self.len += count;
        excess == 0
    }

    /// Fills `out` with one period.
    pub fn take(&mut self, out: &mut AudioBuffer<f32>) -> Taken {
        let period = self.period;
        if !self.filled {
            if self.len < 2 * period {
                out.clear();
                return Taken::Filling;
            }
            self.discard(self.len - 2 * period);
            self.filled = true;
        }
        let step = self.step();
        let (mut fresh, mut skip) = (period, 0);
        if 2 * self.len > 5 * period {
            skip = step;
        } else if 2 * self.len < 3 * period {
            fresh = period - step.min(period - 1);
        }
        if self.len < fresh + skip {
            out.clear();
            self.reset();
            return Taken::Dry;
        }
        let [a, b] = self.runs(0, fresh);
        for c in 0..self.frames.channels() {
            let ring = self.frames.channel(c);
            let block = out.channel_mut(c);
            block[..a.len()].copy_from_slice(&ring[a.clone()]);
            block[a.len()..fresh].copy_from_slice(&ring[b.clone()]);
            let last = block[fresh - 1];
            block[fresh..].fill(last);
        }
        self.discard(fresh + skip);
        Taken::Block
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.len
    }
}
