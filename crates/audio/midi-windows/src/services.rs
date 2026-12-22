// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! MIDI 1.0 ports, UMP ports and virtual endpoints over Windows MIDI Services, behind the
//! private [`MidiService`] trait.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use syrp_device_api::{DeviceError, DeviceId, DeviceInfo, MidiInput, MidiInputCallback};
use syrp_midi::{MidiData, MidiMessage};

use crate::backend::{PortSource, Sender, lock};
use crate::driver::{ChangeSignal, Direction, Result};
use crate::endpoints::{
    Endpoint, GroupPort, endpoint_of, group_ports, port_id, ump_endpoint_of, ump_id,
};
use crate::ump::{GroupReceiver, message_to_packets, split_packets};
use crate::ump_ports::{UmpInput, UmpInputCallback, UmpListener, UmpOutput, VirtualUmpEndpoint};
use crate::{
    UmpDirection, UmpEndpointDetails, UmpEndpointInfo, UmpFunctionBlock, UmpProtocol,
    WindowsMidiError,
};

/// When to list the ports again after the service reports a change. It reports an endpoint
/// once it can be used, so the first delay only gathers changes that arrive together.
pub(crate) const RESCAN_DELAYS: [Duration; 1] = [Duration::from_millis(50)];

/// Receives whole packets with their arrival time in performance-counter seconds.
pub(crate) type WordSink = dyn Fn(&[u32], f64) + Send + Sync;

/// The parts of Windows MIDI Services used here.
pub(crate) trait MidiService: Send + Sync {
    /// Whether the service can be used, starting it if need be.
    fn check(&self) -> Result<()>;
    /// The endpoints meant for apps.
    fn endpoints(&self) -> Result<Vec<Endpoint>>;
    /// Any one endpoint that is present, listed or not.
    fn endpoint(&self, id: &str) -> Result<Endpoint>;
    /// Opens a connection that passes everything the endpoint sends to `sink`.
    fn connect(&self, endpoint: &str, sink: Arc<WordSink>) -> Result<Box<dyn Connection>>;
    /// Creates a virtual device and opens its own side. Also returns the id of the endpoint that
    /// other programs see. `details` are valid and have a product instance id.
    fn create_virtual(
        &self,
        name: &str,
        details: &UmpEndpointDetails,
        sink: Arc<WordSink>,
    ) -> Result<(String, Box<dyn Connection>)>;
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

/// A connection and what shares it.
pub(crate) struct Link {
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
    listener: Mutex<Box<dyn Listener>>,
}

/// Takes the packets of an endpoint and gives them to a callback in its own form.
pub(crate) trait Listener: Send {
    /// Called when the input starts.
    fn reset(&mut self);
    fn receive(&mut self, words: &[u32], seconds: f64);
}

struct GroupListener {
    receiver: GroupReceiver,
    callback: Box<dyn MidiInputCallback>,
}

impl Listener for GroupListener {
    fn reset(&mut self) {
        self.receiver.reset();
    }

    fn receive(&mut self, words: &[u32], seconds: f64) {
        self.receiver
            .feed(words, seconds, |m| self.callback.message(&m));
    }
}

impl Inputs {
    fn deliver(&self, words: &[u32], seconds: f64) {
        let inputs = Arc::clone(&*lock(&self.0));
        for input in inputs.iter() {
            // Poisoned means the user's callback panicked: it is not called again.
            if input.running.load(Ordering::Acquire)
                && let Ok(mut listener) = input.listener.lock()
            {
                listener.receive(words, seconds);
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

impl Link {
    fn open(
        inputs: Arc<Inputs>,
        connect: impl FnOnce(Arc<WordSink>) -> Result<Box<dyn Connection>>,
    ) -> Result<Arc<Self>> {
        let sink = Arc::clone(&inputs);
        let sink = Arc::new(move |words: &[u32], seconds| sink.deliver(words, seconds));
        Ok(Arc::new(Link {
            connection: connect(sink)?,
            inputs,
            sending: Mutex::new(()),
        }))
    }

    /// Sends the whole packets of one message, with no other message in between.
    pub(crate) fn send(&self, words: &[u32]) -> Result<()> {
        let _whole_message = lock(&self.sending);
        // Stop at the first failure: more of a broken message would only confuse the device.
        split_packets(words, self.connection.max_words())
            .try_for_each(|run| self.connection.send(run))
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
        let endpoint = endpoint_of(id).ok_or(WindowsMidiError::PortNotFound)?;
        let endpoint = self.service.endpoint(endpoint)?;
        let mut ports = group_ports(direction, std::slice::from_ref(&endpoint)).into_iter();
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
        let link = Link::open(Arc::default(), |sink| self.service.connect(endpoint, sink))?;
        links.insert(endpoint.to_owned(), Arc::downgrade(&link));
        Ok(link)
    }
}

/// What MIDI 1.0 virtual ports use, as they have a single port.
const VIRTUAL_GROUP: u8 = 0;

impl PortSource for Arc<ServicePorts> {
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
        let listener = Box::new(GroupListener {
            receiver: GroupReceiver::new(port.group),
            callback,
        });
        Ok(Box::new(ServiceInput {
            info: port.info,
            port: InputPort::add(link, listener, removed),
        }))
    }

    fn open_output(&self, id: &DeviceId) -> Result<(DeviceInfo, Box<dyn Sender>)> {
        let port = self.find(Direction::Output, id)?;
        let link = self.link(&port.endpoint)?;
        let group = port.group;
        Ok((port.info, Box::new(ServiceSender { link, group })))
    }

    fn other_ids(&self) -> Vec<DeviceId> {
        let endpoints = self.ump_endpoints();
        endpoints.into_iter().map(|e| e.id().clone()).collect()
    }

    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>> {
        self.service.check()?;
        self.service.watch(signal)
    }
}

/// The receiving side of an open port.
pub(crate) struct InputPort {
    state: Arc<InputState>,
    link: Arc<Link>,
    removed: Arc<AtomicBool>,
}

impl InputPort {
    /// Adds a stopped input to `link`.
    fn add(link: Arc<Link>, listener: Box<dyn Listener>, removed: Arc<AtomicBool>) -> Self {
        let state = Arc::new(InputState {
            running: AtomicBool::new(false),
            listener: Mutex::new(listener),
        });
        link.inputs.update(|list| list.push(Arc::clone(&state)));
        InputPort {
            state,
            link,
            removed,
        }
    }

    pub(crate) fn start(&self) -> Result<()> {
        if self.removed.load(Ordering::Acquire) {
            return Err(WindowsMidiError::PortRemoved);
        }
        if !self.state.running.load(Ordering::Acquire) {
            let listener = self.state.listener.lock();
            listener.unwrap_or_else(PoisonError::into_inner).reset();
            self.state.running.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub(crate) fn stop(&self) {
        self.state.running.store(false, Ordering::Release);
    }

    pub(crate) fn link(&self) -> &Link {
        &self.link
    }
}

impl Drop for InputPort {
    fn drop(&mut self) {
        self.stop();
        let inputs = &self.link.inputs;
        inputs.update(|list| list.retain(|i| !Arc::ptr_eq(i, &self.state)));
        // Wait for a callback that is running, so that none outlives the port.
        drop(self.state.listener.lock());
    }
}

struct ServiceInput {
    info: DeviceInfo,
    port: InputPort,
}

impl MidiInput for ServiceInput {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn start(&mut self) -> std::result::Result<(), DeviceError> {
        Ok(self.port.start()?)
    }

    fn stop(&mut self) {
        self.port.stop();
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
        self.link.send(&words)
    }
}

/// The UMP side, beyond what [`PortSource`] covers.
impl ServicePorts {
    pub(crate) fn ump_endpoints(&self) -> Vec<UmpEndpointInfo> {
        let endpoints = self.service.check().and_then(|()| self.service.endpoints());
        let endpoints = endpoints.unwrap_or_default();
        endpoints.iter().map(Endpoint::info).collect()
    }

    fn find_ump(&self, id: &DeviceId) -> Result<(UmpEndpointInfo, Arc<Link>)> {
        self.service.check()?;
        let endpoint = ump_endpoint_of(id).ok_or(WindowsMidiError::PortNotFound)?;
        let endpoint = self.service.endpoint(endpoint)?;
        Ok((endpoint.info(), self.link(&endpoint.id)?))
    }

    pub(crate) fn open_ump_input(
        &self,
        id: &DeviceId,
        callback: Box<UmpInputCallback>,
        removed: Arc<AtomicBool>,
    ) -> Result<UmpInput> {
        let (info, link) = self.find_ump(id)?;
        let port = InputPort::add(link, Box::new(UmpListener(callback)), removed);
        Ok(UmpInput { info, port })
    }

    pub(crate) fn open_ump_output(
        &self,
        id: &DeviceId,
        removed: Arc<AtomicBool>,
    ) -> Result<UmpOutput> {
        let (info, link) = self.find_ump(id)?;
        Ok(UmpOutput {
            info,
            link,
            removed,
        })
    }

    pub(crate) fn create_virtual_ump_endpoint(
        &self,
        name: &str,
        details: &UmpEndpointDetails,
        callback: Box<UmpInputCallback>,
    ) -> Result<VirtualUmpEndpoint> {
        let details = with_instance_id("ump", name, details.clone());
        let (id, port) = self.create_virtual(name, &details, Box::new(UmpListener(callback)))?;
        port.start()?;
        let info = UmpEndpointInfo {
            id: ump_id(&id),
            name: name.to_owned(),
            protocol: details.protocol(),
            details: Some(details),
        };
        Ok(VirtualUmpEndpoint { info, port })
    }

    /// A port that other programs see as a MIDI output, and send to.
    pub(crate) fn create_virtual_input(
        &self,
        name: &str,
        callback: Box<dyn MidiInputCallback>,
    ) -> Result<Box<dyn MidiInput>> {
        let details = with_instance_id("in", name, one_port(name, UmpDirection::Input));
        let listener = Box::new(GroupListener {
            receiver: GroupReceiver::new(VIRTUAL_GROUP),
            callback,
        });
        let (id, port) = self.create_virtual(name, &details, listener)?;
        let id = port_id(Direction::Output, &id, VIRTUAL_GROUP);
        let info = DeviceInfo::new(id, name);
        Ok(Box::new(ServiceInput { info, port }))
    }

    /// A port that other programs see as a MIDI input, and receive from.
    pub(crate) fn create_virtual_output(
        &self,
        name: &str,
    ) -> Result<(DeviceInfo, Box<dyn Sender>)> {
        let details = with_instance_id("out", name, one_port(name, UmpDirection::Output));
        // What others send here is not wanted.
        let ignore = Box::new(UmpListener(Box::new(|_, _| {})));
        let (id, port) = self.create_virtual(name, &details, ignore)?;
        let id = port_id(Direction::Input, &id, VIRTUAL_GROUP);
        let sender = ServiceSender {
            link: Arc::clone(&port.link), // keeps the endpoint
            group: VIRTUAL_GROUP,
        };
        Ok((DeviceInfo::new(id, name), Box::new(sender)))
    }

    /// Creates the endpoint, with a stopped input for what is sent to it. Returns the id that
    /// other programs see.
    fn create_virtual(
        &self,
        name: &str,
        details: &UmpEndpointDetails,
        listener: Box<dyn Listener>,
    ) -> Result<(String, InputPort)> {
        details.validate(name)?;
        self.service.check()?;
        let mut id = String::new();
        let link = Link::open(Arc::default(), |sink| {
            let made = self.service.create_virtual(name, details, sink)?;
            id = made.0;
            Ok(made.1)
        })?;
        Ok((id, InputPort::add(link, listener, Arc::default())))
    }
}

/// The description of a virtual MIDI 1.0 port.
fn one_port(name: &str, direction: UmpDirection) -> UmpEndpointDetails {
    let block = UmpFunctionBlock::new(name, VIRTUAL_GROUP, 1).with_direction(direction);
    UmpEndpointDetails::new()
        .with_protocol(UmpProtocol::Midi1)
        .with_static_blocks(true)
        .with_function_block(block)
}

/// The name of the running program, to show to users.
pub(crate) fn program_name() -> String {
    let program = std::env::current_exe().ok();
    let name = program.as_deref().and_then(|p| p.file_stem());
    name.map_or_else(|| "Syrp".into(), |n| n.to_string_lossy().into_owned())
}

/// Fills in a missing product instance id. Windows remembers each one for good, so it has to be
/// the same on every run: it is a hash (64-bit FNV-1a) of what tells the endpoint apart.
pub(crate) fn with_instance_id(
    kind: &str,
    name: &str,
    details: UmpEndpointDetails,
) -> UmpEndpointDetails {
    if !details.product_instance_id().is_empty() {
        return details;
    }
    let seed = [kind, &program_name(), name].join("\0");
    let hash = seed.bytes().fold(0xCBF2_9CE4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    });
    details.with_product_instance_id(format!("syrp-{hash:016x}"))
}
