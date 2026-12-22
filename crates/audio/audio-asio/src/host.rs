// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The driver-to-host side: buffer switches and messages.
//!
//! ASIO callbacks carry no user pointer, so a process has one [`HOST`] and at most one open
//! device. A [`Claim`] is that device's exclusive right to the host.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle, Thread};
use std::time::Duration;

use syrp_audio_api::{AudioBlock, AudioBlockMut};
use syrp_device_api::{AudioCallback, DeviceId, DeviceRtCtx};
use syrp_simd::{ALIGN, AlignedBuf};

use crate::caps::Caps;
use crate::driver::{Halves, OutputReady};
use crate::error::{AsioError, AsioErrorKind};
use crate::sample::SampleType;

/// The process's one ASIO host.
pub(crate) static HOST: Host = Host {
    engine: AtomicPtr::new(std::ptr::null_mut()),
    in_flight: AtomicUsize::new(0),
    owner: Mutex::new(None),
};

pub(crate) struct Host {
    /// From `Arc::into_raw`, or null while no device is open.
    engine: AtomicPtr<Engine>,
    /// Driver calls that may be holding a reference to `engine`.
    in_flight: AtomicUsize,
    owner: Mutex<Option<Owner>>,
}

struct Owner {
    id: DeviceId,
    caps: Option<Arc<Caps>>,
}

/// Locks `m`; a panic elsewhere does not make the data unusable.
pub(crate) fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a driver tells or asks the host, translated from the SDK's selectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Message {
    /// Is this message handled? `None` is one the backend does not know.
    IsSupported(Option<Query>),
    /// Which ASIO version does the host speak?
    EngineVersion,
    /// The driver must be unloaded and loaded again.
    ResetRequest,
    /// The driver's buffer size has changed.
    BufferSizeChange,
    /// The driver lost sync. Counted only.
    ResyncRequest,
    /// The driver's latencies have changed.
    LatenciesChanged,
    /// The driver missed a deadline.
    Overload,
    /// Does the host want the buffer switch that carries time information?
    SupportsTimeInfo,
    /// Does the host want time code?
    SupportsTimeCode,
    /// Anything else.
    Unknown,
}

/// The message named in a [`Message::IsSupported`] query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Query {
    IsSupported,
    EngineVersion,
    ResetRequest,
    BufferSizeChange,
    ResyncRequest,
    LatenciesChanged,
    Overload,
    SupportsTimeInfo,
    SupportsTimeCode,
}

impl Host {
    /// Runs `f` on the open device's engine, if there is one. Wait-free.
    fn with_engine(&self, f: impl FnOnce(&Engine)) {
        struct Leave<'a>(&'a AtomicUsize);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        let _leave = Leave(&self.in_flight);
        let engine = self.engine.load(Ordering::SeqCst);
        // SAFETY: the pointer is null or came from `Arc::into_raw` in `install`. `uninstall`
        // releases that reference only after it has cleared the pointer and then seen
        // `in_flight` at zero, and this call raised `in_flight` before it loaded the pointer.
        if let Some(engine) = unsafe { engine.as_ref() } {
            f(engine);
        }
    }

    /// The driver wants half `half` (0 or 1) of every buffer processed. Audio thread.
    pub(crate) fn buffer_switch(&self, half: usize) {
        self.with_engine(|engine| engine.buffer_switch(half));
    }

    /// The driver runs at `rate` Hz now. A rate of 0 means it has lost its clock, which a new
    /// `open` could not fix, so it is ignored.
    pub(crate) fn sample_rate_changed(&self, rate: f64) {
        self.with_engine(|engine| {
            if rate > 0.0 && (rate - engine.sample_rate).abs() >= 1.0 {
                engine.signal.raise(CHANGED);
            }
        });
    }

    /// Answers a driver message with the number ASIO expects. Any thread, the audio thread
    /// included.
    pub(crate) fn message(&self, message: Message) -> i32 {
        match message {
            Message::IsSupported(query) => i32::from(match query {
                Some(Query::SupportsTimeCode) | None => false,
                Some(
                    Query::IsSupported
                    | Query::EngineVersion
                    | Query::ResetRequest
                    | Query::BufferSizeChange
                    | Query::ResyncRequest
                    | Query::LatenciesChanged
                    | Query::Overload
                    | Query::SupportsTimeInfo,
                ) => true,
            }),
            Message::EngineVersion => 2,
            Message::ResetRequest | Message::BufferSizeChange | Message::LatenciesChanged => {
                self.with_engine(|engine| engine.signal.raise(CHANGED));
                1
            }
            Message::ResyncRequest => {
                self.with_engine(|engine| {
                    engine.counts.resyncs.fetch_add(1, Ordering::Relaxed);
                });
                1
            }
            Message::Overload => {
                self.with_engine(|engine| {
                    engine.counts.overloads.fetch_add(1, Ordering::Relaxed);
                });
                1
            }
            Message::SupportsTimeInfo => 1,
            Message::SupportsTimeCode | Message::Unknown => 0,
        }
    }

    /// Takes the host for the driver `id`, or fails if any device holds it.
    pub(crate) fn claim(&'static self, id: &DeviceId) -> Result<Claim, AsioError> {
        let mut owner = lock(&self.owner);
        if owner.is_some() {
            return Err(AsioError::new(AsioErrorKind::DeviceInUse, "open"));
        }
        *owner = Some(Owner {
            id: id.clone(),
            caps: None,
        });
        Ok(Claim { host: self })
    }

    /// What the open device offers, if it is the driver `id`: a second copy of a driver that is
    /// in use must not be loaded just to ask it. `None` if `id` is not open.
    pub(crate) fn open_caps(&self, id: &DeviceId) -> Option<Result<Arc<Caps>, AsioError>> {
        let owner = lock(&self.owner);
        let owner = owner.as_ref().filter(|owner| owner.id == *id)?;
        let busy = AsioError::new(AsioErrorKind::DeviceInUse, "create");
        Some(owner.caps.clone().ok_or(busy))
    }
}

/// The exclusive use of a [`Host`]; dropping it lets another device open.
pub(crate) struct Claim {
    host: &'static Host,
}

impl Claim {
    pub(crate) fn publish_caps(&self, caps: Arc<Caps>) {
        if let Some(owner) = lock(&self.host.owner).as_mut() {
            owner.caps = Some(caps);
        }
    }

    /// Sends driver calls to `engine`.
    pub(crate) fn install(&self, engine: Arc<Engine>) {
        self.uninstall();
        let engine = Arc::into_raw(engine).cast_mut();
        self.host.engine.store(engine, Ordering::SeqCst);
    }

    /// Detaches the engine and waits for driver calls that are inside it, so that afterwards
    /// nothing touches the buffers. Not callable from a driver call.
    pub(crate) fn uninstall(&self) {
        let engine = self
            .host
            .engine
            .swap(std::ptr::null_mut(), Ordering::SeqCst);
        while self.host.in_flight.load(Ordering::SeqCst) != 0 {
            thread::sleep(Duration::from_micros(200));
        }
        if !engine.is_null() {
            // SAFETY: a non-null pointer came from `Arc::into_raw` in `install`; the swap made
            // this call its only owner, and no driver call can still be borrowing it.
            drop(unsafe { Arc::from_raw(engine.cast_const()) });
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.uninstall();
        *lock(&self.host.owner) = None;
    }
}

/// One active channel's buffers.
struct Port {
    halves: Halves,
    sample_type: SampleType,
}

/// Everything a buffer switch needs from an open driver. Ports are in ascending channel order.
pub(crate) struct Plan {
    frames: usize,
    inputs: Vec<Port>,
    outputs: Vec<Port>,
    output_ready: Option<OutputReady>,
}

/// Events counted since the device was opened.
#[derive(Debug, Default)]
pub(crate) struct Counts {
    pub(crate) overloads: AtomicU64,
    pub(crate) resyncs: AtomicU64,
}

/// The audio-thread state of one open device.
pub(crate) struct Engine {
    sample_rate: f64,
    /// Set once the driver has created its buffers.
    plan: OnceLock<Plan>,
    stream: TryCell<Option<Stream>>,
    counts: Arc<Counts>,
    signal: Signal,
}

/// A running callback and its scratch memory.
struct Stream {
    callback: Box<dyn AudioCallback>,
    input: AlignedBuf<f32>,
    output: AlignedBuf<f32>,
    stride: usize,
    position: u64,
}

impl Plan {
    /// `halves` and `sample_types` have one entry per active channel, `inputs` input channels
    /// first.
    pub(crate) fn new(
        frames: u32,
        inputs: u32,
        halves: Vec<Halves>,
        sample_types: Vec<SampleType>,
        output_ready: Option<OutputReady>,
    ) -> Self {
        let mut ports: Vec<Port> = halves
            .into_iter()
            .zip(sample_types)
            .map(|(halves, sample_type)| Port {
                halves,
                sample_type,
            })
            .collect();
        let outputs = ports.split_off(ports.len().min(inputs as usize));
        Plan {
            frames: frames as usize,
            inputs: ports,
            outputs,
            output_ready,
        }
    }
}

impl Engine {
    pub(crate) fn new(sample_rate: f64, counts: Arc<Counts>, signal: Signal) -> Self {
        Engine {
            sample_rate,
            plan: OnceLock::new(),
            stream: TryCell::new(None),
            counts,
            signal,
        }
    }

    /// Hands over the buffers. Every port's halves must hold `plan.frames` samples of its type
    /// and stay valid until the engine is uninstalled.
    pub(crate) fn set_plan(&self, plan: Plan) {
        let _already_set = self.plan.set(plan);
    }

    /// Makes `callback` the one that buffer switches run, from position 0.
    pub(crate) fn attach(&self, callback: Box<dyn AudioCallback>) {
        let Some(plan) = self.plan.get() else { return };
        let stride = plan.frames.next_multiple_of(ALIGN / size_of::<f32>());
        let stream = Stream {
            callback,
            input: AlignedBuf::zeroed(plan.inputs.len() * stride),
            output: AlignedBuf::zeroed(plan.outputs.len() * stride),
            stride,
            position: 0,
        };
        self.stream.with(|slot| *slot = Some(stream));
    }

    /// Takes the callback back, after the buffer switch that may be running it.
    pub(crate) fn detach(&self) -> Option<Box<dyn AudioCallback>> {
        self.stream.with(Option::take).map(|stream| stream.callback)
    }

    fn buffer_switch(&self, half: usize) {
        let Some(plan) = self.plan.get().filter(|_| half < 2) else {
            return;
        };
        // The claim fails only while `attach` or `detach` runs, or if a faulty driver switches
        // on two threads at once. Then this block is skipped rather than waited for.
        let claimed = self.stream.try_with(|stream| {
            if let Some(stream) = stream {
                stream.run(plan, half, self.sample_rate);
            } else {
                for port in &plan.outputs {
                    // SAFETY: the claim on `stream` is held and `half` is 0 or 1.
                    unsafe { port.half_mut(half, plan.frames) }.fill(0);
                }
            }
        });
        if let (Some(()), Some(ready)) = (claimed, &plan.output_ready) {
            ready();
        }
    }
}

impl Port {
    /// The bytes of one half.
    ///
    /// # Safety
    /// `half` is 0 or 1, the driver's buffers exist and hold `frames` samples, and the caller
    /// holds the engine's stream claim for as long as it uses the slice: that claim is what
    /// keeps two slices of one half from existing at once.
    #[allow(clippy::mut_from_ref)]
    unsafe fn half_mut(&self, half: usize, frames: usize) -> &mut [u8] {
        let len = frames * self.sample_type.bytes();
        // SAFETY: the driver allocated `frames` samples of this type at this non-null address
        // (`AsioDriver::create_buffers`), bytes need no alignment, the driver does not touch
        // the half it handed over until the switch returns, and the caller has exclusive use.
        unsafe { std::slice::from_raw_parts_mut(self.halves.0[half].as_ptr(), len) }
    }
}

impl Stream {
    fn run(&mut self, plan: &Plan, half: usize, sample_rate: f64) {
        let (frames, stride) = (plan.frames, self.stride);
        for (port, to) in plan.inputs.iter().zip(self.input.chunks_exact_mut(stride)) {
            // SAFETY: `Engine::buffer_switch` holds the stream claim and checked `half`.
            let from = unsafe { port.half_mut(half, frames) };
            port.sample_type.read(from, &mut to[..frames]);
        }
        self.output.fill(0.0);
        let input = AudioBlock::new(&self.input, plan.inputs.len(), frames, stride);
        let output = AudioBlockMut::new(&mut self.output, plan.outputs.len(), frames, stride);
        // Both are always `Ok`: `attach` sized the memory for exactly this shape.
        if let (Ok(input), Ok(output)) = (input, output) {
            let mut rt = DeviceRtCtx::new(self.position, sample_rate);
            self.callback.process(input, output, &mut rt);
        }
        self.position += frames as u64;
        for (port, from) in plan.outputs.iter().zip(self.output.chunks_exact(stride)) {
            // SAFETY: as for the inputs; input and output ports are different buffers.
            let to = unsafe { port.half_mut(half, frames) };
            port.sample_type.write(&from[..frames], to);
        }
    }
}

/// A value one thread uses at a time. The audio thread tries and never waits; others wait for
/// it.
struct TryCell<T> {
    busy: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: `value` is only reached through `try_with`, whose `busy` flag admits one thread at a
// time, so sharing the cell is no more than sending `T` between threads.
unsafe impl<T: Send> Sync for TryCell<T> {}

impl<T> TryCell<T> {
    fn new(value: T) -> Self {
        TryCell {
            busy: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// Runs `f` on the value, or returns `None` if it is in use. Never blocks.
    fn try_with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if self.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        let _release = Release(&self.busy);
        // SAFETY: `busy` was false and is now true, so no other reference exists until
        // `_release` clears it, after this one has ended.
        Some(f(unsafe { &mut *self.value.get() }))
    }

    /// Runs `f` on the value once it is free. Not for the audio thread.
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut f = Some(f);
        loop {
            let done = self.try_with(|value| f.take().map(|f| f(value)));
            if let Some(Some(result)) = done {
                return result;
            }
            thread::sleep(Duration::from_micros(200));
        }
    }
}

/// The device must stop and be opened again.
const CHANGED: u32 = 1;
/// The watcher thread must end.
const CLOSED: u32 = 2;

/// Wakes a [`Watcher`] from any thread without allocating or locking.
pub(crate) struct Signal {
    flags: Arc<AtomicU32>,
    thread: Thread,
}

impl Signal {
    fn raise(&self, flag: u32) {
        self.flags.fetch_or(flag, Ordering::SeqCst);
        self.thread.unpark();
    }
}

/// A thread that turns signals into calls: drivers send messages from their audio thread, where
/// posting a task, which allocates, is not allowed. Dropping it ends and joins the thread.
pub(crate) struct Watcher {
    signal: Signal,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Runs `on_change` on the watcher thread after every change signal. Signals that arrive
    /// close together may share one call.
    pub(crate) fn spawn(on_change: impl Fn() + Send + 'static) -> Result<Self, AsioError> {
        let flags = Arc::new(AtomicU32::new(0));
        let seen = Arc::clone(&flags);
        let thread = thread::Builder::new()
            .name("syrp-asio-events".into())
            .spawn(move || {
                loop {
                    let raised = seen.swap(0, Ordering::SeqCst);
                    if raised & CLOSED != 0 {
                        return;
                    }
                    if raised & CHANGED != 0 {
                        on_change();
                    }
                    thread::park();
                }
            })
            .map_err(|_| AsioError::new(AsioErrorKind::ThreadFailed, "start event thread"))?;
        let signal = Signal {
            flags,
            thread: thread.thread().clone(),
        };
        Ok(Watcher {
            signal,
            thread: Some(thread),
        })
    }

    pub(crate) fn signal(&self) -> Signal {
        Signal {
            flags: Arc::clone(&self.signal.flags),
            thread: self.signal.thread.clone(),
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.signal.raise(CLOSED);
        if let Some(thread) = self.thread.take() {
            let _panicked = thread.join();
        }
    }
}
