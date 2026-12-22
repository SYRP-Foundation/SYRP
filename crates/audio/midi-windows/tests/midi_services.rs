// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The real Windows MIDI Services backend, where Windows has it.
#![cfg(windows)]

use std::collections::HashSet;

use syrp_device_api::{DeviceError, DeviceId, MidiDeviceType};
use syrp_error::Diagnostic;
use syrp_midi_windows::{MidiServicesDeviceType, WindowsMidiError};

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
    let midi = MidiServicesDeviceType::new();
    if let Err(e) = midi.availability() {
        println!("skipped: {e}");
        return;
    }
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
