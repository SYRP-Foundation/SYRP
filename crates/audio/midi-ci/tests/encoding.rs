// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 (addresses), B2 (7-bit encodings) and the error catalogue.

use proptest::prelude::*;
use syrp_error::Diagnostic;
use syrp_maths::Random;
use syrp_midi_ci::encoding::{
    escape_non_ascii, pack_u14, pack_u28, text_from_7bit, text_to_7bit, unpack_u14, unpack_u28,
};
use syrp_midi_ci::property::PropertyExchangeError;
use syrp_midi_ci::{
    Acknowledgement, ChannelAddress, ChannelInGroup, Encoding, Header, MidiCiError, Muid,
};

#[test]
fn b1_generated_muids_are_never_reserved_and_differ() {
    let mut random = Random::new(1);
    let muids: Vec<Muid> = (0..10_000).map(|_| Muid::generate(&mut random)).collect();
    assert!(muids.iter().all(|m| m.get() < 0x0FFF_FF00));
    // The whole 28-bit range is in use.
    assert!(muids.iter().any(|m| m.get() > 0x0F00_0000));
    assert!(muids.iter().any(|m| m.get() < 0x0100_0000));
    assert!(muids.windows(2).all(|pair| pair[0] != pair[1]));
}

#[test]
fn b1_addresses_map_to_device_ids() {
    for number in 1..=16 {
        let channel = ChannelInGroup::channel(number).unwrap();
        assert_eq!(channel.device_id(), number - 1);
        assert_eq!(channel.channel_number(), Some(number));
        assert_eq!(ChannelInGroup::from_device_id(number - 1), Ok(channel));
    }
    assert_eq!(
        ChannelInGroup::channel(17),
        Err(MidiCiError::ValueOutOfRange)
    );
    for reserved in (0x10..=0x7D).chain(0x80..=0xFF) {
        assert!(ChannelInGroup::from_device_id(reserved).is_err());
    }
    let block = ChannelAddress::new(15, ChannelInGroup::WHOLE_BLOCK).unwrap();
    assert_eq!(
        (block.group(), block.channel().channel_number()),
        (15, None)
    );
    let header = Header::new(block.channel(), Muid::BROADCAST, Muid::BROADCAST);
    assert_eq!(header.version, 2);
}

#[test]
fn b2_number_fields_are_little_endian() {
    assert_eq!(pack_u14(0x1234 & 0x3FFF), Ok([0x34, 0x24]));
    assert_eq!(
        pack_u28(Muid::BROADCAST.get()),
        Ok([0x7F, 0x7F, 0x7F, 0x7F])
    );
    assert_eq!(pack_u14(1 << 14), Err(MidiCiError::ValueOutOfRange));
    assert_eq!(pack_u28(1 << 28), Err(MidiCiError::ValueOutOfRange));
    assert_eq!(unpack_u14([0x80, 0]), Err(MidiCiError::ValueOutOfRange));
    assert_eq!(
        unpack_u28([0, 0, 0, 0x80]),
        Err(MidiCiError::ValueOutOfRange)
    );
}

/// The three-byte example and the seven-byte layout of M2-103-UM §6.1.7.
#[test]
fn b2_mcoded7_matches_the_specification() {
    let encode = |data: &[u8]| Encoding::Mcoded7.encode(data).unwrap();
    assert_eq!(encode(&[0x80, 0x01, 0xFF]), [0b0101_0000, 0x00, 0x01, 0x7F]);
    let seven = [0x81, 0x02, 0x83, 0x04, 0x85, 0x06, 0x87];
    assert_eq!(encode(&seven), [0b0101_0101, 1, 2, 3, 4, 5, 6, 7]);
    assert!(encode(&[]).is_empty());
    assert_eq!(encode(&[0xFF; 8]).len(), 10);
}

#[test]
fn b2_mcoded7_refuses_what_it_never_writes() {
    let decode = |bytes: &[u8]| Encoding::Mcoded7.decode(bytes, 100);
    for bad in [
        &[0x00][..],                           // a header byte without data
        &[0, 1, 2, 3, 4, 5, 6, 7, 0],          // the same after a full group
        &[0b0010_0000, 0x01],                  // a top bit for a byte that is not there
        &[0x00, 0x80],                         // not 7-bit
        &[0x80, 0x00, 0x00, 0, 0, 0, 0, 0x00], // not 7-bit
    ] {
        assert_eq!(decode(bad), Err(MidiCiError::InvalidEncoding), "{bad:?}");
    }
}

#[test]
fn b2_ascii_is_7bit_and_limited() {
    assert_eq!(Encoding::Ascii.encode(b"{}"), Ok(b"{}".to_vec()));
    let invalid = Err(MidiCiError::InvalidEncoding);
    assert_eq!(Encoding::Ascii.decode(&[0x80], 9), invalid);
    assert_eq!(
        Encoding::Ascii.decode(b"abc", 2),
        Err(MidiCiError::TooLarge)
    );
}

#[test]
fn b2_encoding_names_round_trip() {
    for name in ["ASCII", "Mcoded7", "zlib+Mcoded7"] {
        assert_eq!(name.parse::<Encoding>().unwrap().to_string(), name);
    }
    assert_eq!(
        "ascii".parse::<Encoding>(),
        Err(MidiCiError::UnsupportedEncoding)
    );
}

#[cfg(feature = "zlib")]
#[test]
fn b2_zlib_is_rfc_1950_inside_mcoded7() {
    // "a" as a stored zlib stream, written by hand from RFC 1950 and RFC 1951.
    let stream = [0x78, 0x01, 1, 1, 0, 0xFE, 0xFF, b'a', 0, 0x62, 0, 0x62];
    let sent = Encoding::Mcoded7.encode(&stream).unwrap();
    assert_eq!(
        Encoding::ZlibMcoded7.decode(&sent, 1).as_deref(),
        Ok(&b"a"[..])
    );

    let mut damaged = stream;
    damaged[11] ^= 1; // the checksum
    let damaged = Encoding::Mcoded7.encode(&damaged).unwrap();
    let invalid = Err(MidiCiError::InvalidEncoding);
    assert_eq!(Encoding::ZlibMcoded7.decode(&damaged, 9), invalid);
    let cut = Encoding::Mcoded7.encode(&stream[..7]).unwrap();
    assert_eq!(Encoding::ZlibMcoded7.decode(&cut, 9), invalid);

    let bomb = Encoding::ZlibMcoded7.encode(&[0; 1 << 20]).unwrap();
    assert!(bomb.len() < 2000);
    let too_large = Err(MidiCiError::TooLarge);
    assert_eq!(
        Encoding::ZlibMcoded7.decode(&bomb, (1 << 20) - 1),
        too_large
    );
    let all = Encoding::ZlibMcoded7.decode(&bomb, 1 << 20).unwrap();
    assert_eq!(all.len(), 1 << 20);
}

#[cfg(not(feature = "zlib"))]
#[test]
fn b2_zlib_without_its_feature_is_unsupported() {
    let unsupported = Err(MidiCiError::UnsupportedEncoding);
    assert_eq!(Encoding::ZlibMcoded7.encode(b"a"), unsupported);
    assert_eq!(Encoding::ZlibMcoded7.decode(&[0, 1], 9), unsupported);
}

/// The examples of M2-101-UM §5.10.4 and M2-103-UM §6.1.1.
#[test]
fn b2_text_escapes_match_the_specification() {
    assert_eq!(text_to_7bit("Beats♪"), b"Beats\\u266a");
    let bytes = br"\u6B8B\u308A\u308F\u305A\u304B5\u30D0\u30A4\u30C8";
    assert_eq!(text_from_7bit(bytes), "残りわずか5バイト");
    assert_eq!(escape_non_ascii("ピアノ"), r"\u30d4\u30a2\u30ce");
    assert_eq!(text_from_7bit(br#"\/ \" \n"#), "/ \" \n");
    // Outside the Basic Multilingual Plane: a surrogate pair, and half of one.
    assert_eq!(text_to_7bit("🎹"), br"\ud83c\udfb9");
    assert_eq!(text_from_7bit(br"\ud83c!"), "\u{FFFD}!");
    // Cut or unknown escapes stay as they are.
    assert_eq!(text_from_7bit(br"\u12 \x \"), r"\u12 \x \");
}

#[test]
fn b1_every_error_code_is_catalogued() {
    let codes: Vec<&str> = include_str!("../../../../errors/midici.toml")
        .lines()
        .filter_map(|line| line.strip_prefix("code = \"")?.strip_suffix('"'))
        .collect();
    let errors = [
        MidiCiError::NotMidiCi,
        MidiCiError::Malformed,
        MidiCiError::UnsupportedVersion,
        MidiCiError::ValueOutOfRange,
        MidiCiError::UnsupportedEncoding,
        MidiCiError::InvalidEncoding,
        MidiCiError::TooLarge,
        MidiCiError::MessageTooLarge,
        MidiCiError::UnknownDevice,
        MidiCiError::FeatureDisabled,
        MidiCiError::UnknownProfile,
        MidiCiError::InvalidHeader,
        MidiCiError::TooManyRequests,
    ];
    let results = [
        PropertyExchangeError::TooManyRequests, // like the last one above
        PropertyExchangeError::TooLarge,        // like `MidiCiError::TooLarge`
        PropertyExchangeError::Timeout,
        PropertyExchangeError::Refused(Acknowledgement::default()),
        PropertyExchangeError::Terminated,
        PropertyExchangeError::Damaged,
        PropertyExchangeError::DeviceLost,
    ];
    let emitted = errors.iter().map(|e| e.code().as_str());
    let emitted: Vec<_> = emitted
        .chain(results[2..].iter().map(|e| e.code().as_str()))
        .collect();
    assert_eq!(codes, emitted);
    assert_eq!(results[0].code(), MidiCiError::TooManyRequests.code());
    assert_eq!(results[1].code(), MidiCiError::TooLarge.code());
    assert!(errors.iter().all(|e| !e.to_string().is_empty()));
    assert!(results.iter().all(|e| !e.to_string().is_empty()));
}

proptest! {
    #[test]
    fn b2_number_fields_round_trip(small in 0u16..1 << 14, large in 0u32..1 << 28) {
        prop_assert_eq!(unpack_u14(pack_u14(small).unwrap()), Ok(small));
        prop_assert_eq!(unpack_u28(pack_u28(large).unwrap()), Ok(large));
    }

    #[test]
    fn b2_encodings_round_trip_as_7bit(data in prop::collection::vec(any::<u8>(), 0..300)) {
        let mut encodings = vec![Encoding::Mcoded7];
        encodings.extend(cfg!(feature = "zlib").then_some(Encoding::ZlibMcoded7));
        for encoding in encodings {
            let sent = encoding.encode(&data).unwrap();
            prop_assert!(sent.is_ascii());
            prop_assert_eq!(encoding.decode(&sent, data.len()).unwrap(), data.clone());
        }
    }

    #[test]
    fn b2_text_round_trips(text in any::<String>()) {
        let sent = text_to_7bit(&text);
        prop_assert!(sent.is_ascii());
        prop_assert_eq!(text_from_7bit(&sent), text);
    }

    #[test]
    fn b2_decoding_random_bytes_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        for encoding in [Encoding::Ascii, Encoding::Mcoded7, Encoding::ZlibMcoded7] {
            let _ = encoding.decode(&bytes, 64);
        }
        let _ = text_from_7bit(&bytes);
    }
}
