// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B7: subscriptions, from both sides.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::property::{NOW, chunk, tell, with_properties};
use common::{Station, pump};
use syrp_midi_ci::property::{
    PropertyDelegate, PropertyReplyHeader, PropertySubscriptionHeader, SubscriptionCommand,
};
use syrp_midi_ci::subscription::SubscriptionKey;
use syrp_midi_ci::{
    Acknowledgement, Encoding, Message, MidiCiError, Muid, Parsed, PropertyChunk, RequestId,
};

/// Accepts subscriptions to "Mode" and notes what happens to them.
struct Owner(Arc<Mutex<Vec<String>>>);

impl PropertyDelegate for Owner {
    fn subscription_requested(&mut self, _: Muid, header: &PropertySubscriptionHeader) -> bool {
        header.resource == "Mode"
    }
    fn subscription_started(&mut self, _: Muid, id: &str, header: &PropertySubscriptionHeader) {
        let text = format!("{id} started {}{}", header.resource, header.res_id);
        self.0.lock().unwrap().push(text);
    }
    fn subscription_ended(&mut self, _: Muid, id: &str) {
        self.0.lock().unwrap().push(format!("{id} ended"));
    }
}

struct Pair {
    a: Station,
    b: Station,
    /// What b's delegate noted.
    owner: Arc<Mutex<Vec<String>>>,
}

impl Pair {
    /// Two devices that know each other. b has the resource "Mode".
    fn new() -> Self {
        let mut a = Station::new(with_properties(1), 1);
        let mut b = Station::new(with_properties(2), 2);
        let owner = Arc::new(Mutex::new(Vec::new()));
        let delegate = Owner(owner.clone());
        b.device.set_property_delegate(Box::new(delegate));
        a.device.send_discovery(NOW);
        pump(NOW, &mut [&mut a, &mut b]);
        a.events.take();
        Pair { a, b, owner }
    }

    /// The same, and a is subscribed.
    fn subscribed() -> (Self, SubscriptionKey) {
        let mut pair = Pair::new();
        let key = pair.begin("Mode").unwrap();
        pair.pump(NOW);
        assert_eq!(pair.a.events.take(), ["subscription s0"]);
        assert_eq!(pair.noted(), ["s0 started Mode"]);
        (pair, key)
    }

    fn begin(&mut self, resource: &str) -> Result<SubscriptionKey, MidiCiError> {
        let mut header = PropertySubscriptionHeader::new(SubscriptionCommand::Start);
        header.resource = resource.into();
        let muid = self.b.muid();
        self.a.device.begin_subscription(NOW, muid, &header)
    }

    fn update(&mut self, now: Duration, command: SubscriptionCommand, body: &str) -> usize {
        let header = about_mode(command);
        let count = (self.b.device).update_subscribers(now, &header, body.as_bytes());
        count.unwrap()
    }

    fn pump(&mut self, now: Duration) -> Vec<Parsed> {
        pump(now, &mut [&mut self.a, &mut self.b])
    }

    fn noted(&self) -> Vec<String> {
        std::mem::take(&mut self.owner.lock().unwrap())
    }

    /// The ids of a's subscriptions.
    fn ids(&self) -> Vec<String> {
        let all = self.a.device.subscriptions();
        all.map(|(_, header)| header.subscribe_id.clone()).collect()
    }
}

fn about_mode(command: SubscriptionCommand) -> PropertySubscriptionHeader {
    let mut header = PropertySubscriptionHeader::new(command);
    header.resource = "Mode".into();
    header
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// The subscription messages in a log, with their request ids.
fn asked(log: &[Parsed]) -> Vec<(RequestId, String)> {
    let chunks = log.iter().filter_map(|parsed| match &parsed.message {
        Message::PropertySubscribe(chunk) => Some(chunk),
        _ => None,
    });
    let text = |chunk: &PropertyChunk| String::from_utf8(chunk.header.clone()).unwrap();
    chunks
        .map(|chunk| (chunk.request_id, text(chunk)))
        .collect()
}

/// A reply to a subscription message with this header.
fn reply(id: RequestId, header: &str) -> Message {
    Message::PropertySubscribeReply(PropertyChunk::single(id, header.as_bytes()))
}

#[test]
fn b7_a_subscription_starts_brings_updates_and_ends() {
    let (mut pair, key) = Pair::subscribed();
    assert_eq!(key.muid(), pair.b.muid());
    assert_eq!(pair.ids(), ["s0"]);
    let subscriber = pair.b.device.subscribers().next().unwrap().clone();
    assert_eq!(subscriber.muid, pair.a.muid());
    assert_eq!(
        (&*subscriber.subscribe_id, &*subscriber.resource),
        ("s0", "Mode")
    );

    assert_eq!(pair.update(NOW, SubscriptionCommand::Full, "[1]"), 1);
    let log = pair.pump(NOW);
    let (_, header) = &asked(&log)[0];
    assert_eq!(header, r#"{"command":"full","subscribeId":"s0"}"#);
    pair.update(NOW, SubscriptionCommand::Partial, "[2]");
    pair.update(NOW, SubscriptionCommand::Notify, "is not sent");
    pair.pump(NOW);
    assert_eq!(pair.a.events.take(), ["full [1]", "partial [2]", "notify "]);

    assert!(pair.a.device.end_subscription(NOW, key));
    assert!(!pair.a.device.end_subscription(NOW, key));
    let log = pair.pump(NOW);
    let (_, header) = &asked(&log)[0];
    assert!(header.contains(r#""command":"end""#) && header.contains(r#""endedBy":"initiator""#));
    assert_eq!(pair.noted(), ["s0 ended"]);
    assert_eq!(pair.b.device.subscribers().count(), 0);
    assert!(pair.ids().is_empty() && pair.a.events.take().is_empty());
    assert_eq!(pair.update(NOW, SubscriptionCommand::Full, "[3]"), 0);
}

#[test]
fn b7_every_update_arrives_in_order() {
    let (mut pair, _) = Pair::subscribed();
    let big = "x".repeat(3000);
    let mut expected = Vec::new();
    for n in 0..20 {
        // Some need many chunks, and the others must not overtake them.
        let body = if n % 3 == 0 {
            format!("{n}{big}")
        } else {
            format!("{n}")
        };
        assert_eq!(pair.update(NOW, SubscriptionCommand::Full, &body), 1);
        expected.push(format!("full {body}"));
    }
    pair.pump(NOW);
    assert_eq!(pair.a.events.take(), expected);
}

#[test]
fn b7_updates_reach_only_the_subscribers_of_the_resource() {
    let (mut pair, _) = Pair::subscribed();
    let mut other = PropertySubscriptionHeader::new(SubscriptionCommand::Start);
    other.resource = "Mode".into();
    other.res_id = "2".into();
    let muid = pair.b.muid();
    pair.a.device.begin_subscription(NOW, muid, &other).unwrap();
    pair.pump(NOW);
    assert_eq!(pair.noted(), ["s1 started Mode2"]);
    pair.a.events.take();

    let mut header = about_mode(SubscriptionCommand::Full);
    header.res_id = "2".into();
    header.mutual_encoding = Encoding::Mcoded7;
    let count = pair
        .b
        .device
        .update_subscribers(NOW, &header, "é".as_bytes());
    assert_eq!(count, Ok(1));
    let log = pair.pump(NOW);
    assert!(asked(&log)[0].1.contains(r#""subscribeId":"s1""#));
    assert_eq!(pair.a.events.take(), ["full é"]);
    header.command = SubscriptionCommand::End;
    let count = pair.b.device.update_subscribers(NOW, &header, b"");
    assert_eq!(count, Err(MidiCiError::ValueOutOfRange));
}

#[test]
fn b7_the_owner_can_refuse_and_end() {
    let mut pair = Pair::new();
    pair.begin("Secret").unwrap();
    pair.pump(NOW);
    assert_eq!(pair.a.events.take(), ["subscription ended"]);
    assert!(pair.ids().is_empty() && pair.noted().is_empty());

    let (mut pair, _) = Pair::subscribed();
    let muid = pair.a.muid();
    pair.update(NOW, SubscriptionCommand::Full, "last");
    assert!(pair.b.device.end_subscriber(NOW, muid, "s0"));
    assert!(!pair.b.device.end_subscriber(NOW, muid, "s0"));
    let log = pair.pump(NOW);
    assert!(asked(&log)[1].1.contains(r#""endedBy":"responder""#));
    assert_eq!(pair.a.events.take(), ["full last", "subscription ended"]);
    assert!(pair.ids().is_empty() && pair.noted().is_empty());
}

#[test]
fn b7_a_start_is_sent_again_when_the_owner_asks_syrp_choice() {
    let mut pair = Pair::new();
    pair.begin("Mode").unwrap();
    let first = asked(&pair.a.messages())[0].0;
    // Busy: again after a second.
    tell(
        NOW,
        &pair.b,
        &mut pair.a,
        &reply(first, r#"{"status":343}"#),
    );
    pair.a.device.tick(Duration::from_millis(999));
    assert!(asked(&pair.a.messages()).is_empty());
    pair.a.device.tick(secs(1));
    let second = asked(&pair.a.messages())[0].0;
    // A NAK that asks to wait 500 ms.
    let nak = Message::Nak(Acknowledgement {
        original_sub_id: 0x38,
        status: 0x43,
        status_data: 5,
        details: [second.get(), 0, 0, 0, 0],
        ..Default::default()
    });
    tell(secs(1), &pair.b, &mut pair.a, &nak);
    pair.a.device.tick(Duration::from_millis(1499));
    assert!(asked(&pair.a.messages()).is_empty());
    pair.a.device.tick(Duration::from_millis(1500));
    assert_eq!(asked(&pair.a.messages()).len(), 1);
    // No answer at all.
    pair.a.device.tick(secs(5));
    pair.a.device.tick(secs(6));
    pair.pump(secs(6));
    assert_eq!(pair.ids(), ["s0"]);
    let events = pair.a.events.take();
    assert_eq!(events.last().unwrap(), "subscription s0");
    assert!(!events.contains(&"subscription ended".into()));
}

#[test]
fn b7_an_end_before_the_reply_waits_for_the_id() {
    let mut pair = Pair::new();
    let key = pair.begin("Mode").unwrap();
    assert!(pair.a.device.end_subscription(NOW, key));
    assert!(pair.ids().is_empty());
    let log = pair.pump(NOW);
    assert_eq!(asked(&log).len(), 2);
    assert_eq!(pair.noted(), ["s0 started Mode", "s0 ended"]);
    assert!(pair.a.events.take().is_empty());
}

#[test]
fn b7_an_update_without_answer_ends_the_subscription_syrp_choice() {
    let (mut pair, _) = Pair::subscribed();
    pair.update(NOW, SubscriptionCommand::Full, "1");
    pair.update(NOW, SubscriptionCommand::Full, "2");
    let mut sent = Vec::new();
    for second in 0..20 {
        pair.b.device.tick(secs(second));
        sent.extend(asked(&pair.b.messages()));
    }
    assert_eq!(sent.len(), 3, "the second update never overtakes the first");
    assert_eq!(pair.noted(), ["s0 ended"]);
    assert_eq!(pair.b.device.subscribers().count(), 0);
}

#[test]
fn b7_an_invalid_muid_ends_subscriptions_without_a_message() {
    let (mut pair, _) = Pair::subscribed();
    let gone = Message::InvalidateMuid {
        target: pair.b.muid(),
    };
    tell(NOW, &pair.b, &mut pair.a, &gone);
    assert!(pair.a.events.take().contains(&"subscription ended".into()));
    assert!(pair.ids().is_empty() && asked(&pair.a.messages()).is_empty());

    let gone = Message::InvalidateMuid {
        target: pair.a.muid(),
    };
    tell(NOW, &pair.a, &mut pair.b, &gone);
    assert_eq!(pair.noted(), ["s0 ended"]);
    assert!(asked(&pair.b.messages()).is_empty());
}

#[test]
fn b7_only_known_devices_have_subscriptions_syrp_choice() {
    let (mut pair, _) = Pair::subscribed();
    pair.b.device.send_discovery(NOW);
    pair.pump(NOW);
    pair.update(secs(4), SubscriptionCommand::Full, "still here");
    pair.pump(secs(4));
    assert!(pair.a.events.take().contains(&"full still here".into()));

    // Now a does not answer. In the first 3 s it may still do so.
    pair.b.device.send_discovery(secs(5));
    pair.b.sent();
    let start = PropertyChunk::single(
        RequestId::default(),
        br#"{"command":"start","resource":"Mode"}"#,
    );
    for (now, status) in [(5, "341"), (8, "403")] {
        let message = Message::PropertySubscribe(start.clone());
        tell(secs(now), &pair.a, &mut pair.b, &message);
        let sent = pair.b.messages();
        let Message::PropertySubscribeReply(reply) = &sent[0].message else {
            panic!("{sent:?}")
        };
        assert!(String::from_utf8_lossy(&reply.header).contains(status));
        assert_eq!(pair.b.device.subscribers().count(), usize::from(now == 5));
    }
    assert_eq!(pair.noted(), ["s0 ended"]);
}

#[test]
fn b7_one_device_has_128_subscriptions_syrp_choice() {
    let (mut pair, _) = Pair::subscribed();
    for _ in 0..200 {
        let start = PropertyChunk::single(
            RequestId::default(),
            br#"{"command":"start","resource":"Mode"}"#,
        );
        tell(
            NOW,
            &pair.a,
            &mut pair.b,
            &Message::PropertySubscribe(start),
        );
    }
    assert_eq!(pair.b.device.subscribers().count(), 128);
    let sent = pair.b.messages();
    let Message::PropertySubscribeReply(last) = &sent[199].message else {
        panic!("{:?}", sent[199])
    };
    assert_eq!(last.header, br#"{"status":343}"#);
}

#[test]
fn b7_messages_about_unknown_subscriptions_are_refused_syrp_choice() {
    let (mut pair, _) = Pair::subscribed();
    let id = RequestId::new(9).unwrap();
    for (header, status) in [
        (r#"{"command":"full","subscribeId":"s7"}"#, 404),
        (r#"{"command":"end","subscribeId":"s7"}"#, 404),
        (r#"{"command":"full"}"#, 404),
        (r#"{"command":"start"}"#, 400),
        (r#"{"command":"start","resource":"Secret"}"#, 405),
        (r#"{"command":"dance"}"#, 400),
    ] {
        let message = PropertyChunk::single(id, header.as_bytes());
        tell(
            NOW,
            &pair.a,
            &mut pair.b,
            &Message::PropertySubscribe(message),
        );
        let sent = pair.b.messages();
        let Message::PropertySubscribeReply(chunk) = &sent[0].message else {
            panic!("{header}: {sent:?}")
        };
        let reply = PropertyReplyHeader::parse(&chunk.header).unwrap();
        assert_eq!((reply.status, chunk.request_id), (status, id), "{header}");
    }
    assert_eq!(pair.b.device.subscribers().count(), 1);
    assert_eq!(pair.ids(), ["s0"]);
    // A reply that accepts but brings no id is of no use.
    pair.begin("Mode").unwrap();
    let id = asked(&pair.a.messages())[0].0;
    let accepted = Message::PropertySubscribeReply(chunk(id, 1, 1, b""));
    tell(NOW, &pair.b, &mut pair.a, &accepted);
    assert_eq!(pair.a.events.take(), ["subscription ended"]);
}
