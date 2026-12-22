// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4-B6: sender and receiver over loopback.

use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use syrp_loop_api::{ManualLoop, MessageLoop};
use syrp_net::DatagramSocket;
use syrp_osc::{
    Diagnostic, MAX_PACKET_SIZE, OscAddress, OscBundle, OscColour, OscError, OscMessage, OscPacket,
    OscReceiver, OscSender, OscTimeTag,
};

const WAIT: Duration = Duration::from_secs(10);

fn socket() -> (DatagramSocket, u16) {
    let socket = DatagramSocket::new(false).unwrap();
    socket.bind_to_port(0, "127.0.0.1").unwrap();
    let port = socket.bound_port().unwrap();
    (socket, port)
}

fn read(socket: &DatagramSocket) -> Vec<u8> {
    let mut buffer = vec![0; 1 << 16];
    let ready = socket.wait_until_ready(true, Some(WAIT)).unwrap();
    assert_eq!(ready, syrp_net::Readiness::Ready);
    let (length, ..) = socket.read(&mut buffer, false).unwrap();
    buffer.truncate(length);
    buffer
}

fn message(address: &str, n: i32) -> OscMessage {
    let mut m = OscMessage::parse(address).unwrap();
    m.add_int32(n);
    m
}

/// A connected receiver and a sender aimed at it.
fn pair() -> (OscReceiver, OscSender) {
    let mut receiver = OscReceiver::new();
    receiver.connect(0).unwrap();
    let mut sender = OscSender::new();
    let port = receiver.bound_port().unwrap();
    sender.connect("127.0.0.1", port).unwrap();
    (receiver, sender)
}

/// A realtime listener that forwards every packet. It is added after the listeners under
/// test, so its arrival shows that they have run.
fn tap(receiver: &OscReceiver) -> Receiver<OscPacket> {
    let (tx, rx) = channel();
    receiver.listeners().add(move |p| drop(tx.send(p.clone())));
    rx
}

fn numbers<T>(rx: &Receiver<T>) -> Vec<T> {
    rx.try_iter().collect()
}

#[test]
fn b4_send_send_bundle_and_send_to_put_packets_on_the_wire() {
    let ((first, port), (second, other)) = (socket(), socket());
    let mut sender = OscSender::new();
    sender.connect("localhost", port).unwrap();
    let m = message("/a", 1);
    sender.send(&m).unwrap();
    assert_eq!(read(&first), m.encode().unwrap());
    let mut bundle = OscBundle::default();
    bundle.add_element(m.clone());
    sender.send_bundle(&bundle).unwrap();
    assert_eq!(read(&first), bundle.encode().unwrap());
    sender
        .send_to("127.0.0.1", other, &m.clone().into())
        .unwrap();
    assert_eq!(read(&second), m.encode().unwrap());

    sender.disconnect();
    assert!(!sender.is_connected());
    assert_eq!(sender.send(&m), Err(OscError::NotConnected));
    assert_eq!(sender.send_bundle(&bundle), Err(OscError::NotConnected));
    assert_eq!(
        sender.send_to("127.0.0.1", other, &m.into()),
        Err(OscError::NotConnected)
    );
}

#[test]
fn b4_connect_to_socket_sends_from_that_socket() {
    let ((out, from), (to, port)) = (socket(), socket());
    let mut sender = OscSender::new();
    sender.connect_to_socket(out, "127.0.0.1", port).unwrap();
    sender.send(&message("/a", 1)).unwrap();
    let mut buffer = [0; 64];
    to.wait_until_ready(true, Some(WAIT)).unwrap();
    assert_eq!(to.read(&mut buffer, false).unwrap().2, from);
}

#[test]
fn b4_an_oversized_packet_is_an_error_and_nothing_is_sent() {
    let (to, port) = socket();
    let mut sender = OscSender::new();
    sender.connect("127.0.0.1", port).unwrap();
    // "/b", ",b" and the blob size take 12 bytes.
    let blob = |length| {
        let mut m = OscMessage::parse("/b").unwrap();
        m.add_blob(vec![0; length]);
        m
    };
    let err = sender.send(&blob(MAX_PACKET_SIZE - 11)).unwrap_err();
    assert!(matches!(err, OscError::PacketTooLarge { .. }), "{err}");
    assert_eq!(err.code().as_str(), "SYRP-OSC-0006");
    let largest = blob(MAX_PACKET_SIZE / 4 * 4 - 12);
    sender.send(&largest).unwrap();
    assert_eq!(read(&to), largest.encode().unwrap());
}

#[test]
fn b4_an_unknown_host_is_a_coded_error() {
    let err = OscSender::new()
        .connect("no-such-host.invalid", 1)
        .unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-OSC-0009");
}

#[test]
fn b5_realtime_listeners_get_packets_and_matching_messages() {
    let (receiver, sender) = pair();
    let listeners = receiver.listeners();
    let (tx, matched) = channel();
    let address = OscAddress::new("/ch/1").unwrap();
    listeners.add_for_address(address, move |m| {
        let _ = tx.send(m.arguments()[0].as_int32());
    });
    let all = tap(&receiver);
    sender.send(&message("/ch/2", 2)).unwrap();
    sender.send(&message("/ch/*", 3)).unwrap();
    let mut inner = OscBundle::new(OscTimeTag::from_raw(9));
    inner.add_element(message("/ch/1", 4));
    let mut outer = OscBundle::default();
    outer
        .add_element(message("/other", 5))
        .add_element(inner)
        .add_element(message("/ch/?", 6));
    sender.send_bundle(&outer).unwrap();
    let got: Vec<_> = (0..3).map(|_| all.recv_timeout(WAIT).unwrap()).collect();
    assert_eq!(got[2], OscPacket::from(outer));
    assert_eq!(numbers(&matched), [Some(3), Some(4), Some(6)]);
}

#[test]
fn b5_listeners_can_be_added_and_removed_inside_a_callback() {
    let (receiver, sender) = pair();
    let listeners = receiver.listeners();
    let (tx, calls) = channel();
    let id = std::sync::Arc::new(std::sync::OnceLock::new());
    let (own, list, mine) = (id.clone(), listeners.clone(), tx.clone());
    id.set(listeners.add(move |_| {
        assert!(list.remove(*own.get().unwrap()));
        let added = mine.clone();
        list.add(move |_| {
            let _ = added.send("added");
        });
        let _ = mine.send("first");
    }))
    .unwrap();
    let all = tap(&receiver);
    for n in 0..2 {
        sender.send(&message("/a", n)).unwrap();
        all.recv_timeout(WAIT).unwrap();
    }
    // The new listener runs after the tap, so wait for it rather than draining.
    assert_eq!(calls.recv_timeout(WAIT), Ok("first"));
    assert_eq!(calls.recv_timeout(WAIT), Ok("added"));
    assert!(calls.try_recv().is_err());
}

#[test]
fn b5_bad_datagrams_reach_the_format_error_handler_and_panics_do_not_stop_it() {
    let (receiver, sender) = pair();
    let listeners = receiver.listeners();
    let (tx, errors) = channel();
    listeners.set_format_error_handler(move |bytes, error| {
        drop(tx.send((bytes.to_vec(), error.clone())));
    });
    listeners.add(|_| panic!("listener panic, expected in this test"));
    let all = tap(&receiver);
    let (raw, _) = socket();
    let port = receiver.bound_port().unwrap();
    for bad in [&b"junk"[..], b""] {
        raw.write("127.0.0.1", port, bad).unwrap();
        let (bytes, error) = errors.recv_timeout(WAIT).unwrap();
        assert_eq!(bytes, bad);
        assert!(matches!(error, OscError::Format { .. }));
    }
    for n in 0..2 {
        sender.send(&message("/a", n)).unwrap();
        assert_eq!(all.recv_timeout(WAIT).unwrap(), message("/a", n).into());
    }
}

#[test]
fn b5_disconnect_and_drop_join_the_thread_and_leave_a_given_socket_open() {
    let (shared, port) = socket();
    let shared = std::sync::Arc::new(shared);
    let mut receiver = OscReceiver::new();
    receiver.connect_to_socket(shared.clone()).unwrap();
    assert_eq!(receiver.bound_port(), Some(port));
    let all = tap(&receiver);
    receiver.disconnect();
    assert_eq!(receiver.bound_port(), None);
    // The thread has gone, so the datagram is left for us.
    shared.write("127.0.0.1", port, b"later").unwrap();
    assert_eq!(read(&shared), b"later");
    receiver.connect_to_socket(shared.clone()).unwrap();
    let started = Instant::now();
    drop(receiver);
    assert!(started.elapsed() < WAIT);
    // Dropping removes the listeners, which closes the tap's channel.
    assert!(all.recv_timeout(WAIT).is_err());
    assert_eq!(std::sync::Arc::strong_count(&shared), 1);
}

#[test]
fn b5_an_unbound_socket_is_rejected() {
    let socket = DatagramSocket::new(false).unwrap();
    let err = OscReceiver::new().connect_to_socket(socket).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-OSC-0008");
}

#[test]
fn b6_message_thread_listeners_run_on_the_loop_in_arrival_order() {
    let ui = ManualLoop::new();
    let (receiver, sender) = pair();
    let listeners = receiver.listeners();
    let (tx, got) = channel();
    let ui_thread = thread::current().id();
    let every = tx.clone();
    listeners.add_on_message_thread(ui.task_sender(), move |_thread, packet| {
        assert_eq!(thread::current().id(), ui_thread);
        drop(every.send(packet.clone()));
    });
    let address = OscAddress::new("/match").unwrap();
    let id = listeners.add_for_address_on_message_thread(ui.task_sender(), address, {
        move |_thread, m| drop(tx.send(m.clone().into()))
    });
    let all = tap(&receiver);

    let mut every_type = message("/match", 1);
    every_type
        .add_float32(2.5)
        .add_string("three")
        .add_blob(vec![4; 5])
        .add_colour(OscColour::from_u32(6));
    let mut inner = OscBundle::default();
    inner.add_element(every_type.clone());
    let mut outer = OscBundle::default();
    outer.add_element(inner);
    sender.send_bundle(&outer).unwrap();
    sender.send(&message("/no", 2)).unwrap();
    for _ in 0..2 {
        all.recv_timeout(WAIT).unwrap();
    }
    // The bundle posts two tasks and the other message one; nothing runs until we say.
    assert!(got.try_recv().is_err());
    assert_eq!(ui.pending_tasks(), 3);
    assert_eq!(ui.run_until_idle(), Ok(3));
    let expected = [
        OscPacket::from(outer),
        every_type.clone().into(),
        message("/no", 2).into(),
    ];
    assert_eq!(numbers(&got), expected);

    // A listener removed after the packet arrived is not called for it.
    sender.send(&every_type).unwrap();
    all.recv_timeout(WAIT).unwrap();
    assert!(listeners.remove(id));
    ui.run_until_idle().unwrap();
    assert_eq!(numbers(&got), [OscPacket::from(every_type)]);
}
