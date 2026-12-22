// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Virtual devices: endpoints this program offers to others.
//!
//! The service makes two endpoints. This program connects to the device's side; once that is
//! open, others see the client's side. The device's side must have the `MidiVirtualDevice`
//! attached, which answers discovery, and it then cannot use the COM callback that other
//! connections receive through. It receives by event, one packet at a time.

use std::ffi::c_void;
use std::sync::Arc;
use std::time::Duration;

use syrp_midi::UmpPacket;
use windows_core::{HRESULT, HSTRING, Interface, implement};

use super::details::septets;
use super::{
    Agile, Api, E_FAIL, E_POINTER, OpenConnection, Session, deliver, handle, object, ok, out,
    query, statics,
};
use crate::driver::Result;
use crate::midi2::*;
use crate::services::{Connection, WordSink, program_name};
use crate::{UmpDirection, UmpEndpointDetails, UmpFunctionBlock, UmpProtocol, WindowsMidiError};

/// How often, and how many times, to look for the client's side after opening the device's.
/// Windows announces it a moment later.
const LOOK_EVERY: Duration = Duration::from_millis(20);
const LOOKS: u32 = 150;

struct VirtualConnection {
    // Dropped after `Drop` has removed the handlers; this ends the virtual device.
    open: OpenConnection,
    events: Agile<IMidiMessageReceivedEventSource>,
    device: Agile<IMidiVirtualDevice>,
    received: Option<i64>,
    requested: Option<i64>,
}

impl Connection for VirtualConnection {
    fn max_words(&self) -> usize {
        self.open.max_words()
    }

    fn send(&self, words: &[u32]) -> Result<()> {
        self.open.send(words)
    }
}

impl Drop for VirtualConnection {
    fn drop(&mut self) {
        // SAFETY: the tokens came from the same events of these objects.
        unsafe {
            let received = self.received;
            let _ = received.map(|t| self.events.0.remove_MessageReceived(t));
            let device = &self.device.0;
            let requested = self.requested;
            let _ = requested.map(|t| device.remove_StreamConfigRequestReceived(t));
        }
    }
}

/// Creates a virtual device and opens it. Returns the id of the side that others see.
pub(super) fn create(
    api: &Api,
    session: Arc<Session>,
    name: &str,
    details: &UmpEndpointDetails,
    sink: Arc<WordSink>,
) -> Result<(String, Box<dyn Connection>)> {
    let manager =
        statics::<IMidiVirtualDeviceManagerStatics>("Transports.Virtual.MidiVirtualDeviceManager")
            .map_err(|_| WindowsMidiError::VirtualUnsupported)?;
    let manager = &manager.0;
    // SAFETY: `b` is writable.
    if !out("IsTransportAvailable", |b| unsafe {
        manager.get_IsTransportAvailable(b)
    })? {
        return Err(WindowsMidiError::VirtualUnsupported);
    }
    let config = configuration(name, details)?;
    // SAFETY: `config` is a live object of the class the call takes, and `d` is writable.
    let device: Option<IMidiVirtualDevice> = out("CreateVirtualDevice", |d| unsafe {
        manager.CreateVirtualDevice(config.as_raw(), d)
    })?;
    let device = device.ok_or(WindowsMidiError::VirtualRefused)?;
    // SAFETY: `s` is writable.
    let id: HSTRING = out("DeviceEndpointDeviceId", |s| unsafe {
        device.get_DeviceEndpointDeviceId(s)
    })?;
    let (connection, open) = OpenConnection::create(api, session, &id)?;
    let events = Agile::new(query(&connection)?)?;
    let mut made = VirtualConnection {
        open,
        events,
        device: Agile::new(device)?,
        received: None,
        requested: None,
    };

    let plugin: IMidiEndpointMessageProcessingPlugin = query(&made.device.0)?;
    let received: IMessageReceivedHandler = Received {
        sink,
        ticks_per_second: api.ticks_per_second,
    }
    .into();
    let requested: IStreamConfigRequestHandler = Requested {
        raw: Agile::new(made.open.raw.0.clone())?,
        send_now: api.send_now,
        protocol: details.protocol(),
    }
    .into();
    let call = "AddMessageProcessingPlugin";
    // SAFETY: every object passed is live and of the type its call takes, each callee takes its
    // own reference, and the out parameters are writable. All is attached before `Open`, as the
    // API advises.
    unsafe {
        // Zero is success. Unattached, the device would send but never receive.
        if out(call, |r| {
            connection.AddMessageProcessingPlugin(plugin.as_raw(), r)
        })? != 0_i32
        {
            ok(call, E_FAIL)?;
        }
        made.received = Some(out("add_MessageReceived", |t| {
            made.events.0.add_MessageReceived(received.as_raw(), t)
        })?);
        made.requested = Some(out("add_StreamConfigRequestReceived", |t| {
            let device = &made.device.0;
            device.add_StreamConfigRequestReceived(requested.as_raw(), t)
        })?);
    }
    OpenConnection::open(&connection)?;

    // SAFETY: `id` is writable.
    let association = out("AssociationId", |id| unsafe {
        config.get_AssociationId(id)
    })?;
    for _ in 0..LOOKS {
        // SAFETY: `s` is writable.
        let id: HSTRING = out("GetAssociatedClientEndpointDeviceId", |s| unsafe {
            manager.GetAssociatedClientEndpointDeviceId(association, s)
        })?;
        if !id.is_empty() {
            return Ok((id.to_string_lossy(), Box::new(made)));
        }
        std::thread::sleep(LOOK_EVERY);
    }
    Err(WindowsMidiError::VirtualRefused)
}

fn configuration(
    name: &str,
    details: &UmpEndpointDetails,
) -> Result<IMidiVirtualDeviceCreationConfig> {
    let name = HSTRING::from(name);
    let instance = HSTRING::from(details.product_instance_id());
    // Windows shows this next to the name.
    let description = HSTRING::from(program_name());
    let manufacturer = HSTRING::new();
    let midi2 = details.protocol() == UmpProtocol::Midi2;
    #[allow(clippy::cast_possible_truncation)] // `validate` allows 32
    let count = details.function_blocks().len() as u8;
    let id = details.identity();
    let [id1, id2, id3] = id.manufacturer();
    let [family_lsb, family_msb] = septets(id.family());
    let [model_lsb, model_msb] = septets(id.model());
    let [r1, r2, r3, r4] = id.revision();

    const INFO: &str = "Enumeration.MidiDeclaredEndpointInfo";
    const IDENTITY: &str = "Enumeration.MidiDeclaredDeviceIdentity";
    const CONFIG: &str = "Transports.Virtual.MidiVirtualDeviceCreationConfig";
    let infos = statics::<IMidiDeclaredEndpointInfoFactory>(INFO)?;
    let identities = statics::<IMidiDeclaredDeviceIdentityFactory>(IDENTITY)?;
    let configs = statics::<IMidiVirtualDeviceCreationConfigFactory>(CONFIG)?;
    // SAFETY: the strings and objects live through the calls that take them, the objects are of
    // the classes those calls take, and the out parameters are writable.
    unsafe {
        let info = object(INFO, |i| {
            let static_blocks = details.has_static_blocks();
            let (name, instance) = (handle(&name), handle(&instance));
            // No jitter reduction timestamps, and version 1.1 of the UMP specification.
            infos.0.CreateInstance(
                name,
                instance,
                !midi2,
                midi2,
                false,
                false,
                static_blocks,
                count,
                1,
                1,
                i,
            )
        })?;
        let identity = object(IDENTITY, |i| {
            identities.0.CreateInstance(
                id1, id2, id3, family_lsb, family_msb, model_lsb, model_msb, r1, r2, r3, r4, i,
            )
        })?;
        let config = object(CONFIG, |c| {
            configs.0.CreateInstanceWithIdentity(
                handle(&name),
                handle(&description),
                handle(&manufacturer),
                info.as_raw(),
                identity.as_raw(),
                c,
            )
        })?;
        let blocks = object("FunctionBlocks", |b| config.get_FunctionBlocks(b))?;
        // Numbers count up from zero without gaps, as the API demands.
        for (number, block) in (0..count).zip(details.function_blocks()) {
            let block = function_block(number, block, midi2)?;
            ok("IVector.Append", blocks.Append(block.as_raw()))?;
        }
        Ok(config)
    }
}

fn function_block(number: u8, block: &UmpFunctionBlock, midi2: bool) -> Result<IMidiFunctionBlock> {
    const BLOCK: &str = "Enumeration.MidiFunctionBlock";
    let name = HSTRING::from(block.name());
    // The hint has the values "receiver", "sender" and "both", in the order of the directions.
    let direction = match block.direction() {
        UmpDirection::Input => 1,
        UmpDirection::Output => 2,
        UmpDirection::Unknown | UmpDirection::Bidirectional => 3,
    };
    let blocks = statics::<IActivationFactory>(BLOCK)?;
    let groups = statics::<IMidiGroupFactory>("MidiGroup")?;
    // SAFETY: as in `configuration`. An `Option` of an interface is a nullable pointer to it.
    unsafe {
        let made = object(BLOCK, |b: *mut Option<IWinRt>| {
            blocks.0.ActivateInstance(b.cast())
        })?;
        let made: IMidiFunctionBlock = query(&made)?;
        let group = object("MidiGroup", |g| {
            groups.0.CreateInstance(block.first_group(), g)
        })?;
        ok("Number", made.put_Number(number))?;
        ok("Name", made.put_Name(handle(&name)))?;
        ok("IsActive", made.put_IsActive(block.is_active()))?;
        ok("Direction", made.put_Direction(direction))?;
        ok("UIHint", made.put_UIHint(direction))?;
        // 1 is a MIDI 1.0 connection without the speed limit of a DIN cable.
        let midi1 = made.put_RepresentsMidi10Connection(i32::from(!midi2));
        ok("RepresentsMidi10Connection", midi1)?;
        ok("FirstGroup", made.put_FirstGroup(group.as_raw()))?;
        ok("GroupCount", made.put_GroupCount(block.group_count()))?;
        Ok(made)
    }
}

/// Handles the event for each packet the device receives.
#[implement(IMessageReceivedHandler)]
struct Received {
    sink: Arc<WordSink>,
    ticks_per_second: f64,
}

impl IMessageReceivedHandler_Impl for Received_Impl {
    unsafe fn Invoke(&self, _source: *mut c_void, args: *mut c_void) -> HRESULT {
        // SAFETY: the event passes its arguments object, which lives through the call.
        let args = unsafe { IMidiMessageReceivedEventArgs::from_raw_borrowed(&args) };
        let Some(args) = args else {
            return E_POINTER;
        };
        let (mut words, mut count, mut ticks) = ([0; 4], 0, 0);
        let [w0, w1, w2, w3] = &mut words;
        // SAFETY: every out parameter is writable.
        let (filled, stamped) = unsafe {
            (
                args.FillWords(w0, w1, w2, w3, &raw mut count),
                args.get_Timestamp(&raw mut ticks),
            )
        };
        if filled.is_err() || stamped.is_err() {
            return E_FAIL;
        }
        let words = &words[..usize::from(count).min(4)];
        deliver(&self.sink, words, ticks, self.ticks_per_second);
        HRESULT(0)
    }
}

/// Answers a request to change protocol with the one that the endpoint has, as the UMP
/// specification asks of an endpoint that does not change it.
#[implement(IStreamConfigRequestHandler)]
struct Requested {
    raw: Agile<IMidiEndpointConnectionRaw>,
    send_now: u64,
    protocol: UmpProtocol,
}

/// The Stream Configuration Notification for `protocol`, without jitter reduction timestamps.
fn configuration_notice(protocol: UmpProtocol) -> Option<UmpPacket> {
    let protocol: u16 = match protocol {
        UmpProtocol::Midi1 => 1,
        UmpProtocol::Midi2 => 2,
    };
    UmpPacket::stream(0, 0x06, protocol << 8, [0; 3]).ok()
}

impl IStreamConfigRequestHandler_Impl for Requested_Impl {
    unsafe fn Invoke(&self, _device: *mut c_void, _args: *mut c_void) -> HRESULT {
        let Some(notice) = configuration_notice(self.protocol) else {
            return E_FAIL;
        };
        // SAFETY: the packet's four words are readable, and are one whole packet.
        unsafe {
            let words = notice.words().as_ptr();
            self.raw.0.SendMidiMessagesRaw(self.send_now, 4, words)
        }
    }
}

#[cfg(test)]
#[path = "../tests/virtual_device.rs"]
mod tests;
