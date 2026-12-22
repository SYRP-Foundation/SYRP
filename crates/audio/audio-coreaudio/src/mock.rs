//! A scripted [`Hal`] for tests on every OS.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use crate::hal::{
    Aggregate, Direction, Event, Hal, HalError, HalResult, Listener, ObjectId, SYSTEM_OBJECT,
    Subscription,
};
use crate::io::{IoGate, RawBuffer};

/// `kAudioHardwareBadObjectError`, what the real HAL answers for an id that has gone.
pub(crate) const BAD_OBJECT: i32 = i32::from_be_bytes(*b"!obj");

/// One side of a scripted device.
#[derive(Clone, Default)]
pub(crate) struct Side {
    /// Channels per stream.
    pub(crate) streams: Vec<u32>,
    /// Driver names by channel; missing entries have no name.
    pub(crate) names: Vec<String>,
    pub(crate) latency: u32,
    pub(crate) safety: u32,
    /// One latency per stream.
    pub(crate) stream_latencies: Vec<u32>,
}

impl Side {
    pub(crate) fn streams(streams: &[u32]) -> Self {
        Side {
            streams: streams.to_vec(),
            stream_latencies: vec![0; streams.len()],
            ..Side::default()
        }
    }
}

/// How a scripted device answers a request to change its rate or buffer size.
#[derive(Clone, Copy)]
pub(crate) enum Answer {
    /// Changes before the call returns.
    AtOnce,
    /// Changes on another thread after a delay, like real hardware.
    After(Duration),
    /// Reports success and never changes.
    Never,
    /// Refuses with this status.
    Refuse(i32),
}

/// A scripted device object.
#[derive(Clone)]
pub(crate) struct MockDevice {
    pub(crate) uid: String,
    pub(crate) name: String,
    pub(crate) input: Side,
    pub(crate) output: Side,
    pub(crate) ranges: Vec<(f64, f64)>,
    pub(crate) sizes: (u32, u32),
    pub(crate) size: u32,
    pub(crate) rate: f64,
    pub(crate) on_rate: Answer,
    pub(crate) on_size: Answer,
    pub(crate) float: bool,
    /// Refuses to start IO with this status.
    pub(crate) refuse_start: Option<i32>,
    /// Every rate and size asked for, in order.
    pub(crate) requests: Vec<f64>,
}

impl MockDevice {
    /// 44.1 (current) and 48 kHz, 16 to 4096 frames, currently 512; changes happen at once.
    pub(crate) fn new(uid: &str, inputs: &[u32], outputs: &[u32]) -> Self {
        MockDevice {
            uid: uid.to_owned(),
            name: format!("{uid} name"),
            input: Side::streams(inputs),
            output: Side::streams(outputs),
            ranges: vec![(44_100.0, 44_100.0), (48_000.0, 48_000.0)],
            sizes: (16, 4096),
            size: 512,
            rate: 44_100.0,
            on_rate: Answer::AtOnce,
            on_size: Answer::AtOnce,
            float: true,
            refuse_start: None,
            requests: Vec::new(),
        }
    }

    fn side(&self, side: Direction) -> &Side {
        match side {
            Direction::Input => &self.input,
            Direction::Output => &self.output,
        }
    }
}

struct Registration {
    token: u64,
    device: ObjectId,
    event: Event,
    listener: Listener,
}

#[derive(Default)]
struct State {
    devices: Vec<(ObjectId, MockDevice)>,
    default_output: Option<ObjectId>,
    /// Every aggregate asked for.
    aggregates: Vec<Aggregate>,
    /// How an aggregate gets its streams; `None` is at once.
    on_aggregate: Option<Answer>,
    /// Devices plugged in so far.
    last_id: ObjectId,
    fail_list: Option<i32>,
    listeners: Vec<Registration>,
    overloads: Vec<(u64, ObjectId, &'static AtomicU64)>,
    io: Vec<(u64, ObjectId, Arc<IoGate>)>,
    last_token: u64,
}

/// Clones share one set of devices.
#[derive(Default, Clone)]
pub(crate) struct MockHal {
    state: Arc<Mutex<State>>,
}

impl MockHal {
    pub(crate) fn new() -> Arc<Self> {
        Arc::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Plugs `device` in under a fresh object id, as the HAL does on every connection.
    pub(crate) fn plug(&self, device: MockDevice) -> ObjectId {
        let id = {
            let mut st = self.state();
            st.last_id += 1;
            let id = SYSTEM_OBJECT + st.last_id;
            st.devices.push((id, device));
            id
        };
        self.notify(SYSTEM_OBJECT, Event::DeviceList);
        id
    }

    pub(crate) fn unplug(&self, id: ObjectId) {
        self.state().devices.retain(|(d, _)| *d != id);
        self.notify(id, Event::Alive);
        self.notify(SYSTEM_OBJECT, Event::DeviceList);
    }

    pub(crate) fn set_default(&self, id: Option<ObjectId>) {
        self.state().default_output = id;
        self.notify(SYSTEM_OBJECT, Event::DefaultOutput);
    }

    /// Makes reading the device list fail with `status`.
    pub(crate) fn fail_list(&self, status: impl Into<Option<i32>>) {
        self.state().fail_list = status.into();
    }

    pub(crate) fn aggregates(&self) -> Vec<Aggregate> {
        self.state().aggregates.clone()
    }

    pub(crate) fn on_aggregate(&self, answer: Answer) {
        self.state().on_aggregate = Some(answer);
    }

    /// How many listeners are registered.
    pub(crate) fn listeners(&self) -> usize {
        self.state().listeners.len()
    }

    /// Changes a device and calls the listeners of `event`, as the HAL does.
    pub(crate) fn change(&self, id: ObjectId, event: Event, f: impl FnOnce(&mut MockDevice)) {
        if self.with(id, f).is_ok() {
            self.notify(id, event);
        }
    }

    /// Calls the listeners of `event` on this thread.
    pub(crate) fn notify(&self, id: ObjectId, event: Event) {
        let matches = |r: &&Registration| r.device == id && r.event == event;
        let call: Vec<Listener> = {
            let st = self.state();
            let found = st.listeners.iter().filter(matches);
            found.map(|r| Arc::clone(&r.listener)).collect()
        };
        call.iter().for_each(|listener| listener());
    }

    /// Reports one processor overload.
    pub(crate) fn overload(&self, id: ObjectId) {
        let st = self.state();
        let watching = st.overloads.iter().filter(|(_, d, _)| *d == id);
        watching.for_each(|(_, _, counter)| {
            counter.fetch_add(1, Ordering::Relaxed);
        });
    }

    /// The running IO procedures of a device.
    pub(crate) fn running(&self, id: ObjectId) -> Vec<Arc<IoGate>> {
        let st = self.state();
        let gates = st.io.iter().filter(|(_, d, _)| *d == id);
        gates.map(|(_, _, gate)| Arc::clone(gate)).collect()
    }

    /// Removes the entry with `token` when dropped.
    fn subscribe(&self, add: impl FnOnce(&mut State, u64)) -> Subscription {
        let mut st = self.state();
        st.last_token += 1;
        let token = st.last_token;
        add(&mut st, token);
        let hal = self.clone();
        Subscription::new(move || {
            let mut st = hal.state();
            st.listeners.retain(|r| r.token != token);
            st.overloads.retain(|(t, ..)| *t != token);
            st.io.retain(|(t, ..)| *t != token);
        })
    }

    /// Carries out a request to change a setting the way `answer` says.
    fn answer(
        &self,
        id: ObjectId,
        event: Event,
        answer: Answer,
        f: impl FnOnce(&mut MockDevice) + Send + 'static,
    ) -> HalResult<()> {
        match answer {
            Answer::AtOnce => self.change(id, event, f),
            Answer::After(delay) => {
                let hal = self.clone();
                thread::spawn(move || {
                    thread::sleep(delay);
                    hal.change(id, event, f);
                });
            }
            Answer::Never => {}
            Answer::Refuse(status) => {
                let operation = "change a mock setting";
                return Err(HalError { operation, status });
            }
        }
        Ok(())
    }

    pub(crate) fn with<T>(
        &self,
        id: ObjectId,
        f: impl FnOnce(&mut MockDevice) -> T,
    ) -> HalResult<T> {
        let mut st = self.state();
        let device = st.devices.iter_mut().find(|(d, _)| *d == id);
        device.map(|(_, d)| f(d)).ok_or(HalError {
            operation: "read a mock property",
            status: BAD_OBJECT,
        })
    }
}

impl Hal for MockHal {
    fn devices(&self) -> HalResult<Vec<ObjectId>> {
        let st = self.state();
        match st.fail_list {
            Some(status) => Err(HalError {
                operation: "read the device list",
                status,
            }),
            None => Ok(st.devices.iter().map(|(id, _)| *id).collect()),
        }
    }

    fn default_output(&self) -> HalResult<Option<ObjectId>> {
        Ok(self.state().default_output)
    }

    fn find(&self, uid: &str) -> HalResult<Option<ObjectId>> {
        let st = self.state();
        let found = st.devices.iter().find(|(_, d)| d.uid == uid);
        Ok(found.map(|(id, _)| *id))
    }

    fn uid(&self, device: ObjectId) -> HalResult<String> {
        self.with(device, |d| d.uid.clone())
    }

    fn name(&self, device: ObjectId) -> HalResult<String> {
        self.with(device, |d| d.name.clone())
    }

    fn is_alive(&self, device: ObjectId) -> HalResult<bool> {
        self.with(device, |_| true)
    }

    fn stream_channels(&self, device: ObjectId, side: Direction) -> HalResult<Vec<u32>> {
        self.with(device, |d| d.side(side).streams.clone())
    }

    fn channel_name(&self, device: ObjectId, side: Direction, channel: u32) -> Option<String> {
        self.with(device, |d| {
            d.side(side).names.get(channel as usize).cloned()
        })
        .ok()
        .flatten()
    }

    fn rate_ranges(&self, device: ObjectId) -> HalResult<Vec<(f64, f64)>> {
        self.with(device, |d| d.ranges.clone())
    }

    fn buffer_size_range(&self, device: ObjectId) -> HalResult<(u32, u32)> {
        self.with(device, |d| d.sizes)
    }

    fn buffer_size(&self, device: ObjectId) -> HalResult<u32> {
        self.with(device, |d| d.size)
    }

    fn nominal_rate(&self, device: ObjectId) -> HalResult<f64> {
        self.with(device, |d| d.rate)
    }

    fn set_nominal_rate(&self, device: ObjectId, rate: f64) -> HalResult<()> {
        let answer = self.with(device, |d| {
            d.requests.push(rate);
            d.on_rate
        })?;
        self.answer(device, Event::NominalRate, answer, move |d| d.rate = rate)
    }

    fn set_buffer_size(&self, device: ObjectId, frames: u32) -> HalResult<()> {
        let answer = self.with(device, |d| {
            d.requests.push(f64::from(frames));
            d.on_size
        })?;
        self.answer(device, Event::BufferSize, answer, move |d| d.size = frames)
    }

    fn listen(
        &self,
        device: ObjectId,
        event: Event,
        listener: Listener,
    ) -> HalResult<Subscription> {
        Ok(self.subscribe(|st, token| {
            st.listeners.push(Registration {
                token,
                device,
                event,
                listener,
            });
        }))
    }

    fn watch_overloads(
        &self,
        device: ObjectId,
        counter: &'static AtomicU64,
    ) -> HalResult<Subscription> {
        Ok(self.subscribe(|st, token| st.overloads.push((token, device, counter))))
    }

    fn is_float(&self, device: ObjectId, _side: Direction) -> HalResult<bool> {
        self.with(device, |d| d.float)
    }

    fn start_io(&self, device: ObjectId, gate: Arc<IoGate>) -> HalResult<Subscription> {
        if let Some(status) = self.with(device, |d| d.refuse_start)? {
            let operation = "start a mock device";
            return Err(HalError { operation, status });
        }
        Ok(self.subscribe(|st, token| st.io.push((token, device, gate))))
    }

    fn create_aggregate(&self, aggregate: &Aggregate) -> HalResult<ObjectId> {
        let part = |uid: &str| self.with(self.find(uid)?.unwrap_or(0), |d| d.clone());
        let (output, input) = (part(&aggregate.output)?, part(&aggregate.input)?);
        let join = |side| [&output.side(side).streams[..], &input.side(side).streams].concat();
        let (inputs, outputs) = (join(Direction::Input), join(Direction::Output));
        let mut device = MockDevice::new(&aggregate.uid, &[], &[]);
        device.name.clone_from(&aggregate.name);
        device.rate = output.rate;
        device.size = output.size;
        let answer = {
            let mut st = self.state();
            st.aggregates.push(aggregate.clone());
            st.on_aggregate.unwrap_or(Answer::AtOnce)
        };
        let id = self.plug(device);
        let build = move |d: &mut MockDevice| {
            d.input = Side::streams(&inputs);
            d.output = Side::streams(&outputs);
            d.output.latency = 1000;
        };
        self.answer(id, Event::Streams, answer, build)?;
        Ok(id)
    }

    fn destroy_aggregate(&self, device: ObjectId) -> HalResult<()> {
        self.with(device, |_| ())?;
        self.unplug(device);
        Ok(())
    }

    fn device_latency(&self, device: ObjectId, side: Direction) -> HalResult<u32> {
        self.with(device, |d| d.side(side).latency)
    }

    fn safety_offset(&self, device: ObjectId, side: Direction) -> HalResult<u32> {
        self.with(device, |d| d.side(side).safety)
    }

    fn stream_latencies(&self, device: ObjectId, side: Direction) -> HalResult<Vec<u32>> {
        self.with(device, |d| d.side(side).stream_latencies.clone())
    }
}

/// One IO cycle as the hardware sees it: a test-driven IO clock for one [`IoGate`].
pub(crate) struct Cycle {
    /// Interleaved samples and channel count of each input stream.
    pub(crate) input: Vec<(Vec<f32>, u32)>,
    /// The same for each output stream; starts as noise.
    pub(crate) output: Vec<(Vec<f32>, u32)>,
}

impl Cycle {
    /// A cycle for streams of these channel counts. Input sample `f` of hardware channel `c` is
    /// `100 * (c + 1) + f`.
    pub(crate) fn new(inputs: &[u32], outputs: &[u32], frames: usize) -> Self {
        let mut first = 0;
        let mut stream = |&n: &u32| {
            let at = |f| (first..first + n).map(move |c| (100 * (c + 1)) as f32 + f as f32);
            let samples = (0..frames).flat_map(at).collect();
            first += n;
            (samples, n)
        };
        let input = inputs.iter().map(&mut stream).collect();
        let noise = |&n: &u32| (vec![9.0; frames * n as usize], n);
        let output = outputs.iter().map(noise).collect();
        Cycle { input, output }
    }

    /// Plays this cycle through `gate`, with the callback barred from the allocator.
    pub(crate) fn run(&mut self, gate: &IoGate, time: Option<f64>) {
        self.play(|i, o| {
            // SAFETY: the buffers describe this cycle's own vectors, borrowed mutably here.
            syrp_rt::no_alloc(|| unsafe { gate.run(i, o, time) });
        });
    }

    /// Gives `f` the buffer lists the HAL would pass.
    pub(crate) fn play(&mut self, f: impl FnOnce(&[RawBuffer], &[RawBuffer])) {
        let raw = |(samples, channels): &mut (Vec<f32>, u32)| RawBuffer {
            channels: *channels,
            bytes: size_of_val(samples.as_slice()) as u32,
            data: samples.as_mut_ptr(),
        };
        let input: Vec<_> = self.input.iter_mut().map(raw).collect();
        let output: Vec<_> = self.output.iter_mut().map(raw).collect();
        f(&input, &output);
    }
}
