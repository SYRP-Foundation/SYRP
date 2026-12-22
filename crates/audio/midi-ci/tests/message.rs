// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: the message model, parser and writer.

use proptest::collection::vec;
use proptest::prelude::*;
use syrp_midi_ci::{
    Acknowledgement, ChannelInGroup, DeviceFeatures, DeviceIdentity, DeviceInfo, Header, Message,
    MessageReport, MidiCiError, Muid, Parsed, Profile, PropertyCapabilities, PropertyChunk,
    RequestId,
};

/// The header fields after the sub-id: version, source 1, destination 2.
fn payload(sub_id: u8, version: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x7E, 0x7F, 0x0D, sub_id, version, 1, 0, 0, 0, 2, 0, 0, 0];
    bytes.extend(body);
    bytes
}

fn header() -> Header {
    let muid = |value| Muid::new(value).unwrap();
    Header::new(ChannelInGroup::WHOLE_BLOCK, muid(1), muid(2))
}

const IDENTITY: DeviceIdentity = DeviceIdentity {
    manufacturer: [0x7D, 0, 0],
    family: [1, 2],
    model: [3, 4],
    revision: [5, 6, 7, 8],
};
const INFO: DeviceInfo = DeviceInfo {
    identity: IDENTITY,
    features: DeviceFeatures::PROPERTIES,
    max_sysex_size: 512,
};
const PROFILE: Profile = Profile([0x7E, 1, 2, 3, 4]);

/// Byte layouts written by hand from the tables of M2-101-UM.
#[test]
#[rustfmt::skip]
fn b1_messages_match_the_specification_tables() {
    let table_6 = [0x7D, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0x08, 0, 4, 0, 0, 9];
    let nak = Acknowledgement {
        details: [1, 2, 0, 0, 0],
        text: b"hi".to_vec(),
        ..Acknowledgement::new(0x34, 0x43, 5)
    };
    let chunk = PropertyChunk {
        total_chunks: 300,
        body: b"abc".to_vec(),
        ..PropertyChunk::single(RequestId::new(7).unwrap(), b"{}")
    };
    let report = MessageReport { system: 1, channel: 2, note: 3 };
    let profile = PROFILE;
    let cases: Vec<(u8, &[u8], Message)> = vec![
        (0x70, &table_6, Message::Discovery { info: INFO, output_path_id: 9 }),
        (0x7F, &[0x34, 0x43, 5, 1, 2, 0, 0, 0, 2, 0, b'h', b'i'], Message::Nak(nak)),
        (
            0x21,
            &[1, 0, 0x7E, 1, 2, 3, 4, 0, 0],
            Message::ProfileInquiryReply { enabled: vec![profile], disabled: vec![] },
        ),
        (0x22, &[0x7E, 1, 2, 3, 4, 0, 1], Message::ProfileOn { profile, channels: 128 }),
        (0x23, &[0x7E, 1, 2, 3, 4, 0, 0], Message::ProfileOff { profile }),
        (
            0x2F,
            &[0x7E, 1, 2, 3, 4, 2, 0, 0, 0, 8, 9],
            Message::ProfileSpecificData { profile, data: vec![8, 9] },
        ),
        (
            0x35,
            &[7, 2, 0, b'{', b'}', 44, 2, 1, 0, 3, 0, b'a', b'b', b'c'],
            Message::PropertyGetReply(chunk),
        ),
        (0x42, &[0x7F, 1, 0, 2, 3], Message::MessageReportInquiry { control: 0x7F, report }),
    ];
    for (sub_id, body, message) in cases {
        let bytes = payload(sub_id, 2, body);
        let parsed = Message::parse(&bytes).unwrap();
        assert_eq!((&parsed.header, &parsed.message), (&header(), &message));
        assert_eq!(message.sub_id(), sub_id);
        let mut out = vec![0xAA];
        message.write(&header(), &mut out).unwrap();
        assert_eq!(out[1..], bytes);
        // Every field is needed, and fields of a later version are ignored.
        for len in 0..bytes.len() {
            assert!(
                Message::parse(&bytes[..len]).is_err(),
                "{sub_id:#x} cut to {len}"
            );
        }
        let mut longer = payload(sub_id, 3, body);
        longer.extend([1, 2, 3]);
        assert_eq!(Message::parse(&longer).unwrap().message, message);
    }
}

#[test]
fn b1_version_1_messages_get_defaults() {
    let parse = |sub_id, body: &[u8]| Message::parse(&payload(sub_id, 1, body)).unwrap().message;
    let identity = [0x7D, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0x08, 0, 4, 0, 0];
    let reply = Message::DiscoveryReply {
        info: INFO,
        output_path_id: 0,
        function_block: 0x7F,
    };
    assert_eq!(parse(0x71, &identity), reply);
    assert_eq!(parse(0x7F, &[]), Message::Nak(Acknowledgement::default()));
    let on = Message::ProfileOn {
        profile: PROFILE,
        channels: 0,
    };
    assert_eq!(parse(0x22, &PROFILE.0), on);
    let capabilities = Message::PropertyCapabilities(PropertyCapabilities {
        simultaneous_requests: 4,
        ..Default::default()
    });
    assert_eq!(parse(0x30, &[4]), capabilities);

    // The same messages of version 2 are incomplete.
    for (sub_id, body) in [
        (0x71, &identity[..]),
        (0x7F, &[]),
        (0x22, &PROFILE.0),
        (0x30, &[4]),
    ] {
        let malformed = Err(MidiCiError::Malformed);
        assert_eq!(Message::parse(&payload(sub_id, 2, body)), malformed);
    }
    // Written with a version 1 header, the new fields are left out.
    let mut out = Vec::new();
    let v1 = Header {
        version: 1,
        ..header()
    };
    reply.write(&v1, &mut out).unwrap();
    assert_eq!(out, payload(0x71, 1, &identity));
}

#[test]
fn b1_unknown_messages_are_generic() {
    // 0x10 is the deprecated Initiate Protocol Negotiation, 0x55 is reserved.
    for sub_id in [0x10, 0x32, 0x45, 0x55] {
        let message = Message::parse(&payload(sub_id, 2, &[1, 2]))
            .unwrap()
            .message;
        let body = vec![1, 2];
        assert_eq!(message, Message::Generic { sub_id, body });
    }
}

#[test]
fn b1_bad_payloads_are_coded_errors() {
    let good = payload(0x20, 2, &[]);
    let framed = |start: &[u8], end: &[u8]| [start, &good, end].concat();
    assert!(Message::parse(&framed(&[0xF0], &[0xF7])).is_ok());
    let malformed = Err(MidiCiError::Malformed);
    assert_eq!(Message::parse(&framed(&[0xF0], &[])), malformed);
    assert_eq!(Message::parse(&framed(&[], &[0xF7])), malformed);

    let with = |index: usize, value| {
        let mut bytes = good.clone();
        bytes[index] = value;
        Message::parse(&bytes)
    };
    assert_eq!(with(0, 0x7F), Err(MidiCiError::NotMidiCi));
    assert_eq!(with(2, 0x06), Err(MidiCiError::NotMidiCi));
    assert_eq!(Message::parse(&[]), Err(MidiCiError::NotMidiCi));
    assert_eq!(with(1, 0x10), malformed); // a reserved device id
    assert_eq!(with(7, 0x80), malformed);
    for version in [0, 0x10, 0x42] {
        assert_eq!(with(4, version), Err(MidiCiError::UnsupportedVersion));
    }
    // More profiles than there are bytes.
    let greedy = payload(0x21, 2, &[0x7F, 0x7F, 1, 2, 3, 4, 5]);
    assert_eq!(Message::parse(&greedy), malformed);
}

#[test]
fn b1_values_that_do_not_fit_are_not_written() {
    let too_long = Message::EndpointReply {
        status: 0,
        data: vec![0; 1 << 14],
    };
    let not_7bit = Message::ProfileAdded {
        profile: Profile([0x80, 0, 0, 0, 0]),
    };
    let bad_version = Header {
        version: 16,
        ..header()
    };
    let mut out = vec![1, 2];
    for (message, header) in [
        (&too_long, header()),
        (&not_7bit, header()),
        (&Message::ProfileInquiry, bad_version),
    ] {
        let result = message.write(&header, &mut out);
        assert_eq!(result, Err(MidiCiError::ValueOutOfRange));
        assert_eq!(out, [1, 2]);
    }
}

fn data() -> impl Strategy<Value = Vec<u8>> {
    vec(0u8..0x80, 0..40)
}

fn number<const N: usize>() -> impl Strategy<Value = [u8; N]> {
    vec(0u8..0x80, N).prop_map(|v| v.try_into().unwrap())
}

/// Every message: random fields for each sub-id.
#[rustfmt::skip]
fn message() -> impl Strategy<Value = Message> {
    let parts = (
        number::<16>(),
        data(),
        data(),
        0u16..1 << 14,
        0u16..1 << 14,
        0u32..1 << 28,
        vec(number::<5>().prop_map(Profile), 0..4),
    );
    (0usize..33, parts).prop_map(|(kind, (b, data, more, small, other, large, profiles))| {
        let identity = DeviceIdentity {
            manufacturer: [b[0], b[1], b[2]],
            family: [b[3], b[4]],
            model: [b[5], b[6]],
            revision: [b[7], b[8], b[9], b[10]],
        };
        let features = DeviceFeatures::from_bits(b[11]).unwrap();
        let info = DeviceInfo { identity, features, max_sysex_size: large };
        let limits = PropertyCapabilities { simultaneous_requests: b[0], major: b[1], minor: b[2] };
        let profile = Profile([b[0], b[1], b[2], b[3], b[4]]);
        let ack = Acknowledgement {
            original_sub_id: b[5],
            status: b[6],
            status_data: b[7],
            details: profile.0,
            text: data.clone(),
        };
        let chunk = PropertyChunk {
            request_id: RequestId::new(b[0]).unwrap(),
            header: data.clone(),
            total_chunks: small,
            this_chunk: other,
            body: more,
        };
        let report = MessageReport {
            system: b[0],
            channel: b[1],
            note: b[2],
        };
        let (output_path_id, function_block) = (b[12], b[13]);
        let (status, target, channels) = (b[5], b[5], small);
        match kind {
            0 => Message::Discovery { info, output_path_id },
            1 => Message::DiscoveryReply { info, output_path_id, function_block },
            2 => Message::EndpointInquiry { status },
            3 => Message::EndpointReply { status, data },
            4 => Message::InvalidateMuid { target: Muid::new(large).unwrap() },
            5 => Message::Ack(ack),
            6 => Message::Nak(ack),
            7 => Message::ProfileInquiry,
            8 => Message::ProfileInquiryReply { enabled: profiles.clone(), disabled: vec![profile] },
            9 => Message::ProfileInquiryReply { enabled: vec![], disabled: profiles },
            10 => Message::ProfileOn { profile, channels },
            11 => Message::ProfileOff { profile },
            12 => Message::ProfileEnabled { profile, channels },
            13 => Message::ProfileDisabled { profile, channels },
            14 => Message::ProfileAdded { profile },
            15 => Message::ProfileRemoved { profile },
            16 => Message::ProfileDetailsInquiry { profile, target },
            17 => Message::ProfileDetailsReply { profile, target, data },
            18 => Message::ProfileSpecificData { profile, data },
            19 => Message::PropertyCapabilities(limits),
            20 => Message::PropertyCapabilitiesReply(limits),
            21 => Message::PropertyGet(chunk),
            22 => Message::PropertyGetReply(chunk),
            23 => Message::PropertySet(chunk),
            24 => Message::PropertySetReply(chunk),
            25 => Message::PropertySubscribe(chunk),
            26 => Message::PropertySubscribeReply(chunk),
            27 => Message::PropertyNotify(chunk),
            28 => Message::ProcessInquiry,
            29 => Message::ProcessInquiryReply { features: b[0] },
            30 => Message::MessageReportInquiry { control: b[3], report },
            31 => Message::MessageReportReply { report },
            _ => Message::MessageReportEnd,
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn b1_every_message_round_trips(
        message in message(),
        device_id in prop_oneof![0u8..16, Just(0x7E), Just(0x7F)],
        version in 2u8..16,
        source in 0u32..1 << 28,
        destination in 0u32..1 << 28,
    ) {
        let header = Header {
            address: ChannelInGroup::from_device_id(device_id).unwrap(),
            version,
            source: Muid::new(source).unwrap(),
            destination: Muid::new(destination).unwrap(),
        };
        let mut bytes = Vec::new();
        message.write(&header, &mut bytes).unwrap();
        prop_assert!(bytes.is_ascii());
        let known = !matches!(message, Message::Generic { .. });
        prop_assert!(known);
        prop_assert_eq!(Message::parse(&bytes).unwrap(), Parsed { header, message });
    }

    #[test]
    fn b1_random_payloads_never_panic(
        sub_id in 0u8..0x80,
        version in 0u8..0x80,
        body in vec(any::<u8>(), 0..80),
        noise in vec(any::<u8>(), 0..40),
    ) {
        if let Ok(Parsed { header, message }) = Message::parse(&payload(sub_id, version, &body)) {
            // What parses can be written, and reads back the same.
            let mut again = Vec::new();
            message.write(&header, &mut again).unwrap();
            prop_assert_eq!(Message::parse(&again).unwrap().message, message);
        }
        let _ = Message::parse(&noise);
    }
}
