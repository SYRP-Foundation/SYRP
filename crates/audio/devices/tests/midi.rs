// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: MIDI inputs, their callbacks and the default output.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use syrp_device_api::fake::FakeMidiDeviceType;
use syrp_device_api::{
    DeviceChangeNotifier, DeviceError, DeviceId, DeviceInfo, MidiDeviceType, MidiInput,
    MidiInputCallback, MidiOutput,
};
use syrp_devices::AudioDeviceManager;
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_midi::{MidiData, MidiMessage};

/// A fake backend the test keeps a hand on.
#[derive(Clone)]
struct Backend(Arc<FakeMidiDeviceType>);

impl MidiDeviceType for Backend {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn inputs(&self) -> Vec<DeviceInfo> {
        self.0.inputs()
    }
    fn outputs(&self) -> Vec<DeviceInfo> {
        self.0.outputs()
    }
    fn open_input(
        &self,
        id: &DeviceId,
        callback: Box<dyn MidiInputCallback>,
    ) -> Result<Box<dyn MidiInput>, DeviceError> {
        self.0.open_input(id, callback)
    }
    fn open_output(&self, id: &DeviceId) -> Result<Box<dyn MidiOutput>, DeviceError> {
        self.0.open_output(id)
    }
    fn set_change_notifier(&self, notifier: Option<DeviceChangeNotifier>) {
        self.0.set_change_notifier(notifier);
    }
}

fn backend(inputs: &[&str], outputs: &[&str]) -> Backend {
    Backend(Arc::new(FakeMidiDeviceType::new(inputs, outputs)))
}

fn manager(lp: &ManualLoop, backends: &[&Backend]) -> AudioDeviceManager {
    lp.with_token(|mt| {
        let mut manager = AudioDeviceManager::new(mt, lp.task_sender());
        for &backend in backends {
            manager.add_midi_device_type(mt, Box::new(backend.clone()));
        }
        manager
    })
}

fn input(name: &str) -> DeviceId {
    DeviceId::new(format!("fake-in:{name}"))
}

fn output(name: &str) -> DeviceId {
    DeviceId::new(format!("fake-out:{name}"))
}

fn note(number: u8) -> MidiMessage {
    MidiMessage::note_on(1, number, 100).unwrap()
}

/// A callback that logs the note numbers it gets.
fn listener() -> (Box<dyn MidiInputCallback>, impl Fn() -> Vec<u8>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&log);
    let callback = move |m: &MidiMessage| log.lock().unwrap().push(m.note_number().unwrap());
    let take = move || std::mem::take(&mut *heard.lock().unwrap());
    (Box::new(callback), take)
}

#[test]
fn b3_callbacks_hear_the_enabled_inputs_they_asked_for() {
    let lp = ManualLoop::new();
    // The inputs are spread over two backends.
    let (first, second) = (backend(&["A"], &[]), backend(&["B", "C"], &[]));
    let mut manager = manager(&lp, &[&first, &second]);
    let (all, heard_by_all) = listener();
    let (only_b, heard_by_b) = listener();
    let deliver = || {
        first.0.deliver(&input("A"), &note(1));
        second.0.deliver(&input("B"), &note(2));
        second.0.deliver(&input("C"), &note(3));
    };
    lp.with_token(|mt| {
        let all = manager.add_midi_input_device_callback(mt, None, all);
        manager.add_midi_input_device_callback(mt, Some(&input("B")), only_b);
        deliver();
        assert_eq!((heard_by_all(), heard_by_b()), (vec![], vec![]));

        for name in ["A", "B"] {
            manager
                .set_midi_input_device_enabled(mt, &input(name), true)
                .unwrap();
            manager
                .set_midi_input_device_enabled(mt, &input(name), true)
                .unwrap(); // no change
        }
        assert!(manager.is_midi_input_device_enabled(mt, &input("A")));
        assert!(!manager.is_midi_input_device_enabled(mt, &input("C")));
        deliver();
        assert_eq!((heard_by_all(), heard_by_b()), (vec![1, 2], vec![2]));

        manager
            .set_midi_input_device_enabled(mt, &input("B"), false)
            .unwrap();
        deliver();
        assert_eq!((heard_by_all(), heard_by_b()), (vec![1], vec![]));

        // It stayed registered.
        manager
            .set_midi_input_device_enabled(mt, &input("B"), true)
            .unwrap();
        assert!(manager.remove_midi_input_device_callback(mt, all).is_some());
        assert!(manager.remove_midi_input_device_callback(mt, all).is_none());
        deliver();
        assert_eq!((heard_by_all(), heard_by_b()), (vec![], vec![2]));
    });
}

#[test]
fn b3_enabled_inputs_reopen_after_a_replug() {
    let lp = ManualLoop::new();
    let backend = backend(&["A"], &[]);
    let mut manager = manager(&lp, &[&backend]);
    let (callback, heard) = listener();
    let changes = Rc::new(Cell::new(0));
    let count = Rc::clone(&changes);
    let _subscription = lp.with_token(|mt| {
        manager.add_midi_input_device_callback(mt, None, callback);
        manager
            .set_midi_input_device_enabled(mt, &input("A"), true)
            .unwrap();
        manager.add_change_listener(mt, move |_| count.set(count.get() + 1))
    });
    lp.run_until_idle().unwrap();
    changes.set(0);

    backend.0.remove_port(&input("A"));
    lp.run_until_idle().unwrap();
    assert_eq!(changes.get(), 1);
    lp.with_token(|mt| assert!(!manager.is_midi_input_device_enabled(mt, &input("A"))));

    backend.0.add_input("A");
    lp.run_until_idle().unwrap();
    assert_eq!(changes.get(), 2);
    lp.with_token(|mt| assert!(manager.is_midi_input_device_enabled(mt, &input("A"))));
    assert_eq!(backend.0.deliver(&input("A"), &note(5)), 1);
    assert_eq!(heard(), [5]);

    // Disabled while unplugged: stays closed.
    backend.0.remove_port(&input("A"));
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| {
        manager
            .set_midi_input_device_enabled(mt, &input("A"), false)
            .unwrap();
    });
    backend.0.add_input("A");
    lp.run_until_idle().unwrap();
    assert_eq!(backend.0.deliver(&input("A"), &note(5)), 0);
}

#[test]
fn b3_wanted_ports_open_when_they_appear_syrp_choice() {
    let lp = ManualLoop::new();
    let first = backend(&[], &[]);
    let mut manager = manager(&lp, &[&first]);
    lp.with_token(|mt| {
        for id in [input("Late"), input("Second")] {
            let result = manager.set_midi_input_device_enabled(mt, &id, true);
            assert_eq!(result, Err(DeviceError::NotFound));
            assert!(!manager.is_midi_input_device_enabled(mt, &id));
        }
        let result = manager.set_default_midi_output_device(mt, Some(&output("Synth")));
        assert_eq!(result, Err(DeviceError::NotFound));
        assert_eq!(manager.default_midi_output_id(mt), Some(output("Synth")));
        assert!(manager.default_midi_output(mt).is_none());
    });
    first.0.add_input("Late");
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| {
        assert!(manager.is_midi_input_device_enabled(mt, &input("Late")));
        // A backend added later brings its ports with it.
        let second = backend(&["Second"], &["Synth"]);
        manager.add_midi_device_type(mt, Box::new(second));
        assert!(manager.is_midi_input_device_enabled(mt, &input("Second")));
        assert!(manager.default_midi_output(mt).is_some());
    });
}

#[test]
fn b3_the_default_output_sends_and_can_be_changed() {
    let lp = ManualLoop::new();
    let backend = backend(&[], &["A", "B"]);
    let mut manager = manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        assert!(manager.default_midi_output(mt).is_none());
        for name in ["A", "B"] {
            manager
                .set_default_midi_output_device(mt, Some(&output(name)))
                .unwrap();
            let mut port = manager.default_midi_output(mt).unwrap();
            assert_eq!(port.info().name(), name);
            port.send(&note(7)).unwrap();
        }
        assert_eq!(backend.0.sent(&output("A")), [note(7)]);
        assert_eq!(backend.0.sent(&output("B")), [note(7)]);
        manager.set_default_midi_output_device(mt, None).unwrap();
        assert!(manager.default_midi_output(mt).is_none());
        assert_eq!(manager.default_midi_output_id(mt), None);

        manager
            .set_default_midi_output_device(mt, Some(&output("A")))
            .unwrap();
    });
    backend.0.remove_port(&output("A"));
    lp.run_until_idle().unwrap();
    lp.with_token(|mt| {
        assert!(manager.default_midi_output(mt).is_none());
        assert_eq!(manager.default_midi_output_id(mt), Some(output("A")));
    });
}

#[test]
fn b3_removing_a_callback_waits_for_the_midi_thread() {
    let lp = ManualLoop::new();
    let backend = backend(&["A"], &[]);
    let mut manager = manager(&lp, &[&backend]);
    let (entered, running) = mpsc::channel();
    let finished = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&finished);
    let slow = move |_: &MidiMessage| {
        entered.send(()).unwrap();
        thread::sleep(Duration::from_millis(50));
        done.store(true, Ordering::SeqCst);
    };
    let id = lp.with_token(|mt| {
        manager
            .set_midi_input_device_enabled(mt, &input("A"), true)
            .unwrap();
        manager.add_midi_input_device_callback(mt, None, Box::new(slow))
    });
    let midi = Arc::clone(&backend.0);
    let midi = thread::spawn(move || midi.deliver(&input("A"), &note(1)));
    running.recv().unwrap();
    lp.with_token(|mt| assert!(manager.remove_midi_input_device_callback(mt, id).is_some()));
    assert!(finished.load(Ordering::SeqCst));
    assert_eq!(midi.join().unwrap(), 1);
}

#[test]
fn b3_dropping_the_manager_closes_the_ports() {
    let lp = ManualLoop::new();
    let backend = backend(&["A"], &[]);
    let mut manager = manager(&lp, &[&backend]);
    lp.with_token(|mt| {
        manager
            .set_midi_input_device_enabled(mt, &input("A"), true)
            .unwrap()
    });
    assert_eq!(backend.0.deliver(&input("A"), &note(1)), 1);
    drop(manager);
    assert_eq!(backend.0.deliver(&input("A"), &note(1)), 0);
    lp.run_until_idle().unwrap();
    backend.0.add_input("B");
    assert_eq!(lp.run_until_idle(), Ok(0)); // it no longer listens
}
