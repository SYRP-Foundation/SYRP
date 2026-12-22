// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2 to B5 on a real ALSA sequencer, with no hardware. Without a sequencer these skip with a
//! message, or fail if the environment variable `SYRP_REQUIRE_ALSA_SEQ` is set.
#![cfg(target_os = "linux")]

use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use syrp_device_api::{
    DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiDeviceType,
    MidiInputCallback,
};
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_midi::{MidiData, MidiMessage, UmpPacket};
use syrp_midi_alsa::{AlsaMidiDeviceType, AlsaMidiError};

const WAIT: Duration = Duration::from_secs(10);

/// Two backends, so that each sees the other's ports. Their names carry `test`, so that tests
/// running at the same time do not meet.
fn pair(test: &str) -> Option<(AlsaMidiDeviceType, AlsaMidiDeviceType)> {
    let open = |side: &str| AlsaMidiDeviceType::new(&format!("Syrp {test} {side}"));
    match open("A") {
        Err(error @ AlsaMidiError::Open { .. })
            if std::env::var_os("SYRP_REQUIRE_ALSA_SEQ").is_none() =>
        {
            eprintln!("skipped: {error}");
            None
        }
        a => Some((a.unwrap(), open("B").unwrap())),
    }
}

fn collect() -> (Box<dyn MidiInputCallback>, Receiver<MidiMessage>) {
    let (tx, rx) = channel();
    let callback = move |m: &MidiMessage| {
        let _ = tx.send(m.clone());
    };
    (Box::new(callback), rx)
}

fn has(list: &[DeviceInfo], id: &DeviceId) -> bool {
    list.iter().any(|d| d.id() == id)
}

/// Every kind of message, and SysEx from empty to 20,000 bytes.
fn messages() -> Vec<MidiMessage> {
    let mut all = Vec::new();
    for status in 0x80..=0xFF_u8 {
        let bytes = match status {
            0xC0..=0xDF | 0xF1 | 0xF3 => vec![status, 127],
            0x80..=0xEF | 0xF2 => vec![status, 5, 127],
            0xF0 | 0xF4 | 0xF5 | 0xF7 | 0xF9 | 0xFD => continue,
            _ => vec![status],
        };
        all.push(MidiMessage::from_bytes(&bytes).unwrap());
    }
    for len in [0, 1, 253, 254, 255, 256, 5000, 20_000] {
        let data: Vec<u8> = (0..len).map(|i| (i % 128) as u8).collect();
        all.push(MidiMessage::sysex(&data).unwrap());
    }
    all
}

fn expect(rx: &Receiver<MidiMessage>) {
    let mut last = 0.0;
    for sent in messages() {
        let got = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(got.bytes(), sent.bytes());
        assert!(got.timestamp() >= last && got.timestamp() > 0.0);
        last = got.timestamp();
    }
    assert!(rx.try_recv().is_err());
}

#[test]
fn b5_a_virtual_output_reaches_an_input_exactly() {
    let Some((a, b)) = pair("out") else { return };
    let mut output = a.create_virtual_output("Port").unwrap();
    let id = output.info().id().clone();
    assert!(has(&b.inputs(), &id) && !has(&b.outputs(), &id) && !has(&a.inputs(), &id));
    let (callback, rx) = collect();
    let mut input = b.open_input(&id, callback).unwrap();
    input.start().unwrap();
    // Open ports outlive their device type.
    drop((a, b));
    messages().iter().for_each(|m| output.send(m).unwrap());
    expect(&rx);
}

#[test]
fn b5_an_output_reaches_a_virtual_input_exactly() {
    let Some((a, b)) = pair("in") else { return };
    let (callback, rx) = collect();
    let mut input = a.create_virtual_input("Port", callback).unwrap();
    input.start().unwrap();
    let id = input.info().id().clone();
    assert!(has(&b.outputs(), &id) && !has(&b.inputs(), &id));
    let mut output = b.open_output(&id).unwrap();
    messages().iter().for_each(|m| output.send(m).unwrap());
    expect(&rx);
}

#[test]
fn b5_adding_and_removing_a_port_is_announced() {
    let Some((a, b)) = pair("hot") else { return };
    let (tx, changes) = channel();
    let lp = ManualLoop::new();
    b.set_change_notifier(Some(DeviceChangeNotifier::new(
        lp.task_sender(),
        move |_, change| tx.send(change.clone()).unwrap(),
    )));
    let wait_for = |change: DeviceChange| {
        let start = Instant::now();
        // Other tests' ports are announced too.
        while !changes.try_iter().any(|c| c == change) {
            assert!(start.elapsed() < WAIT, "no {change:?}");
            std::thread::sleep(Duration::from_millis(5));
            lp.run_until_idle().unwrap();
        }
    };
    let virtual_input = a.create_virtual_input("Port", collect().0).unwrap();
    let id = virtual_input.info().id().clone();
    wait_for(DeviceChange::Added(id.clone()));
    let mut output = b.open_output(&id).unwrap();
    let clock = MidiMessage::from_bytes(&[0xF8]).unwrap();
    output.send(&clock).unwrap();
    drop(virtual_input);
    wait_for(DeviceChange::Removed(id.clone()));
    assert_eq!(output.send(&clock), Err(DeviceError::Disconnected));
    assert_eq!(b.open_output(&id).err(), Some(DeviceError::NotFound));

    // A program that ends takes its ports with it.
    let port = a.create_virtual_output("Port").unwrap();
    let id = port.info().id().clone();
    wait_for(DeviceChange::Added(id.clone()));
    drop((port, a));
    wait_for(DeviceChange::Removed(id));
}

#[test]
#[ignore = "device-lab"]
fn b5_lab_hardware_loopback_cable() {
    // Connect the MIDI output of the device named by SYRP_LAB_MIDI to its own input.
    let id = DeviceId::new(std::env::var("SYRP_LAB_MIDI").unwrap());
    let midi = AlsaMidiDeviceType::new("Syrp lab").unwrap();
    let (callback, rx) = collect();
    let mut input = midi.open_input(&id, callback).unwrap();
    input.start().unwrap();
    let mut output = midi.open_output(&id).unwrap();
    // System messages are left out: many interfaces use or filter them.
    let sent: Vec<_> = messages()
        .into_iter()
        .filter(|m| m.bytes()[0] <= 0xF0 && m.bytes().len() < 6000)
        .collect();
    sent.iter().for_each(|m| output.send(m).unwrap());
    for message in &sent {
        assert_eq!(rx.recv_timeout(WAIT).unwrap().bytes(), message.bytes());
    }
}

#[test]
#[ignore = "device-lab"]
fn b5_lab_unplug_while_open() {
    // Unplug the device named by SYRP_LAB_MIDI within 30 seconds of the start.
    let id = DeviceId::new(std::env::var("SYRP_LAB_MIDI").unwrap());
    let midi = AlsaMidiDeviceType::new("Syrp lab").unwrap();
    let mut input = midi.open_input(&id, collect().0).unwrap();
    input.start().unwrap();
    let mut output = midi.open_output(&id).unwrap();
    let clock = MidiMessage::from_bytes(&[0xF8]).unwrap();
    let start = Instant::now();
    while output.send(&clock).is_ok() {
        assert!(start.elapsed() < Duration::from_secs(30), "still there");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(output.send(&clock), Err(DeviceError::Disconnected));
    assert_eq!(input.start(), Err(DeviceError::Disconnected));
}

#[test]
#[ignore = "device-lab"]
fn b5_lab_midi2_device() {
    // SYRP_LAB_UMP names an endpoint. If SYRP_LAB_UMP_FROM names one too, what is sent to the
    // first must come out of the second, as with a cable.
    let midi = AlsaMidiDeviceType::new("Syrp lab").unwrap();
    let endpoints = midi.ump_endpoints();
    println!("{endpoints:#?}");
    let id = DeviceId::new(std::env::var("SYRP_LAB_UMP").unwrap());
    let endpoint = endpoints.iter().find(|e| *e.id() == id).unwrap();
    assert!(!endpoint.name().is_empty());
    assert!(!endpoint.details().unwrap().function_blocks().is_empty());
    let mut output = midi.open_ump_output(&id).unwrap();
    let Ok(from) = std::env::var("SYRP_LAB_UMP_FROM") else {
        return;
    };
    let (tx, rx) = channel();
    let callback = Box::new(move |p: &UmpPacket, _| {
        let _ = tx.send(*p);
    });
    let from = DeviceId::new(from);
    let mut input = midi.open_ump_input(&from, callback).unwrap();
    assert!(matches!(
        midi.open_ump_input(&from, Box::new(|_, _| {})),
        Err(AlsaMidiError::UmpOpen { .. })
    ));
    input.start().unwrap();
    let notes: Vec<_> = (0..5000)
        .map(|i| UmpPacket::midi2_note_on(0, 1, (i % 128) as u8, i as u16, 0, 0).unwrap())
        .collect();
    for note in &notes[..300] {
        output.send(note).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), *note);
    }
    // More than the device's buffer holds. Linux (at least 6.8 to 6.12) may send a packet's
    // bytes before it has copied them from the program, so that zeros, two no-ops, go out for a
    // note. Everything else must arrive in order.
    notes.iter().for_each(|p| output.send(p).unwrap());
    let mut lost = 0;
    for note in &notes {
        let got = rx.recv_timeout(WAIT).unwrap();
        if got == UmpPacket::noop() {
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), got);
            lost += 1;
        } else {
            assert_eq!(got, *note);
        }
    }
    println!("{lost} packets were sent as zeros by the kernel");
    assert!(lost < 50);
}
