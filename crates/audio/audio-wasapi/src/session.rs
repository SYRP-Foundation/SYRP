// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The audio thread of an open device. It opens the stream, runs the callback between start
//! and stop, and closes the stream; the stream never leaves it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::time::Duration;

use syrp_device_api::{AudioCallback, AudioDeviceSetup, DeviceError};
use syrp_thread::{RealtimeOptions, Thread, ThreadHandle};

use crate::caps::exclusive_format;
use crate::device::Side;
use crate::endpoint::{Backend, Endpoint, Flow, Sharing, Stream, Streaming};
use crate::engine::{Engine, EngineConfig, Input};
use crate::format::{Encoding, WireFormat, hns_to_frames, hns_to_frames_up};
use crate::{WasapiError, WasapiErrorKind, WasapiMode};

type Callback = Box<dyn AudioCallback>;
type EngineOf<B> = Engine<<<B as Backend>::Endpoint as Streaming>::Stream>;

/// What to open.
pub(crate) struct Plan {
    pub(crate) mode: WasapiMode,
    /// At least one of the two is set.
    pub(crate) input: Option<Side>,
    pub(crate) output: Option<Side>,
    pub(crate) setup: AudioDeviceSetup,
}

/// What was opened.
#[derive(Debug, Clone, Copy)]
struct Opened {
    /// The requested setup, with the buffer size an exclusive driver settled on.
    setup: AudioDeviceSetup,
    input_latency: u32,
    output_latency: u32,
}

/// A callback to run, and where to send the news about it.
struct Start {
    callback: Callback,
    /// `Ok` once the stream runs; otherwise the unstarted callback comes back.
    started: SyncSender<Result<(), (WasapiError, Callback)>>,
    /// Gets the callback after its last block.
    finished: SyncSender<Finished>,
}

/// A callback after its last block.
struct Finished {
    callback: Callback,
    /// Its `stopped` was called already, because the stream was lost.
    told: bool,
}

#[derive(Default)]
struct Status {
    stop: AtomicBool,
    running: AtomicBool,
    /// The stream failed while running, or the callback panicked.
    lost: AtomicBool,
}

/// An open device. Dropping it stops the stream and ends its thread.
pub(crate) struct Session {
    // Dropped before `thread`: the audio thread ends when its command line closes.
    commands: Sender<Start>,
    finished: Option<Receiver<Finished>>,
    status: Arc<Status>,
    xruns: Arc<AtomicU64>,
    opened: Opened,
    _thread: ThreadHandle,
}

impl Session {
    pub(crate) fn open<B>(backend: Arc<B>, plan: Plan) -> Result<Self, WasapiError>
    where
        B: Backend<Endpoint: Streaming>,
    {
        const FAILED: WasapiError =
            WasapiError::new(WasapiErrorKind::ThreadFailed, "starting the audio thread");
        let (commands, inbox) = channel();
        let (reply, opened) = sync_channel(1);
        let status = Arc::new(Status::default());
        let xruns = Arc::new(AtomicU64::new(0));
        let period = f64::from(plan.setup.buffer_size()) / plan.setup.sample_rate();
        let options = RealtimeOptions::new()
            .with_priority(8)
            .with_processing_period(Duration::from_secs_f64(period));
        let (thread_status, thread_xruns) = (Arc::clone(&status), Arc::clone(&xruns));
        let thread = Thread::builder("syrp-wasapi-audio")
            .realtime(options)
            .spawn(move |_| {
                let attached = backend.attach();
                let engine = attached.and_then(|attachment| {
                    let (engine, opened) = open_engine(&*backend, &plan, thread_xruns)?;
                    Ok((engine, opened, attachment))
                });
                match engine {
                    // The engine is dropped before the attachment, which has to outlive it.
                    Ok((engine, opened, _attachment)) => {
                        let _ = reply.send(Ok(opened));
                        serve(engine, &inbox, &thread_status);
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            })
            .map_err(|_| FAILED)?;
        Ok(Session {
            opened: opened.recv().map_err(|_| FAILED)??,
            commands,
            finished: None,
            status,
            xruns,
            _thread: thread,
        })
    }

    pub(crate) fn setup(&self) -> AudioDeviceSetup {
        self.opened.setup
    }

    pub(crate) fn latency(&self, flow: Flow) -> u32 {
        match flow {
            Flow::Capture => self.opened.input_latency,
            Flow::Render => self.opened.output_latency,
        }
    }

    pub(crate) fn xruns(&self) -> u64 {
        self.xruns.load(Ordering::Relaxed)
    }

    pub(crate) fn is_running(&self) -> bool {
        self.status.running.load(Ordering::Acquire)
    }

    /// Whether the endpoint went away, or the callback panicked, while running.
    pub(crate) fn is_lost(&self) -> bool {
        self.status.lost.load(Ordering::Acquire)
    }

    /// Runs `callback` until `stop`. Returns once the stream has started.
    pub(crate) fn start(&mut self, mut callback: Callback) -> Result<(), WasapiError> {
        let contract = |e| WasapiError::new(WasapiErrorKind::Contract(e), "start");
        if self.is_lost() {
            return Err(contract(DeviceError::Disconnected));
        }
        if self.finished.is_some() {
            return Err(contract(DeviceError::AlreadyRunning));
        }
        callback.about_to_start(&self.opened.setup);
        self.status.stop.store(false, Ordering::Release);
        let (started, news) = sync_channel(1);
        let (finished, callback_back) = sync_channel(1);
        let start = Start {
            callback,
            started,
            finished,
        };
        if let Err(unsent) = self.commands.send(start) {
            discard(unsent.0.callback);
            return Err(contract(DeviceError::Disconnected));
        }
        match news.recv() {
            Ok(Ok(())) => {
                self.finished = Some(callback_back);
                Ok(())
            }
            Ok(Err((e, callback))) => {
                discard(callback);
                Err(e)
            }
            // The callback panicked in its first block.
            Err(_) => Err(contract(DeviceError::Disconnected)),
        }
    }

    /// Ends the callback and returns it, after its `stopped`. `None` if none was started, or
    /// if it panicked.
    pub(crate) fn stop(&mut self) -> Option<Callback> {
        let finished = self.finished.take()?;
        self.status.stop.store(true, Ordering::Release);
        let Finished { mut callback, told } = finished.recv().ok()?;
        if !told {
            callback.stopped();
        }
        Some(callback)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.stop());
    }
}

/// Ends a callback that never ran.
fn discard(mut callback: Callback) {
    callback.stopped();
}

/// Calls `stopped` on a callback whose stream was lost, without waiting for the device's owner
/// to call `stop`. A thread of its own does it, because `stopped` must stay off this one.
fn tell_stopped(callback: Callback, finished: SyncSender<Finished>) {
    let (hand_over, handed) = sync_channel::<(Callback, SyncSender<Finished>)>(1);
    let helper = std::thread::Builder::new()
        .name("syrp-wasapi-stopped".into())
        .spawn(move || {
            if let Ok((mut callback, finished)) = handed.recv() {
                callback.stopped();
                let told = true;
                let _ = finished.send(Finished { callback, told });
            }
        });
    if helper.is_ok() {
        let _ = hand_over.send((callback, finished));
    } else {
        // `stop` calls it instead.
        let told = false;
        let _ = finished.send(Finished { callback, told });
    }
}

/// Runs one callback after another until the session closes its command line.
fn serve<S: Stream>(mut engine: Engine<S>, inbox: &Receiver<Start>, status: &Status) {
    /// Clears `running` however the loop ends.
    struct Running<'a>(&'a Status);
    impl Drop for Running<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.lost.store(true, Ordering::Release);
            }
            self.0.running.store(false, Ordering::Release);
        }
    }
    while let Ok(mut start) = inbox.recv() {
        let running = Running(status);
        if let Err(e) = engine.start(&mut *start.callback) {
            let _ = engine.stop();
            drop(running);
            let _ = start.started.send(Err((e, start.callback)));
            continue;
        }
        status.running.store(true, Ordering::Release);
        let _ = start.started.send(Ok(()));
        while !status.stop.load(Ordering::Acquire) {
            if engine.pass(&mut *start.callback).is_err() {
                status.lost.store(true, Ordering::Release);
                break;
            }
        }
        let _ = engine.stop();
        drop(running);
        if status.lost.load(Ordering::Acquire) {
            tell_stopped(start.callback, start.finished);
        } else {
            let told = false;
            let callback = start.callback;
            let _ = start.finished.send(Finished { callback, told });
        }
    }
}

/// A stream and how it is paced.
struct Opening<S> {
    stream: S,
    format: WireFormat,
    block: u32,
    period: u32,
    /// The stream latency plus one period, in frames.
    latency: u32,
}

/// Negotiates the format and opens a stream on one endpoint.
fn open_stream<B>(
    backend: &B,
    plan: &Plan,
    side: &Side,
) -> Result<Opening<<B::Endpoint as Streaming>::Stream>, WasapiError>
where
    B: Backend<Endpoint: Streaming>,
{
    let endpoint = backend.endpoint(&side.id)?;
    let mix = endpoint.mix_format()?;
    if mix != side.mix {
        // What the device offers was read for another format.
        let changed = "open (the endpoint's format has changed)";
        return Err(WasapiError::new(WasapiErrorKind::Invalidated, changed));
    }
    let (rate, block) = (plan.setup.sample_rate() as u32, plan.setup.buffer_size());
    let (format, sharing, period) = match plan.mode {
        WasapiMode::Exclusive => {
            let refused = WasapiError::new(WasapiErrorKind::UnsupportedFormat, "open");
            let format = exclusive_format(&endpoint, &mix, rate)?.ok_or(refused)?;
            (format, Sharing::Exclusive { period: block }, block)
        }
        WasapiMode::SharedLowLatency if rate == mix.rate => {
            (mix, Sharing::LowLatency { period: block }, block)
        }
        // IAudioClient3 streams cannot convert the rate, so other rates get the engine's
        // default period in low-latency mode too.
        WasapiMode::Shared | WasapiMode::SharedLowLatency => {
            let period = hns_to_frames_up(endpoint.device_periods()?.default, rate);
            let buffer = period.saturating_add(block);
            (
                mix.with(Encoding::F32, rate),
                Sharing::Engine { buffer },
                period,
            )
        }
    };
    let stream = endpoint.open(&format, sharing)?;
    // An exclusive event always moves the whole buffer, whatever size was asked for.
    let (block, period) = match plan.mode {
        WasapiMode::Exclusive => (stream.capacity(), stream.capacity()),
        _ => (block, period),
    };
    Ok(Opening {
        latency: hns_to_frames(stream.latency()?, rate).saturating_add(period),
        stream,
        format,
        block,
        period,
    })
}

/// Opens the streams and allocates the loop. With both an input and an output, the render
/// stream paces the callback.
fn open_engine<B>(
    backend: &B,
    plan: &Plan,
    xruns: Arc<AtomicU64>,
) -> Result<(EngineOf<B>, Opened), WasapiError>
where
    B: Backend<Endpoint: Streaming>,
{
    let open = |side: &Option<Side>| {
        let side = side.as_ref();
        side.map(|s| open_stream(backend, plan, s)).transpose()
    };
    let (input, output) = (open(&plan.input)?, open(&plan.output)?);
    let mut opened = Opened {
        setup: plan.setup,
        input_latency: input.as_ref().map_or(0, |i| i.latency),
        output_latency: output.as_ref().map_or(0, |o| o.latency),
    };
    let config = |flow, active, o: &Opening<_>| EngineConfig {
        flow,
        format: o.format,
        active,
        block: o.block,
        period: o.period,
        exclusive: plan.mode == WasapiMode::Exclusive,
    };
    let (inputs, outputs) = (plan.setup.inputs(), plan.setup.outputs());
    let (block, engine) = match (input, output) {
        (Some(i), Some(o)) => {
            let config = config(Flow::Render, outputs, &o);
            let input = Input::new(i.stream, i.format, inputs, i.period, &config)?;
            opened.input_latency = opened.input_latency.saturating_add(input.reserve());
            let engine = Engine::new(o.stream, config, xruns)?;
            (o.block, engine.with_input(input))
        }
        (None, Some(o)) => {
            let config = config(Flow::Render, outputs, &o);
            (o.block, Engine::new(o.stream, config, xruns)?)
        }
        (Some(i), None) => {
            let config = config(Flow::Capture, inputs, &i);
            (i.block, Engine::new(i.stream, config, xruns)?)
        }
        (None, None) => {
            let kind = WasapiErrorKind::Contract(DeviceError::NotFound);
            return Err(WasapiError::new(kind, "open"));
        }
    };
    opened.setup = AudioDeviceSetup::new(plan.setup.sample_rate(), block)
        .with_inputs(inputs)
        .with_outputs(outputs);
    Ok((engine, opened))
}
