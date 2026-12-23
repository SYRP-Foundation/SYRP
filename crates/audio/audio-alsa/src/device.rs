// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The device state machine: closed, open, running, and gone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use syrp_device_api::{AudioCallback, AudioDeviceSetup, DeviceError, DeviceInfo};
use syrp_thread::{RealtimeOptions, SchedulingStatus, Thread, ThreadHandle};

use crate::AlsaError;
use crate::engine::{Control, Engine};
use crate::negotiate::{self, StreamConfig};
use crate::pcm::{Backend, Direction, Errno, HwCaps, Pcm, PcmSource};

/// How long `stop` waits for the audio thread, which only a stuck callback can hold up.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// What the audio thread hands back when it ends.
struct Finished<P> {
    engine: Engine<P>,
    callback: Box<dyn AudioCallback>,
    result: Result<(), Errno>,
}

/// A running callback.
struct Running<P> {
    control: Arc<Control>,
    /// False once the callback has been told it stopped.
    alive: Arc<AtomicBool>,
    finished: Arc<Mutex<Option<Finished<P>>>>,
    /// Waits for the audio thread and calls `stopped`, so that this never happens on the audio
    /// thread, not even when the device vanishes.
    keeper: ThreadHandle,
    realtime: SchedulingStatus,
}

/// One direction of a device: what to open, and what it can do once that is known.
struct Side {
    source: PcmSource,
    caps: Option<HwCaps>,
}

/// An ALSA device over any [`Backend`].
pub(crate) struct Device<B: Backend> {
    backend: Arc<B>,
    info: DeviceInfo,
    capture: Option<Side>,
    playback: Option<Side>,
    same_card: bool,
    setup: Option<AudioDeviceSetup>,
    engine: Option<Engine<B::Pcm>>,
    running: Option<Running<B::Pcm>>,
    control: Arc<Control>,
    latency: (u32, u32),
    last_error: Option<AlsaError>,
}

impl<B: Backend> Device<B> {
    /// A closed device. Opens each PCM briefly to learn what it can do; one that is busy or
    /// has no such direction is left for `open` to report.
    pub fn new(
        backend: Arc<B>,
        info: DeviceInfo,
        capture: Option<PcmSource>,
        playback: Option<PcmSource>,
        same_card: bool,
    ) -> Self {
        let mut last_error = None;
        let mut side = |source: Option<PcmSource>, direction| {
            let source = source?;
            let caps = match backend.open(&source, direction).and_then(|mut p| p.caps()) {
                Ok(caps) => Some(caps),
                // Most devices lack one direction; that is not an error.
                Err(Errno::NOENT) => return None,
                Err(e) => {
                    last_error = Some(AlsaError::opening(e));
                    None
                }
            };
            Some(Side { source, caps })
        };
        let capture = side(capture, Direction::Capture);
        let playback = side(playback, Direction::Playback);
        Device {
            backend,
            info,
            capture,
            playback,
            same_card,
            setup: None,
            engine: None,
            running: None,
            control: Arc::default(),
            latency: (0, 0),
            last_error,
        }
    }

    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn channel_names(side: Option<&Side>, prefix: &str) -> Vec<String> {
        let count = side
            .and_then(|s| s.caps.as_ref())
            .map_or(0, negotiate::channel_count);
        (1..=count).map(|c| format!("{prefix} {c}")).collect()
    }

    pub fn input_channel_names(&self) -> Vec<String> {
        Self::channel_names(self.capture.as_ref(), "Input")
    }

    pub fn output_channel_names(&self) -> Vec<String> {
        Self::channel_names(self.playback.as_ref(), "Output")
    }

    fn caps(&self) -> Vec<&HwCaps> {
        let sides = self.capture.iter().chain(&self.playback);
        sides.filter_map(|s| s.caps.as_ref()).collect()
    }

    pub fn available_sample_rates(&self) -> Vec<f64> {
        negotiate::sample_rates(&self.caps())
    }

    pub fn available_buffer_sizes(&self) -> Vec<u32> {
        negotiate::buffer_sizes(&self.caps())
    }

    pub fn setup(&self) -> Option<AudioDeviceSetup> {
        self.setup
    }

    pub fn latency(&self) -> (u32, u32) {
        self.latency
    }

    pub fn xruns(&self) -> u64 {
        self.control.xruns.load(Ordering::Relaxed)
    }

    /// Why the last call failed, or why the stream stopped by itself.
    pub fn last_error(&self) -> Option<AlsaError> {
        let failed = self.running.as_ref().and_then(|r| {
            let finished = r.finished.lock().unwrap_or_else(PoisonError::into_inner);
            finished.as_ref().and_then(|f| f.result.err())
        });
        failed.map(AlsaError::streaming).or(self.last_error)
    }

    pub fn realtime_status(&self) -> SchedulingStatus {
        let none = SchedulingStatus::NotRequested;
        self.running.as_ref().map_or(none, |r| r.realtime)
    }

    pub fn is_running(&self) -> bool {
        let alive = |r: &Running<B::Pcm>| r.alive.load(Ordering::Acquire);
        self.running.as_ref().is_some_and(alive)
    }

    /// Opens and configures one direction for `channels` channels.
    fn open_side(
        backend: &B,
        side: &mut Side,
        direction: Direction,
        channels: u32,
        (rate, period): (u32, u32),
    ) -> Result<(B::Pcm, StreamConfig), AlsaError> {
        let mut pcm = backend
            .open(&side.source, direction)
            .map_err(AlsaError::opening)?;
        let caps = match &mut side.caps {
            Some(caps) => caps,
            // It was busy when the device was created.
            unknown => unknown.insert(pcm.caps().map_err(AlsaError::opening)?),
        };
        if channels > negotiate::channel_count(caps) {
            return Err(AlsaError::configuring(Errno::INVAL));
        }
        let config = negotiate::configure(&mut pcm, caps, channels, rate, period)?;
        Ok((pcm, config))
    }

    pub fn open(&mut self, setup: &AudioDeviceSetup) -> Result<(), AlsaError> {
        self.close();
        self.last_error = None;
        let result = self.open_streams(setup);
        match result {
            Ok(engine) => {
                self.control = Arc::default();
                self.engine = Some(engine);
                self.setup = Some(*setup);
                Ok(())
            }
            Err(e) => {
                self.last_error = Some(e);
                Err(e)
            }
        }
    }

    fn open_streams(&mut self, setup: &AudioDeviceSetup) -> Result<Engine<B::Pcm>, AlsaError> {
        let refused = AlsaError::configuring(Errno::INVAL);
        let rate = setup.sample_rate();
        // ALSA rates are whole numbers of hertz.
        if !(1.0..=f64::from(u32::MAX)).contains(&rate) || rate.fract() != 0.0 {
            return Err(refused);
        }
        let shape = (rate as u32, setup.buffer_size());
        if shape.1 == 0 {
            return Err(refused);
        }
        let (inputs, outputs) = (setup.inputs().span(), setup.outputs().span());
        // With no active channel at all, one direction still runs to clock the callback.
        let idle = inputs == 0 && outputs == 0;
        let play = outputs > 0 || (idle && self.playback.is_some());
        let capt = inputs > 0 || (idle && !play);
        let backend = &*self.backend;
        let open = |side: &mut Option<Side>, wanted: bool, direction, channels| {
            if !wanted {
                return Ok(None);
            }
            let side = side.as_mut().ok_or(refused)?;
            Self::open_side(backend, side, direction, channels, shape).map(Some)
        };
        let playback = open(&mut self.playback, play, Direction::Playback, outputs)?;
        let capture = open(&mut self.capture, capt, Direction::Capture, inputs)?;
        let latency = (
            capture.as_ref().map_or(0, |(_, c)| c.period),
            playback.as_ref().map_or(0, |(_, c)| c.buffer),
        );
        let engine = Engine::new(setup, capture, playback, self.same_card)?;
        self.latency = latency;
        Ok(engine)
    }

    pub fn close(&mut self) {
        drop(self.stop());
        self.engine = None;
        self.setup = None;
        self.latency = (0, 0);
    }

    pub fn start(&mut self, mut callback: Box<dyn AudioCallback>) -> Result<(), AlsaError> {
        if self.is_running() {
            return Err(DeviceError::AlreadyRunning.into());
        }
        // Collects a stream that stopped by itself and whose callback was not taken back.
        drop(self.stop());
        if let Some(e @ AlsaError::Gone { .. }) = self.last_error {
            return Err(e);
        }
        let (Some(setup), Some(engine)) = (self.setup, self.engine.take()) else {
            return Err(DeviceError::NotOpen.into());
        };
        callback.about_to_start(&setup);
        let result = self.launch(&setup, engine, callback);
        self.last_error = result.err();
        result
    }

    /// Starts the audio thread, waits for its streams to start, and leaves a keeper with it.
    /// If either thread cannot be created, the callback is still told that it stopped.
    fn launch(
        &mut self,
        setup: &AudioDeviceSetup,
        engine: Engine<B::Pcm>,
        callback: Box<dyn AudioCallback>,
    ) -> Result<(), AlsaError> {
        // The audio thread takes the parts from here and puts them back at the end.
        let parts = Finished {
            engine,
            callback,
            result: Ok(()),
        };
        let control = Arc::clone(&self.control);
        control.exit.store(false, Ordering::Release);
        let finished = Arc::new(Mutex::new(Some(parts)));
        let alive = Arc::new(AtomicBool::new(true));
        let (give, given) = sync_channel::<ThreadHandle>(1);
        let (slot, flag) = (Arc::clone(&finished), Arc::clone(&alive));
        let keeper = Thread::builder("syrp-alsa-keeper")
            .spawn(move |_| {
                // Joins the audio thread; there is none if it could not be spawned.
                if let Ok(audio) = given.recv() {
                    audio.wait_for_thread_to_exit(None);
                }
                let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(f) = &mut *slot {
                    f.callback.stopped();
                }
                flag.store(false, Ordering::Release);
            })
            .map_err(|_| {
                let mut slot = finished.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(f) = &mut *slot {
                    f.callback.stopped();
                }
                self.lose_streams()
            })?;
        let (tell, told) = sync_channel(1);
        let period = Duration::from_secs_f64(f64::from(setup.buffer_size()) / setup.sample_rate());
        let slot = Arc::clone(&finished);
        let audio = Thread::builder("syrp-alsa-audio")
            .realtime(RealtimeOptions::new().with_processing_period(period))
            .spawn(move |_| {
                let taken = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
                let Some(mut parts) = taken else { return };
                let begun = parts.engine.begin();
                let _ = tell.send(begun);
                parts.result = match begun {
                    Ok(_) => parts.engine.run(&mut *parts.callback, &control),
                    Err(e) => Err(e),
                };
                parts.engine.halt();
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(parts);
            })
            .map_err(|_| self.lose_streams())?;
        let realtime = audio.realtime_status();
        if let SchedulingStatus::Refused { os_error, .. } = realtime {
            syrp_sys::write_to_log(&format!(
                "warning: ALSA audio thread runs without real-time priority (OS error \
                 {os_error:?}); expect dropouts at small buffer sizes"
            ));
        }
        let _ = give.send(audio);
        let begun = told.recv().unwrap_or(Err(Errno::INVAL));
        self.running = Some(Running {
            control: Arc::clone(&self.control),
            alive,
            finished,
            keeper,
            realtime,
        });
        match begun {
            Ok(latency) => {
                self.latency = latency;
                Ok(())
            }
            Err(e) => {
                drop(self.stop());
                Err(AlsaError::streaming(e))
            }
        }
    }

    /// Narrows both directions to one sample format, to test each on PCMs that take them all.
    #[cfg(test)]
    pub fn only_format(&mut self, format: syrp_audio_basics::convert::SampleFormat) {
        for side in self.capture.iter_mut().chain(&mut self.playback) {
            if let Some(caps) = &mut side.caps {
                caps.formats.retain(|f| *f == format);
            }
        }
    }

    /// Closes the device after its streams were lost with a thread.
    fn lose_streams(&mut self) -> AlsaError {
        self.setup = None;
        AlsaError::ThreadFailed
    }

    pub fn stop(&mut self) -> Option<Box<dyn AudioCallback>> {
        let running = self.running.take()?;
        running.control.exit.store(true, Ordering::Release);
        let joined = running.keeper.stop(STOP_TIMEOUT).is_ok();
        let finished = running
            .finished
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(finished) = finished.filter(|_| joined) else {
            // The callback panicked or never returned: its streams went with it.
            self.last_error = Some(self.lose_streams());
            return None;
        };
        self.last_error = finished.result.err().map(AlsaError::streaming);
        self.engine = Some(finished.engine);
        Some(finished.callback)
    }
}

impl<B: Backend> Drop for Device<B> {
    fn drop(&mut self) {
        self.close();
    }
}
