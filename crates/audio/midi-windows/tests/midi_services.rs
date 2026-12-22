// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The real Windows MIDI Services backend, where Windows has it.
#![cfg(windows)]

use std::collections::HashSet;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use syrp_device_api::{DeviceError, DeviceId, MidiDeviceType};
use syrp_error::Diagnostic;
use syrp_midi::{BytesToUmp, MidiData, MidiMessage, SysExStatus, UmpPacket};
use syrp_midi_windows::{
    MidiServicesDeviceType, UmpEndpointDetails, UmpFunctionBlock, UmpInputCallback, UmpProtocol,
    WindowsMidiError,
};

#[test]
fn b3_without_the_service_there_are_no_ports_and_a_coded_error() {
    let midi = MidiServicesDeviceType::new();
    let Err(e) = midi.availability() else {
        println!("skipped: this machine has Windows MIDI Services");
        return;
    };
    println!("{e}");
    assert_eq!(e.code().as_str(), "SYRP-DEVICE-0807");
    assert!(!midi.is_available());
    assert!(midi.inputs().is_empty() && midi.outputs().is_empty());
    let opened = midi.open_output(&DeviceId::new("wms-out:x|0"));
    assert_eq!(opened.err(), Some(DeviceError::NotFound));
    assert_eq!(
        midi.last_error(),
        Some(WindowsMidiError::ServicesUnavailable)
    );
}

#[test]
fn b3_enumeration_gives_unique_stable_ids() {
    let Some(midi) = services() else { return };
    for list in [
        MidiServicesDeviceType::inputs,
        MidiServicesDeviceType::outputs,
    ] {
        let ports = list(&midi);
        println!("{ports:?}");
        assert_eq!(ports, list(&midi));
        let ids: HashSet<_> = ports.iter().map(|p| p.id()).collect();
        assert_eq!(ids.len(), ports.len());
    }
    let missing = midi.open_output(&DeviceId::new("wms-out:x|0"));
    assert_eq!(missing.err(), Some(DeviceError::NotFound));
    assert_eq!(midi.last_error(), Some(WindowsMidiError::PortNotFound));
}

const WAIT: Duration = Duration::from_secs(5);

/// The device type, or `None` with a message if this machine has no Windows MIDI Services.
fn services() -> Option<MidiServicesDeviceType> {
    let midi = MidiServicesDeviceType::new();
    match midi.availability() {
        Ok(()) => Some(midi),
        Err(e) => {
            println!("skipped: {e}");
            None
        }
    }
}

/// Polls until `find` finds something, as Windows announces new endpoints a little later.
fn eventually<T>(what: &str, mut find: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + WAIT;
    loop {
        if let Some(found) = find() {
            return found;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn packets() -> (Receiver<(UmpPacket, f64)>, Box<UmpInputCallback>) {
    let (tx, rx) = channel();
    let callback = move |packet: &UmpPacket, seconds: f64| {
        let _ = tx.send((*packet, seconds));
    };
    (rx, Box::new(callback))
}

/// MIDI 1.0 and 2.0 packets of one, two and four words.
fn round_trip_packets() -> Vec<UmpPacket> {
    let mut packets = vec![
        UmpPacket::midi1_channel_voice(0, 0x90, 60, 100).unwrap(),
        UmpPacket::midi1_channel_voice(15, 0xE3, 1, 127).unwrap(),
        UmpPacket::system(3, 0xF8, 0, 0).unwrap(),
        UmpPacket::midi2_note_on(0, 1, 60, 0xFFFF, 0, 0).unwrap(),
        UmpPacket::midi2_note_off(9, 16, 60, 0x1234, 0, 0).unwrap(),
        UmpPacket::sysex8(0, SysExStatus::Complete, 0, &[0x80, 0xFF, 0]).unwrap(),
    ];
    let mut encoder = BytesToUmp::new(2).unwrap();
    encoder.feed(MidiMessage::sysex(&[7; 50]).unwrap().bytes(), |p| {
        packets.push(p)
    });
    packets
}

#[test]
fn b5_the_loopback_endpoints_return_every_packet_unchanged() {
    let Some(midi) = services() else { return };
    // The service always has this pair: what is sent to one comes in on the other.
    let id = |side| {
        let class = "e7cce071-3c03-423f-88d3-f1045d02552b";
        DeviceId::new(format!(
            r"wms-ump:\\?\swd#midisrv#midiu_diag_loopback_{side}#{{{class}}}"
        ))
    };
    let (rx, callback) = packets();
    let mut input = midi.open_ump_input(&id('b'), callback).unwrap();
    let mut output = midi.open_ump_output(&id('a')).unwrap();
    input.start().unwrap();
    let mut last = 0.0;
    for packet in round_trip_packets() {
        output.send(&packet).unwrap();
        let (back, seconds) = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(back, packet);
        assert!(seconds >= last);
        last = seconds;
    }
}

#[test]
fn b5_a_virtual_endpoint_exchanges_midi2_packets_with_its_other_side() {
    let Some(midi) = services() else { return };
    let details = UmpEndpointDetails::new()
        .with_product_instance_id("syrp-test-ump")
        .with_function_block(UmpFunctionBlock::new("Main", 0, 1));
    let (at_device, callback) = packets();
    let made = midi.create_virtual_ump_endpoint("Syrp test", &details, callback);
    let mut device = match made {
        Err(WindowsMidiError::VirtualUnsupported) => {
            println!("skipped: virtual devices are switched off");
            return;
        }
        made => made.unwrap(),
    };
    let id = device.info().id().clone();
    let listed = || midi.ump_endpoints().into_iter().find(|e| *e.id() == id);
    eventually("the endpoint to be listed", listed);

    let (at_client, callback) = packets();
    let mut input = midi.open_ump_input(&id, callback).unwrap();
    let mut output = midi.open_ump_output(&id).unwrap();
    input.start().unwrap();
    let note = UmpPacket::midi2_note_on(0, 1, 60, 0xC000, 0, 0).unwrap();
    // Discovery messages may come in as well.
    let arrives = |rx: &Receiver<(UmpPacket, f64)>| {
        eventually("the note", || rx.try_iter().find(|(p, _)| *p == note));
    };
    output.send(&note).unwrap();
    arrives(&at_device);
    device.send(&note).unwrap();
    arrives(&at_client);

    drop((input, output, device));
    eventually("the endpoint to go", || listed().is_none().then_some(()));
}

#[test]
fn b5_a_virtual_output_reaches_an_input_opened_on_it() {
    let Some(midi) = services() else { return };
    let mut output = match midi.create_virtual_output("Syrp test out") {
        Err(WindowsMidiError::VirtualUnsupported) => {
            println!("skipped: virtual devices are switched off");
            return;
        }
        made => made.unwrap(),
    };
    let id = output.info().id().clone();
    eventually("the port to be listed", || {
        midi.inputs().into_iter().find(|p| *p.id() == id)
    });
    let (tx, rx) = channel();
    let callback = Box::new(move |m: &MidiMessage| {
        let _ = tx.send(m.clone());
    });
    let mut input = midi.open_input(&id, callback).unwrap();
    input.start().unwrap();
    let long: Vec<u8> = (0..1000).map(|i| (i % 128) as u8).collect();
    for message in [
        MidiMessage::note_on(1, 60, 100).unwrap(),
        MidiMessage::sysex(&long).unwrap(),
        MidiMessage::note_off(1, 60, 0).unwrap(),
    ] {
        output.send(&message).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap().bytes(), message.bytes());
    }
}

/// Needs a MIDI 2.0 device. Check what is printed against its manual.
#[test]
#[ignore = "device-lab"]
fn b5_a_midi2_device_describes_itself() {
    let midi = services().expect("Windows MIDI Services");
    let endpoints = midi.ump_endpoints();
    let device = endpoints.iter().find(|e| {
        let details = e.details();
        e.protocol() == UmpProtocol::Midi2
            && details.is_some_and(|d| !d.function_blocks().is_empty())
    });
    let device = device.expect("a MIDI 2.0 device with function blocks");
    println!("{device:#?}");
    let mut output = midi.open_ump_output(device.id()).unwrap();
    let note = UmpPacket::midi2_note_on(0, 1, 60, 0xC000, 0, 0).unwrap();
    output.send(&note).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let off = UmpPacket::midi2_note_off(0, 1, 60, 0, 0, 0).unwrap();
    output.send(&off).unwrap();
}

/// Unplug the first endpoint's device when asked.
#[test]
#[ignore = "device-lab"]
fn b5_unplugging_disconnects_an_open_ump_output() {
    let midi = services().expect("Windows MIDI Services");
    let endpoint = midi.ump_endpoints().remove(0);
    let mut output = midi.open_ump_output(endpoint.id()).unwrap();
    println!("unplug {} within 30 seconds", endpoint.name());
    for _ in 0..300 {
        if output.send(&UmpPacket::noop()) == Err(WindowsMidiError::PortRemoved) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("still connected");
}
