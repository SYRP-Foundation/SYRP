// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 and B3: UMP conversion, and ports over a mock of Windows MIDI Services, on every OS.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proptest::prelude::*;
use syrp_device_api::{
    DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId, MidiDeviceType, MidiInput,
};
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_midi::{MidiData, MidiMessage, SysExStatus, UmpPacket};

use super::core::any_message;
use crate::backend::Backend;
use crate::driver::{ChangeSignal, Direction};
use crate::endpoints::{Endpoint, group_ports, ump_id};
use crate::mock::wait_until;
use crate::services::{Connection, MidiService, ServicePorts, WordSink, with_instance_id};
use crate::ump::{GroupReceiver, message_to_packets, split_packets};
use crate::ump_ports::UmpInputCallback;
use crate::{UmpDirection, UmpEndpointDetails, UmpFunctionBlock, UmpProtocol, WindowsMidiError};

fn words(message: &MidiMessage, group: u8) -> Vec<u32> {
    let mut words = Vec::new();
    message_to_packets(message, group, |p| words.extend_from_slice(p.words())).unwrap();
    words
}

fn receive(receiver: &mut GroupReceiver, words: &[u32], seconds: f64) -> Vec<MidiMessage> {
    let mut out = Vec::new();
    receiver.feed(words, seconds, |m| out.push(m));
    out
}

#[test]
fn b1_messages_become_packets_on_their_group() {
    let note = MidiMessage::note_on(2, 60, 100).unwrap();
    assert_eq!(words(&note, 3), [0x2391_3C64]);
    let sysex = MidiMessage::sysex(&[1, 2, 3, 4, 5, 6, 7]).unwrap();
    let want = [0x3F16_0102, 0x0304_0506, 0x3F31_0700, 0];
    assert_eq!(words(&sysex, 15), want);
    let meta = MidiMessage::meta(0x2F, &[]).unwrap();
    let error = message_to_packets(&meta, 0, |_| {}).unwrap_err();
    assert_eq!(DeviceError::from(error), DeviceError::UnsupportedSetup);
    let error = message_to_packets(&note, 16, |_| {}).unwrap_err();
    assert_eq!(error, WindowsMidiError::PortNotFound);
}

#[test]
fn b1_a_group_receiver_ignores_other_groups_and_forms() {
    let mut receiver = GroupReceiver::new(1);
    let sysex = words(&MidiMessage::sysex(&[7; 20]).unwrap(), 1);
    let (first, rest) = sysex.split_at(2);
    let mut stream = first.to_vec();
    // Another group's channel message does not end this group's SysEx, nor does the clock.
    stream.extend(words(&MidiMessage::note_on(1, 1, 1).unwrap(), 0));
    stream.extend(words(&MidiMessage::from_bytes(&[0xF8]).unwrap(), 1));
    let midi2 = UmpPacket::midi2_note_on(1, 1, 60, 0xFFFF, 0, 0).unwrap();
    stream.extend_from_slice(midi2.words());
    let got = receive(&mut receiver, &stream, 1.0);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].bytes(), [0xF8]);
    let got = receive(&mut receiver, rest, 2.0);
    assert_eq!(got[0].sysex_data(), Some(&[7; 20][..]));
    assert_eq!(got[0].timestamp(), 1.0, "the time of the first packet");
}

#[test]
fn b1_a_malformed_packet_ends_the_buffer() {
    let mut receiver = GroupReceiver::new(0);
    let clock = words(&MidiMessage::from_bytes(&[0xF8]).unwrap(), 0);
    // A Data 64 packet with its second word missing.
    let got = receive(&mut receiver, &[clock[0], 0x3016_0102], 0.0);
    assert_eq!(got.len(), 1);
    let end = [0x3031_0700, 0];
    assert!(
        receive(&mut receiver, &end, 0.0).is_empty(),
        "no SysEx is open"
    );
}

fn block(name: &str, direction: UmpDirection, first_group: u8, count: u8) -> UmpFunctionBlock {
    UmpFunctionBlock::new(name, first_group, count).with_direction(direction)
}

fn endpoint(blocks: Vec<UmpFunctionBlock>, terminal_blocks: Vec<UmpFunctionBlock>) -> Endpoint {
    let details = blocks.into_iter().fold(
        UmpEndpointDetails::new(),
        UmpEndpointDetails::with_function_block,
    );
    Endpoint {
        id: "ep".into(),
        name: "Synth".into(),
        protocol: UmpProtocol::Midi2,
        details: Some(details),
        terminal_blocks,
    }
}

fn listed(direction: Direction, endpoint: &Endpoint) -> Vec<(String, String)> {
    let ports = group_ports(direction, std::slice::from_ref(endpoint));
    let text = |p: &crate::endpoints::GroupPort| (p.info.id().to_string(), p.info.name().into());
    ports.iter().map(text).collect()
}

#[test]
fn b3_a_port_is_an_endpoint_a_group_and_a_direction() {
    let e = endpoint(
        vec![],
        vec![
            block("Keys", UmpDirection::Output, 0, 1),
            block("", UmpDirection::Bidirectional, 4, 2),
            block("Out", UmpDirection::Input, 0, 1),
        ],
    );
    let pair = |id: &str, name: &str| (id.to_owned(), name.to_owned());
    let inputs = [
        pair("wms-in:ep|0", "Synth (Group 1, Keys)"),
        pair("wms-in:ep|4", "Synth (Group 5)"),
        pair("wms-in:ep|5", "Synth (Group 6)"),
    ];
    assert_eq!(listed(Direction::Input, &e), inputs);
    let outputs = [
        pair("wms-out:ep|0", "Synth (Group 1, Out)"),
        pair("wms-out:ep|4", "Synth (Group 5)"),
        pair("wms-out:ep|5", "Synth (Group 6)"),
    ];
    assert_eq!(listed(Direction::Output, &e), outputs);
}

#[test]
fn b3_function_blocks_replace_terminal_blocks() {
    let terminal = vec![block("Old", UmpDirection::Bidirectional, 0, 16)];
    let mut e = endpoint(
        vec![block("New", UmpDirection::Bidirectional, 2, 1)],
        terminal,
    );
    let ids = |e: &Endpoint| listed(Direction::Input, e).into_iter().map(|(id, _)| id);
    assert_eq!(ids(&e).collect::<Vec<_>>(), ["wms-in:ep|2"]);
    // An inactive block gives no ports, but still means the terminal blocks are not used.
    let old = e.terminal_blocks.clone();
    let off = block("New", UmpDirection::Bidirectional, 2, 1).with_active(false);
    e = endpoint(vec![off], old.clone());
    assert_eq!(ids(&e).count(), 0);
    // Groups past the last, and blocks that overlap, are listed once at most.
    let overlapping = vec![
        block("A", UmpDirection::Unknown, 14, 255),
        block("B", UmpDirection::Bidirectional, 15, 1),
    ];
    e = endpoint(overlapping, old);
    assert_eq!(
        ids(&e).collect::<Vec<_>>(),
        ["wms-in:ep|14", "wms-in:ep|15"]
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b1_random_sequences_survive_ump(
        messages in proptest::collection::vec(any_message(), 0..40),
        group in 0..16_u8,
        size in 1..12_usize,
    ) {
        let stream: Vec<u32> = messages.iter().flat_map(|m| words(m, group)).collect();
        let mut receiver = GroupReceiver::new(group);
        let mut got = Vec::new();
        // The service may hand over any number of whole packets at a time.
        let mut rest = &stream[..];
        while !rest.is_empty() {
            let before = rest;
            for _ in 0..size {
                if !rest.is_empty() {
                    rest = UmpPacket::read(rest).unwrap().1;
                }
            }
            let taken = &before[..before.len() - rest.len()];
            receiver.feed(taken, 0.0, |m| got.push(m.bytes().to_vec()));
        }
        let want: Vec<Vec<u8>> = messages.iter().map(|m| m.bytes().to_vec()).collect();
        prop_assert_eq!(got, want);
    }

    #[test]
    fn b1_random_words_never_panic(words in proptest::collection::vec(any::<u32>(), 0..40)) {
        GroupReceiver::new(0).feed(&words, 0.0, |_| {});
    }
}

/// An in-memory service whose connections send everything back, as the diagnostics loopback
/// endpoints do.
#[derive(Default)]
struct MockService {
    unavailable: AtomicBool,
    endpoints: Mutex<Vec<Endpoint>>,
    /// Present but not meant for apps.
    unlisted: Mutex<Vec<Endpoint>>,
    sinks: Arc<Mutex<Vec<Arc<WordSink>>>>,
    /// The length of every `send`, across connections.
    sends: Arc<Mutex<Vec<usize>>>,
    signal: Arc<Mutex<Option<ChangeSignal>>>,
}

/// Drops the signal, which ends the watching thread.
struct MockWatch(Arc<Mutex<Option<ChangeSignal>>>);

impl Drop for MockWatch {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
}

struct MockConnection {
    sinks: Arc<Mutex<Vec<Arc<WordSink>>>>,
    sends: Arc<Mutex<Vec<usize>>>,
}

impl MidiService for MockService {
    fn check(&self) -> Result<(), WindowsMidiError> {
        if self.unavailable.load(Ordering::Relaxed) {
            return Err(WindowsMidiError::ServicesUnavailable);
        }
        Ok(())
    }

    fn endpoints(&self) -> Result<Vec<Endpoint>, WindowsMidiError> {
        Ok(self.endpoints.lock().unwrap().clone())
    }

    fn endpoint(&self, id: &str) -> Result<Endpoint, WindowsMidiError> {
        let listed = self.endpoints()?;
        let all = listed
            .into_iter()
            .chain(self.unlisted.lock().unwrap().clone());
        all.into_iter()
            .find(|e| e.id == id)
            .ok_or(WindowsMidiError::PortNotFound)
    }

    fn connect(
        &self,
        _endpoint: &str,
        sink: Arc<WordSink>,
    ) -> Result<Box<dyn Connection>, WindowsMidiError> {
        self.sinks.lock().unwrap().push(sink);
        Ok(Box::new(MockConnection {
            sinks: Arc::clone(&self.sinks),
            sends: Arc::clone(&self.sends),
        }))
    }

    /// The endpoint others see is listed until the connection is dropped, as in Windows.
    fn create_virtual(
        &self,
        name: &str,
        details: &UmpEndpointDetails,
        sink: Arc<WordSink>,
    ) -> Result<(String, Box<dyn Connection>), WindowsMidiError> {
        let id = format!("app-{}", details.product_instance_id());
        let mut made = endpoint(vec![], vec![]);
        made.id.clone_from(&id);
        made.name = name.into();
        made.details = Some(details.clone());
        self.endpoints.lock().unwrap().push(made);
        Ok((id.clone(), self.connect(&id, sink)?))
    }

    fn watch(&self, signal: ChangeSignal) -> Result<Box<dyn Send>, WindowsMidiError> {
        *self.signal.lock().unwrap() = Some(signal);
        Ok(Box::new(MockWatch(Arc::clone(&self.signal))))
    }
}

impl Connection for MockConnection {
    fn max_words(&self) -> usize {
        5
    }

    fn send(&self, words: &[u32]) -> Result<(), WindowsMidiError> {
        self.sends.lock().unwrap().push(words.len());
        let sinks = self.sinks.lock().unwrap().clone();
        sinks.iter().for_each(|sink| sink(words, 2.0));
        Ok(())
    }
}

impl Drop for MockConnection {
    fn drop(&mut self) {
        self.sinks.lock().unwrap().clear();
    }
}

const DELAYS: [Duration; 1] = [Duration::from_millis(1); 1];

/// One endpoint with two two-way groups.
fn two_groups() -> (Arc<MockService>, Backend) {
    let (service, _, backend) = with_ports();
    (service, backend)
}

fn with_ports() -> (Arc<MockService>, Arc<ServicePorts>, Backend) {
    let service = Arc::new(MockService::default());
    let blocks = vec![block("", UmpDirection::Bidirectional, 0, 2)];
    *service.endpoints.lock().unwrap() = vec![endpoint(blocks, vec![])];
    let ports = Arc::new(ServicePorts::new(
        Arc::clone(&service) as Arc<dyn MidiService>
    ));
    let backend = Backend::new(Box::new(Arc::clone(&ports)), &DELAYS);
    (service, ports, backend)
}

type Received = Arc<Mutex<Vec<MidiMessage>>>;

fn open_input(backend: &Backend, index: usize) -> (Box<dyn MidiInput>, Received) {
    let received = Received::default();
    let sink = Arc::clone(&received);
    let callback = Box::new(move |m: &MidiMessage| sink.lock().unwrap().push(m.clone()));
    let input = backend.open_input(backend.inputs()[index].id(), callback);
    (input.unwrap(), received)
}

#[test]
fn b3_ports_of_an_endpoint_share_one_connection() {
    let (service, backend) = two_groups();
    let (mut first, first_got) = open_input(&backend, 0);
    let (mut second, second_got) = open_input(&backend, 1);
    let mut out = backend.open_output(backend.outputs()[1].id()).unwrap();
    assert_eq!(service.sinks.lock().unwrap().len(), 1);
    first.start().unwrap();
    let note = MidiMessage::note_on(1, 60, 100).unwrap();
    out.send(&note).unwrap();
    assert!(second_got.lock().unwrap().is_empty(), "not started");
    second.start().unwrap();
    out.send(&note).unwrap();
    assert!(first_got.lock().unwrap().is_empty(), "another group");
    assert_eq!(second_got.lock().unwrap()[0], note.with_timestamp(2.0));

    drop(second);
    drop(out);
    assert_eq!(service.sinks.lock().unwrap().len(), 1, "still in use");
    drop(first);
    assert!(
        service.sinks.lock().unwrap().is_empty(),
        "closed with the last port"
    );
}

#[test]
fn b3_long_messages_are_split_between_packets() {
    let (service, backend) = two_groups();
    let (mut input, got) = open_input(&backend, 0);
    input.start().unwrap();
    let mut out = backend.open_output(backend.outputs()[0].id()).unwrap();
    let sysex = MidiMessage::sysex(&[9; 100]).unwrap();
    out.send(&sysex).unwrap();
    // 17 packets of two words, two packets to a call as a call takes five words.
    assert_eq!(*service.sends.lock().unwrap(), [4, 4, 4, 4, 4, 4, 4, 4, 2]);
    assert_eq!(got.lock().unwrap()[0].bytes(), sysex.bytes());
    let runs: Vec<_> = split_packets(&[0x4090_3C00, 0, 0x10F8_0000], 1).collect();
    assert_eq!(runs, [&[0x4090_3C00, 0][..], &[0x10F8_0000]]);
}

#[test]
fn b3_an_absent_service_has_no_ports_and_a_coded_error() {
    let (service, backend) = two_groups();
    let id = backend.outputs()[0].id().clone();
    service.unavailable.store(true, Ordering::Relaxed);
    assert!(backend.inputs().is_empty() && backend.outputs().is_empty());
    assert_eq!(backend.open_output(&id).err(), Some(DeviceError::NotFound));
    let error = backend.last_error();
    assert_eq!(error, Some(WindowsMidiError::ServicesUnavailable));
    // It may be switched on later.
    service.unavailable.store(false, Ordering::Relaxed);
    assert!(backend.open_output(&id).is_ok());
}

#[test]
fn b3_endpoint_updates_reach_the_notifier() {
    let (service, backend) = two_groups();
    let main_loop = ManualLoop::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    backend.set_change_notifier(Some(DeviceChangeNotifier::new(
        main_loop.task_sender(),
        move |_, change| log.lock().unwrap().push(change.clone()),
    )));
    let mut out = backend.open_output(backend.outputs()[1].id()).unwrap();
    // The device moves its function block from groups 1 and 2 to group 1 alone.
    let blocks = vec![block("", UmpDirection::Bidirectional, 0, 1)];
    *service.endpoints.lock().unwrap() = vec![endpoint(blocks, vec![])];
    service.signal.lock().unwrap().as_ref().unwrap()();
    wait_until("device changes", || {
        main_loop.run_until_idle().unwrap();
        seen.lock().unwrap().len() >= 2
    });
    let gone = ["wms-in:ep|1", "wms-out:ep|1"].map(|id| DeviceChange::Removed(DeviceId::new(id)));
    assert_eq!(*seen.lock().unwrap(), gone);
    let clock = MidiMessage::from_bytes(&[0xF8]).unwrap();
    assert_eq!(out.send(&clock), Err(DeviceError::Disconnected));
}

type Packets = Arc<Mutex<Vec<(UmpPacket, f64)>>>;

fn collect_packets() -> (Packets, Box<UmpInputCallback>) {
    let packets = Packets::default();
    let sink = Arc::clone(&packets);
    let callback = move |p: &UmpPacket, t: f64| sink.lock().unwrap().push((*p, t));
    (packets, Box::new(callback))
}

/// Packets of every length, with a group and without.
fn assorted() -> [UmpPacket; 4] {
    [
        UmpPacket::midi1_channel_voice(1, 0x90, 60, 1).unwrap(),
        UmpPacket::midi2_note_on(9, 1, 60, 0xFFFF, 1, 2).unwrap(),
        UmpPacket::sysex8(0, SysExStatus::Complete, 0, &[0x80, 0xFF]).unwrap(),
        UmpPacket::stream(0, 0, 0x101, [1, 2, 3]).unwrap(),
    ]
}

#[test]
fn b4_ump_ports_pass_every_packet_unchanged() {
    let (service, ports, backend) = with_ports();
    let listed = ports.ump_endpoints();
    assert_eq!((listed.len(), listed[0].name()), (1, "Synth"));
    assert_eq!(listed[0].protocol(), UmpProtocol::Midi2);
    assert_eq!(listed[0].details().unwrap().function_blocks().len(), 1);
    let id = listed[0].id();

    let (got, callback) = collect_packets();
    let mut input = ports
        .open_ump_input(id, callback, backend.track(id))
        .unwrap();
    let mut out = ports.open_ump_output(id, backend.track(id)).unwrap();
    assert_eq!((input.info(), out.info()), (&listed[0], &listed[0]));
    assert_eq!(service.sinks.lock().unwrap().len(), 1, "one connection");
    out.send(&assorted()[0]).unwrap();
    assert!(got.lock().unwrap().is_empty(), "not started");
    input.start().unwrap();
    assorted().iter().for_each(|p| out.send(p).unwrap());
    assert_eq!(*got.lock().unwrap(), assorted().map(|p| (p, 2.0)));
    input.stop();
    out.send(&assorted()[0]).unwrap();
    assert_eq!(got.lock().unwrap().len(), 4, "stopped");

    let (_, callback) = collect_packets();
    let none = ports.open_ump_input(&DeviceId::new("ep"), callback, Arc::default());
    assert_eq!(none.err(), Some(WindowsMidiError::PortNotFound));

    service.endpoints.lock().unwrap().clear();
    service.signal.lock().unwrap().as_ref().unwrap()();
    wait_until("removal", || input.start().is_err());
    assert_eq!(input.start(), Err(WindowsMidiError::PortRemoved));
    assert_eq!(out.send(&assorted()[0]), Err(WindowsMidiError::PortRemoved));
}

#[test]
fn b4_an_unlisted_endpoint_opens_by_id() {
    let (service, ports, backend) = with_ports();
    let blocks = vec![block("", UmpDirection::Bidirectional, 0, 1)];
    let mut hidden = endpoint(blocks, vec![]);
    hidden.id = r"\\?\swd#diag|a:b".into();
    let id = ump_id(&hidden.id);
    *service.unlisted.lock().unwrap() = vec![hidden];
    assert_eq!(ports.ump_endpoints().len(), 1);
    let mut out = ports.open_ump_output(&id, backend.track(&id)).unwrap();
    assert_eq!(out.info().id(), &id);
    out.send(&assorted()[0]).unwrap();
    let port = DeviceId::new(r"wms-out:\\?\swd#diag|a:b|0");
    assert!(backend.open_output(&port).is_ok());
    let wrong_way = DeviceId::new(r"wms-in:\\?\swd#diag|a:b|0");
    assert_eq!(
        backend.open_output(&wrong_way).err(),
        Some(DeviceError::NotFound)
    );
}

#[test]
fn b4_a_virtual_endpoint_receives_from_creation_to_drop() {
    let (service, ports, _backend) = with_ports();
    let details = UmpEndpointDetails::new()
        .with_product_instance_id("synth-1")
        .with_function_block(UmpFunctionBlock::new("Main", 0, 1));
    let (got, callback) = collect_packets();
    let made = ports.create_virtual_ump_endpoint("Mine", &details, callback);
    let mut made = made.unwrap();
    assert_eq!(*made.info().id(), ump_id("app-synth-1"));
    assert_eq!(made.info().details(), Some(&details));
    assert!(ports.ump_endpoints().contains(&{
        let mut info = made.info().clone();
        info.protocol = UmpProtocol::Midi2;
        info
    }));
    assorted().iter().for_each(|p| made.send(p).unwrap());
    assert_eq!(*got.lock().unwrap(), assorted().map(|p| (p, 2.0)));
    drop(made);
    assert!(service.sinks.lock().unwrap().is_empty(), "removed");

    let (_, callback) = collect_packets();
    let refused = ports.create_virtual_ump_endpoint("", &details, callback);
    assert_eq!(refused.err(), Some(WindowsMidiError::InvalidUmpDetails));
}

#[test]
fn b4_virtual_midi1_ports_have_the_id_that_others_open() {
    let (service, ports, backend) = with_ports();
    let received = Received::default();
    let sink = Arc::clone(&received);
    let callback = Box::new(move |m: &MidiMessage| sink.lock().unwrap().push(m.clone()));
    let mut input = ports.create_virtual_input("In", callback).unwrap();
    let other_side = backend.outputs().pop().unwrap();
    assert_eq!(
        (input.info().id(), input.info().name()),
        (other_side.id(), "In")
    );
    assert_eq!(backend.inputs().len(), 2, "others cannot receive from it");
    input.start().unwrap();
    let note = MidiMessage::note_on(1, 60, 100).unwrap();
    backend
        .open_output(other_side.id())
        .unwrap()
        .send(&note)
        .unwrap();
    assert_eq!(
        *received.lock().unwrap(),
        [note.clone().with_timestamp(2.0)]
    );
    drop(input);

    let (info, mut sender) = ports.create_virtual_output("Out").unwrap();
    assert_eq!(info.id(), backend.inputs().pop().unwrap().id());
    service.sends.lock().unwrap().clear();
    sender.send(&note).unwrap();
    assert_eq!(*service.sends.lock().unwrap(), [1]);
}

#[test]
fn b4_made_up_instance_ids_are_stable_and_distinct_syrp_choice() {
    let id = |kind, name| {
        let details = with_instance_id(kind, name, UmpEndpointDetails::new());
        details.product_instance_id().to_owned()
    };
    assert_eq!(id("ump", "Synth"), id("ump", "Synth"));
    let ids = HashSet::from([id("ump", "Synth"), id("in", "Synth"), id("ump", "Synth2")]);
    assert_eq!(ids.len(), 3);
    for id in ids {
        assert!(id.len() <= 32, "Windows compares the first 32 characters");
        assert!(id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    }
    let own = UmpEndpointDetails::new().with_product_instance_id("own");
    assert_eq!(with_instance_id("ump", "Synth", own.clone()), own);
}
