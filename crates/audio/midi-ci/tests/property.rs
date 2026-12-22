// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: property exchange.

mod common;

use std::time::Duration;

use common::{Station, options, pump};
use syrp_midi_ci::property::{
    PropertyDelegate, PropertyReply, PropertyReplyHeader, PropertyRequestHeader, status,
};
use syrp_midi_ci::{
    Acknowledgement, ChannelInGroup, DeviceFeatures, DeviceOptions, Encoding, Header, Message,
    Muid, Parsed, PropertyCapabilities, PropertyChunk, RequestId,
};

const NOW: Duration = Duration::ZERO;

/// One resource, "Data", which can be read and written, in any encoding.
struct Store(Vec<u8>);

impl PropertyDelegate for Store {
    fn get(&mut self, _: Muid, header: &PropertyRequestHeader) -> PropertyReply {
        if header.resource != "Data" {
            return PropertyReply::with_status(status::NOT_FOUND);
        }
        let mutual_encoding = header.mutual_encoding;
        let header = PropertyReplyHeader {
            mutual_encoding,
            ..Default::default()
        };
        PropertyReply {
            header,
            body: self.0.clone(),
        }
    }
    fn set(&mut self, _: Muid, _: &PropertyRequestHeader, body: &[u8]) -> PropertyReplyHeader {
        self.0 = body.to_vec();
        PropertyReplyHeader::with_status(status::ACCEPTED)
    }
}

fn with_properties(model: u8) -> DeviceOptions {
    DeviceOptions {
        features: DeviceFeatures::PROPERTIES,
        max_sysex_size: 512,
        ..options(model)
    }
}

/// Two devices that know each other. The second one has a `Store`.
fn pair_with(second: DeviceOptions) -> (Station, Station) {
    let mut a = Station::new(with_properties(1), 1);
    let mut b = Station::new(second, 2);
    b.device
        .set_property_delegate(Box::new(Store(b"[1]".to_vec())));
    a.device.send_discovery(NOW);
    pump(NOW, &mut [&mut a, &mut b]);
    (a, b)
}

fn pair() -> (Station, Station) {
    pair_with(with_properties(2))
}

/// Hands `message` to `to` as if it came from `from`.
fn tell(now: Duration, from: &Station, to: &mut Station, message: &Message) {
    let header = Header::new(ChannelInGroup::WHOLE_BLOCK, from.muid(), to.muid());
    let mut bytes = Vec::new();
    message.write(&header, &mut bytes).unwrap();
    to.device.process_message(now, 0, &bytes).unwrap();
}

fn chunk(id: RequestId, total: u16, this: u16, body: &[u8]) -> PropertyChunk {
    let header: &[u8] = if this == 1 { br#"{"status":200}"# } else { b"" };
    PropertyChunk {
        total_chunks: total,
        this_chunk: this,
        body: body.to_vec(),
        ..PropertyChunk::single(id, header)
    }
}

/// The status of the only message `station` sent, which must be a NAK about a property.
fn nak_sent(station: &Station) -> (u8, u8, u8) {
    let sent = station.messages();
    let [Message::Nak(nak)] = &sent.iter().map(|p| p.message.clone()).collect::<Vec<_>>()[..]
    else {
        panic!("{sent:?}")
    };
    (nak.original_sub_id, nak.status, nak.status_data)
}

#[test]
fn b6_requests_beyond_the_limit_are_refused() {
    let mut second = with_properties(2);
    second.max_property_requests = 1;
    let (a, mut b) = pair_with(second);
    let ids = [3, 4].map(|n| RequestId::new(n).unwrap());
    let set = |id| {
        Message::PropertySet(PropertyChunk {
            total_chunks: 2,
            body: b"[".to_vec(),
            ..PropertyChunk::single(id, br#"{"resource":"Data"}"#)
        })
    };
    tell(NOW, &a, &mut b, &set(ids[0]));
    assert_eq!(b.device.incoming_property_requests(), 1);
    assert!(b.sent().is_empty());
    tell(NOW, &a, &mut b, &set(ids[1]));
    let refused = PropertyChunk::single(ids[1], br#"{"status":343}"#);
    assert_eq!(
        b.messages()[0].message,
        Message::PropertySetReply(refused.clone())
    );
    // The rest of the refused one is ignored. The first can end.
    tell(
        NOW,
        &a,
        &mut b,
        &Message::PropertySet(chunk(ids[1], 2, 2, b"]")),
    );
    assert!(b.sent().is_empty());
    tell(
        NOW,
        &a,
        &mut b,
        &Message::PropertySet(chunk(ids[0], 2, 2, b"]")),
    );
    let done = PropertyChunk::single(ids[0], br#"{"status":201}"#);
    assert_eq!(b.messages()[0].message, Message::PropertySetReply(done));
}

/// Requests of many devices, known or not, share one limit.
#[test]
fn b6_arriving_bodies_share_one_limit_syrp_choice() {
    let mut second = with_properties(2);
    second.max_property_size = 1000;
    let (_, mut b) = pair_with(second);
    let to = b.muid();
    let mut send = |from: u32, this_chunk: u16, size: usize| {
        let header: &[u8] = if this_chunk == 1 {
            br#"{"resource":"Data"}"#
        } else {
            b""
        };
        let set = Message::PropertySet(PropertyChunk {
            total_chunks: 2,
            this_chunk,
            body: vec![b' '; size],
            ..PropertyChunk::single(RequestId::default(), header)
        });
        let from = Muid::new(from).unwrap();
        let mut bytes = Vec::new();
        let header = Header::new(ChannelInGroup::WHOLE_BLOCK, from, to);
        set.write(&header, &mut bytes).unwrap();
        b.device.process_message(NOW, 0, &bytes).unwrap();
        let status = b.messages().first().map(|sent| match &sent.message {
            Message::PropertySetReply(chunk) => {
                PropertyReplyHeader::parse(&chunk.header).unwrap().status
            }
            other => panic!("{other:?}"),
        });
        (status, b.device.incoming_property_requests())
    };
    // 300 bytes each: the fourth does not fit, whoever sends it.
    for from in 1..=20 {
        let expected = if from <= 3 {
            (None, from as usize)
        } else {
            (Some(343), 3)
        };
        assert_eq!(send(from, 1, 300), expected, "device {from}");
    }
    // Later chunks count as well: 100 bytes are left.
    assert_eq!(send(1, 2, 101), (Some(343), 2));
    assert_eq!(send(2, 2, 400), (Some(201), 1));
    // What is too large alone is not worth another try.
    assert_eq!(send(3, 2, 701), (Some(413), 0));
    assert_eq!(send(4, 1, 1000), (None, 1));
}

#[test]
fn b6_a_request_that_changes_its_kind_gets_a_nak() {
    let (a, mut b) = pair();
    let id = RequestId::default();
    let first = PropertyChunk {
        total_chunks: 2,
        ..PropertyChunk::single(id, br#"{"resource":"Data"}"#)
    };
    tell(NOW, &a, &mut b, &Message::PropertyGet(first));
    let second = Message::PropertySet(chunk(id, 2, 2, b""));
    tell(NOW, &a, &mut b, &second);
    assert!(matches!(
        &b.messages()[..],
        [Parsed { message: Message::Nak(nak), .. }] if nak.original_sub_id == 0x36
    ));
    assert_eq!(b.device.incoming_property_requests(), 0);
}

#[test]
fn b6_bad_requests_get_a_status() {
    let mut second = with_properties(2);
    second.max_property_size = 100;
    let (a, mut b) = pair_with(second);
    let id = RequestId::default();
    let set = |header: &str, body: &[u8]| PropertyChunk {
        body: body.to_vec(),
        ..PropertyChunk::single(id, header.as_bytes())
    };
    let coded = r#"{"resource":"Data","mutualEncoding":"Mcoded7"}"#;
    for (request, status) in [
        (set("{}", b""), 400),
        (set(r#"{"resource":"Data","mutualEncoding":"x"}"#, b""), 415),
        (set(r#"{"resource":"Data","flowControl":true}"#, b""), 406),
        (set(coded, &[0x40]), 342),
        (set(r#"{"resource":"Data"}"#, &[0; 101]), 413),
        (
            PropertyChunk {
                this_chunk: 1,
                ..set(r#"{"resource":"Data"}"#, b"[]")
            },
            201,
        ),
    ] {
        tell(NOW, &a, &mut b, &Message::PropertySet(request));
        let json = format!("{{\"status\":{status}}}");
        let reply = PropertyChunk::single(id, json.as_bytes());
        let sent: Vec<_> = b.messages().into_iter().map(|p| p.message).collect();
        assert_eq!(sent, [Message::PropertySetReply(reply)]);
    }
    // Chunks that are out of order get a NAK.
    let first = PropertyChunk {
        total_chunks: 3,
        ..set("{}", b"")
    };
    tell(NOW, &a, &mut b, &Message::PropertySet(first));
    tell(NOW, &a, &mut b, &Message::PropertySet(chunk(id, 3, 3, b"")));
    assert_eq!(nak_sent(&b), (0x36, 0x21, 0));
}

#[test]
fn b6_capabilities_are_told_and_remembered() {
    let (mut a, mut b) = pair();
    let id = b.muid();
    assert_eq!(a.device.property_capabilities(id), None);
    a.device.send_property_capabilities_inquiry(id).unwrap();
    pump(NOW, &mut [&mut a, &mut b]);
    let limits = PropertyCapabilities {
        simultaneous_requests: 8,
        major: 0,
        minor: 0,
    };
    assert_eq!(a.device.property_capabilities(id), Some(limits));
    assert_eq!(b.device.property_capabilities(a.muid()), Some(limits));
}

#[test]
fn b6_a_large_resource_is_sent_in_chunks_that_fit() {
    let (a, mut b) = pair();
    let big: Vec<u8> = (0..20_000u32).map(|n| (n * n % 251) as u8).collect();
    b.device.set_property_delegate(Box::new(Store(big.clone())));
    let id = RequestId::new(9).unwrap();
    let header = br#"{"resource":"Data","mutualEncoding":"Mcoded7"}"#;
    let get = PropertyChunk::single(id, header);
    tell(NOW, &a, &mut b, &Message::PropertyGet(get));
    let sent = b.sent();
    assert!(sent.len() > 40);
    let mut body = Vec::new();
    for (index, (_, bytes)) in sent.iter().enumerate() {
        assert!(bytes.len() + 2 <= 512);
        let Message::PropertyGetReply(chunk) = Message::parse(bytes).unwrap().message else {
            panic!("{bytes:?}")
        };
        let numbers = (
            usize::from(chunk.this_chunk),
            usize::from(chunk.total_chunks),
        );
        assert_eq!((chunk.request_id, numbers), (id, (index + 1, sent.len())));
        assert_eq!(chunk.header.is_empty(), index > 0);
        body.extend(chunk.body);
    }
    assert!(Encoding::Mcoded7.decode(&body, big.len()).unwrap() == big);
}

/// After 3 seconds, or when the device that asked says so.
#[test]
fn b6_requests_that_stop_arriving_are_forgotten() {
    let id = RequestId::default();
    let part = PropertyChunk {
        total_chunks: 2,
        ..PropertyChunk::single(id, b"{}")
    };
    let notify = |json: &[u8]| Message::PropertyNotify(PropertyChunk::single(id, json));
    for end in [
        None,
        Some(Message::Nak(Acknowledgement::new(0x36, 0x20, 1))),
        Some(Message::Nak(Acknowledgement::new(0x36, 0x42, 0))),
        Some(notify(br#"{"status":144}"#)),
        Some(notify(br#"{"status":408}"#)),
        Some(Message::InvalidateMuid {
            target: pair().0.muid(),
        }),
    ] {
        let (a, mut b) = pair();
        tell(NOW, &a, &mut b, &Message::PropertySet(part.clone()));
        b.device.tick(Duration::from_millis(2999));
        assert_eq!(b.device.incoming_property_requests(), 1);
        match end {
            None => b.device.tick(Duration::from_secs(3)),
            Some(message) => tell(NOW, &a, &mut b, &message),
        }
        assert_eq!(b.device.incoming_property_requests(), 0);
        assert!(b.sent().is_empty());
    }
}

/// Refuses with a message of this many letters, or with 0, has a body that is not ASCII.
struct Wordy(usize);

impl PropertyDelegate for Wordy {
    fn get(&mut self, _: Muid, _: &PropertyRequestHeader) -> PropertyReply {
        let mut reply = PropertyReply::with_status(status::FORBIDDEN);
        reply.header.message = "x".repeat(self.0);
        reply.body = vec![0x80; usize::from(self.0 == 0)];
        reply
    }
}

#[test]
fn b6_replies_that_cannot_be_sent_are_refused() {
    let (a, mut b) = pair();
    let id = RequestId::default();
    let get = PropertyChunk::single(id, br#"{"resource":"Data"}"#);
    let get = Message::PropertyGet(get);
    b.device.set_property_delegate(Box::new(Wordy(600)));
    tell(NOW, &a, &mut b, &get);
    assert_eq!(nak_sent(&b), (0x34, 0, 0));
    // A body that its encoding cannot hold is the delegate's mistake.
    b.device.set_property_delegate(Box::new(Wordy(0)));
    tell(NOW, &a, &mut b, &get);
    let reply = PropertyChunk::single(id, br#"{"status":500}"#);
    assert_eq!(b.messages()[0].message, Message::PropertyGetReply(reply));
    // Without a delegate there is no resource, and without the feature no request.
    let mut without = Station::new(with_properties(3), 3);
    tell(NOW, &a, &mut without, &get);
    let reply = PropertyChunk::single(id, br#"{"status":404}"#);
    assert_eq!(
        without.messages()[0].message,
        Message::PropertyGetReply(reply)
    );
    let mut without = Station::new(options(3), 3);
    tell(NOW, &a, &mut without, &get);
    assert_eq!(nak_sent(&without), (0x34, 1, 0));
}
