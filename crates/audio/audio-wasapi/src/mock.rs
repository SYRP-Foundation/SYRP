// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A scripted backend for tests on every OS.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use syrp_device_api::{DeviceError, DeviceId, DeviceInfo};

use crate::endpoint::{
    Backend, DevicePeriods, Endpoint, EnginePeriods, Flow, Packet, Sharing, Stream, Streaming,
};
use crate::format::{Encoding, WireFormat};
use crate::watch::Listener;
use crate::{WasapiError, WasapiErrorKind};

/// One scripted endpoint: 48 kHz stereo float mix format, 10 ms and 3 ms periods.
#[derive(Debug, Clone)]
pub(crate) struct MockEndpoint {
    pub(crate) id: &'static str,
    pub(crate) flow: Flow,
    pub(crate) mix: WireFormat,
    /// The encodings and rates exclusive mode takes, or the `HRESULT` it always fails with.
    pub(crate) exclusive: Result<Vec<(Encoding, u32)>, u32>,
    pub(crate) device: DevicePeriods,
    pub(crate) engine: EnginePeriods,
    /// What the endpoint's streams go through.
    pub(crate) script: Script,
    pub(crate) log: Arc<Log>,
}

impl MockEndpoint {
    pub(crate) fn new(id: &'static str, flow: Flow) -> Self {
        MockEndpoint {
            id,
            flow,
            mix: WireFormat {
                encoding: Encoding::F32,
                channels: 2,
                rate: 48_000,
                speakers: 3,
            },
            exclusive: Ok(vec![(Encoding::I16, 44_100), (Encoding::I16, 48_000)]),
            device: DevicePeriods {
                default: 100_000,
                minimum: 30_000,
            },
            engine: EnginePeriods {
                default: 480,
                fundamental: 48,
                minimum: 144,
                maximum: 480,
            },
            script: Script::default(),
            log: Arc::default(),
        }
    }
}

impl Endpoint for MockEndpoint {
    fn info(&self) -> Result<DeviceInfo, WasapiError> {
        let name = format!("{} name", self.id);
        Ok(DeviceInfo::new(DeviceId::new(self.id), name))
    }

    fn flow(&self) -> Result<Flow, WasapiError> {
        Ok(self.flow)
    }

    fn mix_format(&self) -> Result<WireFormat, WasapiError> {
        Ok(self.mix)
    }

    fn accepts_exclusive(&self, format: &WireFormat) -> Result<bool, WasapiError> {
        assert_eq!(format.channels, self.mix.channels);
        match &self.exclusive {
            Ok(accepted) => Ok(accepted.contains(&(format.encoding, format.rate))),
            Err(hr) => Err(WasapiError::from_hresult("IsFormatSupported", *hr as i32)),
        }
    }

    fn device_periods(&self) -> Result<DevicePeriods, WasapiError> {
        Ok(self.device)
    }

    fn engine_periods(&self, format: &WireFormat) -> Result<EnginePeriods, WasapiError> {
        assert_eq!(
            *format, self.mix,
            "the engine range is read for the mix format"
        );
        Ok(self.engine)
    }
}

impl Streaming for MockEndpoint {
    type Stream = MockStream;

    fn open(&self, format: &WireFormat, sharing: Sharing) -> Result<MockStream, WasapiError> {
        self.log.opened.lock().unwrap().push((*format, sharing));
        let capacity = match sharing {
            Sharing::Engine { buffer } => buffer,
            Sharing::LowLatency { period } => period * 2,
            // Some hardware wants whole 128-byte units: 32 frames of 16-bit stereo.
            Sharing::Exclusive { period } => period.next_multiple_of(32),
        };
        Ok(MockStream::new(
            *format,
            capacity,
            self.script.clone(),
            Arc::clone(&self.log),
        ))
    }
}

thread_local! {
    static ATTACHED: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct Attached;

impl Drop for Attached {
    fn drop(&mut self) {
        ATTACHED.set(false);
    }
}

pub(crate) struct MockRegistration(Arc<Mutex<Option<Listener>>>);

impl Drop for MockRegistration {
    fn drop(&mut self) {
        // Windows crashes when a COM object outlives its apartment.
        let detached = !ATTACHED.get() && !std::thread::panicking();
        assert!(!detached, "dropped after its attachment");
        *self.0.lock().unwrap() = None;
    }
}

/// Scripted endpoints. Checks that the device logic makes its calls on attached threads.
#[derive(Default)]
pub(crate) struct MockBackend {
    pub(crate) endpoints: Vec<MockEndpoint>,
    pub(crate) default_render: Option<&'static str>,
    /// When set, every call fails with this `HRESULT`.
    pub(crate) broken: Option<u32>,
    /// Set to unplug every endpoint.
    pub(crate) unplugged: Arc<AtomicBool>,
    /// Where to send endpoint events while someone watches.
    pub(crate) listener: Arc<Mutex<Option<Listener>>>,
}

impl MockBackend {
    fn check(&self) -> Result<(), WasapiError> {
        assert!(ATTACHED.get(), "called on a thread that is not attached");
        match self.broken {
            Some(hr) => Err(WasapiError::from_hresult("mock", hr as i32)),
            None => Ok(()),
        }
    }
}

impl Backend for MockBackend {
    type Endpoint = MockEndpoint;

    type Attachment = Attached;

    type Registration = MockRegistration;

    fn attach(&self) -> Result<Attached, WasapiError> {
        ATTACHED.set(true);
        Ok(Attached)
    }

    fn list(&self, flow: Flow) -> Result<Vec<DeviceInfo>, WasapiError> {
        self.check()?;
        let here = !self.unplugged.load(Ordering::Relaxed);
        let matching = self.endpoints.iter().filter(|e| here && e.flow == flow);
        matching.map(Endpoint::info).collect()
    }

    fn default_render(&self) -> Result<Option<DeviceId>, WasapiError> {
        self.check()?;
        Ok(self.default_render.map(DeviceId::new))
    }

    fn endpoint(&self, id: &DeviceId) -> Result<MockEndpoint, WasapiError> {
        self.check()?;
        let here = !self.unplugged.load(Ordering::Relaxed);
        let found = self.endpoints.iter().find(|e| here && e.id == id.as_str());
        let kind = WasapiErrorKind::Contract(DeviceError::NotFound);
        found.cloned().ok_or(WasapiError::new(kind, "mock"))
    }

    fn watch(&self, listener: Listener) -> Result<MockRegistration, WasapiError> {
        self.check()?;
        *self.listener.lock().unwrap() = Some(listener);
        Ok(MockRegistration(Arc::clone(&self.listener)))
    }
}

/// One scripted packet of capture frames.
#[derive(Debug, Clone, Default)]
pub(crate) struct MockPacket {
    pub(crate) wire: Vec<u8>,
    pub(crate) position: u64,
    pub(crate) discontinuity: bool,
    pub(crate) silent: bool,
}

/// One buffer event: when it fires, and what the endpoint did since the one before.
#[derive(Debug, Clone, Default)]
pub(crate) struct Event {
    /// 100 ns units.
    pub(crate) at: u64,
    /// Render frames the endpoint played.
    pub(crate) played: u32,
    pub(crate) packets: Vec<MockPacket>,
}

/// The events of a stream. After the last one, waits time out.
#[derive(Debug, Clone, Default)]
pub(crate) struct Script {
    pub(crate) events: Vec<Event>,
    /// Once the events are used up, every call fails with this `HRESULT`.
    pub(crate) then_fail: Option<u32>,
    /// Packets that arrive at a time, for the capture half of a duplex device, whose own events
    /// nobody waits for.
    pub(crate) arrivals: Vec<(u64, MockPacket)>,
}

/// What a stream did, for tests to read.
#[derive(Debug, Default)]
pub(crate) struct Log {
    /// The time of the last event, which duplex halves share by sharing the log.
    pub(crate) clock: AtomicU64,
    /// The streams opened, in order.
    pub(crate) opened: Mutex<Vec<(WireFormat, Sharing)>>,
    /// The bytes written, up to the capacity a test reserves.
    pub(crate) written: Mutex<Vec<u8>>,
    /// Frames the endpoint wanted and did not find.
    pub(crate) starved: AtomicU32,
    pub(crate) starts: AtomicU32,
    pub(crate) stops: AtomicU32,
    /// Events fired so far.
    pub(crate) events: AtomicU32,
}

/// A stream that follows its script. Allocates nothing once made.
pub(crate) struct MockStream {
    format: WireFormat,
    capacity: u32,
    script: Script,
    log: Arc<Log>,
    next_event: usize,
    next_packet: usize,
    now: u64,
    queued: u32,
    wire: Vec<u8>,
}

impl MockStream {
    pub(crate) fn new(format: WireFormat, capacity: u32, script: Script, log: Arc<Log>) -> Self {
        MockStream {
            wire: vec![0xAA; capacity as usize * Self::frame(&format)],
            format,
            capacity,
            script,
            log,
            next_event: 0,
            next_packet: 0,
            now: 0,
            queued: 0,
        }
    }

    fn frame(format: &WireFormat) -> usize {
        usize::from(format.channels) * usize::from(format.encoding.bytes())
    }

    fn check(&self) -> Result<(), WasapiError> {
        match self.script.then_fail {
            Some(hr) if self.next_event == self.script.events.len() => {
                Err(WasapiError::from_hresult("mock stream", hr as i32))
            }
            _ => Ok(()),
        }
    }
}

impl Stream for MockStream {
    fn capacity(&self) -> u32 {
        self.capacity
    }

    fn latency(&self) -> Result<i64, WasapiError> {
        Ok(50_000)
    }

    fn start(&mut self) -> Result<(), WasapiError> {
        self.log.starts.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), WasapiError> {
        self.log.stops.fetch_add(1, Ordering::Relaxed);
        self.queued = 0;
        Ok(())
    }

    fn wait(&mut self) -> Result<bool, WasapiError> {
        let Some(event) = self.script.events.get(self.next_event) else {
            std::thread::sleep(Duration::from_millis(1));
            return Ok(false);
        };
        (self.now, self.next_packet) = (event.at, 0);
        self.log.clock.store(event.at, Ordering::Relaxed);
        let starved = event.played.saturating_sub(self.queued);
        self.log.starved.fetch_add(starved, Ordering::Relaxed);
        self.queued = self.queued.saturating_sub(event.played);
        self.next_event += 1;
        self.log.events.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    fn now(&self) -> u64 {
        self.now
    }

    fn padding(&self) -> Result<u32, WasapiError> {
        self.check()?;
        Ok(self.queued)
    }

    fn write(&mut self, frames: u32, fill: impl FnOnce(&mut [u8])) -> Result<bool, WasapiError> {
        assert!(
            self.queued + frames <= self.capacity,
            "wrote past the buffer"
        );
        let wire = &mut self.wire[..frames as usize * Self::frame(&self.format)];
        fill(wire);
        self.queued += frames;
        let mut written = self.log.written.lock().unwrap();
        if written.len() + wire.len() <= written.capacity() {
            written.extend_from_slice(wire);
        }
        Ok(true)
    }

    fn read(&mut self, take: impl FnOnce(Packet<'_>)) -> Result<bool, WasapiError> {
        self.check()?;
        let now = self.log.clock.load(Ordering::Relaxed);
        let packet = match self.next_event {
            0 => self
                .script
                .arrivals
                .get(self.next_packet)
                .filter(|a| a.0 <= now)
                .map(|a| &a.1),
            n => self.script.events[n - 1].packets.get(self.next_packet),
        };
        let Some(packet) = packet else {
            return Ok(false);
        };
        self.next_packet += 1;
        take(Packet {
            wire: &packet.wire,
            frames: (packet.wire.len() / Self::frame(&self.format)) as u32,
            position: packet.position,
            discontinuity: packet.discontinuity,
            silent: packet.silent,
        });
        Ok(true)
    }
}
