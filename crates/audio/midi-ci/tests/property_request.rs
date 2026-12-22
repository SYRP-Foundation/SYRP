// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: requests to other devices.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::property::{NOW, chunk, data, nak_sent, pair, pair_with, tell, with_properties};
use common::{Station, options, pump};
use syrp_midi_ci::property::{
    PropertyDelegate, PropertyExchangeError, PropertyExchangeResult, PropertyReply,
    PropertyRequestHeader, status,
};
use syrp_midi_ci::{
    Acknowledgement, Encoding, Message, MidiCiError, Muid, PropertyCapabilities, PropertyChunk,
    RequestId,
};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// Where a request's result ends up.
#[derive(Clone, Default)]
struct Slot(Arc<Mutex<Option<PropertyExchangeResult>>>);

impl Slot {
    fn done(&self) -> impl FnOnce(PropertyExchangeResult) + Send + 'static {
        let slot = self.0.clone();
        move |result| *slot.lock().unwrap() = Some(result)
    }
    fn take(&self) -> Option<PropertyExchangeResult> {
        self.0.lock().unwrap().take()
    }
    fn error(&self) -> Option<PropertyExchangeError> {
        self.take()?.err()
    }
    fn status(&self) -> Option<u16> {
        Some(self.take()?.unwrap().header.status)
    }
}

/// Asks b for "Data" and returns the slot and the request id. b does not hear it.
fn asked(a: &mut Station, b: &Station) -> (Slot, RequestId) {
    let slot = Slot::default();
    let key = a
        .device
        .get_property(NOW, b.muid(), &data(), slot.done())
        .unwrap();
    a.sent();
    (slot, key.id())
}

#[test]
fn b6_get_and_set_carry_data_in_every_encoding() {
    let (mut a, mut b) = pair();
    let big: Vec<u8> = (0..20_000u32).map(|n| (n * n % 251) as u8).collect();
    for encoding in [Encoding::Mcoded7, Encoding::ZlibMcoded7, Encoding::Ascii] {
        if encoding == Encoding::ZlibMcoded7 && !cfg!(feature = "zlib") {
            continue;
        }
        let body: Vec<u8> = match encoding {
            Encoding::Ascii => big.iter().map(|byte| byte & 0x7F).collect(),
            _ => big.clone(),
        };
        let mut header = data();
        header.mutual_encoding = encoding;
        let slot = Slot::default();
        let id = b.muid();
        a.device
            .set_property(NOW, id, &header, &body, slot.done())
            .unwrap();
        let log = pump(NOW, &mut [&mut a, &mut b]);
        let compressed = encoding == Encoding::ZlibMcoded7;
        assert!(compressed || log.len() > 40, "the body needs many chunks");
        assert_eq!(slot.status(), Some(status::ACCEPTED));
        a.device
            .get_property(NOW, id, &header, slot.done())
            .unwrap();
        pump(NOW, &mut [&mut a, &mut b]);
        let reply = slot.take().unwrap().unwrap();
        assert_eq!((reply.header.status, reply.body == body), (200, true));
    }
    let mut unknown = data();
    unknown.resource = "Other".into();
    let slot = Slot::default();
    a.device
        .get_property(NOW, b.muid(), &unknown, slot.done())
        .unwrap();
    pump(NOW, &mut [&mut a, &mut b]);
    assert_eq!(slot.status(), Some(status::NOT_FOUND));
}

#[test]
fn b6_capabilities_are_negotiated_before_the_first_request() {
    let mut second = with_properties(2);
    second.max_property_requests = 2;
    let (mut a, mut b) = pair_with(second);
    let id = b.muid();
    let slots = [Slot::default(), Slot::default(), Slot::default()];
    let ask = |a: &mut Station, n: usize| {
        let result = a.device.get_property(NOW, id, &data(), slots[n].done());
        result.map(|key| key.id().get())
    };
    assert_eq!(a.device.property_capabilities(id), None);
    assert_eq!(ask(&mut a, 0), Ok(0));
    // One request until the limit is known, then two.
    assert_eq!(ask(&mut a, 1), Err(MidiCiError::TooManyRequests));
    let log = pump(NOW, &mut [&mut a, &mut b]);
    assert!(matches!(log[0].message, Message::PropertyCapabilities(_)));
    assert!(matches!(log[1].message, Message::PropertyGet(_)));
    let limits = PropertyCapabilities {
        simultaneous_requests: 2,
        major: 0,
        minor: 0,
    };
    assert_eq!(a.device.property_capabilities(id), Some(limits));
    assert_eq!(slots[0].status(), Some(200));
    assert_eq!((ask(&mut a, 0), ask(&mut a, 1)), (Ok(1), Ok(2)));
    assert_eq!(ask(&mut a, 2), Err(MidiCiError::TooManyRequests));
    let log = pump(NOW, &mut [&mut a, &mut b]);
    assert_eq!(log.len(), 4, "the limits are known now");
}

#[test]
fn b6_request_ids_in_flight_are_never_reused() {
    let mut second = with_properties(2);
    second.max_property_requests = 127;
    let (mut a, mut b) = pair_with(second);
    let id = b.muid();
    a.device.send_property_capabilities_inquiry(id).unwrap();
    pump(NOW, &mut [&mut a, &mut b]);
    let waiting = Slot::default();
    let first = a
        .device
        .get_property(NOW, id, &data(), waiting.done())
        .unwrap();
    a.sent(); // lost on the way
    for _ in 0..300 {
        let slot = Slot::default();
        let key = a
            .device
            .get_property(NOW, id, &data(), slot.done())
            .unwrap();
        assert_ne!(key.id(), first.id());
        pump(NOW, &mut [&mut a, &mut b]);
        assert_eq!(slot.status(), Some(200));
    }
    assert!(waiting.take().is_none());
    // An old key does not reach a newer request.
    assert!(a.device.abort_property_request(first));
    assert!(!a.device.abort_property_request(first));
    assert_eq!(nak_sent(&a), (0x34, 0x20, 1));
    assert!(waiting.take().is_none());
}

#[test]
fn b6_requests_time_out_after_three_seconds() {
    let (mut a, b) = pair();
    let (slot, _) = asked(&mut a, &b);
    a.device.tick(Duration::from_millis(2999));
    assert!(slot.take().is_none());
    a.device.tick(secs(3));
    assert_eq!(slot.error(), Some(PropertyExchangeError::Timeout));
    assert_eq!(nak_sent(&a), (0x34, 0x42, 0));

    // An ACK adds time, and so does the notify message of older devices.
    let (mut a, b) = pair();
    let (slot, id) = asked(&mut a, &b);
    let mut wait = Acknowledgement::new(0x34, 0x10, 0x3C);
    wait.details[0] = id.get();
    tell(NOW, &b, &mut a, &Message::Ack(wait));
    a.device.tick(Duration::from_millis(8999));
    let notify = PropertyChunk::single(id, br#"{"status":100}"#);
    tell(NOW, &b, &mut a, &Message::PropertyNotify(notify));
    a.device.tick(Duration::from_millis(11_999));
    assert!(slot.take().is_none());
    // Every chunk starts the time again.
    tell(
        NOW,
        &b,
        &mut a,
        &Message::PropertyGetReply(chunk(id, 2, 1, b"[")),
    );
    a.device.tick(Duration::from_millis(14_998));
    assert!(slot.take().is_none());
    a.device.tick(secs(15));
    assert_eq!(slot.error(), Some(PropertyExchangeError::Timeout));
}

#[test]
fn b6_a_request_ends_when_the_other_device_says_so() {
    use PropertyExchangeError::{Refused, Terminated, Timeout};
    fn nak(status: u8, id: RequestId) -> Acknowledgement {
        let mut nak = Acknowledgement::new(0x34, status, 0);
        nak.details[0] = id.get();
        nak
    }
    fn notify(json: &[u8], id: RequestId) -> Message {
        Message::PropertyNotify(PropertyChunk::single(id, json))
    }
    let busy = nak(0x43, RequestId::default());
    type Tell = fn(RequestId) -> Message;
    let cases: [(Tell, _); 5] = [
        (|id| Message::Nak(nak(0x20, id)), Terminated),
        (|id| Message::Nak(nak(0x42, id)), Timeout),
        (|id| Message::Nak(nak(0x43, id)), Refused(busy)),
        (|id| notify(br#"{"status":144}"#, id), Terminated),
        (|id| notify(br#"{"status":408}"#, id), Timeout),
    ];
    for (message, error) in cases {
        let (mut a, b) = pair();
        let (slot, id) = asked(&mut a, &b);
        let other = RequestId::new(id.get() + 1).unwrap();
        tell(NOW, &b, &mut a, &message(other));
        assert!(slot.take().is_none(), "it was about another request");
        tell(NOW, &b, &mut a, &message(id));
        assert_eq!(slot.error(), Some(error));
    }
}

/// Both devices have a request with the same id: a gets, b sets.
#[test]
fn b6_a_nak_ends_the_request_that_it_is_about() {
    let (mut a, b) = pair();
    let (slot, id) = asked(&mut a, &b);
    let set = PropertyChunk {
        total_chunks: 2,
        ..PropertyChunk::single(id, br#"{"resource":"Data"}"#)
    };
    let nak = |sub_id, status| {
        let mut nak = Acknowledgement::new(sub_id, status, 0);
        nak.details[0] = id.get();
        Message::Nak(nak)
    };
    tell(NOW, &b, &mut a, &Message::PropertySet(set));
    // b, which answers the get, ends it. Its own request goes on.
    tell(NOW, &b, &mut a, &nak(0x34, 0x20));
    assert_eq!(slot.error(), Some(PropertyExchangeError::Terminated));
    assert_eq!(a.device.incoming_property_requests(), 1);
    // b gives up its own.
    tell(NOW, &b, &mut a, &nak(0x36, 0x42));
    assert_eq!(a.device.incoming_property_requests(), 0);
}

#[test]
fn b6_damaged_replies_are_errors() {
    use PropertyExchangeError::{Damaged, TooLarge};
    let coded = br#"{"status":200,"mutualEncoding":"Mcoded7"}"#;
    let id = RequestId::default();
    let cases = [
        (
            vec![chunk(id, 3, 1, b"["), chunk(id, 3, 3, b"]")],
            Damaged,
            Some(0x21),
        ),
        (
            vec![chunk(id, 3, 1, b"["), chunk(id, 3, 0, b"")],
            Damaged,
            None,
        ),
        (vec![PropertyChunk::single(id, b"{}")], Damaged, None),
        (
            vec![PropertyChunk {
                body: vec![0],
                ..PropertyChunk::single(id, coded)
            }],
            Damaged,
            None,
        ),
        (vec![chunk(id, 1, 1, &[b' '; 2000])], TooLarge, Some(0x20)),
    ];
    for (chunks, error, status) in cases {
        let mut first = with_properties(1);
        first.max_property_size = 1000;
        let (_, b) = pair();
        let mut a = Station::new(first, 1);
        let discovery = Message::Discovery {
            info: Default::default(),
            output_path_id: 0,
        };
        tell(NOW, &b, &mut a, &discovery);
        let (slot, asked) = asked(&mut a, &b);
        assert_eq!(asked, id);
        for chunk in chunks {
            tell(NOW, &b, &mut a, &Message::PropertyGetReply(chunk));
        }
        assert_eq!(slot.error(), Some(error));
        match status {
            Some(status) => assert_eq!(nak_sent(&a).1, status),
            None => assert!(a.sent().is_empty()),
        }
    }
}

#[test]
fn b6_replies_that_do_not_fit_are_refused() {
    struct Wordy(usize);
    impl PropertyDelegate for Wordy {
        fn get(&mut self, _: Muid, _: &PropertyRequestHeader) -> PropertyReply {
            let mut reply = PropertyReply::with_status(status::FORBIDDEN);
            reply.header.message = "x".repeat(self.0);
            reply.body = vec![0x80; usize::from(self.0 == 0)];
            reply
        }
    }
    let (mut a, mut b) = pair();
    let slot = Slot::default();
    b.device.set_property_delegate(Box::new(Wordy(600)));
    a.device
        .get_property(NOW, b.muid(), &data(), slot.done())
        .unwrap();
    pump(NOW, &mut [&mut a, &mut b]);
    let error = slot.error();
    assert!(matches!(error, Some(PropertyExchangeError::Refused(nak)) if nak.status == 0));
    // A body that its encoding cannot hold is the delegate's mistake.
    b.device.set_property_delegate(Box::new(Wordy(0)));
    a.device
        .get_property(NOW, b.muid(), &data(), slot.done())
        .unwrap();
    pump(NOW, &mut [&mut a, &mut b]);
    assert_eq!(slot.status(), Some(status::INTERNAL_ERROR));

    // The local errors.
    let mut long = data();
    long.res_id = "x".repeat(600);
    let id = b.muid();
    let result = a.device.get_property(NOW, id, &long, |_| {});
    assert_eq!(result.err(), Some(MidiCiError::MessageTooLarge));
    let result = a.device.set_property(NOW, id, &data(), &[0x80], |_| {});
    assert_eq!(result.err(), Some(MidiCiError::InvalidEncoding));
    assert!(a.sent().is_empty());
}

#[test]
fn b6_requests_end_with_their_device() {
    let lost = Some(PropertyExchangeError::DeviceLost);
    let (mut a, b) = pair();
    let (slot, _) = asked(&mut a, &b);
    let gone = Message::InvalidateMuid { target: b.muid() };
    tell(NOW, &b, &mut a, &gone);
    assert_eq!(slot.error(), lost);
    // The same when this device loses its own MUID.
    let (mut a, b) = pair();
    let (slot, _) = asked(&mut a, &b);
    let gone = Message::InvalidateMuid { target: a.muid() };
    tell(NOW, &b, &mut a, &gone);
    assert_eq!(slot.error(), lost);
}

#[test]
fn b6_a_device_without_the_feature_refuses_requests() {
    let (mut a, mut b) = pair_with(options(2));
    let slot = Slot::default();
    a.device
        .get_property(NOW, b.muid(), &data(), slot.done())
        .unwrap();
    pump(NOW, &mut [&mut a, &mut b]);
    let error = slot.error();
    assert!(matches!(error, Some(PropertyExchangeError::Refused(nak)) if nak.status == 1));
}

#[test]
fn b6_a_device_with_too_many_requests_is_an_error() {
    let (mut a, b) = pair();
    let (slot, id) = asked(&mut a, &b);
    let reply = PropertyChunk::single(id, br#"{"status":343}"#);
    tell(NOW, &b, &mut a, &Message::PropertyGetReply(reply));
    assert_eq!(slot.error(), Some(PropertyExchangeError::TooManyRequests));
}
