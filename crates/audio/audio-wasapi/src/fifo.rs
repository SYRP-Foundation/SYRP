// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The capture FIFO of a duplex device, with clock-drift correction. Runs on the audio thread:
//! nothing here allocates after `new`.
//!
//! Two endpoints never run at exactly the same rate, so the FIFO slowly fills or empties. Its
//! policy (Syrp's choice) is to start with a reserve, learn its average level from the first
//! passes, and when the level has since moved a quarter of a period away, to drop or repeat
//! single frames until it is back, at most one in every [`MIN_SPACING`] frames.

use syrp_audio_api::AudioBlockMut;

use crate::WasapiError;
use crate::engine::Planar;

/// The fewest frames between two corrections: a drift of up to 0.19 % is made up.
pub(crate) const MIN_SPACING: u32 = 512;

/// How much one pass moves the averaged reserve. The average hides the saw-tooth of packets
/// and blocks of different sizes.
const SMOOTHING: f64 = 1.0 / 64.0;

/// Passes after priming whose average level becomes the target.
const LEARNING: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Correction {
    None,
    Drop,
    Repeat,
}

/// What [`Fifo::pop`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Popped {
    /// The FIFO is still filling up; the block is silent.
    Priming,
    Full,
    /// The FIFO ran dry. The rest of the block is silent, and the FIFO fills up again.
    Dry,
}

pub(crate) struct Fifo {
    ring: Planar,
    capacity: u32,
    read: u32,
    len: u32,
    /// The most frames that the blocks of one render event take.
    pull: u32,
    /// Frames to keep back once the first render event is served.
    reserve: u32,
    /// How far the average may be off the target before it is corrected.
    slack: f64,
    /// The level the corrections aim for, once `learned` reaches [`LEARNING`].
    target: f64,
    learned: u32,
    average: f64,
    correction: Correction,
    since_correction: u32,
    primed: bool,
}

impl Fifo {
    /// `packet` is the capture period, `block` the callback's and `period` the render one.
    pub(crate) fn new(
        channels: usize,
        packet: u32,
        block: u32,
        period: u32,
    ) -> Result<Self, WasapiError> {
        let pull = period.div_ceil(block.max(1)).saturating_mul(block);
        let swing = packet.max(pull);
        // One swing for a packet that slips to the next render event. Packets longer than a
        // render event also leave events without any, which takes one more.
        let reserve = swing.saturating_add(if packet > pull { packet } else { 0 });
        let capacity = reserve
            .saturating_mul(4)
            .saturating_add(swing.saturating_mul(2));
        Ok(Fifo {
            ring: Planar::new(channels, capacity as usize)?,
            capacity,
            read: 0,
            len: 0,
            pull,
            reserve,
            slack: f64::from(swing) / 4.0,
            target: 0.0,
            learned: 0,
            average: 0.0,
            correction: Correction::None,
            since_correction: 0,
            primed: false,
        })
    }

    /// The frames it keeps back: latency it adds to the input.
    pub(crate) fn reserve(&self) -> u32 {
        self.reserve
    }

    pub(crate) fn clear(&mut self) {
        (self.read, self.len, self.primed) = (0, 0, false);
    }

    fn wrap(&self, frame: u32) -> u32 {
        // `frame` is at most twice the capacity.
        if frame >= self.capacity {
            frame - self.capacity
        } else {
            frame
        }
    }

    fn discard(&mut self, frames: u32) {
        let frames = frames.min(self.len);
        self.read = self.wrap(self.read + frames);
        self.len -= frames;
    }

    /// Adds a block, dropping the oldest frames if it does not fit. Returns whether any were
    /// lost after priming; before it, old input is only there to be thrown away.
    pub(crate) fn push(&mut self, block: &AudioBlockMut<'_, f32>) -> bool {
        let frames = (block.frames() as u32).min(self.capacity);
        let excess = (self.len + frames).saturating_sub(self.capacity);
        self.discard(excess);
        let start = self.wrap(self.read + self.len);
        let first = frames.min(self.capacity - start) as usize;
        let mut ring = self.ring.block(self.capacity as usize);
        for channel in 0..block.channels() {
            let from = &block.channel(channel)[..frames as usize];
            let to = ring.channel_mut(channel);
            to[start as usize..start as usize + first].copy_from_slice(&from[..first]);
            to[..from.len() - first].copy_from_slice(&from[first..]);
        }
        self.len += frames;
        excess > 0 && self.primed
    }

    /// Fills `out` with the oldest frames, correcting the drift by at most one frame.
    pub(crate) fn pop(&mut self, out: &mut AudioBlockMut<'_, f32>) -> Popped {
        let frames = out.frames() as u32;
        if !self.primed {
            let start = self.pull + self.reserve;
            if self.len < start {
                out.fill(0.0);
                return Popped::Priming;
            }
            // Start on the same level every time.
            self.discard(self.len - start);
            self.primed = true;
            (self.learned, self.average) = (0, 0.0);
            (self.correction, self.since_correction) = (Correction::None, 0);
        }
        let mut take = frames;
        self.since_correction = self.since_correction.saturating_add(frames);
        if self.since_correction >= MIN_SPACING && self.correction != Correction::None && frames > 1
        {
            take = match self.correction {
                Correction::Drop => frames + 1,
                _ => frames - 1,
            };
            self.since_correction = 0;
        }
        let got = take.min(self.len).min(frames);
        self.copy_out(out, got as usize);
        if self.len < take {
            self.clear();
            for channel in out.split_channels_mut() {
                channel[got as usize..].fill(0.0);
            }
            return Popped::Dry;
        }
        if got < frames {
            // Repeat the last frame.
            for channel in out.split_channels_mut() {
                channel[got as usize] = channel[got as usize - 1];
            }
        }
        self.discard(take);
        Popped::Full
    }

    fn copy_out(&mut self, out: &mut AudioBlockMut<'_, f32>, frames: usize) {
        let start = self.read as usize;
        let first = frames.min(self.capacity as usize - start);
        let ring = self.ring.block(self.capacity as usize);
        for (channel, to) in out.split_channels_mut().enumerate() {
            let from = ring.channel(channel);
            to[..first].copy_from_slice(&from[start..start + first]);
            to[first..frames].copy_from_slice(&from[..frames - first]);
        }
    }

    /// Looks at what is left once the blocks of one render event are done.
    pub(crate) fn end_pass(&mut self) {
        if !self.primed {
            return;
        }
        let level = f64::from(self.len);
        if self.learned < LEARNING {
            self.learned += 1;
            self.average += (level - self.average) / f64::from(self.learned);
            self.target = self.average;
            return;
        }
        self.average += (level - self.average) * SMOOTHING;
        let (off, slack) = (self.average - self.target, self.slack);
        self.correction = match self.correction {
            Correction::None if off > slack => Correction::Drop,
            Correction::None if off < -slack => Correction::Repeat,
            Correction::Drop if off <= 0.0 => Correction::None,
            Correction::Repeat if off >= 0.0 => Correction::None,
            unchanged => unchanged,
        };
    }
}
