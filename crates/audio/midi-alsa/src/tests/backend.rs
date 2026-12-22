// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2 and B3: ids, the port list, and the backend over a mock sequencer.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use syrp_device_api::{
    DeviceChange, DeviceChangeNotifier, DeviceError, DeviceId, MidiInput, MidiInputCallback,
    MidiOutput,
};
use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_midi::{MidiData, MidiMessage};

use super::{Event, KEYS, OTHER, control, events, own, sysex};
use crate::backend::{self, Backend, Seq};
use crate::event::{Addr, Received, SeqEvent, kind};
use crate::ports::{Direction, PortDesc, caps, device_id, display_name};

#[test]
fn b2_device_ids_come_from_names_syrp_choice() {
    assert_eq!(
        device_id("Keys", "MIDI 1", 1).as_str(),
        "alsa-seq:Keys/MIDI 1"
    );
    assert_eq!(
        device_id("Keys", "MIDI 1", 2).as_str(),
        "alsa-seq:Keys/MIDI 1#2"
    );
    assert_eq!(
        device_id("a/b", "c#2%", 1).as_str(),
        "alsa-seq:a%2Fb/c%232%25"
    );
    assert_eq!(display_name("Keys", "Keys MIDI 1"), "Keys MIDI 1");
    assert_eq!(display_name("App", "Out"), "App: Out");
    assert_eq!(display_name("App", ""), "App");
}

/// What the mock sequencer has done and will do.
#[derive(Default)]
struct World {
    ports: Vec<PortDesc>,
    next_port: u8,
    /// This client's ports: number, capabilities, connected device.
    own: Vec<(u8, u32, Option<Addr>)>,
    incoming: VecDeque<Result<Received, i32>>,
    sent: Vec<(u8, Event)>,
    /// Errors for the next sends.
    refuse: VecDeque<i32>,
    subscribers: usize,
}

#[derive(Clone, Default)]
struct Mock(Arc<Mutex<World>>);

impl Mock {
    fn with<R>(&self, f: impl FnOnce(&mut World) -> R) -> R {
        f(&mut self.0.lock().unwrap())
    }

    fn connect(&self, port: u8, to: Addr) -> Result<(), i32> {
        self.with(|w| {
            let own = w.own.iter_mut().find(|p| p.0 == port).ok_or(-2)?;
            own.2 = Some(to);
            Ok(())
        })
    }
}

impl Seq for Mock {
    fn ports(&mut self) -> Result<Vec<PortDesc>, i32> {
        Ok(self.with(|w| w.ports.clone()))
    }
    fn create_port(&mut self, _name: &str, caps: u32) -> Result<u8, i32> {
        self.with(|w| {
            w.own.push((w.next_port, caps, None));
            w.next_port += 1;
            Ok(w.next_port - 1)
        })
    }
    fn delete_port(&mut self, port: u8) {
        self.with(|w| w.own.retain(|p| p.0 != port));
    }
    fn connect_from(&mut self, port: u8, from: Addr) -> Result<(), i32> {
        self.connect(port, from)
    }
    fn connect_to(&mut self, port: u8, to: Addr) -> Result<(), i32> {
        self.connect(port, to)
    }
    fn read(&mut self) -> Result<Option<Received>, i32> {
        self.with(|w| w.incoming.pop_front()).transpose()
    }
    fn send(&mut self, port: u8, event: &SeqEvent<&[u8]>) -> Result<(), i32> {
        self.with(|w| match w.refuse.pop_front() {
            Some(errno) => Err(errno),
            None => {
                w.sent.push((port, own(event)));
                Ok(())
            }
        })
    }
    fn subscribers(&mut self, _port: u8) -> usize {
        self.with(|w| w.subscribers)
    }
}

fn port(addr: Addr, client: &str, name: &str, caps: u32) -> PortDesc {
    PortDesc {
        addr,
        client_name: client.into(),
        port_name: name.into(),
        caps,
    }
}

const IN: u32 = caps::READ | caps::SUBS_READ;
const OUT: u32 = caps::WRITE | caps::SUBS_WRITE;

/// A backend whose sequencer has a two-way port `Keys/A`, with the announce port at 0.
fn setup() -> (Mock, Arc<Backend<Mock>>) {
    let mock = Mock::default();
    mock.with(|w| w.ports.push(port(KEYS, "Keys", "A", IN | OUT)));
    let backend = Backend::new(mock.clone(), "Test".into()).unwrap();
    (mock, Arc::new(backend))
}

/// Received bytes and times.
type Messages = Receiver<(Vec<u8>, f64)>;

fn collect() -> (Box<dyn MidiInputCallback>, Messages) {
    let (tx, rx) = channel();
    let callback = move |m: &MidiMessage| {
        let _ = tx.send((m.bytes().to_vec(), m.timestamp()));
    };
    (Box::new(callback), rx)
}

fn open_input(b: &Arc<Backend<Mock>>, id: &str) -> (Box<dyn MidiInput>, Messages) {
    let (callback, rx) = collect();
    let input = backend::open_input(b, (), &DeviceId::new(id), callback).unwrap();
    (input, rx)
}

fn open_output(b: &Arc<Backend<Mock>>, id: &str) -> Result<Box<dyn MidiOutput>, DeviceError> {
    backend::open_output(b, (), &DeviceId::new(id))
}

fn arrives(mock: &Mock, port: u8, event: Event) {
    let source = KEYS;
    mock.with(|w| {
        w.incoming.push_back(Ok(Received {
            source,
            port,
            event,
        }))
    });
}

fn announce(mock: &Mock, kind: u8, addr: Addr) {
    let mut event = control(kind, addr.client, 0, 0);
    event.data[1] = addr.port;
    arrives(mock, 0, event);
}

fn ids(b: &Backend<Mock>, direction: Direction) -> Vec<String> {
    let list = b.devices(direction);
    list.iter().map(|d| d.id().to_string()).collect()
}

#[test]
fn b2_lists_only_ports_other_programs_may_use() {
    let (mock, backend) = setup();
    let at = |port| Addr { client: 30, port };
    mock.with(|w| {
        w.ports.extend([
            port(at(0), "X", "in", IN),
            port(at(1), "X", "out", OUT),
            port(at(2), "X", "no subscriptions", caps::READ | caps::WRITE),
            port(at(3), "X", "private", IN | caps::NO_EXPORT),
            port(at(4), "X", "off", IN | caps::INACTIVE),
            port(at(5), "X", "all groups", IN | caps::UMP_ENDPOINT),
        ]);
    });
    assert_eq!(
        ids(&backend, Direction::Input),
        ["alsa-seq:Keys/A", "alsa-seq:X/in"]
    );
    assert_eq!(
        ids(&backend, Direction::Output),
        ["alsa-seq:Keys/A", "alsa-seq:X/out"]
    );
}

#[test]
fn b2_ids_survive_renumbering_and_twins_keep_theirs() {
    let (mock, backend) = setup();
    mock.with(|w| w.ports.push(port(OTHER, "Keys", "A", IN)));
    let twins = ["alsa-seq:Keys/A", "alsa-seq:Keys/A#2"];
    assert_eq!(ids(&backend, Direction::Input), twins);
    // The first goes: the second keeps its id, and the first gets its own back.
    mock.with(|w| w.ports.remove(0));
    assert_eq!(ids(&backend, Direction::Input), twins[1..]);
    let renumbered = Addr {
        client: 40,
        port: 1,
    };
    mock.with(|w| w.ports.push(port(renumbered, "Keys", "A", IN)));
    assert_eq!(ids(&backend, Direction::Input), [twins[1], twins[0]]);
}

#[test]
fn b2_an_input_delivers_only_between_start_and_stop() {
    let (mock, backend) = setup();
    let (mut input, rx) = open_input(&backend, "alsa-seq:Keys/A");
    assert_eq!(input.info().name(), "Keys: A");
    assert_eq!(
        mock.with(|w| w.own[1]),
        (1, caps::WRITE | caps::NO_EXPORT, Some(KEYS))
    );
    let play = |note| {
        arrives(&mock, 1, events(&[0x90, note, 1]).unwrap().remove(0));
        assert_eq!(backend.pump(|| 2.5), Ok(1));
    };
    play(1);
    input.start().unwrap();
    play(2);
    input.stop();
    play(3);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [(vec![0x90, 2, 1], 2.5)]);
    drop(input);
    assert_eq!(mock.with(|w| w.own.len()), 1);
    play(4);
}

#[test]
fn b2_a_panicking_callback_stops_only_its_input() {
    let (mock, backend) = setup();
    let id = DeviceId::new("alsa-seq:Keys/A");
    let bad = Box::new(|_: &MidiMessage| panic!("callback bug"));
    let mut bad = backend::open_input(&backend, (), &id, bad).unwrap();
    let (mut good, rx) = open_input(&backend, id.as_str());
    bad.start().unwrap();
    good.start().unwrap();
    for port in [1, 2, 1, 2] {
        arrives(&mock, port, events(&[0xF8]).unwrap().remove(0));
    }
    assert_eq!(backend.pump(|| 0.0), Ok(4));
    assert_eq!(rx.try_iter().count(), 2);
}

#[test]
fn b2_an_input_may_be_dropped_in_its_own_callback() {
    let (mock, backend) = setup();
    let slot: Arc<Mutex<Option<Box<dyn MidiInput>>>> = Arc::default();
    let inside = Arc::clone(&slot);
    let callback = Box::new(move |_: &MidiMessage| drop(inside.lock().unwrap().take()));
    let id = DeviceId::new("alsa-seq:Keys/A");
    let mut input = backend::open_input(&backend, (), &id, callback).unwrap();
    input.start().unwrap();
    *slot.lock().unwrap() = Some(input);
    arrives(&mock, 1, events(&[0xF8]).unwrap().remove(0));
    assert_eq!(backend.pump(|| 0.0), Ok(1));
    assert!(slot.lock().unwrap().is_none());
    assert_eq!(mock.with(|w| w.own.len()), 1);
}

#[test]
fn b2_a_removed_device_disconnects_its_open_ports() {
    let (mock, backend) = setup();
    let (mut input, _rx) = open_input(&backend, "alsa-seq:Keys/A");
    let mut output = open_output(&backend, "alsa-seq:Keys/A").unwrap();
    let clock = MidiMessage::from_bytes(&[0xF8]).unwrap();
    output.send(&clock).unwrap();
    assert_eq!(mock.with(|w| w.sent.remove(0).0), 2);

    mock.with(|w| w.ports.clear());
    announce(&mock, kind::PORT_EXIT, KEYS);
    backend.pump(|| 0.0).unwrap();
    assert_eq!(output.send(&clock), Err(DeviceError::Disconnected));
    assert_eq!(input.start(), Err(DeviceError::Disconnected));
    assert_eq!(
        open_output(&backend, "alsa-seq:Keys/A").err(),
        Some(DeviceError::NotFound)
    );
}

#[test]
fn b2_announcements_reach_the_notifier_as_added_and_removed() {
    let (mock, backend) = setup();
    let (lp, (tx, rx)) = (ManualLoop::new(), channel());
    let notifier = DeviceChangeNotifier::new(lp.task_sender(), move |_, change| {
        let _ = tx.send(change.clone());
    });
    backend.set_notifier(Some(notifier));
    let changes = || {
        backend.pump(|| 0.0).unwrap();
        lp.run_until_idle().unwrap();
        rx.try_iter().collect::<Vec<_>>()
    };
    let added = |id: &str| DeviceChange::Added(DeviceId::new(id));
    let removed = |id: &str| DeviceChange::Removed(DeviceId::new(id));

    mock.with(|w| w.ports.push(port(OTHER, "New", "B", OUT)));
    announce(&mock, kind::PORT_START, OTHER);
    assert_eq!(changes(), [added("alsa-seq:New/B")]);
    // A new name is a new device.
    mock.with(|w| w.ports[1].port_name = "C".into());
    announce(&mock, kind::PORT_CHANGE, OTHER);
    assert_eq!(
        changes(),
        [removed("alsa-seq:New/B"), added("alsa-seq:New/C")]
    );
    mock.with(|w| w.ports.truncate(1));
    announce(&mock, kind::CLIENT_EXIT, OTHER);
    assert_eq!(changes(), [removed("alsa-seq:New/C")]);
    // Listing the devices first does not hide a change from the notifier.
    mock.with(|w| w.ports.clear());
    assert_eq!(ids(&backend, Direction::Input), [""; 0]);
    assert_eq!(changes(), [removed("alsa-seq:Keys/A")]);
    backend.set_notifier(None);
}

#[test]
fn b2_lost_events_reset_sysex_and_refresh_the_list() {
    let (mock, backend) = setup();
    let (mut input, rx) = open_input(&backend, "alsa-seq:Keys/A");
    input.start().unwrap();
    arrives(&mock, 1, sysex(&[0xF0, 1]));
    mock.with(|w| {
        w.incoming.push_back(Err(-28));
        w.ports.clear();
    });
    arrives(&mock, 1, sysex(&[2, 0xF7]));
    assert_eq!(backend.pump(|| 0.0), Ok(3));
    assert_eq!(rx.try_iter().count(), 0);
    assert_eq!(input.start(), Err(DeviceError::Disconnected));
    // Any other error ends reception.
    mock.with(|w| w.incoming.push_back(Err(-19)));
    assert_eq!(backend.pump(|| 0.0), Err(-19));
}

#[test]
fn b2_sends_wait_for_a_full_receiver_unless_others_would_get_repeats() {
    let (mock, backend) = setup();
    let mut output = open_output(&backend, "alsa-seq:Keys/A").unwrap();
    let message = MidiMessage::sysex(&[1; 600]).unwrap();
    mock.with(|w| {
        w.subscribers = 1;
        w.refuse.extend([-11, -12]);
    });
    output.send(&message).unwrap();
    let sent: Vec<u8> = mock.with(|w| w.sent.drain(..).flat_map(|(_, e)| e.ext).collect());
    assert_eq!(sent, message.bytes());
    mock.with(|w| {
        w.subscribers = 2;
        w.refuse.push_back(-11);
    });
    assert_eq!(output.send(&message), Err(DeviceError::NotOpen));
    mock.with(|w| w.refuse.push_back(-19));
    assert_eq!(output.send(&message), Err(DeviceError::Disconnected));
}

#[test]
fn b3_virtual_ports_are_public_and_removed_on_drop() {
    let (mock, backend) = setup();
    let (callback, rx) = collect();
    let mut input = backend::virtual_input(&backend, (), "In", callback).unwrap();
    let mut output = backend::virtual_output(&backend, (), "Out").unwrap();
    assert_eq!(
        mock.with(|w| w.own[1..].to_vec()),
        [(1, OUT, None), (2, IN, None)]
    );
    assert_eq!(input.info().id().as_str(), "alsa-seq:Test/In");
    assert_eq!(output.info().name(), "Test: Out");
    input.start().unwrap();
    arrives(&mock, 1, sysex(&[0xF0, 0xF7]));
    backend.pump(|| 0.0).unwrap();
    assert_eq!(rx.try_iter().count(), 1);
    output
        .send(&MidiMessage::note_on(1, 2, 3).unwrap())
        .unwrap();
    assert_eq!(mock.with(|w| w.sent.len()), 1);
    drop((input, output));
    assert_eq!(mock.with(|w| w.own.len()), 1);
}
