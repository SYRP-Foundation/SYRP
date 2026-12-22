// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: messages, bundles and the wire format.

use proptest::prelude::*;
use syrp_osc::{
    Diagnostic, MAX_BUNDLE_DEPTH, OscArgument, OscBundle, OscColour, OscError, OscMessage,
    OscPacket, OscTimeTag,
};

#[test]
fn b3_encodes_the_specification_examples() {
    let mut a = OscMessage::parse("/oscillator/4/frequency").unwrap();
    a.add_float32(440.0);
    let a_bytes: &[u8] = b"/oscillator/4/frequency\0,f\0\0\x43\xdc\0\0";
    let mut b = OscMessage::parse("/foo").unwrap();
    b.add_int32(1000)
        .add_int32(-1)
        .add_string("hello")
        .add_float32(1.234)
        .add_float32(5.678);
    let b_bytes: &[u8] = b"/foo\0\0\0\0,iisff\0\0\x00\x00\x03\xe8\xff\xff\xff\xff\
        hello\0\0\0\x3f\x9d\xf3\xb6\x40\xb5\xb2\x2d";
    for (message, bytes) in [(a, a_bytes), (b, b_bytes)] {
        let packet = OscPacket::from(message);
        assert_eq!(packet.encode().unwrap(), bytes);
        assert_eq!(OscPacket::decode(bytes).unwrap(), packet);
    }
}

#[test]
fn b3_encodes_blobs_colours_and_bundles() {
    let mut m = OscMessage::parse("/b").unwrap();
    m.add_blob(vec![1, 2, 3, 4, 5])
        .add_colour(OscColour::from_u32(0x0102_0304));
    let m_bytes: &[u8] = b"/b\0\0,br\0\0\0\0\x05\x01\x02\x03\x04\x05\0\0\0\x01\x02\x03\x04";
    let mut bundle = OscBundle::default();
    bundle.add_element(m).add_element(OscBundle::default());
    let mut expected = b"#bundle\0\0\0\0\0\0\0\0\x01\0\0\0\x18".to_vec();
    expected.extend_from_slice(m_bytes);
    expected.extend_from_slice(b"\0\0\0\x10#bundle\0\0\0\0\0\0\0\0\x01");
    let packet = OscPacket::from(bundle);
    assert_eq!(packet.encode().unwrap(), expected);
    assert_eq!(OscPacket::decode(&expected).unwrap(), packet);
}

#[test]
fn b3_malformed_packets_are_coded_format_errors() {
    let bad: &[&[u8]] = &[
        b"",
        b"abcd",
        b"/a\0",
        b"/a\0\0",
        b"/a\0x,\0\0\0",
        b"/a b\0\0\0\0,\0\0\0",
        b"/a\0\0i\0\0\0",
        b"/a\0\0,h\0\0\0\0\0\0\0\0\0\0",
        b"/a\0\0,i\0\0",
        b"/a\0\0,\0\0\0\0\0\0\0",
        b"/a\0\0,s\0\0abcd",
        b"/a\0\0,s\0\0\xff\0\0\0",
        b"/a\0\0,b\0\0\xff\xff\xff\xff",
        b"/a\0\0,b\0\0\0\0\0\x08abcd",
        b"/a\0\0,b\0\0\0\0\0\x01a\0\0x",
        b"#bundle\0\0\0\0\0",
        b"#bundlx\0\0\0\0\0\0\0\0\x01",
        b"#bundle\0\0\0\0\0\0\0\0\x01\0\0\0\x00",
        b"#bundle\0\0\0\0\0\0\0\0\x01\0\0\0\x02ab\0\0",
        b"#bundle\0\0\0\0\0\0\0\0\x01\0\0\0\x0c/a\0\0,\0\0\0",
    ];
    for bytes in bad {
        let err = OscPacket::decode(bytes).expect_err(&format!("{bytes:?}"));
        assert!(matches!(err, OscError::Format { .. }), "{err}");
        assert_eq!(err.code().as_str(), "SYRP-OSC-0003");
        assert!(err.hint().is_some());
    }
}

fn nested(depth: usize) -> OscBundle {
    let mut bundle = OscBundle::default();
    for _ in 1..depth {
        let mut outer = OscBundle::default();
        outer.add_element(bundle);
        bundle = outer;
    }
    bundle
}

#[test]
fn b3_bundle_depth_and_nul_strings_are_limited() {
    let deepest = OscPacket::from(nested(MAX_BUNDLE_DEPTH));
    let bytes = deepest.encode().unwrap();
    assert_eq!(OscPacket::decode(&bytes).unwrap(), deepest);
    let too_deep = OscPacket::from(nested(MAX_BUNDLE_DEPTH + 1)).encode();
    assert!(matches!(too_deep, Err(OscError::Encode { .. })));

    let mut hostile = b"#bundle\0\0\0\0\0\0\0\0\x01".to_vec();
    hostile.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
    hostile.extend_from_slice(&bytes);
    assert!(OscPacket::decode(&hostile).is_err());

    let mut m = OscMessage::parse("/a").unwrap();
    m.add_string("a\0b");
    let err = OscPacket::from(m).encode().unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-OSC-0004");
}

fn argument() -> impl Strategy<Value = OscArgument> {
    prop_oneof![
        any::<i32>().prop_map(OscArgument::int32),
        (-1.0e9_f32..1.0e9).prop_map(OscArgument::float32),
        "[^\0]{0,9}".prop_map(OscArgument::string),
        proptest::collection::vec(any::<u8>(), 0..9).prop_map(OscArgument::blob),
        any::<u32>().prop_map(|v| OscArgument::colour(OscColour::from_u32(v))),
    ]
}

fn packet() -> impl Strategy<Value = OscPacket> {
    let message = (
        "/[a-z?*]{0,6}(/[a-z]{1,4}){0,2}",
        proptest::collection::vec(argument(), 0..6),
    )
        .prop_map(|(pattern, args)| {
            let mut m = OscMessage::parse(&pattern).unwrap();
            for a in args {
                m.add_argument(a);
            }
            OscPacket::from(m)
        });
    message.prop_recursive(3, 16, 4, |element| {
        (any::<u64>(), proptest::collection::vec(element, 0..4)).prop_map(|(tag, elements)| {
            let mut bundle = OscBundle::new(OscTimeTag::from_raw(tag));
            for e in elements {
                bundle.add_element(e);
            }
            OscPacket::from(bundle)
        })
    })
}

proptest! {
    #[test]
    fn b3_encode_then_decode_is_identity(packet in packet()) {
        let bytes = packet.encode().unwrap();
        prop_assert_eq!(bytes.len() % 4, 0);
        prop_assert_eq!(OscPacket::decode(&bytes).unwrap(), packet);
    }

    #[test]
    fn b3_decoding_random_bytes_never_panics(
        bytes in proptest::collection::vec(any::<u8>(), 0..96),
        prefix in prop_oneof![Just(&b""[..]), Just(&b"/a\0\0,"[..]), Just(&b"#bundle\0"[..])],
    ) {
        let _ = OscPacket::decode(&[prefix, &bytes].concat());
    }

    #[test]
    fn b3_damaged_packets_never_panic(packet in packet(), at in any::<prop::sample::Index>(), byte: u8) {
        let mut bytes = packet.encode().unwrap();
        let i = at.index(bytes.len());
        bytes[i] = byte;
        let _ = OscPacket::decode(&bytes);
    }
}
