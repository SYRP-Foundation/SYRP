// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3 (discovery) and B4 (NAK and ACK).

mod common;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use common::{Station, options, pump};
use proptest::prelude::*;
use syrp_maths::Random;
use syrp_midi_ci::{
    ChannelInGroup, Device, DeviceFeatures, DeviceOptions, Header, Message, MidiCiError, Muid,
};

const NOW: Duration = Duration::ZERO;
const BLOCK: ChannelInGroup = ChannelInGroup::WHOLE_BLOCK;

fn bytes(header: Header, message: &Message) -> Vec<u8> {
    let mut out = Vec::new();
    message.write(&header, &mut out).unwrap();
    out
}

fn muid(value: u32) -> Muid {
    Muid::new(value).unwrap()
}

/// A message from a made-up device with MUID 5.
fn from_5(to: Muid, message: &Message) -> Vec<u8> {
    bytes(Header::new(BLOCK, muid(5), to), message)
}

fn discovery_from(options: &DeviceOptions) -> Message {
    let mut station = Station::new(options.clone(), 99);
    station.device.send_discovery(NOW);
    station.messages().remove(0).message
}

/// The NAK (sub-id it is about, status, details) that the device sent, if it sent one thing.
fn only_nak(station: &Station) -> Option<(u8, u8, [u8; 5])> {
    let sent = station.messages();
    assert!(sent.len() <= 1, "{sent:?}");
    sent.into_iter().next().map(|parsed| {
        assert_eq!(parsed.header.source, station.muid());
        assert_eq!(parsed.header.destination, muid(5));
        let Message::Nak(nak) = parsed.message else {
            panic!("{parsed:?}")
        };
        (nak.original_sub_id, nak.status, nak.details)
    })
}

#[test]
fn b3_devices_find_each_other() {
    let mut a = Station::new(options(1), 1);
    let mut b_options = options(2);
    b_options.features = DeviceFeatures::PROFILES;
    b_options.max_sysex_size = 600;
    b_options.function_block = 3;
    let mut b = Station::new(b_options.clone(), 2);
    let mut c = Station::new(options(3), 3);

    a.device.send_discovery(NOW);
    let log = pump(NOW, &mut [&mut a, &mut b, &mut c]);
    assert_eq!(log.len(), 3); // the inquiry and two replies
    assert_eq!(log[0].header.destination, Muid::BROADCAST);
    assert_eq!(log[1].header.destination, a.muid());

    let found = a.device.device(b.muid()).unwrap();
    assert_eq!(found.info.identity, b_options.identity);
    assert_eq!(found.info.features, DeviceFeatures::PROFILES);
    assert_eq!(found.info.max_sysex_size, 600);
    assert_eq!((found.function_block, found.version), (Some(3), 2));
    assert_eq!(a.device.devices().count(), 2);
    let c_found = a.device.device(c.muid()).unwrap();
    assert_eq!(c_found.function_block, None);
    // The inquiry introduced a to the others.
    let added = [format!("added {}", a.muid().get())];
    assert_eq!(b.events.take(), added);
    assert_eq!(c.events.take(), added);
    assert_eq!(a.events.take().len(), 2);

    // Its own discovery later adds only the function block, which is not a change.
    b.device.send_discovery(NOW);
    pump(NOW, &mut [&mut a, &mut b, &mut c]);
    assert!(a.events.take().is_empty());
}

#[test]
fn b3_replies_echo_the_output_path_and_group() {
    let mut a = Station::new(options(1), 1);
    let info = a_info();
    let inquiry = Message::Discovery {
        info,
        output_path_id: 42,
    };
    let bytes = from_5(Muid::BROADCAST, &inquiry);
    a.device.process_message(NOW, 7, &bytes).unwrap();
    let sent = a.sent();
    assert_eq!((sent.len(), sent[0].0), (1, 7));
    let reply = Message::parse(&sent[0].1).unwrap().message;
    let Message::DiscoveryReply { output_path_id, .. } = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(output_path_id, 42);
    assert_eq!(a.device.device(muid(5)).unwrap().group, 7);
}

fn a_info() -> syrp_midi_ci::DeviceInfo {
    syrp_midi_ci::DeviceInfo {
        max_sysex_size: 512,
        ..Default::default()
    }
}

#[test]
fn b3_invalidated_devices_are_removed() {
    let mut a = Station::new(options(1), 1);
    let mut b = Station::new(options(2), 2);
    a.device.send_discovery(NOW);
    pump(NOW, &mut [&mut a, &mut b]);
    a.events.take();
    let gone = b.muid();
    // Dropping a device invalidates its MUID.
    for bytes in drop_and_collect(b) {
        a.device.process_message(NOW, 0, &bytes).unwrap();
    }
    assert_eq!(a.events.take(), [format!("removed {}", gone.get())]);
    assert_eq!(a.device.device(gone), None);
    assert!(a.sent().is_empty()); // an invalidation is never answered
}

fn drop_and_collect(station: Station) -> Vec<Vec<u8>> {
    let wire = station.wire();
    drop(station);
    let sent = std::mem::take(&mut *wire.lock().unwrap());
    sent.into_iter().map(|(_, bytes)| bytes).collect()
}

/// Two seeds whose first MUIDs are equal and whose later ones differ.
fn colliding_seeds() -> (u64, u64) {
    let mut seen = HashMap::new();
    for seed in 0.. {
        let first = Muid::generate(&mut Random::new(seed));
        if let Some(other) = seen.insert(first, seed) {
            return (other, seed);
        }
    }
    unreachable!()
}

#[test]
fn b3_a_collision_gives_both_devices_new_muids() {
    let (first, second) = colliding_seeds();
    let mut a = Station::new(options(1), first);
    let mut b = Station::new(options(2), second);
    let mut c = Station::new(options(3), 3);
    let shared = a.muid();
    assert_eq!(b.muid(), shared);
    a.device.send_discovery(NOW);
    let log = pump(NOW, &mut [&mut a, &mut b, &mut c]);
    let invalidate = Message::InvalidateMuid { target: shared };
    assert!(log.iter().any(|parsed| parsed.message == invalidate));
    assert_ne!(a.muid(), shared);
    assert_ne!(b.muid(), shared);
    assert_ne!(a.muid(), b.muid());
    // Everybody ends up knowing the other two, by their new MUIDs.
    let known = |s: &Station| s.device.devices().map(|d| d.muid).collect::<HashSet<_>>();
    assert_eq!(known(&a), HashSet::from([b.muid(), c.muid()]));
    assert_eq!(known(&b), HashSet::from([a.muid(), c.muid()]));
    assert_eq!(known(&c), HashSet::from([a.muid(), b.muid()]));
}

#[test]
fn b3_a_discovery_with_our_muid_invalidates_it_and_rediscovers() {
    let mut a = Station::new(options(1), 1);
    let old = a.muid();
    let inquiry = discovery_from(&options(2));
    let bytes = bytes(Header::new(BLOCK, old, Muid::BROADCAST), &inquiry);
    a.device.process_message(NOW, 0, &bytes).unwrap();
    let sent = a.messages();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].message, Message::InvalidateMuid { target: old });
    assert_eq!(sent[0].header.source, old);
    assert!(matches!(sent[1].message, Message::Discovery { .. }));
    assert_eq!(sent[1].header.source, a.muid());
    assert_ne!(a.muid(), old);
    assert_eq!(a.events.take(), ["new muid"]);
}

#[test]
fn b3_an_invalidated_own_muid_is_replaced() {
    let mut a = Station::new(options(1), 1);
    let old = a.muid();
    // From a device with the same MUID, and from another one.
    for source in [old, muid(5)] {
        let target = a.muid();
        let source = if source == old { target } else { source };
        let header = Header::new(BLOCK, source, Muid::BROADCAST);
        let bytes = bytes(header, &Message::InvalidateMuid { target });
        a.device.process_message(NOW, 0, &bytes).unwrap();
        assert_ne!(a.muid(), target);
        let sent = a.messages();
        assert_eq!(sent.len(), 1);
        assert!(matches!(sent[0].message, Message::Discovery { .. }));
    }
}

/// Four new discoveries, then only a new MUID; after three quiet seconds it may try again.
#[test]
fn b3_rediscovery_stops_after_four_collisions_syrp_choice() {
    let mut a = Station::new(options(1), 1);
    // A cable from the output to the input: every discovery comes back.
    let run = |a: &mut Station, now| {
        let mut discoveries = 0;
        loop {
            let sent = a.sent();
            if sent.is_empty() {
                return discoveries;
            }
            for (group, bytes) in sent {
                let message = Message::parse(&bytes).unwrap().message;
                discoveries += usize::from(matches!(message, Message::Discovery { .. }));
                a.device.process_message(now, group, &bytes).unwrap();
            }
        }
    };
    a.device.send_discovery(NOW);
    assert_eq!(run(&mut a, NOW), 1 + 4);
    let later = Duration::from_secs(1);
    a.device.send_discovery(later);
    assert_eq!(run(&mut a, later), 1);
    let quiet = Duration::from_secs(5);
    a.device.send_discovery(quiet);
    assert_eq!(run(&mut a, quiet), 1 + 4);
}

#[test]
fn b3_two_other_devices_with_one_muid_are_told() {
    let mut a = Station::new(options(1), 1);
    a.device.send_discovery(NOW);
    a.sent();
    let reply = |model| Message::DiscoveryReply {
        info: syrp_midi_ci::DeviceInfo {
            identity: options(model).identity,
            ..a_info()
        },
        output_path_id: 0,
        function_block: 0x7F,
    };
    let to = a.muid();
    let invalidate = Message::InvalidateMuid { target: muid(5) };
    // Another model, and the same model answering twice.
    for models in [[2, 3], [2, 2]] {
        for model in models {
            let bytes = from_5(to, &reply(model));
            a.device.process_message(NOW, 0, &bytes).unwrap();
        }
        let sent = a.messages();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].message, invalidate);
        assert_eq!(a.events.take(), ["added 5", "removed 5"]);
    }
    // After two discoveries in a row, two answers from one device are right.
    a.device.send_discovery(NOW);
    a.device.send_discovery(NOW);
    a.sent();
    for _ in 0..2 {
        let bytes = from_5(to, &reply(2));
        a.device.process_message(NOW, 0, &bytes).unwrap();
    }
    assert!(a.sent().is_empty());
    assert_eq!(a.events.take(), ["added 5"]);
}

#[test]
fn b3_a_new_discovery_forgets_and_changes_are_reported() {
    let mut a = Station::new(options(1), 1);
    let mut inquiry = |max_sysex_size| {
        let info = syrp_midi_ci::DeviceInfo {
            max_sysex_size,
            ..a_info()
        };
        let message = Message::Discovery {
            info,
            output_path_id: 0,
        };
        let bytes = from_5(Muid::BROADCAST, &message);
        a.device.process_message(NOW, 0, &bytes).unwrap();
        a.events.take()
    };
    assert_eq!(inquiry(512), ["added 5"]);
    assert!(inquiry(512).is_empty());
    assert_eq!(inquiry(1024), ["changed 5"]);
    a.device.send_discovery(NOW);
    assert_eq!(a.events.take(), ["removed 5"]);
    assert_eq!(a.device.devices().count(), 0);
}

#[test]
fn b3_messages_for_others_are_ignored() {
    let mut a = Station::new(options(1), 1);
    let own = a.muid();
    for (source, destination, message) in [
        (muid(5), muid(6), Message::ProfileInquiry),
        (muid(5), Muid::BROADCAST, Message::ProfileInquiry), // not allowed to everyone
        (Muid::BROADCAST, own, Message::ProfileInquiry),     // nobody to answer
        (own, own, Message::ProfileInquiry),                 // this device's own, returned
    ] {
        let bytes = bytes(Header::new(BLOCK, source, destination), &message);
        assert_eq!(a.device.process_message(NOW, 0, &bytes), Ok(()));
        assert!(a.sent().is_empty());
    }
    // Not even a damaged one gets a NAK.
    let mut cut = from_5(muid(6), &Message::EndpointInquiry { status: 0 });
    cut.pop();
    assert_eq!(a.device.process_message(NOW, 0, &cut), Ok(()));
    assert!(a.sent().is_empty());
}

#[test]
fn b3_the_device_table_is_limited_syrp_choice() {
    let mut a = Station::new(options(1), 1);
    let inquiry = discovery_from(&options(2));
    for source in 0..1100 {
        let header = Header::new(BLOCK, muid(source), Muid::BROADCAST);
        a.device
            .process_message(NOW, 0, &bytes(header, &inquiry))
            .unwrap();
    }
    assert_eq!(a.device.devices().count(), 1024);
    assert_eq!(a.sent().len(), 1100); // each is still answered
}

#[test]
fn b3_options_are_checked() {
    let bad = |change: fn(&mut DeviceOptions)| {
        let mut options = options(1);
        change(&mut options);
        let result = Device::new(options, |_: u8, _: &[u8]| {});
        assert_eq!(result.err(), Some(MidiCiError::ValueOutOfRange));
    };
    bad(|o| o.max_sysex_size = 127);
    bad(|o| o.max_sysex_size = 1 << 28);
    bad(|o| (o.max_sysex_size, o.features) = (511, DeviceFeatures::PROPERTIES));
    bad(|o| o.max_send_size = 511);
    bad(|o| o.product_instance_id = "seventeen letters".into());
    bad(|o| o.product_instance_id = "é".into());
    bad(|o| o.function_block = 32);
    bad(|o| o.group = 16);
    bad(|o| o.identity.revision[3] = 0x80);
}

#[test]
fn b3_endpoint_inquiry_returns_the_product_instance_id() {
    let mut a = Station::new(options(1), 1);
    let mut b_options = options(2);
    b_options.product_instance_id = "unit 7".into();
    let mut b = Station::new(b_options, 2);
    a.device.send_discovery(NOW);
    pump(NOW, &mut [&mut a, &mut b]);
    a.events.take();

    let id = b.muid();
    a.device.send_endpoint_inquiry(id, 0).unwrap();
    a.device.send_endpoint_inquiry(id, 1).unwrap(); // reserved
    pump(NOW, &mut [&mut a, &mut b]);
    let id = id.get();
    let expected = [
        format!("endpoint {id} 0 unit 7"),
        format!("nak {id} 0x72 0x0"),
    ];
    assert_eq!(a.events.take(), expected);
    // a itself has no product instance id.
    b.device.send_endpoint_inquiry(a.muid(), 0).unwrap();
    pump(NOW, &mut [&mut a, &mut b]);
    let refused = format!("nak {} 0x72 0x0", a.muid().get());
    assert_eq!(b.events.take().last(), Some(&refused));
}

#[test]
fn b4_what_a_device_cannot_do_gets_a_nak() {
    let mut a = Station::new(options(1), 1);
    let own = a.muid();
    let profile = syrp_midi_ci::Profile([1, 2, 3, 4, 5]);
    let on = Message::ProfileOn {
        profile,
        channels: 1,
    };
    let get = Message::Generic {
        sub_id: 0x34,
        body: vec![9, 0, 0, 1, 0, 1, 0, 0, 0],
    };
    let unknown = Message::Generic {
        sub_id: 0x55,
        body: vec![],
    };
    for (message, expected) in [
        (Message::ProfileInquiry, (0x20, 0x01, [0; 5])),
        (on, (0x22, 0x01, [1, 2, 3, 4, 5])),
        (get, (0x34, 0x01, [9, 0, 0, 0, 0])),
        (unknown, (0x55, 0x01, [0; 5])),
    ] {
        let bytes = from_5(own, &message);
        a.device.process_message(NOW, 0, &bytes).unwrap();
        assert_eq!(only_nak(&a), Some(expected));
    }
}

#[test]
fn b4_unreadable_messages_get_a_nak() {
    let mut a = Station::new(options(1), 1);
    let endpoint = from_5(a.muid(), &Message::EndpointInquiry { status: 0 });
    let discovery = from_5(Muid::BROADCAST, &discovery_from(&options(2)));
    let version_4 = |bytes: &[u8]| {
        let mut bytes = bytes.to_vec();
        bytes[4] = 0x12;
        bytes
    };
    let cut = |bytes: &[u8]| bytes[..bytes.len() - 1].to_vec();
    let (malformed, version) = (MidiCiError::Malformed, MidiCiError::UnsupportedVersion);
    for (bytes, error, expected) in [
        (cut(&endpoint), malformed, (0x72, 0x41)),
        (cut(&discovery), malformed, (0x70, 0x41)),
        (version_4(&endpoint), version, (0x72, 0x02)),
        (version_4(&discovery), version, (0x70, 0x02)),
    ] {
        assert_eq!(a.device.process_message(NOW, 0, &bytes), Err(error));
        let (about, status, _) = only_nak(&a).unwrap();
        assert_eq!((about, status), expected);
    }
}

#[test]
fn b4_naks_and_acks_are_never_answered() {
    let mut a = Station::new(options(1), 1);
    let own = a.muid();
    let nak = syrp_midi_ci::Acknowledgement::new(0x20, 0x41, 0);
    for message in [Message::Nak(nak.clone()), Message::Ack(nak)] {
        let whole = from_5(own, &message);
        a.device.process_message(NOW, 0, &whole).unwrap();
        let cut = &whole[..whole.len() - 1];
        assert!(a.device.process_message(NOW, 0, cut).is_err());
        assert!(a.sent().is_empty());
    }
    assert_eq!(a.events.take(), ["nak 5 0x20 0x41"]);
}

#[test]
fn b4_nothing_larger_than_the_receiver_takes_is_sent() {
    let mut b = Station::new(options(2), 2);
    let info = syrp_midi_ci::DeviceInfo {
        max_sysex_size: 128,
        ..a_info()
    };
    let inquiry = Message::Discovery {
        info,
        output_path_id: 0,
    };
    let bytes = from_5(Muid::BROADCAST, &inquiry);
    b.device.process_message(NOW, 0, &bytes).unwrap();
    assert!(b.sent().iter().all(|(_, bytes)| bytes.len() + 2 <= 128));
    assert_eq!(
        b.device.send_endpoint_inquiry(muid(6), 0),
        Err(MidiCiError::UnknownDevice)
    );
    assert_eq!(
        b.device.send_endpoint_inquiry(muid(5), 0x80),
        Err(MidiCiError::ValueOutOfRange)
    );
    assert!(b.sent().is_empty());
}

proptest! {
    #[test]
    fn b4_random_payloads_never_panic(
        messages in prop::collection::vec(
            (0u8..0x80, 0u8..4, any::<bool>(), prop::collection::vec(0u8..0x80, 0..40)),
            1..20,
        ),
        noise in prop::collection::vec(any::<u8>(), 0..40),
    ) {
        let mut a = Station::new(options(1), 1);
        for (sub_id, version, broadcast, body) in messages {
            let to = if broadcast { Muid::BROADCAST } else { a.muid() };
            let mut bytes = from_5(to, &Message::Generic { sub_id, body });
            bytes[4] = version;
            let _ = a.device.process_message(NOW, 0, &bytes);
            // At most a NAK or a reply, and a new discovery.
            prop_assert!(a.sent().len() <= 2);
        }
        let _ = a.device.process_message(NOW, 0, &noise);
    }
}
