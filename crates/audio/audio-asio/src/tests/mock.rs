// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A scripted driver. A test keeps the [`MockDriver`] handle and plays the hardware: it fires
//! buffer switches and messages through the real [`HOST`], as a loaded driver would.

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use syrp_device_api::{DeviceError, DeviceId, DeviceInfo};

use crate::driver::{AsioDriver, BufferLimits, Catalog, Channel, Direction, Halves, OutputReady};
use crate::error::{AsioError, AsioErrorKind};
use crate::host::{HOST, Message, lock};
use crate::sample::{Encoding, SampleType};

pub(super) const F32_LE: SampleType = SampleType {
    encoding: Encoding::F32,
    big_endian: false,
};

/// Every test that creates or opens a device holds this: a process has one [`HOST`].
pub(super) fn host_turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    lock(&TURN)
}

/// What the driver answers. Tests change it at any time.
#[derive(Clone)]
pub(super) struct Script {
    pub(super) inputs: Vec<Option<SampleType>>,
    pub(super) outputs: Vec<Option<SampleType>>,
    pub(super) limits: BufferLimits,
    pub(super) rates: Vec<f64>,
    pub(super) rate: f64,
    pub(super) latencies: (u32, u32),
    /// Added to both latencies while buffers exist.
    pub(super) buffer_latency: bool,
    pub(super) output_ready: bool,
    /// The call, by name, that fails, and how.
    pub(super) fail: Option<(&'static str, AsioError)>,
    /// Messages the driver sends from inside `create_buffers`.
    pub(super) sends_in_create: Vec<Message>,
}

impl Script {
    pub(super) fn new(inputs: usize, outputs: usize) -> Self {
        Script {
            inputs: vec![Some(F32_LE); inputs],
            outputs: vec![Some(F32_LE); outputs],
            limits: BufferLimits {
                min: 4,
                max: 64,
                preferred: 16,
                granularity: -1,
            },
            rates: vec![44_100.0, 48_000.0],
            rate: 44_100.0,
            latencies: (10, 20),
            buffer_latency: false,
            output_ready: false,
            fail: None,
            sends_in_create: Vec::new(),
        }
    }
}

/// One channel's double buffer.
struct Buffer {
    channel: (Direction, u32),
    halves: Halves,
    layout: Layout,
}

struct State {
    script: Script,
    buffers: Vec<Buffer>,
    calls: Vec<String>,
    loaded: u32,
}

/// A test's handle on one installed driver.
#[derive(Clone)]
pub(super) struct MockDriver {
    state: Arc<Mutex<State>>,
    ready_signals: Arc<AtomicU32>,
}

impl MockDriver {
    pub(super) fn new(script: Script) -> Self {
        let state = State {
            script,
            buffers: Vec::new(),
            calls: Vec::new(),
            loaded: 0,
        };
        MockDriver {
            state: Arc::new(Mutex::new(state)),
            ready_signals: Arc::default(),
        }
    }

    pub(super) fn edit(&self, change: impl FnOnce(&mut Script)) {
        change(&mut lock(&self.state).script);
    }

    /// The calls since the last `take_calls` that change the driver's state.
    pub(super) fn take_calls(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.state).calls)
    }

    /// How many copies of the driver are loaded.
    pub(super) fn loaded(&self) -> u32 {
        lock(&self.state).loaded
    }

    pub(super) fn ready_signals(&self) -> u32 {
        self.ready_signals.load(Ordering::SeqCst)
    }

    fn half(&self, channel: (Direction, u32), half: usize) -> (NonNull<u8>, usize) {
        let state = lock(&self.state);
        let buffer = state.buffers.iter().find(|b| b.channel == channel).unwrap();
        (buffer.halves.0[half], buffer.layout.size())
    }

    /// Writes the start of an input half, as the converter hardware would.
    pub(super) fn set_input(&self, channel: u32, half: usize, bytes: &[u8]) {
        let (to, len) = self.half((Direction::Input, channel), half);
        assert!(bytes.len() <= len);
        // SAFETY: the half holds `len` bytes, and no buffer switch runs: the test thread that
        // calls this is the one that fires them.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.as_ptr(), bytes.len()) }
    }

    pub(super) fn fill_output(&self, channel: u32, half: usize, byte: u8) {
        let (to, len) = self.half((Direction::Output, channel), half);
        // SAFETY: as in `set_input`.
        unsafe { std::ptr::write_bytes(to.as_ptr(), byte, len) }
    }

    pub(super) fn output(&self, channel: u32, half: usize) -> Vec<u8> {
        let (from, len) = self.half((Direction::Output, channel), half);
        // SAFETY: as in `set_input`; the memory was zeroed when it was allocated.
        unsafe { std::slice::from_raw_parts(from.as_ptr(), len) }.to_vec()
    }

    pub(super) fn output_f32(&self, channel: u32, half: usize) -> Vec<f32> {
        let bytes = self.output(channel, half);
        let samples = bytes.as_chunks().0.iter();
        samples.map(|b| f32::from_le_bytes(*b)).collect()
    }
}

/// The installed drivers of a test, each named by its id.
#[derive(Default)]
pub(super) struct MockCatalog(pub(super) Vec<(&'static str, MockDriver)>);

impl Catalog for MockCatalog {
    fn drivers(&self) -> Vec<DeviceInfo> {
        let info = |(id, _): &(&'static str, _)| DeviceInfo::new(DeviceId::new(*id), *id);
        self.0.iter().map(info).collect()
    }

    fn load(&self, id: &DeviceId) -> Result<Box<dyn AsioDriver>, AsioError> {
        let missing = AsioError::contract(DeviceError::NotFound, "load driver");
        let (_, driver) = (self.0.iter())
            .find(|(name, _)| *name == id.as_str())
            .ok_or(missing)?;
        lock(&driver.state).loaded += 1;
        Ok(Box::new(MockAsioDriver {
            handle: driver.clone(),
        }))
    }
}

/// The loaded side of a [`MockDriver`].
struct MockAsioDriver {
    handle: MockDriver,
}

impl MockAsioDriver {
    /// Records a call that changes state and fails it if the script says so.
    fn enter(&self, call: &'static str, detail: &str) -> Result<MutexGuard<'_, State>, AsioError> {
        let mut state = lock(&self.handle.state);
        state.calls.push(format!("{call}{detail}"));
        Self::check(&state, call)?;
        Ok(state)
    }

    fn ask(&self, call: &'static str) -> Result<MutexGuard<'_, State>, AsioError> {
        let state = lock(&self.handle.state);
        Self::check(&state, call)?;
        Ok(state)
    }

    fn check(state: &State, call: &'static str) -> Result<(), AsioError> {
        match state.script.fail {
            Some((name, error)) if name == call => Err(error),
            _ => Ok(()),
        }
    }
}

impl AsioDriver for MockAsioDriver {
    fn init(&mut self) -> Result<(), AsioError> {
        self.ask("init").map(drop)
    }

    fn channel_counts(&mut self) -> Result<(u32, u32), AsioError> {
        let state = self.ask("channel_counts")?;
        let (inputs, outputs) = (&state.script.inputs, &state.script.outputs);
        Ok((inputs.len() as u32, outputs.len() as u32))
    }

    fn channel(&mut self, direction: Direction, index: u32) -> Result<Channel, AsioError> {
        let state = self.ask("channel")?;
        let (list, name) = match direction {
            Direction::Input => (&state.script.inputs, "In"),
            Direction::Output => (&state.script.outputs, "Out"),
        };
        Ok(Channel {
            name: format!("{name} {index}"),
            sample_type: list[index as usize],
        })
    }

    fn buffer_limits(&mut self) -> Result<BufferLimits, AsioError> {
        Ok(self.ask("buffer_limits")?.script.limits)
    }

    fn latencies(&mut self) -> Result<(u32, u32), AsioError> {
        let state = self.ask("latencies")?;
        let (input, output) = state.script.latencies;
        let frames = match state.buffers.first() {
            Some(buffer) if state.script.buffer_latency => buffer.layout.size() as u32 / 4,
            _ => 0,
        };
        Ok((input + frames, output + frames))
    }

    fn supports_rate(&mut self, rate: f64) -> bool {
        lock(&self.handle.state).script.rates.contains(&rate)
    }

    fn sample_rate(&mut self) -> Result<f64, AsioError> {
        Ok(self.ask("sample_rate")?.script.rate)
    }

    fn set_sample_rate(&mut self, rate: f64) -> Result<(), AsioError> {
        self.enter("set_sample_rate", &format!(" {rate}"))?
            .script
            .rate = rate;
        Ok(())
    }

    fn create_buffers(
        &mut self,
        channels: &[(Direction, u32)],
        frames: u32,
    ) -> Result<Vec<Halves>, AsioError> {
        let mut state = self.enter("create_buffers", &format!(" {frames}"))?;
        assert!(state.buffers.is_empty(), "buffers created twice");
        for (direction, index) in channels {
            let list = match direction {
                Direction::Input => &state.script.inputs,
                Direction::Output => &state.script.outputs,
            };
            let bytes = list[*index as usize].unwrap().bytes();
            // Exact and unaligned to a cache line, so that Miri sees any overrun.
            let layout = Layout::from_size_align(bytes * frames as usize, 4).unwrap();
            // SAFETY: the size is above zero: every sample type and buffer size is.
            let half = || NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
            let halves = Halves([half(), half()]);
            state.buffers.push(Buffer {
                channel: (*direction, *index),
                halves,
                layout,
            });
        }
        let halves = state.buffers.iter().map(|b| b.halves).collect();
        let messages = state.script.sends_in_create.clone();
        drop(state);
        for message in messages {
            HOST.message(message);
        }
        Ok(halves)
    }

    fn dispose_buffers(&mut self) {
        let mut state = lock(&self.handle.state);
        if state.buffers.is_empty() {
            return;
        }
        state.calls.push("dispose_buffers".into());
        for buffer in state.buffers.drain(..) {
            for half in buffer.halves.0 {
                // SAFETY: allocated in `create_buffers` with this layout and freed once.
                unsafe { dealloc(half.as_ptr(), buffer.layout) }
            }
        }
    }

    fn output_ready(&mut self) -> Option<OutputReady> {
        let signals = Arc::clone(&self.handle.ready_signals);
        let wanted = lock(&self.handle.state).script.output_ready;
        wanted.then(|| -> OutputReady {
            Box::new(move || {
                signals.fetch_add(1, Ordering::SeqCst);
            })
        })
    }

    fn start(&mut self) -> Result<(), AsioError> {
        self.enter("start", "").map(drop)
    }

    fn stop(&mut self) -> Result<(), AsioError> {
        self.enter("stop", "").map(drop)
    }

    fn control_panel(&mut self) -> Result<(), AsioError> {
        self.enter("control_panel", "").map(drop)
    }
}

impl Drop for MockAsioDriver {
    fn drop(&mut self) {
        self.dispose_buffers();
        lock(&self.handle.state).loaded -= 1;
    }
}

/// A driver error with a code, for scripts.
pub(super) const fn driver_error(kind: AsioErrorKind, code: i32) -> AsioError {
    AsioError::with_code(kind, "mock call", code)
}
