// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: the port logic against the mock driver, on every OS.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use syrp_device_api::{DeviceError, DeviceId, DeviceInfo, MidiInput, MidiInputCallback};
use syrp_error::Diagnostic;
use syrp_midi::{MidiData, MidiMessage};

use crate::WindowsMidiError;
use crate::codec::{pack_short, unpack_short, unwrap_millis};
use crate::driver::{BUFFER_COUNT, WinMmDriver};
use crate::input::OpenInput;
use crate::mock::Mock;

type Received = Arc<Mutex<Vec<MidiMessage>>>;

fn open_with(mock: &Mock, callback: Box<dyn MidiInputCallback>) -> OpenInput {
    let driver: Arc<dyn WinMmDriver> = Arc::new(mock.clone());
    let info = DeviceInfo::new(DeviceId::new("a"), "A");
    let removed = Arc::new(AtomicBool::new(false));
    OpenInput::open(&driver, 0, info, callback, removed).unwrap()
}

fn open_input(mock: &Mock) -> (OpenInput, Received) {
    let received = Received::default();
    let sink = Arc::clone(&received);
    let callback = Box::new(move |m: &MidiMessage| sink.lock().unwrap().push(m.clone()));
    (open_with(mock, callback), received)
}

fn bytes(received: &Received) -> Vec<Vec<u8>> {
    let received = received.lock().unwrap();
    received.iter().map(|m| m.bytes().to_vec()).collect()
}

fn sysex(len: usize) -> Vec<u8> {
    let data: Vec<u8> = (0..len).map(|i| (i % 128) as u8).collect();
    MidiMessage::sysex(&data).unwrap().bytes().to_vec()
}

#[test]
fn b1_short_messages_pack_and_unpack_for_every_status() {
    for status in 0..=255_u8 {
        let len = match status {
            0x80..=0xBF | 0xE0..=0xEF | 0xF2 => 3,
            0xC0..=0xDF | 0xF1 | 0xF3 => 2,
            0xF6 | 0xF8 | 0xFA | 0xFB | 0xFC | 0xFE | 0xFF => 1,
            _ => 0, // data bytes, SysEx and undefined statuses
        };
        let word = u32::from_le_bytes([status, 0x12, 0x34, 0]);
        let full = [status, 0x12, 0x34];
        if len == 0 {
            assert_eq!(unpack_short(word), None, "{status:#x}");
            assert!((1..=3).all(|n| pack_short(&full[..n]).is_none()));
            continue;
        }
        let message = unpack_short(word).unwrap();
        assert_eq!(message.bytes(), &full[..len]);
        // Packing leaves the unused bytes zero, and takes only the exact length.
        let mask = u32::MAX >> (32 - 8 * len);
        assert_eq!(pack_short(message.bytes()), Some(word & mask));
        assert!((1..=3).all(|n| pack_short(&full[..n]).is_some() == (n == len)));
    }
    assert_eq!(pack_short(&[]), None);
    assert_eq!(unpack_short(0x0080_3C90), None, "a data byte above 127");
}

#[test]
fn b1_sysex_is_reassembled_at_every_split_and_buffers_recycle() {
    let mock = Mock::default();
    let (mut input, received) = open_input(&mock);
    input.start().unwrap();
    let message = sysex(40);
    for size in 1..=message.len() {
        mock.sysex(&message, size, 0);
    }
    assert_eq!(bytes(&received), vec![message.clone(); message.len()]);
    mock.wait_for_buffers(BUFFER_COUNT);
    let uses = mock.state().uses;
    assert!(
        uses.iter().all(|&n| n > 1),
        "every buffer is reused: {uses:?}"
    );
}

#[test]
fn b1_broken_sysex_is_dropped_whole() {
    let mock = Mock::default();
    let (mut input, received) = open_input(&mock);
    input.start().unwrap();
    // The driver reports an error in the middle: the tail is not taken for a message.
    assert!(mock.long(&[0xF0, 1], 0, true));
    assert!(mock.long(&[2], 0, false));
    assert!(mock.long(&[3, 0xF7], 0, true));
    // A channel message ends a SysEx; a real-time one does not.
    mock.wait_for_buffers(BUFFER_COUNT);
    assert!(mock.long(&[0xF0, 1], 0, true));
    mock.short(0x0064_3C90, 0);
    assert!(mock.long(&[2, 0xF7], 0, true));
    assert!(mock.long(&[0xF0, 4], 0, true));
    mock.short(0xF8, 0);
    assert!(mock.long(&[5, 0xF7], 0, true));
    let want = [vec![0x90, 60, 100], vec![0xF8], vec![0xF0, 4, 5, 0xF7]];
    assert_eq!(bytes(&received), want);
}

#[test]
fn b1_sysex_with_a_possible_hole_is_dropped() {
    let mock = Mock::default();
    let (mut input, received) = open_input(&mock);
    input.start().unwrap();
    mock.state().hold_refills = true;
    assert!(mock.long(&[0xF0], 0, true));
    for _ in 1..BUFFER_COUNT {
        assert!(mock.long(&[1], 0, true));
    }
    assert!(
        !mock.long(&[2], 0, true),
        "the driver has no buffer: data is lost"
    );
    drop(input);
    assert!(received.lock().unwrap().is_empty());

    // A message completed by the last buffer is whole.
    let mock = Mock::default();
    let (mut input, received) = open_input(&mock);
    input.start().unwrap();
    mock.state().hold_refills = true;
    for _ in 0..BUFFER_COUNT {
        assert!(mock.long(&[0xF0, 1, 0xF7], 0, true));
    }
    assert_eq!(received.lock().unwrap().len(), BUFFER_COUNT);
}

#[test]
fn b1_timestamps_are_seconds_on_the_performance_counter() {
    let mock = Mock::default();
    mock.state().now = 100.0;
    let (mut input, received) = open_input(&mock);
    input.start().unwrap();
    mock.state().now = 101.5;
    mock.short(0xF8, 1500);
    // A split SysEx has the time of its first buffer.
    assert!(mock.long(&[0xF0, 1], 1600, true));
    assert!(mock.long(&[0xF7], 1700, true));
    // Stopping and starting restarts the driver's count, but not the clock.
    input.stop();
    mock.state().now = 200.0;
    input.start().unwrap();
    mock.short(0xF8, 250);
    let times: Vec<f64> = received
        .lock()
        .unwrap()
        .iter()
        .map(MidiMessage::timestamp)
        .collect();
    assert_eq!(times, [101.5, 101.6, 200.25]);
}

#[test]
fn b1_millisecond_timestamps_unwrap_after_any_silence() {
    let wrap = 4_294_967.296;
    assert_eq!(unwrap_millis(0, 0.0), 0.0);
    assert_eq!(
        unwrap_millis(500, 0.4),
        0.5,
        "the two clocks may disagree a little"
    );
    assert_eq!(
        unwrap_millis(u32::MAX, wrap + 0.01),
        4_294_967.295,
        "read just after the wrap"
    );
    assert_eq!(unwrap_millis(10, wrap + 0.01), wrap + 0.01);
    assert!((unwrap_millis(10, 5.0 * wrap - 1.0) - (5.0 * wrap + 0.01)).abs() < 1e-6);
}

#[test]
fn b1_errors_are_catalogued_and_map_to_device_errors() {
    let mm = |mmresult| WindowsMidiError::WinMm {
        call: "midiInOpen",
        mmresult,
    };
    let system = WindowsMidiError::System {
        call: "CreateEventW",
        hresult: -1,
    };
    let cases = [
        (mm(2), DeviceError::NotFound),
        (mm(4), DeviceError::AlreadyRunning),
        (mm(67), DeviceError::AlreadyRunning),
        (mm(6), DeviceError::Disconnected),
        (mm(7), DeviceError::UnsupportedSetup),
        (system, DeviceError::Disconnected),
        (WindowsMidiError::PortNotFound, DeviceError::NotFound),
        (WindowsMidiError::PortRemoved, DeviceError::Disconnected),
        (WindowsMidiError::NotSendable, DeviceError::UnsupportedSetup),
        (WindowsMidiError::SysExTimeout, DeviceError::Disconnected),
        (WindowsMidiError::OutOfMemory, DeviceError::UnsupportedSetup),
        (WindowsMidiError::ServicesUnavailable, DeviceError::NotFound),
        (
            WindowsMidiError::VirtualUnsupported,
            DeviceError::UnsupportedSetup,
        ),
        (
            WindowsMidiError::InvalidUmpDetails,
            DeviceError::UnsupportedSetup,
        ),
        (
            WindowsMidiError::VirtualRefused,
            DeviceError::UnsupportedSetup,
        ),
    ];
    let catalogue = include_str!("../../../../../errors/device.toml");
    for (error, device) in cases {
        assert_eq!(DeviceError::from(error), device, "{error}");
        let line = format!("code = \"{}\"", error.code().as_str());
        assert!(catalogue.lines().any(|l| l == line), "{line}");
    }
    assert_eq!(mm(4).to_string(), "midiInOpen failed with MMRESULT 4");
}

#[test]
fn b1_messages_arrive_only_while_started() {
    let mock = Mock::default();
    let (mut input, received) = open_input(&mock);
    mock.short(0xF8, 0);
    input.start().unwrap();
    input.start().unwrap();
    mock.short(0xFA, 0);
    assert!(mock.long(&[0xF0, 1], 0, true));
    input.stop();
    mock.short(0xFC, 0);
    assert!(mock.long(&[2, 0xF7], 0, true));
    input.start().unwrap();
    assert!(mock.long(&[3, 0xF7], 0, true)); // not the end of the SysEx cut by the stop
    assert_eq!(bytes(&received), [vec![0xFA]]);
    drop(input);
    assert!(!mock.has_input(), "dropping closes the port");
}

#[test]
fn b1_a_panicking_callback_is_not_called_again() {
    let mock = Mock::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let callback = Box::new(move |_: &MidiMessage| {
        counter.fetch_add(1, Ordering::Relaxed);
        panic!("expected by the test");
    });
    let mut input = open_with(&mock, callback);
    input.start().unwrap();
    for _ in 0..2 {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| mock.short(0xF8, 0)));
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

pub(super) fn any_message() -> impl Strategy<Value = MidiMessage> {
    prop_oneof![
        (0x80..0xF0_u8, 0..128_u8, 0..128_u8).prop_map(|(s, a, b)| {
            let len = if (0xC0..0xE0).contains(&s) { 2 } else { 3 };
            MidiMessage::from_bytes(&[s, a, b][..len]).unwrap()
        }),
        proptest::sample::select(vec![0xF6, 0xF8, 0xFA, 0xFB, 0xFC, 0xFE, 0xFF])
            .prop_map(|s: u8| MidiMessage::from_bytes(&[s]).unwrap()),
        proptest::collection::vec(0..128_u8, 0..60).prop_map(|d| MidiMessage::sysex(&d).unwrap()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b1_random_sequences_survive_packing_and_input(
        messages in proptest::collection::vec(any_message(), 0..40),
        size in 1..20_usize,
    ) {
        let mock = Mock::default();
        let (mut input, received) = open_input(&mock);
        input.start().unwrap();
        for m in &messages {
            match pack_short(m.bytes()) {
                Some(word) => mock.short(word, 0),
                None => mock.sysex(m.bytes(), size, 0),
            }
        }
        let want: Vec<Vec<u8>> = messages.iter().map(|m| m.bytes().to_vec()).collect();
        prop_assert_eq!(bytes(&received), want);
    }

    #[test]
    fn b1_random_driver_data_never_panics(
        words in proptest::collection::vec(any::<u32>(), 0..20),
        parts in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..20), 0..8),
    ) {
        let mock = Mock::default();
        let (mut input, received) = open_input(&mock);
        input.start().unwrap();
        for w in words {
            mock.short(w, w);
        }
        for p in parts {
            mock.long(&p, 0, true);
        }
        for m in bytes(&received) {
            prop_assert!(MidiMessage::from_bytes(&m).is_ok());
        }
    }
}
