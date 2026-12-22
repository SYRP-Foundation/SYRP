// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2 against the real CoreMIDI, with no hardware: the other end of each connection is a
//! virtual endpoint this file makes with CoreMIDI's own functions, not the backend's. Tests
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
use syrp_midi::{MidiData, MidiMessage};
use syrp_midi_coremidi::{CoreMidiDeviceType, CoreMidiError, HostClock, UmpDecoder};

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
