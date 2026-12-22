// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! UMP endpoints: listing, opening and creating them.

use std::sync::Arc;

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyClass;
use objc2_core_midi::{
    MIDI2DeviceInfo, MIDI2DeviceManufacturer, MIDI2DeviceRevisionLevel, MIDIProtocolID,
    MIDIUMPEndpoint, MIDIUMPEndpointManager, MIDIUMPFunctionBlockDirection,
    MIDIUMPFunctionBlockMIDI1Info, MIDIUMPFunctionBlockUIHint, MIDIUMPMutableEndpoint,
    MIDIUMPMutableFunctionBlock, kMIDIPropertyProtocolID, kMIDIUnknownError,
};
use objc2_foundation::{NSArray, NSError, NSString};
use syrp_device_api::{DeviceError, DeviceId, DeviceInfo};
use syrp_midi::UmpPacket;

use super::{
    Client, CoreMidiDeviceType, InputPort, OutputPort, Receiver, Route, Sink, endpoint, integer,
    receive_block,
};
use crate::codec::read_packets;
use crate::event_list::EventList;
use crate::registry::{Direction, Endpoint};
use crate::{
    CoreMidiError, UmpDeviceIdentity, UmpDirection, UmpEndpointDetails, UmpEndpointInfo,
    UmpFunctionBlock, UmpProtocol,
};

/// Receives the packets of a [`UmpInput`] or [`VirtualUmpEndpoint`] on CoreMIDI's thread, each
/// with its arrival time in seconds on [`HostClock::system`](crate::HostClock::system).
/// ```
/// let _print: Box<syrp_midi_coremidi::UmpInputCallback> =
///     Box::new(|packet, seconds| println!("{seconds}: {packet:?}"));
/// ```
pub type UmpInputCallback = dyn FnMut(&UmpPacket, f64) + Send;

struct UmpSink(Box<UmpInputCallback>);

impl Sink for UmpSink {
    fn restart(&mut self) {}

    fn receive(
        &mut self,
        words: &[u32],
        seconds: f64,
        running: &dyn Fn() -> bool,
    ) -> Result<(), CoreMidiError> {
        read_packets(words, |packet| {
            let packet = packet.ok_or(CoreMidiError::MalformedUmp)?;
            if running() {
                (self.0)(&packet, seconds);
            }
            Ok(())
        })
    }
}

/// An open UMP input. Dropping it closes it. Made by [`CoreMidiDeviceType::open_ump_input`].
/// ```
/// fn listen(mut input: syrp_midi_coremidi::UmpInput) {
///     input.start().unwrap();
///     std::thread::sleep(std::time::Duration::from_secs(1));
///     input.stop();
/// }
/// ```
pub struct UmpInput {
    port: InputPort,
    info: UmpEndpointInfo,
}

impl UmpInput {
    /// The endpoint, as it was when the input was opened.
    /// ```
    /// # fn f(input: &syrp_midi_coremidi::UmpInput) {
    /// println!("{}", input.info().name());
    /// # }
    /// ```
    #[must_use]
    pub fn info(&self) -> &UmpEndpointInfo {
        &self.info
    }

    /// Starts delivering packets to the callback.
    ///
    /// # Errors
    /// [`CoreMidiError::Device`] with `Disconnected` if the endpoint has gone, or
    /// [`CoreMidiError::Connect`].
    /// ```
    /// # fn f(input: &mut syrp_midi_coremidi::UmpInput) {
    /// input.start().unwrap();
    /// # }
    /// ```
    pub fn start(&mut self) -> Result<(), CoreMidiError> {
        self.port.connect()
    }

    /// Stops delivery; packets arriving while stopped are discarded.
    /// ```
    /// # fn f(input: &mut syrp_midi_coremidi::UmpInput) {
    /// input.stop();
    /// # }
    /// ```
    pub fn stop(&mut self) {
        self.port.disconnect();
    }
}

/// An open UMP output. Dropping it closes it. Made by [`CoreMidiDeviceType::open_ump_output`].
/// ```
/// fn play(mut output: syrp_midi_coremidi::UmpOutput) {
///     let note = syrp_midi::UmpPacket::midi2_note_on(0, 1, 60, 0xFFFF, 0, 0).unwrap();
///     output.send(&note).unwrap();
/// }
/// ```
pub struct UmpOutput {
    port: OutputPort,
    info: UmpEndpointInfo,
}

impl UmpOutput {
    /// The endpoint, as it was when the output was opened.
    /// ```
    /// # fn f(output: &syrp_midi_coremidi::UmpOutput) {
    /// println!("{}", output.info().name());
    /// # }
    /// ```
    #[must_use]
    pub fn info(&self) -> &UmpEndpointInfo {
        &self.info
    }

    /// Sends one packet now, unchanged.
    ///
    /// # Errors
    /// [`CoreMidiError::Device`] with `Disconnected` if the endpoint has gone, or
    /// [`CoreMidiError::Send`].
    /// ```
    /// # fn f(output: &mut syrp_midi_coremidi::UmpOutput) {
    /// output.send(&syrp_midi::UmpPacket::noop()).unwrap();
    /// # }
    /// ```
    pub fn send(&mut self, packet: &UmpPacket) -> Result<(), CoreMidiError> {
        self.port.send_packet(packet)
    }
}

/// A UMP endpoint this application offers to others. Dropping it removes it. Made by
/// [`CoreMidiDeviceType::create_virtual_ump_endpoint`]. Stays on the thread that made it.
/// ```
/// fn announce(endpoint: &mut syrp_midi_coremidi::VirtualUmpEndpoint) {
///     let note = syrp_midi::UmpPacket::midi2_note_on(0, 1, 60, 0xFFFF, 0, 0).unwrap();
///     endpoint.send(&note).unwrap();
/// }
/// ```
pub struct VirtualUmpEndpoint {
    endpoint: Retained<MIDIUMPMutableEndpoint>,
    info: UmpEndpointInfo,
    receiver: Arc<Receiver>,
    port: OutputPort,
    client: &'static Client,
}

impl VirtualUmpEndpoint {
    /// The endpoint, as other applications see it in their listings.
    /// ```
    /// # fn f(endpoint: &syrp_midi_coremidi::VirtualUmpEndpoint) {
    /// println!("{}", endpoint.info().id());
    /// # }
    /// ```
    #[must_use]
    pub fn info(&self) -> &UmpEndpointInfo {
        &self.info
    }

    /// Sends one packet, unchanged, to every application that is listening.
    ///
    /// # Errors
    /// [`CoreMidiError::Send`].
    /// ```
    /// # fn f(endpoint: &mut syrp_midi_coremidi::VirtualUmpEndpoint) {
    /// endpoint.send(&syrp_midi::UmpPacket::noop()).unwrap();
    /// # }
    /// ```
    pub fn send(&mut self, packet: &UmpPacket) -> Result<(), CoreMidiError> {
        self.port.send_packet(packet)
    }
}

impl Drop for VirtualUmpEndpoint {
    fn drop(&mut self) {
        self.receiver.stop();
        // SAFETY: the endpoint is alive and on the thread that made it. Failing to disable it
        // is harmless: releasing it removes it too.
        let _ = unsafe { self.endpoint.setEnabled_error(false) };
        self.client.refresh();
    }
}

impl CoreMidiDeviceType {
    /// The UMP endpoints present now: those CoreMIDI knows as MIDI 2.0 devices, with their
    /// details, then every other input and output on its own.
    /// ```
    /// for endpoint in syrp_midi_coremidi::CoreMidiDeviceType::new().ump_endpoints() {
    ///     println!("{} {:?}", endpoint.name(), endpoint.protocol());
    /// }
    /// ```
    #[must_use]
    pub fn ump_endpoints(&self) -> Vec<UmpEndpointInfo> {
        match self.client() {
            Ok(client) => list(client),
            Err(error) => {
                self.shared.note(error);
                Vec::new()
            }
        }
    }

    /// Opens a UMP endpoint, stopped, to receive its packets unchanged.
    ///
    /// # Errors
    /// [`CoreMidiError::Device`] with `NotFound` if no endpoint with an input has `id`, or
    /// [`CoreMidiError::PortCreate`].
    /// ```
    /// # use syrp_device_api::DeviceId;
    /// let midi = syrp_midi_coremidi::CoreMidiDeviceType::new();
    /// assert!(midi.open_ump_input(&DeviceId::new("none"), Box::new(|_, _| {})).is_err());
    /// ```
    pub fn open_ump_input(
        &self,
        id: &DeviceId,
        callback: Box<UmpInputCallback>,
    ) -> Result<UmpInput, CoreMidiError> {
        let (client, info) = self.find_ump(id)?;
        let endpoint = locate(client, info.input(), Direction::Input)?;
        let receiver = Receiver::new(Box::new(UmpSink(callback)), Arc::clone(&self.shared));
        // Asking for the endpoint's own protocol keeps CoreMIDI from translating.
        let port = InputPort::open(client, endpoint, receiver, protocol_id(info.protocol))?;
        Ok(UmpInput { port, info })
    }

    /// Opens a UMP endpoint to send packets to it unchanged.
    ///
    /// # Errors
    /// [`CoreMidiError::Device`] with `NotFound` if no endpoint with an output has `id`, or
    /// [`CoreMidiError::PortCreate`].
    /// ```
    /// # use syrp_device_api::DeviceId;
    /// let midi = syrp_midi_coremidi::CoreMidiDeviceType::new();
    /// assert!(midi.open_ump_output(&DeviceId::new("none")).is_err());
    /// ```
    pub fn open_ump_output(&self, id: &DeviceId) -> Result<UmpOutput, CoreMidiError> {
        let (client, info) = self.find_ump(id)?;
        let endpoint = locate(client, info.output(), Direction::Output)?;
        let shared = Arc::clone(&self.shared);
        let port = OutputPort::open(client, endpoint, protocol_id(info.protocol), shared)?;
        Ok(UmpOutput { port, info })
    }

    /// Creates a UMP endpoint called `name` that other applications can send to and receive
    /// from, and that describes itself with `details`. What they send goes to `callback`,
    /// from now until the endpoint is dropped.
    ///
    /// Apple asks for this to be done on the main thread. On iOS the app also needs the audio
    /// background mode.
    ///
    /// # Errors
    /// - [`CoreMidiError::UmpUnsupported`] before macOS 15 and iOS 18.
    /// - [`CoreMidiError::InvalidUmpDetails`] if `name` or `details` break a limit.
    /// - [`CoreMidiError::ClientCreate`] or [`CoreMidiError::EndpointCreate`] if CoreMIDI
    ///   refuses.
    /// ```
    /// use syrp_midi_coremidi::{CoreMidiDeviceType, UmpEndpointDetails, UmpFunctionBlock};
    /// let details = UmpEndpointDetails::new().with_function_block(UmpFunctionBlock::new("Main", 0, 1));
    /// let midi = CoreMidiDeviceType::new();
    /// let print = Box::new(|packet: &syrp_midi::UmpPacket, _: f64| println!("{packet:?}"));
    /// match midi.create_virtual_ump_endpoint("My synth", &details, print) {
    ///     Ok(endpoint) => println!("created {}", endpoint.info().id()),
    ///     Err(error) => println!("{error}"),
    /// }
    /// ```
    pub fn create_virtual_ump_endpoint(
        &self,
        name: &str,
        details: &UmpEndpointDetails,
        callback: Box<UmpInputCallback>,
    ) -> Result<VirtualUmpEndpoint, CoreMidiError> {
        details.validate(name)?;
        if AnyClass::get(c"MIDIUMPMutableEndpoint").is_none() {
            return Err(CoreMidiError::UmpUnsupported);
        }
        let client = self.client()?;
        let sink = Box::new(UmpSink(callback));
        let receiver = Arc::new(Receiver::new(sink, Arc::clone(&self.shared)));
        let made = autoreleasepool(|_| create(name, details, &receiver))?;
        // SAFETY: the endpoint is alive, and these getters have no preconditions.
        let (source, destination) = unsafe { (made.MIDISource(), made.MIDIDestination()) };
        client.refresh();
        let refused = CoreMidiError::EndpointCreate {
            status: kMIDIUnknownError,
        };
        let source = endpoint(source, Direction::Input).ok_or(refused)?;
        let output = endpoint(destination, Direction::Output).map(|e| e.info.id().clone());
        let info = UmpEndpointInfo {
            name: name.to_owned(),
            protocol: details.protocol(),
            input: Some(source.info.id().clone()),
            output,
            id: source.info.id().clone(),
            details: Some(details.clone()),
        };
        receiver.start();
        Ok(VirtualUmpEndpoint {
            endpoint: made,
            info,
            receiver,
            port: OutputPort {
                endpoint: source,
                route: Route::Owned,
                list: EventList::new(protocol_id(details.protocol()).0),
                shared: Arc::clone(&self.shared),
            },
            client,
        })
    }

    fn find_ump(&self, id: &DeviceId) -> Result<(&'static Client, UmpEndpointInfo), CoreMidiError> {
        let client = self.client()?;
        let found = list(client).into_iter().find(|e| e.id() == id);
        Ok((client, found.ok_or(DeviceError::NotFound)?))
    }
}

fn locate(
    client: &Client,
    id: Option<&DeviceId>,
    direction: Direction,
) -> Result<Endpoint, CoreMidiError> {
    let found = id.and_then(|id| client.find(id, direction));
    Ok(found.ok_or(DeviceError::NotFound)?)
}

fn protocol_id(protocol: UmpProtocol) -> MIDIProtocolID {
    match protocol {
        UmpProtocol::Midi1 => MIDIProtocolID::Protocol_1_0,
        UmpProtocol::Midi2 => MIDIProtocolID::Protocol_2_0,
    }
}

fn protocol(id: MIDIProtocolID) -> UmpProtocol {
    if id == MIDIProtocolID::Protocol_2_0 {
        UmpProtocol::Midi2
    } else {
        UmpProtocol::Midi1
    }
}

fn list(client: &Client) -> Vec<UmpEndpointInfo> {
    let mut single: Vec<(DeviceInfo, Direction)> = Vec::new();
    for direction in [Direction::Input, Direction::Output] {
        single.extend(client.list(direction).into_iter().map(|d| (d, direction)));
    }
    let mut found = autoreleasepool(|_| described());
    // Anything not listed as an ordinary endpoint is offline or has just gone.
    for info in &mut found {
        info.input
            .take_if(|id| !single.iter().any(|(d, _)| d.id() == id));
        info.output
            .take_if(|id| !single.iter().any(|(d, _)| d.id() == id));
    }
    found.retain(|e| e.input.is_some() || e.output.is_some());
    single.retain(|(d, _)| {
        let id = Some(d.id());
        !found.iter().any(|e| e.input() == id || e.output() == id)
    });
    found.extend(single.into_iter().map(|(device, direction)| {
        let id = device.id().clone();
        // SAFETY: the property name is a constant that CoreMIDI initialises when it is loaded.
        let property = unsafe { kMIDIPropertyProtocolID };
        let object = client.known(&id, direction).map_or(0, |e| e.object);
        UmpEndpointInfo {
            name: device.name().to_owned(),
            protocol: integer(object, property)
                .map_or(UmpProtocol::Midi1, |id| protocol(MIDIProtocolID(id))),
            input: (direction == Direction::Input).then(|| id.clone()),
            output: (direction == Direction::Output).then(|| id.clone()),
            id,
            details: None,
        }
    }));
    found
}

/// The endpoints CoreMIDI has descriptions of; none before macOS 15 and iOS 18.
fn described() -> Vec<UmpEndpointInfo> {
    if AnyClass::get(c"MIDIUMPEndpointManager").is_none() {
        return Vec::new();
    }
    // SAFETY: the class exists, and this getter has no preconditions.
    let endpoints = unsafe { MIDIUMPEndpointManager::sharedInstance().UMPEndpoints() };
    endpoints.iter().filter_map(|e| describe(&e)).collect()
}

fn describe(ump: &MIDIUMPEndpoint) -> Option<UmpEndpointInfo> {
    // SAFETY: getters without preconditions, on a live object.
    let (source, destination, name) =
        unsafe { (ump.MIDISource(), ump.MIDIDestination(), ump.name()) };
    let id = |object, direction| endpoint(object, direction).map(|e| e.info.id().clone());
    let input = id(source, Direction::Input);
    let output = id(destination, Direction::Output);
    let details = details(ump);
    Some(UmpEndpointInfo {
        name: name.to_string(),
        protocol: details.protocol(),
        id: input.clone().or_else(|| output.clone())?,
        input,
        output,
        details: Some(details),
    })
}

fn details(ump: &MIDIUMPEndpoint) -> UmpEndpointDetails {
    // SAFETY: getters without preconditions, on live objects.
    unsafe {
        let device = ump.deviceInfo();
        let details = UmpEndpointDetails::new()
            .with_protocol(protocol(ump.MIDIProtocol()))
            .with_identity(UmpDeviceIdentity::new(
                device.manufacturerID().sysExIDByte,
                device.family(),
                device.modelNumber(),
                device.revisionLevel().revisionLevel,
            ))
            .with_product_instance_id(ump.productInstanceID().to_string())
            .with_static_blocks(ump.hasStaticFunctionBlocks());
        ump.functionBlocks().iter().fold(details, |details, block| {
            let direction = match block.direction() {
                MIDIUMPFunctionBlockDirection::Input => UmpDirection::Input,
                MIDIUMPFunctionBlockDirection::Output => UmpDirection::Output,
                MIDIUMPFunctionBlockDirection::Bidirectional => UmpDirection::Bidirectional,
                _ => UmpDirection::Unknown,
            };
            let (first, count) = (block.firstGroup(), block.totalGroupsSpanned());
            details.with_function_block(
                UmpFunctionBlock::new(block.name().to_string(), first, count)
                    .with_direction(direction)
                    .with_active(block.isEnabled()),
            )
        })
    }
}

fn refused(error: Option<&NSError>) -> CoreMidiError {
    let code = error.and_then(|e| i32::try_from(e.code()).ok());
    CoreMidiError::EndpointCreate {
        status: code.unwrap_or(kMIDIUnknownError),
    }
}

/// Makes, describes and enables an endpoint. The caller has checked that the classes exist and
/// that `details` is valid.
fn create(
    name: &str,
    details: &UmpEndpointDetails,
    receiver: &Arc<Receiver>,
) -> Result<Retained<MIDIUMPMutableEndpoint>, CoreMidiError> {
    let identity = details.identity();
    // SAFETY: every number is within the documented range (checked by the caller).
    let device = unsafe {
        MIDI2DeviceInfo::initWithManufacturerID_family_modelNumber_revisionLevel(
            MIDI2DeviceInfo::alloc(),
            MIDI2DeviceManufacturer {
                sysExIDByte: identity.manufacturer(),
            },
            identity.family(),
            identity.model(),
            MIDI2DeviceRevisionLevel {
                revisionLevel: identity.revision(),
            },
        )
    };
    let block = receive_block(Arc::clone(receiver));
    // SAFETY: the block matches `MIDIReceiveBlock`, is safe to run on any thread, and is
    // retained by the endpoint, which copies it.
    let endpoint = unsafe {
        MIDIUMPMutableEndpoint::initWithName_deviceInfo_productInstanceID_MIDIProtocol_destinationCallback(
            MIDIUMPMutableEndpoint::alloc(),
            &NSString::from_str(name),
            &device,
            &NSString::from_str(details.product_instance_id()),
            protocol_id(details.protocol()),
            RcBlock::as_ptr(&block),
        )
    }
    .ok_or(refused(None))?;
    let mut blocks = Vec::new();
    for block in details.function_blocks() {
        let direction = match block.direction() {
            UmpDirection::Unknown => MIDIUMPFunctionBlockDirection::Unknown,
            UmpDirection::Input => MIDIUMPFunctionBlockDirection::Input,
            UmpDirection::Output => MIDIUMPFunctionBlockDirection::Output,
            UmpDirection::Bidirectional => MIDIUMPFunctionBlockDirection::Bidirectional,
        };
        // SAFETY: the groups are within the documented range (checked by the caller).
        let made = unsafe {
            MIDIUMPMutableFunctionBlock::initWithName_direction_firstGroup_totalGroupsSpanned_maxSysEx8Streams_MIDI1Info_UIHint_isEnabled(
                MIDIUMPMutableFunctionBlock::alloc(),
                &NSString::from_str(block.name()),
                direction,
                block.first_group(),
                block.group_count(),
                0,
                MIDIUMPFunctionBlockMIDI1Info::NotMIDI1,
                MIDIUMPFunctionBlockUIHint::Unknown,
                block.is_active(),
            )
        };
        blocks.push(made.ok_or(refused(None))?);
    }
    // SAFETY: the endpoint is live and not enabled yet, which registering blocks requires.
    unsafe {
        if !blocks.is_empty() {
            let blocks = NSArray::from_retained_slice(&blocks);
            endpoint
                .registerFunctionBlocks_markAsStatic_error(&blocks, details.has_static_blocks())
                .map_err(|e| refused(Some(&e)))?;
        }
        endpoint
            .setEnabled_error(true)
            .map_err(|e| refused(Some(&e)))?;
    }
    Ok(endpoint)
}
