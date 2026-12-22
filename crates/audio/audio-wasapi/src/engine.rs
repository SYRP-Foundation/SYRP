// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The event-driven processing loop: one [`Engine::pass`] per buffer event. After
//! construction nothing here allocates, locks or blocks, except the event wait itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use syrp_audio_api::{AudioBlock, AudioBlockMut, SIMD_ALIGN};
use syrp_device_api::{AudioCallback, ChannelMask, DeviceError, DeviceRtCtx};

use crate::convert::{decode, encode};
use crate::endpoint::{Flow, Stream};
use crate::format::{WireFormat, frames_to_hns};
use crate::{WasapiError, WasapiErrorKind};

/// Planar scratch space whose channels start on SIMD boundaries.
struct Planar {
    samples: Vec<f32>,
    /// Samples to skip so that channel 0 is aligned.
    offset: usize,
    channels: usize,
    stride: usize,
}

impl Planar {
    fn new(channels: usize, frames: usize) -> Result<Self, WasapiError> {
        const LANE: usize = SIMD_ALIGN / size_of::<f32>();
        let failed = WasapiError::new(WasapiErrorKind::CallFailed, "allocating the stream buffer");
        let stride = frames.next_multiple_of(LANE);
        let len = channels
            .checked_mul(stride)
            .and_then(|n| n.checked_add(LANE))
            .ok_or(failed)?;
        let mut samples = Vec::new();
        samples.try_reserve_exact(len).map_err(|_| failed)?;
        samples.resize(len, 0.0);
        // `align_offset` may give up with usize::MAX; unaligned is slower, not wrong.
        let offset = samples.as_ptr().align_offset(SIMD_ALIGN);
        Ok(Planar {
            offset: if offset < LANE { offset } else { 0 },
            samples,
            channels,
            stride,
        })
    }

    /// The first `frames` frames of every channel.
    fn block(&mut self, frames: usize) -> AudioBlockMut<'_, f32> {
        let samples = &mut self.samples[self.offset..];
        AudioBlockMut::new(samples, self.channels, frames, self.stride)
            .expect("the scratch buffer was sized for the endpoint buffer")
    }
}

/// How a stream is paced and which of its channels the callback sees.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EngineConfig {
    pub(crate) flow: Flow,
    pub(crate) format: WireFormat,
    pub(crate) active: ChannelMask,
    /// The most frames one callback gets.
    pub(crate) block: u32,
    /// Frames the endpoint moves between two buffer events.
    pub(crate) period: u32,
    /// In exclusive mode every event asks for the whole endpoint buffer.
    pub(crate) exclusive: bool,
}

/// Drives one stream and one callback.
pub(crate) struct Engine<S> {
    stream: S,
    config: EngineConfig,
    /// Wire channel of each block channel.
    active: Vec<u16>,
    scratch: Planar,
    xruns: Arc<AtomicU64>,
    /// Frames since `start`, lost ones included.
    position: u64,
    last_event: Option<u64>,
    /// Where the next captured packet should begin; `None` before the first.
    next_packet: Option<u64>,
}

impl<S: Stream> Engine<S> {
    /// Allocates everything the loop needs.
    pub(crate) fn new(
        stream: S,
        config: EngineConfig,
        xruns: Arc<AtomicU64>,
    ) -> Result<Self, WasapiError> {
        let capacity = stream.capacity();
        if config.block == 0 || config.period == 0 || capacity < config.block {
            let kind = WasapiErrorKind::Contract(DeviceError::UnsupportedSetup);
            return Err(WasapiError::new(kind, "sizing the endpoint buffer"));
        }
        let active: Vec<u16> = config
            .active
            .iter()
            .filter_map(|c| u16::try_from(c).ok())
            .collect();
        debug_assert!(active.iter().all(|&c| c < config.format.channels));
        Ok(Engine {
            scratch: Planar::new(active.len(), capacity as usize)?,
            stream,
            config,
            active,
            xruns,
            position: 0,
            last_event: None,
            next_packet: None,
        })
    }

    /// Fills the first period of a render stream, then starts the clock.
    pub(crate) fn start(&mut self, callback: &mut dyn AudioCallback) -> Result<(), WasapiError> {
        (self.position, self.last_event, self.next_packet) = (0, None, None);
        if self.config.flow == Flow::Render {
            self.render(callback)?;
        }
        self.stream.start()
    }

    pub(crate) fn stop(&mut self) -> Result<(), WasapiError> {
        self.stream.stop()
    }

    /// Waits for one buffer event and moves the audio it announces.
    pub(crate) fn pass(&mut self, callback: &mut dyn AudioCallback) -> Result<(), WasapiError> {
        if !self.stream.wait()? {
            // A silent event usually means the endpoint went away; `padding` says so.
            return self.stream.padding().map(|_| ());
        }
        match self.config.flow {
            Flow::Render => {
                self.count_missed_periods();
                self.render(callback)
            }
            Flow::Capture => self.capture(callback),
        }
    }

    /// Only one period is queued ahead, so an event that comes a whole period late found the
    /// endpoint out of data. The threshold is 1.75 periods, because an event is itself up to
    /// a fraction of a period early or late.
    fn count_missed_periods(&mut self) {
        let now = self.stream.now();
        let period = frames_to_hns(self.config.period, self.config.format.rate).max(1);
        if let Some(last) = self.last_event.replace(now) {
            let elapsed = now.saturating_sub(last);
            if elapsed.saturating_mul(4) >= period.saturating_mul(7) {
                let missed = (elapsed + period / 2) / period - 1;
                self.xrun(missed.saturating_mul(u64::from(self.config.period)));
            }
        }
    }

    /// Counts one glitch that lost `frames` frames.
    fn xrun(&mut self, frames: u64) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
        self.position = self.position.saturating_add(frames);
    }

    fn render(&mut self, callback: &mut dyn AudioCallback) -> Result<(), WasapiError> {
        let capacity = self.stream.capacity();
        if self.config.exclusive {
            return self.render_block(callback, capacity);
        }
        // Blocks need not divide the period: queue blocks until one period is covered.
        loop {
            let queued = self.stream.padding()?;
            let block = self.config.block;
            if queued >= self.config.period || queued.saturating_add(block) > capacity {
                return Ok(());
            }
            self.render_block(callback, block)?;
        }
    }

    fn render_block(
        &mut self,
        callback: &mut dyn AudioCallback,
        frames: u32,
    ) -> Result<(), WasapiError> {
        let mut out = self.scratch.block(frames as usize);
        out.fill(0.0);
        let mut rt = DeviceRtCtx::new(self.position, f64::from(self.config.format.rate));
        callback.process(no_channels(frames), out.reborrow(), &mut rt);
        let (out, active, format) = (out.into_block(), &self.active, &self.config.format);
        let written = self
            .stream
            .write(frames, |wire| encode(&out, active, format, wire))?;
        self.position += u64::from(frames);
        if !written {
            self.xrun(0);
        }
        Ok(())
    }

    fn capture(&mut self, callback: &mut dyn AudioCallback) -> Result<(), WasapiError> {
        loop {
            let (scratch, active) = (&mut self.scratch, &self.active);
            let (format, capacity) = (&self.config.format, self.stream.capacity());
            let mut got = (0, 0, false);
            // Copy the packet out first, so that it goes back to Windows before the callback runs.
            let more = self.stream.read(|packet| {
                let frames = packet.frames.min(capacity);
                let mut block = scratch.block(frames as usize);
                if packet.silent {
                    block.fill(0.0);
                } else {
                    decode(packet.wire, format, active, &mut block);
                }
                got = (frames, packet.position, packet.discontinuity);
            })?;
            if !more {
                return Ok(());
            }
            let (frames, position, discontinuity) = got;
            // The first packet of a stream is often flagged; there is nothing before it to lose.
            if let (true, Some(expected)) = (discontinuity, self.next_packet) {
                self.xrun(position.saturating_sub(expected));
            }
            self.next_packet = Some(position.saturating_add(u64::from(frames)));
            self.deliver(callback, frames);
        }
    }

    /// Passes the captured frames on in blocks the callback's buffer size allows.
    fn deliver(&mut self, callback: &mut dyn AudioCallback, frames: u32) {
        let captured = self.scratch.block(frames as usize).into_block();
        let mut from = 0;
        while from < frames {
            let to = frames.min(from + self.config.block);
            let input = captured.slice_frames(from as usize..to as usize);
            let mut rt = DeviceRtCtx::new(self.position, f64::from(self.config.format.rate));
            let output = AudioBlockMut::new(&mut [], 0, input.frames(), input.frames())
                .expect("a block without channels needs no samples");
            callback.process(input, output, &mut rt);
            self.position += u64::from(to - from);
            from = to;
        }
    }
}

/// The input of a device that has none.
fn no_channels(frames: u32) -> AudioBlock<'static, f32> {
    AudioBlock::new(&[], 0, frames as usize, frames as usize)
        .expect("a block without channels needs no samples")
}
