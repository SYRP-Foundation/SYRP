// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2 to B5 against the real CoreMIDI, with no hardware. In the B2 tests the other end of each
//! connection is a virtual endpoint made with CoreMIDI's own functions, not the backend's. Tests
//! skip with a message if the machine has no working MIDI server.
#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2_core_foundation::CFString;
use objc2_core_midi::{
    MIDIClientCreateWithBlock, MIDIDestinationCreateWithProtocol, MIDIEndpointDispose,
    MIDIEventList, MIDIProtocolID, MIDIReceivedEventList, MIDISourceCreateWithProtocol,
};
use syrp_device_api::{
    DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiDeviceType,
};
use syrp_loop_api::{ManualLoop, MessageLoop, MessageThread};
use syrp_midi::{MidiData, MidiMessage, UmpPacket};
use syrp_midi_coremidi::{
    CoreMidiDeviceType, CoreMidiError, HostClock, UmpDecoder, UmpDeviceIdentity, UmpDirection,
    UmpEndpointDetails, UmpFunctionBlock, UmpProtocol,
};

const TIMEOUT: Duration = Duration::from_secs(10);
const MIDI_1: MIDIProtocolID = MIDIProtocolID::Protocol_1_0;

/// The backend, or `None` (with a message) where CoreMIDI does not work.
fn backend() -> Option<CoreMidiDeviceType> {
    let midi = CoreMidiDeviceType::new();
    midi.inputs();
    match midi.take_error() {
        Some(error @ CoreMidiError::ClientCreate { .. }) => {
            println!("skipped: {error}");
            None
        }
        _ => Some(midi),
    }
}

/// A client for the test's own endpoints. Never disposed of, as Apple advises.
fn client() -> u32 {
    let mut client = 0;
    // SAFETY: `client` is writable for the call and a null block is allowed.
    let status = unsafe {
        MIDIClientCreateWithBlock(
            &CFString::from_static_str("Syrp test"),
            NonNull::from(&mut client),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, 0);
    client
}

/// A virtual endpoint, removed on drop.
struct Virtual(u32);

impl Virtual {
    fn source(name: &str) -> Self {
        let mut source = 0;
        // SAFETY: `source` is writable for the call.
        let status = unsafe {
            MIDISourceCreateWithProtocol(
                client(),
                &CFString::from_str(name),
                MIDI_1,
                NonNull::from(&mut source),
            )
        };
        assert_eq!(status, 0);
        Virtual(source)
    }

    /// A destination that forwards the words of each packet.
    fn destination(name: &str) -> (Self, Receiver<Vec<u32>>) {
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        let block = RcBlock::new(move |list: NonNull<MIDIEventList>, _: *mut c_void| {
            let list = list.cast::<u32>().as_ptr();
            // SAFETY: CoreMIDI passes a complete list: two header words, then packets of a
            // two-word time, a word count and that many words.
            unsafe {
                let mut at = list.add(2);
                for _ in 0..*list.add(1) {
                    let len = *at.add(2) as usize;
                    let words = std::slice::from_raw_parts(at.add(3), len).to_vec();
                    let _ = sender.lock().unwrap().send(words);
                    at = at.add(3 + len);
                }
            }
        });
        let mut destination = 0;
        // SAFETY: `destination` is writable for the call; CoreMIDI copies the block, whose
        // captures are safe to use from any thread.
        let status = unsafe {
            MIDIDestinationCreateWithProtocol(
                client(),
                &CFString::from_str(name),
                MIDI_1,
                NonNull::from(&mut destination),
                RcBlock::as_ptr(&block),
            )
        };
        assert_eq!(status, 0);
        (Virtual(destination), receiver)
    }

    /// Transmits `words` from a source as one packet stamped `time`.
    fn transmit(&self, time: u64, words: &[u32]) {
        let time = time.to_ne_bytes();
        let half = |i: usize| u32::from_ne_bytes(time[i..i + 4].try_into().unwrap());
        let mut list = vec![1, 1, half(0), half(4), words.len() as u32];
        list.extend_from_slice(words);
        let list = NonNull::from(&mut list[..]).cast::<MIDIEventList>();
        // SAFETY: `list` is a complete one-packet event list that outlives the call.
        assert_eq!(unsafe { MIDIReceivedEventList(self.0, list) }, 0);
    }
}

impl Drop for Virtual {
    fn drop(&mut self) {
        // SAFETY: takes no pointers; this value owns the endpoint.
        unsafe { MIDIEndpointDispose(self.0) };
    }
}

/// Polls until `f` gives a value.
fn wait<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(start.elapsed() < TIMEOUT, "timed out waiting for {what}");
        sleep(Duration::from_millis(10));
    }
}

fn named(list: impl Fn() -> Vec<DeviceInfo>, name: &str) -> DeviceId {
    wait(name, || {
        let found = list().into_iter().find(|d| d.name() == name)?;
        Some(found.id().clone())
    })
}

#[test]
fn b2_an_input_delivers_timestamped_messages_from_a_source() {
    let Some(midi) = backend() else { return };
    let source = Virtual::source("Syrp b2 source");
    let id = named(|| midi.inputs(), "Syrp b2 source");
    assert!(id.as_str().parse::<i32>().is_ok());
    let (sender, received) = mpsc::channel();
    let callback = move |m: &MidiMessage| sender.send(m.clone()).unwrap();
    let mut input = midi.open_input(&id, Box::new(callback)).unwrap();
    assert_eq!(
        (input.info().id(), input.info().name()),
        (&id, "Syrp b2 source")
    );

    source.transmit(0, &[0x2090_0101]); // not started: discarded
    sleep(Duration::from_millis(100));
    input.start().unwrap();
    input.start().unwrap();
    let clock = HostClock::system();
    let sent = clock.now();
    source.transmit(clock.ticks(sent), &[0x2090_3C64]);
    let note = received.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(note.bytes(), [0x90, 60, 100]);
    assert!((note.timestamp() - sent).abs() < 1e-3);

    // One SysEx over two lists.
    source.transmit(clock.ticks(sent), &[0x3016_0102, 0x0304_0506]);
    source.transmit(clock.ticks(sent), &[0x3031_0700, 0]);
    let sysex = received.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(sysex.bytes(), [0xF0, 1, 2, 3, 4, 5, 6, 7, 0xF7]);

    input.stop();
    source.transmit(0, &[0x2090_0101]);
    assert!(received.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn b2_an_output_sends_to_a_destination() {
    let Some(midi) = backend() else { return };
    let (_destination, received) = Virtual::destination("Syrp b2 destination");
    let id = named(|| midi.outputs(), "Syrp b2 destination");
    let mut output = midi.open_output(&id).unwrap();
    // The SysEx needs several event lists.
    let data: Vec<u8> = (0..10_000).map(|i| (i % 128) as u8).collect();
    let messages = [
        MidiMessage::note_on(1, 60, 100).unwrap(),
        MidiMessage::sysex(&data).unwrap(),
        MidiMessage::pitch_bend(16, 0x1234).unwrap(),
    ];
    for message in &messages {
        output.send(message).unwrap();
    }
    let (mut decoder, mut out) = (UmpDecoder::new(), Vec::new());
    while out.len() < messages.len() {
        let words = received.recv_timeout(TIMEOUT).unwrap();
        decoder.feed(&words, 0.0, |m| out.push(m.clone())).unwrap();
    }
    assert_eq!(out, messages);
    let meta = MidiMessage::meta(0x2F, &[]).unwrap();
    assert_eq!(output.send(&meta), Err(DeviceError::UnsupportedSetup));
    assert_eq!(midi.take_error(), Some(CoreMidiError::NotSendable));
}

#[test]
fn b2_hot_plug_notifies_and_disconnects_open_ports() {
    let Some(midi) = backend() else { return };
    let main = ManualLoop::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let listener = move |_: &MessageThread<'_>, change: &DeviceChange| {
        log.lock().unwrap().push(change.clone())
    };
    midi.set_change_notifier(Some(DeviceChangeNotifier::new(
        main.task_sender(),
        listener,
    )));
    // Waits on the notifier alone: listing the devices here would find the change itself.
    let notified = |change: &DeviceChange| {
        wait("a notification", || {
            main.run_until_idle().unwrap();
            seen.lock().unwrap().contains(change).then_some(())
        });
    };

    let source = Virtual::source("Syrp b2 unplug source");
    let (destination, _received) = Virtual::destination("Syrp b2 unplug destination");
    wait("two additions", || {
        main.run_until_idle().unwrap();
        (seen.lock().unwrap().len() >= 2).then_some(())
    });
    let input_id = named(|| midi.inputs(), "Syrp b2 unplug source");
    let output_id = named(|| midi.outputs(), "Syrp b2 unplug destination");
    notified(&DeviceChange::Added(input_id.clone()));
    notified(&DeviceChange::Added(output_id.clone()));

    let ignore = Box::new(|_: &MidiMessage| {});
    let mut input = midi.open_input(&input_id, ignore.clone()).unwrap();
    let mut output = midi.open_output(&output_id).unwrap();
    drop((source, destination));
    notified(&DeviceChange::Removed(input_id.clone()));
    notified(&DeviceChange::Removed(output_id));
    assert_eq!(input.start(), Err(DeviceError::Disconnected));
    let note = MidiMessage::note_on(1, 60, 100).unwrap();
    assert_eq!(output.send(&note), Err(DeviceError::Disconnected));
    let reopened = midi.open_input(&input_id, ignore);
    assert_eq!(reopened.err(), Some(DeviceError::NotFound));
}

/// One message of every kind that can be sent, with a SysEx of several event lists.
fn every_kind() -> Vec<MidiMessage> {
    let long: Vec<u8> = (0..5_000).map(|i| (i % 127) as u8).collect();
    let system = |bytes: &[u8]| MidiMessage::from_bytes(bytes).unwrap();
    vec![
        MidiMessage::note_on(1, 60, 100).unwrap(),
        MidiMessage::note_off(16, 60, 64).unwrap(),
        MidiMessage::poly_pressure(2, 61, 5).unwrap(),
        MidiMessage::controller(3, 7, 127).unwrap(),
        MidiMessage::program_change(4, 12).unwrap(),
        MidiMessage::channel_pressure(5, 99).unwrap(),
        MidiMessage::pitch_bend(6, 0x1234).unwrap(),
        MidiMessage::sysex(&[0x7E, 0x7F, 6, 1]).unwrap(),
        MidiMessage::sysex(&long).unwrap(),
        system(&[0xF1, 0x23]),
        system(&[0xF2, 1, 2]),
        system(&[0xF3, 4]),
        system(&[0xF6]),
        system(&[0xF8]),
        system(&[0xFA]),
        system(&[0xFC]),
    ]
}

fn assert_delivered(received: &Receiver<MidiMessage>, sent: &[MidiMessage], since: f64) {
    for message in sent {
        let got = received.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(got.bytes(), message.bytes());
        let now = HostClock::system().now();
        assert!((since - 1e-3..=now).contains(&got.timestamp()));
    }
}

#[test]
fn b3_a_virtual_output_reaches_an_input_opened_on_it() {
    let Some(midi) = backend() else { return };
    let mut output = midi.create_virtual_output("Syrp b3 source").unwrap();
    assert_eq!(output.info().name(), "Syrp b3 source");
    let id = named(|| midi.inputs(), "Syrp b3 source");
    assert_eq!(output.info().id(), &id);
    let (sender, received) = mpsc::channel();
    let callback = move |m: &MidiMessage| sender.send(m.clone()).unwrap();
    let mut input = midi.open_input(&id, Box::new(callback)).unwrap();
    input.start().unwrap();
    let start = HostClock::system().now();
    let messages = every_kind();
    for message in &messages {
        output.send(message).unwrap();
    }
    assert_delivered(&received, &messages, start);
    drop(output);
    assert!(midi.inputs().iter().all(|d| d.id() != &id));
    input.stop();
    assert_eq!(input.start(), Err(DeviceError::Disconnected));
}

#[test]
fn b3_a_virtual_input_receives_from_an_output_opened_on_it() {
    let Some(midi) = backend() else { return };
    let (sender, received) = mpsc::channel();
    let callback = move |m: &MidiMessage| sender.send(m.clone()).unwrap();
    let mut input = midi
        .create_virtual_input("Syrp b3 destination", Box::new(callback))
        .unwrap();
    let id = named(|| midi.outputs(), "Syrp b3 destination");
    assert_eq!(input.info().id(), &id);
    let mut output = midi.open_output(&id).unwrap();
    let messages = every_kind();
    output.send(&messages[0]).unwrap(); // not started: discarded
    sleep(Duration::from_millis(100));
    input.start().unwrap();
    let start = HostClock::system().now();
    for message in &messages {
        output.send(message).unwrap();
    }
    assert_delivered(&received, &messages, start);
    drop(input);
    assert_eq!(output.send(&messages[0]), Err(DeviceError::Disconnected));
}

/// MIDI 2.0 packets of several sizes, none of which has a MIDI 1.0 form.
fn midi_2_packets() -> Vec<UmpPacket> {
    vec![
        UmpPacket::midi2_note_on(0, 1, 60, 0xABCD, 3, 0x1234).unwrap(),
        UmpPacket::midi2_channel_voice(3, 0xB0, 16, 7 << 8, 0x8765_4321).unwrap(),
        UmpPacket::midi2_note_off(0, 1, 60, 0x0001, 0, 0).unwrap(),
    ]
}

type Packets = Receiver<(UmpPacket, f64)>;

fn collect() -> (Box<syrp_midi_coremidi::UmpInputCallback>, Packets) {
    let (sender, received) = mpsc::channel();
    let callback = move |p: &UmpPacket, seconds: f64| sender.send((*p, seconds)).unwrap();
    (Box::new(callback), received)
}

fn assert_unchanged(received: &Packets, sent: &[UmpPacket]) {
    for packet in sent {
        let (got, seconds) = received.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(&got, packet);
        assert!((HostClock::system().now() - seconds).abs() < TIMEOUT.as_secs_f64());
    }
}

#[test]
fn b5_midi_2_packets_loop_back_through_a_virtual_ump_endpoint() {
    let Some(midi) = backend() else { return };
    let name = "Syrp b5 endpoint";
    let details = UmpEndpointDetails::new()
        .with_identity(UmpDeviceIdentity::new([0x7D, 0, 0], 1, 2, [0, 0, 0, 3]))
        .with_product_instance_id("SYRP-B5")
        .with_function_block(UmpFunctionBlock::new("Main", 0, 1))
        .with_function_block(
            UmpFunctionBlock::new("Out", 3, 2).with_direction(UmpDirection::Output),
        );
    let (callback, at_endpoint) = collect();
    let mut endpoint = match midi.create_virtual_ump_endpoint(name, &details, callback) {
        Err(CoreMidiError::UmpUnsupported) => {
            println!("skipped: {}", CoreMidiError::UmpUnsupported);
            return;
        }
        made => made.unwrap(),
    };
    let id = endpoint.info().id().clone();
    let listed = wait("the endpoint's description", || {
        let found = midi.ump_endpoints().into_iter().find(|e| e.id() == &id)?;
        found.details().is_some().then_some(found)
    });
    assert_eq!(
        (listed.name(), listed.protocol()),
        (name, UmpProtocol::Midi2)
    );
    let described = listed.details().unwrap();
    assert_eq!(described.identity(), details.identity());
    assert_eq!(described.product_instance_id(), "SYRP-B5");
    assert_eq!(described.function_blocks(), details.function_blocks());

    let (callback, at_input) = collect();
    let mut input = midi.open_ump_input(&id, callback).unwrap();
    input.start().unwrap();
    let mut output = midi.open_ump_output(&id).unwrap();
    let packets = midi_2_packets();
    for packet in &packets {
        endpoint.send(packet).unwrap();
        output.send(packet).unwrap();
    }
    assert_unchanged(&at_input, &packets);
    assert_unchanged(&at_endpoint, &packets);

    drop(endpoint);
    let gone = CoreMidiError::Device(DeviceError::Disconnected);
    wait("the endpoint to go", || {
        midi.ump_endpoints()
            .iter()
            .all(|e| e.id() != &id)
            .then_some(())
    });
    assert_eq!(output.send(&packets[0]), Err(gone));
}

#[test]
fn b4_plain_endpoints_are_listed_without_details_and_carry_packets() {
    let Some(midi) = backend() else { return };
    let mut source = midi.create_virtual_output("Syrp b4 source").unwrap();
    let id = source.info().id().clone();
    let listed = midi.ump_endpoints();
    let listed = listed.iter().find(|e| e.id() == &id).unwrap();
    assert_eq!(
        (listed.name(), listed.protocol()),
        ("Syrp b4 source", UmpProtocol::Midi1)
    );
    assert_eq!((listed.input(), listed.output()), (Some(&id), None));
    assert_eq!(listed.details(), None);
    let missing = CoreMidiError::Device(DeviceError::NotFound);
    assert_eq!(midi.open_ump_output(&id).err(), Some(missing));

    let (callback, received) = collect();
    let mut input = midi.open_ump_input(&id, callback).unwrap();
    input.start().unwrap();
    source
        .send(&MidiMessage::note_on(1, 60, 100).unwrap())
        .unwrap();
    let note = UmpPacket::midi1_channel_voice(0, 0x90, 60, 100).unwrap();
    assert_unchanged(&received, &[note]);
}

#[test]
#[ignore = "device-lab"]
fn b5_lab_a_midi_2_device_describes_itself() {
    let midi = backend().expect("a working MIDI server");
    let endpoints = midi.ump_endpoints();
    println!("{endpoints:#?}");
    let blocks = endpoints.iter().filter_map(|e| e.details());
    assert!(blocks.into_iter().any(|d| !d.function_blocks().is_empty()));
}

/// Needs an interface whose first output is cabled to its first input.
#[test]
#[ignore = "device-lab"]
fn b5_lab_a_hardware_cable_loops_back() {
    let midi = backend().expect("a working MIDI server");
    let (sender, received) = mpsc::channel();
    let callback = move |m: &MidiMessage| sender.send(m.clone()).unwrap();
    let mut input = midi
        .open_input(midi.inputs()[0].id(), Box::new(callback))
        .unwrap();
    input.start().unwrap();
    let mut output = midi.open_output(midi.outputs()[0].id()).unwrap();
    let start = HostClock::system().now();
    let messages = every_kind();
    for message in &messages {
        output.send(message).unwrap();
    }
    assert_delivered(&received, &messages, start);
}

/// Unplug the first output's device within a minute of starting this.
#[test]
#[ignore = "device-lab"]
fn b5_lab_unplugging_disconnects_an_open_port() {
    let midi = backend().expect("a working MIDI server");
    let mut output = midi.open_output(midi.outputs()[0].id()).unwrap();
    let sensing = MidiMessage::from_bytes(&[0xFE]).unwrap();
    println!("unplug {} now", output.info().name());
    let start = Instant::now();
    while output.send(&sensing) != Err(DeviceError::Disconnected) {
        assert!(start.elapsed() < Duration::from_secs(60), "still connected");
        sleep(Duration::from_millis(50));
    }
}
