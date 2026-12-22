// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The real WinMM backend. CI machines may have no MIDI ports, so only enumeration is certain.
#![cfg(windows)]

use std::collections::HashSet;
use std::sync::mpsc::channel;
use std::time::Duration;

use syrp_device_api::{DeviceChangeNotifier, DeviceError, DeviceId, MidiDeviceType};
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_midi::{MidiData, MidiMessage};
use syrp_midi_windows::{WinMmDeviceType, WindowsMidiError};

#[test]
fn b2_enumeration_gives_unique_stable_ids_and_names() {
    let midi = WinMmDeviceType::new();
    for list in [WinMmDeviceType::inputs, WinMmDeviceType::outputs] {
        let ports = list(&midi);
        println!("{ports:?}");
        assert_eq!(ports, list(&midi));
        let ids: HashSet<_> = ports.iter().map(|p| p.id()).collect();
        let names: HashSet<_> = ports.iter().map(|p| p.name()).collect();
        assert_eq!((ids.len(), names.len()), (ports.len(), ports.len()));
    }
}

#[test]
fn b2_an_output_opens_and_sends_if_there_is_one() {
    let midi = WinMmDeviceType::new();
    let Some(port) = midi.outputs().into_iter().next() else {
        println!("skipped: this machine has no WinMM output");
        return;
    };
    let mut out = midi
        .open_output(port.id())
        .unwrap_or_else(|e| panic!("{}: {e}: {:?}", port.name(), midi.last_error()));
    for message in [
        MidiMessage::note_on(1, 60, 1).unwrap(),
        MidiMessage::note_off(1, 60, 0).unwrap(),
        // The universal "GM system on" message.
        MidiMessage::sysex(&[0x7E, 0x7F, 0x09, 0x01]).unwrap(),
    ] {
        let sent = out.send(&message);
        assert_eq!(
            sent,
            Ok(()),
            "{:?}: {:?}",
            message.bytes(),
            midi.last_error()
        );
    }
}

#[test]
fn b2_watching_starts_and_stops() {
    let midi = WinMmDeviceType::new();
    let main_loop = ManualLoop::new();
    midi.set_change_notifier(Some(DeviceChangeNotifier::new(
        main_loop.task_sender(),
        |_, _| {},
    )));
    assert_eq!(
        midi.last_error(),
        None,
        "registering for notifications succeeded"
    );
    midi.set_change_notifier(None);
    let missing = midi.open_input(
        &DeviceId::new("no such port"),
        Box::new(|_: &MidiMessage| {}),
    );
    assert_eq!(missing.err(), Some(DeviceError::NotFound));
    assert_eq!(midi.last_error(), Some(WindowsMidiError::PortNotFound));
}

/// Needs a cable from the first output to the first input.
#[test]
#[ignore = "device-lab"]
fn b5_hardware_loopback_returns_what_was_sent() {
    let midi = WinMmDeviceType::new();
    let (tx, rx) = channel();
    let callback = Box::new(move |m: &MidiMessage| {
        let _ = tx.send(m.clone());
    });
    let mut input = midi.open_input(midi.inputs()[0].id(), callback).unwrap();
    let mut out = midi.open_output(midi.outputs()[0].id()).unwrap();
    input.start().unwrap();
    let long: Vec<u8> = (0..10_000).map(|i| (i % 128) as u8).collect();
    let mut last = 0.0;
    for message in [
        MidiMessage::note_on(1, 60, 100).unwrap(),
        MidiMessage::program_change(16, 5).unwrap(),
        MidiMessage::sysex(&long).unwrap(),
        MidiMessage::note_off(1, 60, 0).unwrap(),
    ] {
        out.send(&message).unwrap();
        let back = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(back.bytes(), message.bytes());
        assert!(back.timestamp() >= last);
        last = back.timestamp();
    }
}

/// Unplug the first output's device when asked.
#[test]
#[ignore = "device-lab"]
fn b5_unplugging_disconnects_an_open_output() {
    let midi = WinMmDeviceType::new();
    let port = midi.outputs()[0].clone();
    let mut out = midi.open_output(port.id()).unwrap();
    println!("unplug {} within 30 seconds", port.name());
    let clock = MidiMessage::from_bytes(&[0xF8]).unwrap();
    for _ in 0..300 {
        if out.send(&clock) == Err(DeviceError::Disconnected) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("still connected");
}
