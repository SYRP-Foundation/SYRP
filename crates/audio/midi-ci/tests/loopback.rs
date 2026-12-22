// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B8: everything at once, between two devices, over plain payloads and over UMP packets, and
//! the same with random damage.

mod common;

use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Station, options};
use proptest::prelude::*;
use syrp_midi::UmpPacket;
use syrp_midi_ci::profile::ProfileAtAddress;
use syrp_midi_ci::property::{
    PropertyDelegate, PropertyExchangeError, PropertyExchangeResult, PropertyReply,
    PropertyReplyHeader, PropertyRequestHeader, PropertySubscriptionHeader, SubscriptionCommand,
};
use syrp_midi_ci::{
    ChannelAddress, ChannelInGroup, DeviceFeatures, DeviceOptions, Encoding, Header, Message, Muid,
    Profile,
};
use syrp_midi_utils::ump::{BytestreamToUmpDispatcher, MidiProtocol, ToBytestreamDispatcher};

const PIANO: Profile = Profile([1, 0, 0, 0, 0]);
/// The size of the resource.
const SIZE: usize = 100 * 1024;

/// One resource that can be read, written and subscribed to.
struct Resource(Arc<Mutex<Vec<u8>>>);

impl PropertyDelegate for Resource {
    fn get(&mut self, _: Muid, header: &PropertyRequestHeader) -> PropertyReply {
        PropertyReply {
            header: PropertyReplyHeader {
                mutual_encoding: header.mutual_encoding,
                ..Default::default()
            },
            body: self.0.lock().unwrap().clone(),
        }
    }
    fn set(&mut self, _: Muid, _: &PropertyRequestHeader, body: &[u8]) -> PropertyReplyHeader {
        *self.0.lock().unwrap() = body.to_vec();
        PropertyReplyHeader::default()
    }
    fn subscription_requested(&mut self, _: Muid, _: &PropertySubscriptionHeader) -> bool {
        true
    }
}

/// Carries a payload from one device to the other. It may arrive as any number of payloads.
trait Link {
    fn carry(&mut self, group: u8, payload: &[u8]) -> Vec<(u8, Vec<u8>)>;
}

impl<F: FnMut(u8, &[u8]) -> Vec<(u8, Vec<u8>)>> Link for F {
    fn carry(&mut self, group: u8, payload: &[u8]) -> Vec<(u8, Vec<u8>)> {
        self(group, payload)
    }
}

fn plain(group: u8, payload: &[u8]) -> Vec<(u8, Vec<u8>)> {
    vec![(group, payload.to_vec())]
}

/// Payloads as SysEx7 packets.
struct Ump {
    out: BytestreamToUmpDispatcher,
    back: ToBytestreamDispatcher,
    packets: usize,
}

impl Ump {
    fn new() -> Self {
        Ump {
            out: BytestreamToUmpDispatcher::new(0, MidiProtocol::Midi2, 4096).unwrap(),
            back: ToBytestreamDispatcher::new(4096).unwrap(),
            packets: 0,
        }
    }
}

impl Link for Ump {
    fn carry(&mut self, group: u8, payload: &[u8]) -> Vec<(u8, Vec<u8>)> {
        assert_eq!(group, 0);
        let bytes = [&[0xF0], payload, &[0xF7]].concat();
        let mut arrived = Vec::new();
        let (back, packets) = (&mut self.back, &mut self.packets);
        self.out
            .dispatch(&bytes, 0.0, &mut |packet: UmpPacket, time: f64| {
                *packets += 1;
                back.dispatch(packet, time, &mut |group: u8, bytes: &[u8], _: f64| {
                    arrived.push((group, bytes.to_vec()));
                });
            });
        arrived
    }
}

/// Two devices, the link between them and the time.
struct World<'a> {
    a: Station,
    b: Station,
    link: &'a mut dyn Link,
    now: Duration,
    stored: Arc<Mutex<Vec<u8>>>,
    /// What the requests of a brought, in short.
    results: Arc<Mutex<Vec<String>>>,
}

impl<'a> World<'a> {
    fn new(link: &'a mut dyn Link) -> Self {
        let both = DeviceFeatures::PROFILES | DeviceFeatures::PROPERTIES;
        let with_features = |model| DeviceOptions {
            features: both,
            ..options(model)
        };
        let mut b = Station::new(with_features(2), 2);
        let stored = Arc::new(Mutex::new(contents()));
        let resource = Resource(stored.clone());
        b.device.set_property_delegate(Box::new(resource));
        b.device.add_profile(piano(), 4).unwrap();
        World {
            a: Station::new(with_features(1), 1),
            b,
            link,
            now: Duration::ZERO,
            stored,
            results: Arc::default(),
        }
    }

    /// Delivers until nobody has anything to say. Returns how many payloads were sent.
    fn run(&mut self) -> usize {
        let mut count = 0;
        loop {
            let (from_a, from_b) = (self.a.sent(), self.b.sent());
            if from_a.is_empty() && from_b.is_empty() {
                return count;
            }
            count += from_a.len() + from_b.len();
            assert!(count < 20_000, "the devices never stop talking");
            for (sent, to) in [(from_a, &mut self.b), (from_b, &mut self.a)] {
                for (group, payload) in sent {
                    for (group, bytes) in self.link.carry(group, &payload) {
                        // Damaged payloads are errors.
                        let _ = to.device.process_message(self.now, group, &bytes);
                    }
                }
            }
        }
    }

    fn wait(&mut self, millis: u64) {
        self.now += Duration::from_millis(millis);
        self.a.device.tick(self.now);
        self.b.device.tick(self.now);
    }

    /// Notes the result of a request.
    fn note(&self, what: &'static str) -> impl FnOnce(PropertyExchangeResult) + Send + 'static {
        let results = self.results.clone();
        move |result| {
            let text = match result {
                Ok(reply) => {
                    let whole = reply.body == contents();
                    format!(
                        "{what} {} {} {whole}",
                        reply.header.status,
                        reply.body.len()
                    )
                }
                Err(error) => format!("{what} {error:?}"),
            };
            results.lock().unwrap().push(text);
        }
    }

    fn results(&self) -> Vec<String> {
        std::mem::take(&mut self.results.lock().unwrap())
    }

    /// Everything a device can be asked for. With a damaged link the calls may fail.
    fn talk(&mut self) {
        self.a.device.send_discovery(self.now);
        self.run();
        let id = self.b.muid();
        let _ = self.a.device.request_profile_on(id, piano(), 2);
        self.run();
        let _ = self.a.device.request_profile_off(id, piano());
        self.run();
        let header = sample();
        let done = self.note("get");
        let _ = self.a.device.get_property(self.now, id, &header, done);
        self.run();
        let done = self.note("set");
        let _ = (self.a.device).set_property(self.now, id, &header, &[1, 2, 0xFF], done);
        self.run();
        let start = about("Sample", SubscriptionCommand::Start);
        let _ = self.a.device.begin_subscription(self.now, id, &start);
        self.run();
        for (command, body) in [
            (SubscriptionCommand::Full, "[1]"),
            (SubscriptionCommand::Partial, "[2]"),
            (SubscriptionCommand::Notify, ""),
        ] {
            let header = about("Sample", command);
            (self.b.device)
                .update_subscribers(self.now, &header, body.as_bytes())
                .unwrap();
        }
        self.run();
    }
}

fn piano() -> ProfileAtAddress {
    let channel = ChannelInGroup::channel(3).unwrap();
    let address = ChannelAddress::new(0, channel).unwrap();
    ProfileAtAddress {
        profile: PIANO,
        address,
    }
}

fn contents() -> Vec<u8> {
    (0..SIZE).map(|n| (n * 7 + n / 256) as u8).collect()
}

/// A header that asks for the resource, which is not text.
fn sample() -> PropertyRequestHeader {
    let mut header = PropertyRequestHeader::new("Sample");
    header.mutual_encoding = Encoding::Mcoded7;
    header
}

fn about(resource: &str, command: SubscriptionCommand) -> PropertySubscriptionHeader {
    let mut header = PropertySubscriptionHeader::new(command);
    header.resource = resource.into();
    header
}

/// The whole story over a link that loses nothing.
fn story(link: &mut dyn Link) {
    let mut world = World::new(link);
    world.talk();
    let (old, id) = (world.a.muid(), world.b.muid());
    assert_eq!(
        world.a.events.take(),
        [
            &format!("added {}", id.get()),
            "profile 1 on 2",
            "profile 1 on 0",
            "subscription s0",
            "full [1]",
            "partial [2]",
            "notify ",
        ]
    );
    let get = format!("get 200 {SIZE} true");
    assert_eq!(world.results(), [&*get, "set 200 0 false"]);
    assert_eq!(*world.stored.lock().unwrap(), [1, 2, 0xFF]);

    // Somebody else has the MUID of a: it takes a new one and finds b again. Its subscription
    // belonged to the old one.
    world.wait(10_000);
    let mut twin = Station::new(options(3), 1);
    assert_eq!(twin.muid(), old);
    twin.device.send_discovery(world.now);
    for (group, payload) in twin.sent() {
        for (group, bytes) in world.link.carry(group, &payload) {
            let device = &mut world.a.device;
            device.process_message(world.now, group, &bytes).unwrap();
        }
    }
    world.run();
    assert_ne!(world.a.muid(), old);
    assert_eq!(world.b.device.device(old), None);
    assert!(world.b.device.device(world.a.muid()).is_some());
    assert!(world.a.device.device(id).is_some());
    assert_eq!(world.b.device.subscribers().count(), 0);
    let events = world.a.events.take();
    for event in ["subscription ended", "new muid"] {
        assert!(events.contains(&event.to_owned()), "{events:?}");
    }

    // b stops answering.
    let header = sample();
    let done = world.note("get");
    (world.a.device)
        .get_property(world.now, id, &header, done)
        .unwrap();
    world.a.sent();
    world.wait(2999);
    assert!(world.results().is_empty());
    world.wait(1);
    let timeout = format!("get {:?}", PropertyExchangeError::Timeout);
    assert_eq!(world.results(), [timeout]);
    // And answers again.
    let done = world.note("get");
    (world.a.device)
        .get_property(world.now, id, &header, done)
        .unwrap();
    world.run();
    assert_eq!(world.results(), ["get 200 3 false"]);
}

#[test]
fn b8_two_devices_do_everything() {
    story(&mut plain);
}

#[test]
fn b8_two_devices_do_everything_over_ump() {
    let mut ump = Ump::new();
    story(&mut ump);
    // 100 KB as Mcoded7, with six bytes in each packet.
    assert!(ump.packets > SIZE * 8 / 7 / 6);
    assert_eq!((ump.out.dropped_sysex(), ump.back.dropped_sysex()), (0, 0));
}

/// JSON headers, some of them wrong.
fn header() -> impl Strategy<Value = Vec<u8>> {
    let known = [
        r#"{"resource":"Sample"}"#,
        r#"{"resource":"Sample","mutualEncoding":"Mcoded7"}"#,
        r#"{"command":"start","resource":"Sample"}"#,
        r#"{"command":"full","subscribeId":"s0"}"#,
        r#"{"command":"end","subscribeId":"s0"}"#,
        r#"{"status":200}"#,
        r#"{"status":200,"subscribeId":"s0"}"#,
        r#"{"status":343}"#,
        r#"{"status":"#,
    ];
    prop_oneof![
        4 => prop::sample::select(known.to_vec()).prop_map(|json| json.as_bytes().to_vec()),
        1 => prop::collection::vec(0u8..0x80, 0..20),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Property messages of every kind, with small ids and chunk numbers so that they meet.
    #[test]
    fn b8_random_property_messages_never_break_a_device(
        messages in prop::collection::vec(
            (0x30u8..0x40, 0u8..4, header(), 0u16..4, 0u16..4,
             prop::collection::vec(0u8..0x80, 0..20), 0u64..1500),
            1..60,
        ),
    ) {
        let mut link = plain;
        let mut world = World::new(&mut link);
        *world.stored.lock().unwrap() = b"[1]".to_vec();
        world.talk();
        let start = about("Sample", SubscriptionCommand::Start);
        for (sub_id, request, header, total, this, data, wait) in messages {
            let mut body = vec![request];
            for part in [&header, &data] {
                if part == &data {
                    body.extend([total as u8, 0, this as u8, 0]);
                }
                body.extend([part.len() as u8, 0]);
                body.extend(part);
            }
            let message = Message::Generic { sub_id, body };
            let (a, b) = (world.a.muid(), world.b.muid());
            for (from, to, station) in [(a, b, &mut world.b), (b, a, &mut world.a)] {
                let header = Header::new(ChannelInGroup::WHOLE_BLOCK, from, to);
                let mut bytes = Vec::new();
                message.write(&header, &mut bytes).unwrap();
                let _ = station.device.process_message(world.now, 0, &bytes);
            }
            world.run();
            world.wait(wait);
            let id = world.b.muid();
            let _ = world.a.device.begin_subscription(world.now, id, &start);
        }
        // Nothing is left behind.
        world.run();
        for _ in 0..20 {
            world.wait(3000);
            world.run();
        }
        prop_assert_eq!(world.b.device.incoming_property_requests(), 0);
        world.results();
        let done = world.note("get");
        let (id, header) = (world.b.muid(), sample());
        world.a.device.get_property(world.now, id, &header, done).unwrap();
        world.run();
        prop_assert_eq!(world.results().len(), 1);
    }

    /// The whole conversation, with lost payloads and changed bytes.
    #[test]
    fn b8_a_damaged_link_never_breaks_a_device(
        damage in prop::collection::vec((0usize..60, any::<prop::sample::Index>(), any::<u8>()), 0..12),
        lost in prop::collection::vec(0usize..60, 0..4),
    ) {
        let count = Cell::new(0);
        let repaired = Cell::new(false);
        let mut link = |group: u8, payload: &[u8]| {
            if repaired.get() {
                return plain(group, payload);
            }
            let now = count.replace(count.get() + 1);
            let mut bytes = payload.to_vec();
            for (at, index, value) in &damage {
                if *at == now {
                    let index = index.index(bytes.len());
                    bytes[index] = *value;
                }
            }
            if lost.contains(&now) { vec![] } else { vec![(group, bytes)] }
        };
        let mut world = World::new(&mut link);
        *world.stored.lock().unwrap() = vec![7; 2000];
        world.talk();
        for _ in 0..20 {
            world.wait(3000);
            world.run();
        }
        // With a good link the devices work again.
        repaired.set(true);
        world.a.device.send_discovery(world.now);
        world.run();
        world.results();
        let (id, done) = (world.b.muid(), world.note("get"));
        let header = sample();
        world.a.device.get_property(world.now, id, &header, done).unwrap();
        world.run();
        let results = world.results();
        prop_assert!(results.len() == 1 && results[0].starts_with("get 200"), "{:?}", results);
    }
}
