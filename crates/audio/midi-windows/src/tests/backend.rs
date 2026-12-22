// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: enumeration, outputs and hot-plug against the mock driver, on every OS.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use syrp_device_api::{DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId, MidiDeviceType};
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_midi::MidiMessage;

use crate::WindowsMidiError;
use crate::backend::Backend;
use crate::driver::Direction;
use crate::mock::{Mock, NO_DRIVER, record, wait_until};
use crate::ports::{WinMmPorts, identify};

const DELAYS: [Duration; 4] = [Duration::from_millis(1); 4];

fn backend(mock: &Mock) -> Backend {
    Backend::new(Box::new(WinMmPorts(Arc::new(mock.clone()))), &DELAYS)
}

#[test]
fn b2_ids_come_from_the_interface_path_not_the_index() {
    let ids = |records: &[_]| -> Vec<String> {
        let infos = identify(Direction::Input, records);
        infos.iter().map(|i| i.id().as_str().to_owned()).collect()
    };
    let (a, b) = (record(0, Some("usb#a"), "Keys"), record(1, None, "Synth"));
    assert_eq!(
        ids(&[a.clone(), b.clone()]),
        ["winmm-in:usb#a", "winmm-in:name:Synth"]
    );
    assert_eq!(
        ids(&[b, a.clone()]),
        ["winmm-in:name:Synth", "winmm-in:usb#a"]
    );
    // Two ports of one device share a path.
    assert_eq!(
        ids(&[a.clone(), a.clone()]),
        ["winmm-in:usb#a", "winmm-in:usb#a|2"]
    );
    let out = identify(Direction::Output, &[a]);
    assert_eq!(out[0].id().as_str(), "winmm-out:usb#a");
}

#[test]
fn b2_duplicate_names_are_numbered_in_id_order_syrp_choice() {
    let names = |paths: &[(&str, &str)]| -> Vec<String> {
        let records: Vec<_> = paths.iter().map(|(p, n)| record(0, Some(p), n)).collect();
        let infos = identify(Direction::Input, &records);
        infos.iter().map(|i| i.name().to_owned()).collect()
    };
    assert_eq!(names(&[("a", "Keys"), ("b", "Pads")]), ["Keys", "Pads"]);
    assert_eq!(names(&[("a", "Keys"), ("b", "Keys")]), ["Keys", "Keys (2)"]);
    assert_eq!(names(&[("b", "Keys"), ("a", "Keys")]), ["Keys (2)", "Keys"]);
    // A numbered name is never given out twice, even if a device really has it.
    let clash = names(&[("a", "Keys"), ("b", "Keys"), ("c", "Keys (2)")]);
    assert_eq!(clash, ["Keys", "Keys (2)", "Keys (2) (2)"]);
}

#[test]
fn b2_outputs_send_short_and_long_messages() {
    let mock = Mock::one_each();
    let backend = backend(&mock);
    let mut out = backend.open_output(backend.outputs()[0].id()).unwrap();
    assert_eq!(out.info().name(), "A");
    out.send(&MidiMessage::note_on(1, 60, 100).unwrap())
        .unwrap();
    out.send(&MidiMessage::program_change(2, 5).unwrap())
        .unwrap();
    out.send(&MidiMessage::sysex(&[]).unwrap()).unwrap();
    out.send(&MidiMessage::sysex(&[1, 2]).unwrap()).unwrap();
    let want = [
        vec![0x90, 60, 100, 0],
        vec![0xC1, 5, 0, 0],
        vec![0xF0, 0xF7],
        vec![0xF0, 1, 2, 0xF7],
    ];
    assert_eq!(mock.state().sent, want);
    // Meta events exist only in files.
    let meta = MidiMessage::meta(0x2F, &[]).unwrap();
    assert_eq!(out.send(&meta), Err(DeviceError::UnsupportedSetup));
}

#[test]
fn b2_failures_keep_the_windows_code() {
    let mock = Mock::one_each();
    let backend = backend(&mock);
    let missing = backend.open_output(&DeviceId::new("winmm-out:gone"));
    assert_eq!(missing.err(), Some(DeviceError::NotFound));
    assert_eq!(backend.last_error(), Some(WindowsMidiError::PortNotFound));
    let mut out = backend.open_output(backend.outputs()[0].id()).unwrap();
    mock.state().unplugged = true;
    let clock = MidiMessage::from_bytes(&[0xF8]).unwrap();
    assert_eq!(out.send(&clock), Err(DeviceError::Disconnected));
    assert_eq!(backend.last_error(), Some(NO_DRIVER));
}

#[test]
fn b2_device_changes_are_notified_and_disconnect_open_ports() {
    let mock = Mock::one_each();
    let backend = backend(&mock);
    let main_loop = ManualLoop::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    backend.set_change_notifier(Some(DeviceChangeNotifier::new(
        main_loop.task_sender(),
        move |_, change| log.lock().unwrap().push(change.clone()),
    )));
    let ids = [
        backend.inputs()[0].id().clone(),
        backend.outputs()[0].id().clone(),
    ];
    let mut input = backend
        .open_input(&ids[0], Box::new(|_: &MidiMessage| {}))
        .unwrap();
    let mut out = backend.open_output(&ids[1]).unwrap();
    let wait_for = |n| {
        wait_until("device changes", || {
            main_loop.run_until_idle().unwrap();
            seen.lock().unwrap().len() >= n
        });
    };

    {
        let mut state = mock.state();
        state.outputs.clear();
        state.inputs = vec![record(0, Some("path-b"), "B")];
    }
    mock.signal_change();
    wait_for(3);
    let b = DeviceId::new("winmm-in:path-b");
    let [a_in, a_out] = ids;
    let want = [
        DeviceChange::Removed(a_in),
        DeviceChange::Removed(a_out.clone()),
        DeviceChange::Added(b),
    ];
    assert_eq!(*seen.lock().unwrap(), want);
    let clock = MidiMessage::from_bytes(&[0xF8]).unwrap();
    assert_eq!(out.send(&clock), Err(DeviceError::Disconnected));
    assert_eq!(input.start(), Err(DeviceError::Disconnected));

    // The device comes back: the old handle stays dead, a new one works.
    mock.state().outputs = vec![record(0, Some("path-a"), "A")];
    mock.signal_change();
    wait_for(4);
    assert_eq!(seen.lock().unwrap()[3], DeviceChange::Added(a_out.clone()));
    assert_eq!(out.send(&clock), Err(DeviceError::Disconnected));
    assert!(backend.open_output(&a_out).unwrap().send(&clock).is_ok());
    drop(backend);
    assert!(
        !mock.is_watched(),
        "dropping the device type stops watching"
    );
}
