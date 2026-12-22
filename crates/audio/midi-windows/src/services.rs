// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI 1.0 ports over Windows MIDI Services, behind the private [`MidiService`] trait.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use syrp_device_api::{DeviceError, DeviceId, DeviceInfo, MidiInput, MidiInputCallback};
use syrp_midi::{MidiData, MidiMessage};

use crate::WindowsMidiError;
use crate::backend::{PortSource, Sender, lock};
use crate::driver::{ChangeSignal, Direction, Result};
use crate::endpoints::{Endpoint, GroupPort, group_ports};
use crate::ump::{GroupReceiver, message_to_packets, split_packets};

/// When to list the ports again after the service reports a change. It reports an endpoint
/// once it can be used, so the first delay only gathers changes that arrive together.
pub(crate) const RESCAN_DELAYS: [Duration; 1] = [Duration::from_millis(50)];

/// Receives whole packets with their arrival time in performance-counter seconds.
pub(crate) type WordSink = dyn Fn(&[u32], f64) + Send + Sync;

/// The parts of Windows MIDI Services used here.
pub(crate) trait MidiService: Send + Sync {
    /// Whether the service can be used, starting it if need be.
    fn check(&self) -> Result<()>;
    fn endpoints(&self) -> Result<Vec<Endpoint>>;
    /// Opens a connection that passes everything the endpoint sends to `sink`.
    fn connect(&self, endpoint: &str, sink: Arc<WordSink>) -> Result<Box<dyn Connection>>;
    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>>;
}

/// An open connection to an endpoint. Dropping it closes it.
pub(crate) trait Connection: Send + Sync {
    /// The most words one `send` takes.
    fn max_words(&self) -> usize;
    /// Sends whole packets now.
    fn send(&self, words: &[u32]) -> Result<()>;
}

/// Windows MIDI Services as a [`PortSource`]. All ports of an endpoint share one connection,
/// since each connection costs the service a buffer and a client.
pub(crate) struct ServicePorts {
    service: Arc<dyn MidiService>,
    links: Mutex<HashMap<String, Weak<Link>>>,
}

struct Link {
    connection: Box<dyn Connection>,
    inputs: Arc<Inputs>,
    /// Held for a whole message, so that two outputs cannot mix their SysEx packets.
    sending: Mutex<()>,
}

/// The open inputs of one endpoint. The list is replaced and never changed, so delivery holds
/// no lock on it while callbacks run.
#[derive(Default)]
struct Inputs(Mutex<Arc<[Arc<InputState>]>>);

struct InputState {
    running: AtomicBool,
    delivery: Mutex<Delivery>,
}

struct Delivery {
    receiver: GroupReceiver,
    callback: Box<dyn MidiInputCallback>,
}

impl Inputs {
    fn deliver(&self, words: &[u32], seconds: f64) {
        let inputs = Arc::clone(&*lock(&self.0));
        for input in inputs.iter() {
            // Poisoned means the user's callback panicked: it is not called again.
            if input.running.load(Ordering::Acquire)
                && let Ok(mut delivery) = input.delivery.lock()
            {
                let Delivery { receiver, callback } = &mut *delivery;
                receiver.feed(words, seconds, |m| callback.message(&m));
            }
        }
    }

    fn update(&self, change: impl FnOnce(&mut Vec<Arc<InputState>>)) {
        let mut inputs = lock(&self.0);
        let mut list = inputs.to_vec();
        change(&mut list);
        *inputs = list.into();
    }
}

impl ServicePorts {
    pub(crate) fn new(service: Arc<dyn MidiService>) -> Self {
        ServicePorts {
            service,
            links: Mutex::default(),
        }
    }

    fn find(&self, direction: Direction, id: &DeviceId) -> Result<GroupPort> {
        self.service.check()?;
        let endpoints = self.service.endpoints()?;
        let mut ports = group_ports(direction, &endpoints).into_iter();
        ports
            .find(|p| p.info.id() == id)
            .ok_or(WindowsMidiError::PortNotFound)
    }

    fn link(&self, endpoint: &str) -> Result<Arc<Link>> {
        // Held while connecting, so that two callers do not both open one.
        let mut links = lock(&self.links);
        links.retain(|_, link| link.strong_count() > 0);
        if let Some(link) = links.get(endpoint).and_then(Weak::upgrade) {
            return Ok(link);
        }
        let inputs = Arc::new(Inputs::default());
        let sink = Arc::clone(&inputs);
        let connection = self.service.connect(
            endpoint,
            Arc::new(move |words, seconds| sink.deliver(words, seconds)),
        )?;
        let link = Arc::new(Link {
            connection,
            inputs,
            sending: Mutex::new(()),
        });
        links.insert(endpoint.to_owned(), Arc::downgrade(&link));
        Ok(link)
    }
}

impl PortSource for ServicePorts {
    fn name(&self) -> &'static str {
        "Windows MIDI Services"
    }

    fn list(&self, direction: Direction) -> Vec<DeviceInfo> {
        let endpoints = self.service.check().and_then(|()| self.service.endpoints());
        let ports = group_ports(direction, &endpoints.unwrap_or_default());
        ports.into_iter().map(|p| p.info).collect()
    }

    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
        removed: Arc<AtomicBool>,
    ) -> Result<Box<dyn MidiInput>> {
        let port = self.find(Direction::Input, id)?;
        let link = self.link(&port.endpoint)?;
        let state = Arc::new(InputState {
            running: AtomicBool::new(false),
            delivery: Mutex::new(Delivery {
                receiver: GroupReceiver::new(port.group),
                callback,
            }),
        });
        link.inputs.update(|list| list.push(Arc::clone(&state)));
        Ok(Box::new(ServiceInput {
            info: port.info,
            state,
            link,
            removed,
        }))
    }

    fn open_output(&self, id: &DeviceId) -> Result<(DeviceInfo, Box<dyn Sender>)> {
        let port = self.find(Direction::Output, id)?;
        let link = self.link(&port.endpoint)?;
        let group = port.group;
        Ok((port.info, Box::new(ServiceSender { link, group })))
    }

    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>> {
        self.service.check()?;
        self.service.watch(signal)
    }
}

struct ServiceInput {
    info: DeviceInfo,
    state: Arc<InputState>,
    link: Arc<Link>,
    removed: Arc<AtomicBool>,
}

impl MidiInput for ServiceInput {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn start(&mut self) -> std::result::Result<(), DeviceError> {
        if self.removed.load(Ordering::Acquire) {
            return Err(DeviceError::Disconnected);
        }
        if !self.state.running.load(Ordering::Acquire) {
            let delivery = self.state.delivery.lock();
            let mut delivery = delivery.unwrap_or_else(PoisonError::into_inner);
            delivery.receiver.reset();
            self.state.running.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn stop(&mut self) {
        self.state.running.store(false, Ordering::Release);
    }
}

impl Drop for ServiceInput {
    fn drop(&mut self) {
        self.stop();
        let inputs = &self.link.inputs;
        inputs.update(|list| list.retain(|i| !Arc::ptr_eq(i, &self.state)));
        // Wait for a callback that is running, so that none outlives the port.
        drop(self.state.delivery.lock());
    }
}

struct ServiceSender {
    link: Arc<Link>,
    group: u8,
}

impl Sender for ServiceSender {
    fn send(&mut self, message: &MidiMessage) -> Result<()> {
        // A SysEx packet is two words and carries six bytes.
        let mut words = Vec::new();
        words
            .try_reserve_exact(message.bytes().len() / 6 * 2 + 2)
            .map_err(|_| WindowsMidiError::OutOfMemory)?;
        message_to_packets(message, self.group, |p| words.extend_from_slice(p.words()))?;
        let connection = &self.link.connection;
        let _whole_message = lock(&self.link.sending);
        // Stop at the first failure: more of a broken message would only confuse the device.
        split_packets(&words, connection.max_words()).try_for_each(|run| connection.send(run))
    }
}
