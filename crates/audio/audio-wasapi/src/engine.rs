// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The event-driven processing loop: one [`Engine::pass`] per buffer event. After
//! construction nothing here allocates, locks or blocks, except the event wait itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use syrp_audio_api::{AudioBlock, AudioBlockMut, SIMD_ALIGN};
use syrp_device_api::{AudioCallback, ChannelMask, DeviceError, DeviceRtCtx};

use crate::convert::{decode, encode};
use crate::endpoint::{Flow, Stream};
use crate::fifo::{Fifo, Popped};
use crate::format::{WireFormat, frames_to_hns};
use crate::{WasapiError, WasapiErrorKind};

/// Planar scratch space whose channels start on SIMD boundaries.
pub(crate) struct Planar {
    samples: Vec<f32>,
    /// Samples to skip so that channel 0 is aligned.
    offset: usize,
    channels: usize,
    stride: usize,
}

impl Planar {
    pub(crate) fn new(channels: usize, frames: usize) -> Result<Self, WasapiError> {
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
    pub(crate) fn block(&mut self, frames: usize) -> AudioBlockMut<'_, f32> {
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

/// The wire channel of each active channel.
fn wire_channels(active: ChannelMask, format: &WireFormat) -> Vec<u16> {
    let channels = active.iter().filter_map(|c| u16::try_from(c).ok());
    channels.filter(|&c| c < format.channels).collect()
}

/// The capture half of a duplex device. The render event drives it; its own is ignored.
pub(crate) struct Input<S> {
    stream: S,
    format: WireFormat,
    active: Vec<u16>,
    /// One packet, on its way into the FIFO.
    packet: Planar,
    /// One block, on its way to the callback.
    block: Planar,
    fifo: Fifo,
    next_packet: Option<u64>,
}

impl<S: Stream> Input<S> {
    /// `period` is the capture period, `render` the configuration it will run beside.
    pub(crate) fn new(
        stream: S,
        format: WireFormat,
        active: ChannelMask,
        period: u32,
        render: &EngineConfig,
    ) -> Result<Self, WasapiError> {
        let active = wire_channels(active, &format);
        let channels = active.len();
        Ok(Input {
            packet: Planar::new(channels, stream.capacity() as usize)?,
            block: Planar::new(channels, render.block as usize)?,
            fifo: Fifo::new(channels, period, render.block, render.period)?,
            stream,
            format,
            active,
            next_packet: None,
        })
    }

    /// Frames of latency the FIFO adds.
    pub(crate) fn reserve(&self) -> u32 {
        self.fifo.reserve()
    }

    /// Moves every waiting packet into the FIFO. Returns how many glitches it saw.
    fn drain(&mut self) -> Result<u64, WasapiError> {
        let mut glitches = 0;
        loop {
            let packet = &mut self.packet;
            let Some(got) = take_packet(&mut self.stream, packet, &self.format, &self.active)?
            else {
                return Ok(glitches);
            };
            let after_another = self.next_packet.replace(got.end()).is_some();
            let overflow = self.fifo.push(&self.packet.block(got.frames as usize));
            glitches += u64::from(overflow || got.cut > 0 || (got.discontinuity && after_another));
        }
    }
}

/// A packet that was copied into scratch space.
struct Taken {
    frames: u32,
    /// Frames beyond the endpoint buffer's size, which were dropped. Windows should never
    /// send any.
    cut: u32,
    position: u64,
    discontinuity: bool,
}

impl Taken {
    /// Where the next packet should begin.
    fn end(&self) -> u64 {
        self.position
            .saturating_add(u64::from(self.frames) + u64::from(self.cut))
    }
}

/// Copies the next packet out, so that it goes back to Windows before the callback runs.
fn take_packet<S: Stream>(
    stream: &mut S,
    scratch: &mut Planar,
    format: &WireFormat,
    active: &[u16],
) -> Result<Option<Taken>, WasapiError> {
    let capacity = stream.capacity();
    let mut taken = None;
    stream.read(|packet| {
        let frames = packet.frames.min(capacity);
        let mut block = scratch.block(frames as usize);
        if packet.silent {
            block.fill(0.0);
        } else {
            decode(packet.wire, format, active, &mut block);
        }
        taken = Some(Taken {
            frames,
            cut: packet.frames - frames,
            position: packet.position,
            discontinuity: packet.discontinuity,
        });
    })?;
    Ok(taken)
}

/// Drives one stream, or a render stream with a capture stream beside it, and one callback.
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
    /// Set on a duplex device.
    input: Option<Input<S>>,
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
        let active = wire_channels(config.active, &config.format);
        Ok(Engine {
            scratch: Planar::new(active.len(), capacity as usize)?,
            stream,
            config,
            active,
            xruns,
            position: 0,
            last_event: None,
            next_packet: None,
            input: None,
        })
    }

    /// Makes a render engine duplex.
    pub(crate) fn with_input(mut self, input: Input<S>) -> Self {
        debug_assert_eq!(self.config.flow, Flow::Render);
        self.input = Some(input);
        self
    }

    /// Fills the first period of a render stream, then starts the clock.
    pub(crate) fn start(&mut self, callback: &mut dyn AudioCallback) -> Result<(), WasapiError> {
        (self.position, self.last_event, self.next_packet) = (0, None, None);
        if let Some(input) = &mut self.input {
            input.fifo.clear();
            input.next_packet = None;
            input.stream.start()?;
        }
        if self.config.flow == Flow::Render {
            self.render(callback)?;
        }
        self.stream.start()
    }

    pub(crate) fn stop(&mut self) -> Result<(), WasapiError> {
        let input = self.input.as_mut().map_or(Ok(()), |i| i.stream.stop());
        self.stream.stop().and(input)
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
                if let Some(input) = &mut self.input {
                    let glitches = input.drain()?;
                    self.xruns.fetch_add(glitches, Ordering::Relaxed);
                }
                self.render(callback)?;
                if let Some(input) = &mut self.input {
                    input.fifo.end_pass();
                }
                Ok(())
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
        let mut dry = false;
        if let Some(input) = &mut self.input {
            let mut block = input.block.block(frames as usize);
            dry = input.fifo.pop(&mut block) == Popped::Dry;
            callback.process(block.into_block(), out.reborrow(), &mut rt);
        } else {
            callback.process(no_channels(frames), out.reborrow(), &mut rt);
        }
        let (out, active, format) = (out.into_block(), &self.active, &self.config.format);
        let written = self
            .stream
            .write(frames, |wire| encode(&out, active, format, wire))?;
        self.position += u64::from(frames);
        if dry || !written {
            self.xrun(0);
        }
        Ok(())
    }

    fn capture(&mut self, callback: &mut dyn AudioCallback) -> Result<(), WasapiError> {
        loop {
            let (format, active) = (&self.config.format, &self.active);
            let Some(got) = take_packet(&mut self.stream, &mut self.scratch, format, active)?
            else {
                return Ok(());
            };
            // The first packet of a stream is often flagged; there is nothing before it to lose.
            let expected = self.next_packet.replace(got.end());
            if let (true, Some(expected)) = (got.discontinuity, expected) {
                self.xrun(got.position.saturating_sub(expected));
            }
            self.deliver(callback, got.frames);
            if got.cut > 0 {
                self.xrun(u64::from(got.cut));
            }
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
