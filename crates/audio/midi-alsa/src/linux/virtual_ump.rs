// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Virtual MIDI 2.0 endpoints, each a sequencer client of its own.

use std::ffi::{CString, c_int, c_uint};
use std::ptr::{self, NonNull};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use alsa_sys as alsa;
use syrp_midi::{BytesToUmp, MidiData, UmpMessageType, UmpPacket};

use super::api::{UMP, UmpApi, VIRTUAL, VirtualApi};
use super::ump::{BlockInfo, EndpointInfo, Sink, UmpInputCallback, block_info, endpoint_info};
use super::{
    AlsaMidiDeviceType, DIRECT, LinuxSeq, Receiver, SUBSCRIBERS, check, receive, received,
};
use crate::AlsaMidiError;
use crate::backend::{EAGAIN, EINTR, ENOSPC, Seq, lock, send_when_free};
use crate::event::{Decoder, Received};
use crate::ports::ump_device_id;
use crate::ump::{
    UmpDirection, UmpEndpointDetails, UmpEndpointInfo, UmpFunctionBlock, UmpProtocol,
};

const EINVAL: i32 = 22;
const ENOTTY: i32 = 25;

/// A UMP endpoint of this program that other programs can send to and receive from. Dropping it
/// removes it. Made by [`AlsaMidiDeviceType::create_virtual_ump_endpoint`].
/// ```
/// fn play(endpoint: &mut syrp_midi_alsa::VirtualUmpEndpoint) {
///     let note = syrp_midi::UmpPacket::midi2_note_on(0, 1, 60, 0xC000, 0, 0).unwrap();
///     endpoint.send(&note).unwrap();
/// }
/// ```
pub struct VirtualUmpEndpoint {
    info: UmpEndpointInfo,
    groups: u8,
    seq: Arc<Mutex<LinuxSeq>>,
    sink: Arc<Sink>,
    _receiver: Receiver,
}

impl VirtualUmpEndpoint {
    /// The endpoint as it was created.
    /// ```
    /// # fn f(endpoint: &syrp_midi_alsa::VirtualUmpEndpoint) {
    /// println!("{}", endpoint.info().id());
    /// # }
    /// ```
    #[must_use]
    pub fn info(&self) -> &UmpEndpointInfo {
        &self.info
    }

    /// Sends one packet, unchanged, to every program that is connected to the endpoint, or to
    /// the port of the packet's group.
    ///
    /// # Errors
    /// [`AlsaMidiError::Send`].
    /// ```
    /// # fn f(endpoint: &mut syrp_midi_alsa::VirtualUmpEndpoint) {
    /// endpoint.send(&syrp_midi::UmpPacket::noop()).unwrap();
    /// # }
    /// ```
    pub fn send(&mut self, packet: &UmpPacket) -> Result<(), AlsaMidiError> {
        // Port 0 is the whole endpoint, and port n is group n, counted from 1. What a group's
        // port sends also reaches the receivers of port 0.
        let port = match packet.group() {
            Some(group) if group < self.groups => group + 1,
            _ => 0,
        };
        send_when_free(|| {
            let mut seq = lock(&self.seq);
            let sent = seq.send_ump(port, packet);
            sent.map_err(|errno| {
                let whole = if port == 0 { 0 } else { seq.subscribers(0) };
                (errno, seq.subscribers(port) + whole <= 1)
            })
        })
    }
}

#[cfg(test)]
impl VirtualUmpEndpoint {
    /// Receives what `port` of another endpoint sends, at this endpoint's port of that number.
    pub(crate) fn connect_from(&self, other: &VirtualUmpEndpoint, port: u8) {
        let client = lock(&other.seq).client as u8;
        let from = crate::event::Addr { client, port };
        lock(&self.seq).connect_from(port, from).unwrap();
    }
}

impl Drop for VirtualUmpEndpoint {
    fn drop(&mut self) {
        self.sink.stop();
    }
}

impl LinuxSeq {
    fn send_ump(&mut self, port: u8, packet: &UmpPacket) -> Result<(), i32> {
        let api = UMP.as_ref().ok_or(-EINVAL)?;
        // SAFETY: an event is plain data, for which all zeros is a valid value.
        let mut event: alsa::snd_seq_ump_event_t = unsafe { std::mem::zeroed() };
        event.flags = alsa::SND_SEQ_EVENT_UMP as u8;
        event.queue = DIRECT;
        event.source.port = port;
        event.dest.client = SUBSCRIBERS;
        event.dest.port = SUBSCRIBERS;
        let mut words = [0; 4];
        words[..packet.words().len()].copy_from_slice(packet.words());
        event.__bindgen_anon_1.ump = words;
        // SAFETY: the handle is open and `event` is a complete UMP event of fixed length.
        let sent = unsafe { (api.snd_seq_ump_event_output_direct)(self.raw(), &mut event) };
        check(sent).map(drop)
    }

    /// The next event: a UMP packet, or a MIDI 1.0 event from a program that does not use UMP.
    fn read_ump(&mut self) -> Result<Option<Arrival>, i32> {
        let api = UMP.as_ref().ok_or(-EINVAL)?;
        let mut event = ptr::null_mut();
        // SAFETY: the handle is open and `event` is a valid place for the pointer.
        let result = unsafe { (api.snd_seq_ump_event_input)(self.raw(), &mut event) };
        if result == -EAGAIN {
            return Ok(None);
        }
        check(result)?;
        let Some(event) = NonNull::new(event) else {
            return Ok(None);
        };
        // SAFETY: on success `event` points to an event in alsa-lib's input buffer, which stays
        // valid until the next input call; `self` is borrowed until then. alsa-lib documents
        // the two event types as compatible, and the one read here is the shorter.
        let legacy = unsafe { event.cast::<alsa::snd_seq_event_t>().as_ref() };
        if u32::from(legacy.flags) & alsa::SND_SEQ_EVENT_UMP == 0 {
            // SAFETY: `legacy` is as alsa-lib returned it, and still valid.
            return Ok(Some(Arrival::Midi1(unsafe { received(legacy) })));
        }
        // SAFETY: as above, and the flag says that this is the longer type with `ump` as the
        // active field, which is plain data.
        Ok(Some(Arrival::Packet(unsafe {
            event.as_ref().__bindgen_anon_1.ump
        })))
    }
}

/// What a virtual endpoint receives.
enum Arrival {
    /// The words of one packet, padded to four.
    Packet([u32; 4]),
    Midi1(Received),
}

/// Hands arrivals to a virtual endpoint's callback. The sequencer is told not to convert, since
/// it would turn MIDI 1.0 packets into MIDI 2.0 ones; so events from programs that do not use UMP
/// are put into MIDI 1.0 packets here.
struct Feeder {
    sink: Arc<Sink>,
    decoder: Decoder,
}

impl Feeder {
    fn feed(&mut self, arrival: &Arrival) {
        let received = match arrival {
            Arrival::Packet(words) => {
                let message_type = UmpMessageType::from_nibble((words[0] >> 28) as u8);
                return self.sink.receive(&words[..message_type.word_count()]);
            }
            Arrival::Midi1(received) => received,
        };
        // Port n is group n, counted from 1; what comes to the whole endpoint goes to the first.
        let Some(mut packets) = BytesToUmp::new(received.port.saturating_sub(1)) else {
            return;
        };
        let event = &received.event;
        // A bad event is dropped; there is nowhere to report it.
        let _ = self.decoder.feed(received.source, event, 0.0, |message| {
            packets.feed(message.bytes(), |packet| self.sink.receive(packet.words()));
        });
    }
}

/// ALSA keeps a 14-bit number as two 7-bit bytes, low first.
fn to_packed(value: u16) -> c_uint {
    (c_uint::from(value & 0x7F) << 8) | c_uint::from(value >> 7)
}

/// Fills in what a new virtual endpoint says about itself.
fn endpoint_description(
    api: &UmpApi,
    set: &VirtualApi,
    name: &str,
    details: &UmpEndpointDetails,
) -> Result<EndpointInfo, i32> {
    let info = endpoint_info(api)?;
    // `validate` has refused names with a NUL, so these never fall back.
    let name = CString::new(name).unwrap_or_default();
    let product = CString::new(details.product_instance_id()).unwrap_or_default();
    let identity = details.identity();
    let [m1, m2, m3] = identity.manufacturer();
    let both = alsa::SND_UMP_EP_INFO_PROTO_MIDI1 | alsa::SND_UMP_EP_INFO_PROTO_MIDI2;
    let (caps, protocol) = match details.protocol() {
        UmpProtocol::Midi1 => (
            alsa::SND_UMP_EP_INFO_PROTO_MIDI1,
            alsa::SND_UMP_EP_INFO_PROTO_MIDI1,
        ),
        UmpProtocol::Midi2 => (both, alsa::SND_UMP_EP_INFO_PROTO_MIDI2),
    };
    let fixed = c_uint::from(details.has_static_blocks()) * alsa::SND_UMP_EP_INFO_STATIC_BLOCKS;
    let e = info.get();
    // SAFETY: a live container; the texts are C strings and the revision is four bytes, all
    // copied during the calls.
    unsafe {
        (set.snd_ump_endpoint_info_set_name)(e, name.as_ptr());
        (set.snd_ump_endpoint_info_set_product_id)(e, product.as_ptr());
        (set.snd_ump_endpoint_info_set_sw_revision)(e, identity.revision().as_ptr());
        (set.snd_ump_endpoint_info_set_manufacturer_id)(e, u32::from_be_bytes([0, m1, m2, m3]));
        (set.snd_ump_endpoint_info_set_family_id)(e, to_packed(identity.family()));
        (set.snd_ump_endpoint_info_set_model_id)(e, to_packed(identity.model()));
        (set.snd_ump_endpoint_info_set_flags)(e, fixed);
        (set.snd_ump_endpoint_info_set_protocol_caps)(e, caps);
        (set.snd_ump_endpoint_info_set_protocol)(e, protocol);
        (set.snd_ump_endpoint_info_set_num_blocks)(e, details.function_blocks().len() as c_uint);
    }
    Ok(info)
}

fn block_description(
    api: &UmpApi,
    set: &VirtualApi,
    block: &UmpFunctionBlock,
) -> Result<BlockInfo, i32> {
    let info = block_info(api)?;
    let name = CString::new(block.name()).unwrap_or_default();
    let direction = match block.direction() {
        UmpDirection::Input => alsa::SND_UMP_DIR_INPUT,
        UmpDirection::Output => alsa::SND_UMP_DIR_OUTPUT,
        UmpDirection::Bidirectional | UmpDirection::Unknown => alsa::SND_UMP_DIR_BIDIRECTION,
    };
    let b = info.get();
    // SAFETY: a live container; the name is a C string that is copied during the call.
    unsafe {
        (set.snd_ump_block_info_set_name)(b, name.as_ptr());
        (set.snd_ump_block_info_set_direction)(b, direction);
        (set.snd_ump_block_info_set_first_group)(b, block.first_group().into());
        (set.snd_ump_block_info_set_num_groups)(b, block.group_count().into());
        (set.snd_ump_block_info_set_active)(b, block.is_active().into());
    }
    Ok(info)
}

impl AlsaMidiDeviceType {
    /// Creates a UMP endpoint called `name` that other programs can send to and receive from,
    /// and that describes itself with `details`. What they send goes to `callback`, from now
    /// until the endpoint is dropped. It is a sequencer client of its own.
    ///
    /// # Errors
    /// - [`AlsaMidiError::UmpUnsupported`] if alsa-lib is older than 1.2.13, or the kernel's
    ///   sequencer has no UMP support.
    /// - [`AlsaMidiError::InvalidUmpDetails`] if `name` or `details` break a limit.
    /// - [`AlsaMidiError::Open`], [`AlsaMidiError::PortCreate`] or
    ///   [`AlsaMidiError::ThreadStart`] if ALSA or the system refuses.
    /// ```no_run
    /// use syrp_midi_alsa::{AlsaMidiDeviceType, UmpEndpointDetails, UmpFunctionBlock};
    /// let midi = AlsaMidiDeviceType::new("My Synth")?;
    /// let details = UmpEndpointDetails::new()
    ///     .with_function_block(UmpFunctionBlock::new("Main", 0, 1));
    /// let endpoint = midi.create_virtual_ump_endpoint(
    ///     "My Synth",
    ///     &details,
    ///     Box::new(|packet, time| println!("{time}: {packet:?}")),
    /// )?;
    /// # drop(endpoint);
    /// # Ok::<(), syrp_midi_alsa::AlsaMidiError>(())
    /// ```
    pub fn create_virtual_ump_endpoint(
        &self,
        name: &str,
        details: &UmpEndpointDetails,
        callback: Box<UmpInputCallback>,
    ) -> Result<VirtualUmpEndpoint, AlsaMidiError> {
        details.validate(name)?;
        let (Some(api), Some(set)) = (UMP.as_ref(), VIRTUAL.as_ref()) else {
            return Err(AlsaMidiError::UmpUnsupported);
        };
        let blocks = details.function_blocks();
        let last_group = |b: &UmpFunctionBlock| b.first_group() + b.group_count();
        let groups = blocks.iter().map(last_group).max().unwrap_or(1);
        let open = |errno| AlsaMidiError::Open { errno };
        let refused = |errno| AlsaMidiError::PortCreate { errno };

        let seq = LinuxSeq::open(name).map_err(open)?;
        let info = endpoint_description(api, set, name, details).map_err(refused)?;
        // SAFETY: the handle is open and `info` is a live container.
        let made =
            unsafe { (set.snd_seq_create_ump_endpoint)(seq.raw(), info.get(), groups.into()) };
        check(made).map_err(|errno| match -errno {
            // How a kernel without the feature answers; the details have been checked.
            EINVAL | ENOTTY => AlsaMidiError::UmpUnsupported,
            _ => AlsaMidiError::PortCreate { errno },
        })?;
        // SAFETY: the handle is open.
        check(unsafe { (api.snd_seq_set_client_ump_conversion)(seq.raw(), 0) }).map_err(refused)?;
        for (number, block) in blocks.iter().enumerate() {
            let info = block_description(api, set, block).map_err(refused)?;
            // SAFETY: the handle is open and `info` is a live container.
            check(unsafe {
                (set.snd_seq_create_ump_block)(seq.raw(), number as c_int, info.get())
            })
            .map_err(refused)?;
        }

        let fds = seq.poll_fds().map_err(open)?;
        let seq = Arc::new(Mutex::new(seq));
        let sink = Sink::new(callback);
        sink.started.store(true, Ordering::Release);
        let from = Arc::clone(&seq);
        let mut feeder = Feeder {
            sink: Arc::clone(&sink),
            decoder: Decoder::default(),
        };
        let _receiver = receive(fds, move || {
            for count in 0.. {
                let read = lock(&from).read_ump();
                match read {
                    Ok(Some(arrival)) => feeder.feed(&arrival),
                    Ok(None) => return Ok(count),
                    // Some events were lost, parts of a SysEx perhaps, but reception goes on.
                    Err(errno) if errno == -ENOSPC || errno == -EINTR => feeder.decoder.reset(),
                    Err(errno) => return Err(errno),
                }
            }
            Ok(0)
        })?;
        Ok(VirtualUmpEndpoint {
            info: UmpEndpointInfo {
                id: ump_device_id(name, details.product_instance_id(), 1),
                name: name.to_owned(),
                protocol: details.protocol(),
                details: Some(details.clone()),
            },
            groups,
            seq,
            sink,
            _receiver,
        })
    }
}
