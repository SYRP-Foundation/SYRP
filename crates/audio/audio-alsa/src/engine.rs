// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The period loop: waits, reads, calls back, writes, and recovers. Everything from
//! [`Engine::run`] down is on the audio thread and neither allocates nor locks.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use syrp_audio_basics::AudioBuffer;
use syrp_audio_basics::convert::{self, Endianness};
use syrp_device_api::{AudioCallback, AudioDeviceSetup, ChannelMask, DeviceRtCtx};

use crate::AlsaError;
use crate::fifo::{DriftFifo, Taken};
use crate::negotiate::StreamConfig;
use crate::pcm::{Direction, Errno, Pcm};

/// Longest single wait, so that a stop request is seen even when the hardware stalls.
const WAIT: Duration = Duration::from_millis(100);
/// Waits with no progress before a stream counts as stalled and is restarted: two seconds, or
/// twice the period if that is longer.
fn patience(period: usize, rate: f64) -> u32 {
    (2.0 * period as f64 / rate / WAIT.as_secs_f64()).max(20.0) as u32
}

/// Recoveries in a row, with no block between them, before the stream counts as failed.
const MAX_RECOVERIES: u32 = 10;
/// How often, and how many times, to ask a suspended device to resume before preparing it anew.
const RESUME_PAUSE: Duration = Duration::from_millis(10);
const MAX_RESUMES: u32 = 500;

/// What the audio thread shares with the device.
#[derive(Debug, Default)]
pub(crate) struct Control {
    pub exit: AtomicBool,
    pub xruns: AtomicU64,
}

impl Control {
    fn exiting(&self) -> bool {
        self.exit.load(Ordering::Acquire)
    }

    fn count_xrun(&self) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
    }
}

/// One running direction: the PCM, one period in its own format, and the same period planar
/// with every hardware channel.
struct Stream<P> {
    pcm: P,
    config: StreamConfig,
    bytes: Vec<u8>,
    planar: AudioBuffer<f32>,
    /// The active channels.
    mask: ChannelMask,
    /// The same period with the active channels only, as the callback sees it.
    block: AudioBuffer<f32>,
    /// Frames of the current period already read or written.
    done: usize,
    /// See [`patience`].
    patience: u32,
}

impl<P: Pcm> Stream<P> {
    fn new(pcm: P, config: StreamConfig, mask: ChannelMask, rate: f64) -> Result<Self, AlsaError> {
        let no_room = |_| AlsaError::configuring(Errno::INVAL);
        let (channels, period) = (config.channels as usize, config.period as usize);
        let size = channels * period * config.format.bytes_per_sample();
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|_| AlsaError::configuring(Errno::INVAL))?;
        bytes.resize(size, 0);
        let mut stream = Stream {
            pcm,
            config,
            bytes,
            planar: AudioBuffer::new(channels, period).map_err(no_room)?,
            mask,
            block: AudioBuffer::new(mask.count() as usize, period).map_err(no_room)?,
            done: 0,
            patience: patience(period, rate),
        };
        // Probes the CPU for the converters now, off the audio thread.
        stream.encode().map_err(AlsaError::configuring)?;
        Ok(stream)
    }

    fn frame_bytes(&self) -> usize {
        self.config.channels as usize * self.config.format.bytes_per_sample()
    }

    fn period(&self) -> usize {
        self.config.period as usize
    }

    /// Decodes the first `frames` frames of `bytes` into the active-channel block.
    fn decode(&mut self, frames: usize) -> Result<(), Errno> {
        let bytes = &self.bytes[..frames * self.frame_bytes()];
        convert::read_into(
            bytes,
            self.config.format,
            Endianness::Little,
            true,
            self.config.channels as usize,
            &mut self.planar.as_block_mut().into_slice_frames(0..frames),
        )
        .map_err(|_| Errno::INVAL)?;
        for (k, c) in self.mask.iter().enumerate() {
            self.block.channel_mut(k)[..frames]
                .copy_from_slice(&self.planar.channel(c as usize)[..frames]);
        }
        Ok(())
    }

    /// Encodes the active-channel block into `bytes`; inactive channels are silent.
    fn encode(&mut self) -> Result<(), Errno> {
        for (k, c) in self.mask.iter().enumerate() {
            self.planar
                .channel_mut(c as usize)
                .copy_from_slice(self.block.channel(k));
        }
        convert::write_from(
            &self.planar.as_block(),
            &mut self.bytes,
            self.config.format,
            Endianness::Little,
            true,
        )
        .map_err(|_| Errno::INVAL)
    }

    /// Whether a whole period can be moved, waiting up to [`WAIT`] for it.
    fn ready(&mut self) -> Result<bool, Errno> {
        let need = self.config.period - self.done as u32;
        if self.pcm.avail()? >= need {
            return Ok(true);
        }
        if !self.pcm.wait(WAIT)? {
            return Ok(false);
        }
        let ready = self.pcm.avail()?;
        if ready < need {
            // Woken early (some plugins do that): nap instead of spinning.
            syrp_thread::sleep(Duration::from_micros(500));
        }
        Ok(ready >= need)
    }

    /// Reads until `bytes` holds a whole period; `false` if the PCM ran out first.
    fn read_period(&mut self) -> Result<bool, Errno> {
        let size = self.frame_bytes();
        while self.done < self.period() {
            match self.pcm.read(&mut self.bytes[self.done * size..]) {
                Ok(0) | Err(Errno::AGAIN) => return Ok(false),
                Ok(n) => self.done += n,
                Err(e) => return Err(e),
            }
        }
        self.done = 0;
        Ok(true)
    }

    /// Writes the whole of `bytes`, waiting for room as long as [`patience`] says.
    fn write_period(&mut self) -> Result<(), Errno> {
        let size = self.frame_bytes();
        let mut idle = 0;
        self.done = 0;
        while self.done < self.period() {
            match self.pcm.write(&self.bytes[self.done * size..]) {
                Ok(0) | Err(Errno::AGAIN) => {
                    idle += 1;
                    if idle > self.patience {
                        return Err(Errno::TIMEDOUT);
                    }
                    self.pcm.wait(WAIT)?;
                }
                Ok(n) => self.done += n,
                Err(e) => return Err(e),
            }
        }
        self.done = 0;
        Ok(())
    }

    /// Fills the playback buffer with silence, so that the callback has a full buffer of time.
    fn prefill(&mut self) -> Result<(), Errno> {
        self.block.clear();
        self.encode()?;
        for _ in 0..self.config.buffer / self.config.period {
            self.write_period()?;
        }
        Ok(())
    }
}

/// Where a period failed.
type Fault = (Direction, Errno);

/// The streams of one open device.
pub(crate) struct Engine<P> {
    capture: Option<Stream<P>>,
    playback: Option<Stream<P>>,
    /// Set when the two directions run on separate clocks.
    fifo: Option<DriftFifo>,
    /// What the callback reads when input comes through the FIFO, or there is none.
    input: AudioBuffer<f32>,
    /// What the callback writes when there is no playback.
    no_output: AudioBuffer<f32>,
    period: usize,
    rate: f64,
    position: u64,
}

impl<P: Pcm> Engine<P> {
    /// Joins the configured PCMs. With both directions, `same_card` asks for them to be linked;
    /// when they cannot be, they run on separate clocks.
    pub fn new(
        setup: &AudioDeviceSetup,
        capture: Option<(P, StreamConfig)>,
        playback: Option<(P, StreamConfig)>,
        same_card: bool,
    ) -> Result<Self, AlsaError> {
        let no_room = |_| AlsaError::configuring(Errno::INVAL);
        let mut capture = capture
            .map(|(pcm, config)| Stream::new(pcm, config, setup.inputs(), setup.sample_rate()))
            .transpose()?;
        let mut playback = playback
            .map(|(pcm, config)| Stream::new(pcm, config, setup.outputs(), setup.sample_rate()))
            .transpose()?;
        let period = setup.buffer_size() as usize;
        let mut fifo = None;
        let mut inputs = 0;
        if let (Some(c), Some(p)) = (&mut capture, &mut playback)
            && !(same_card && p.pcm.link(&mut c.pcm).is_ok())
        {
            inputs = setup.inputs().count() as usize;
            let buffer = c.config.buffer as usize;
            fifo = Some(DriftFifo::new(inputs, period, buffer).map_err(no_room)?);
        }
        Ok(Engine {
            capture,
            playback,
            fifo,
            input: AudioBuffer::new(inputs, period).map_err(no_room)?,
            no_output: AudioBuffer::new(0, period).map_err(no_room)?,
            period,
            rate: setup.sample_rate(),
            position: 0,
        })
    }

    /// Whether both directions start and stop as one.
    #[cfg(test)]
    pub fn is_linked(&self) -> bool {
        self.capture.is_some() && self.playback.is_some() && self.fifo.is_none()
    }

    /// Starts every stream from empty buffers and returns the input and output latency.
    pub fn begin(&mut self) -> Result<(u32, u32), Errno> {
        self.position = 0;
        self.restart(None)?;
        Ok(self.latency())
    }

    /// Input latency is one period (plus the FIFO's target), output latency the full buffer.
    /// Both add whatever the driver reports on top of the frames known to be queued.
    fn latency(&mut self) -> (u32, u32) {
        let beyond = |pcm: &mut P, queued: u32| {
            let extra = pcm.delay().unwrap_or(0) - i64::from(queued);
            u32::try_from(extra).unwrap_or(0)
        };
        let held = self.fifo.as_ref().map_or(0, |_| self.period as u32);
        let input = self.capture.as_mut().map_or(0, |c| {
            let queued = c.pcm.avail().unwrap_or(0);
            c.config.period + held + beyond(&mut c.pcm, queued)
        });
        let output = self
            .playback
            .as_mut()
            .map_or(0, |p| p.config.buffer + beyond(&mut p.pcm, p.config.buffer));
        (input, output)
    }

    /// Runs `callback` once per period until asked to exit (`Ok`) or the stream fails.
    pub fn run(
        &mut self,
        callback: &mut dyn AudioCallback,
        control: &Control,
    ) -> Result<(), Errno> {
        let (mut idle, mut recoveries) = (0, 0);
        let patience = patience(self.period, self.rate);
        while !control.exiting() {
            let (side, errno) = match self.cycle(callback, control) {
                Ok(true) => {
                    (idle, recoveries) = (0, 0);
                    continue;
                }
                Ok(false) if idle < patience => {
                    idle += 1;
                    continue;
                }
                Ok(false) => (Direction::Playback, Errno::TIMEDOUT),
                Err((_, Errno::INTR)) => continue,
                Err(fault) => fault,
            };
            idle = 0;
            recoveries += 1;
            if errno.is_gone() || recoveries > MAX_RECOVERIES {
                return Err(errno);
            }
            if errno == Errno::STRPIPE {
                if self.resume(side, control)? {
                    continue;
                }
            } else {
                control.count_xrun();
            }
            // The lost block still counts towards the stream position.
            self.position += self.period as u64;
            // A stall says nothing about which side is stuck.
            let side = (errno != Errno::TIMEDOUT).then_some(side);
            match self.restart(side) {
                Err(e) if e.is_gone() => return Err(e),
                // Anything else shows up again in the next cycle, which counts it.
                _ => {}
            }
        }
        Ok(())
    }

    /// Stops the streams and drops what they hold.
    pub fn halt(&mut self) {
        for s in self.playback.iter_mut().chain(&mut self.capture) {
            let _ = s.pcm.halt();
        }
    }

    /// One period. `false` when the hardware was not ready in time; the next call carries on.
    fn cycle(
        &mut self,
        callback: &mut dyn AudioCallback,
        control: &Control,
    ) -> Result<bool, Fault> {
        let play = |e| (Direction::Playback, e);
        let capt = |e| (Direction::Capture, e);
        if let Some(p) = &mut self.playback
            && !p.ready().map_err(play)?
        {
            return Ok(false);
        }
        if let Some(c) = &mut self.capture {
            if let Some(fifo) = &mut self.fifo {
                if let Err(e) = drain(c, fifo, control) {
                    if e.is_gone() || e == Errno::STRPIPE {
                        return Err(capt(e));
                    }
                    // Playback goes on; only the input starts afresh.
                    control.count_xrun();
                    fifo.reset();
                    restart_capture(c).map_err(capt)?;
                }
                if fifo.take(&mut self.input) == Taken::Dry {
                    control.count_xrun();
                }
            } else {
                if !c.ready().map_err(capt)? || !c.read_period().map_err(capt)? {
                    return Ok(false);
                }
                c.decode(c.period()).map_err(capt)?;
            }
        }
        let input = match (&self.fifo, &self.capture) {
            (None, Some(c)) => c.block.as_block(),
            _ => self.input.as_block(),
        };
        let output = match &mut self.playback {
            Some(p) => &mut p.block,
            None => &mut self.no_output,
        };
        output.clear();
        let mut rt = DeviceRtCtx::new(self.position, self.rate);
        callback.process(input, output.as_block_mut(), &mut rt);
        self.position += self.period as u64;
        if let Some(p) = &mut self.playback {
            p.encode().and_then(|()| p.write_period()).map_err(play)?;
        }
        Ok(true)
    }

    /// Asks a suspended device to carry on. `false` if it has to be prepared anew.
    fn resume(&mut self, side: Direction, control: &Control) -> Result<bool, Errno> {
        let stream = match side {
            Direction::Capture => &mut self.capture,
            Direction::Playback => &mut self.playback,
        };
        let Some(stream) = stream else {
            return Ok(false);
        };
        for _ in 0..MAX_RESUMES {
            match stream.pcm.resume() {
                Ok(()) => return Ok(true),
                Err(Errno::AGAIN) if !control.exiting() => syrp_thread::sleep(RESUME_PAUSE),
                Err(e) if e.is_gone() => return Err(e),
                Err(_) => break,
            }
        }
        Ok(false)
    }

    /// Prepares and starts one side, or everything for `None`. Linked streams always restart
    /// together.
    fn restart(&mut self, side: Option<Direction>) -> Result<(), Errno> {
        let apart = self.fifo.is_some();
        let on = |d| !apart || side.is_none_or(|s| s == d);
        let mut capture = self.capture.as_mut().filter(|_| on(Direction::Capture));
        let mut playback = self.playback.as_mut().filter(|_| on(Direction::Playback));
        for s in playback.iter_mut().chain(&mut capture) {
            let _ = s.pcm.halt();
            s.done = 0;
        }
        // Preparing one linked PCM prepares both and empties them, so prefill comes last.
        if let Some(c) = &mut capture {
            c.pcm.prepare()?;
        }
        if let Some(p) = &mut playback {
            p.pcm.prepare()?;
            p.prefill()?;
            p.pcm.start()?;
        }
        if let Some(c) = &mut capture {
            if apart || playback.is_none() {
                c.pcm.start()?;
            }
            if let Some(fifo) = &mut self.fifo {
                fifo.reset();
            }
        }
        Ok(())
    }
}

fn restart_capture<P: Pcm>(c: &mut Stream<P>) -> Result<(), Errno> {
    let _ = c.pcm.halt();
    c.done = 0;
    c.pcm.prepare()?;
    c.pcm.start()
}

/// Moves the captured frames that are ready into the FIFO, one device buffer at most.
fn drain<P: Pcm>(c: &mut Stream<P>, fifo: &mut DriftFifo, control: &Control) -> Result<(), Errno> {
    let mut left = (c.pcm.avail()?).min(c.config.buffer) as usize;
    while left > 0 {
        let want = left.min(c.period()) * c.frame_bytes();
        let got = match c.pcm.read(&mut c.bytes[..want]) {
            Ok(0) | Err(Errno::AGAIN) => break,
            Ok(n) => n,
            Err(e) => return Err(e),
        };
        c.decode(got)?;
        if !fifo.push(&c.block, got) {
            control.count_xrun();
        }
        left -= got;
    }
    Ok(())
}
