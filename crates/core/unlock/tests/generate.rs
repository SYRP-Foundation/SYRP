// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1 and B4: generated files are the ones JUCE 9.0.4 was observed to generate (SYRP issue 275).

mod common;

use syrp_crypto::RsaKey;
use syrp_sys::Time;
use syrp_unlock::decode_key_file;
use syrp_unlock::key_generation::{
    generate_expiring_key_file, generate_key_file, generate_key_file_at,
};

/// Drops the dates, which are in the time zone of the machine that made the file.
fn without_dates(text: &str) -> String {
    text.split_inclusive("\r\n")
        .filter(|l| !l.starts_with("Created: ") && !l.starts_with("Expires: "))
        .collect()
}

#[test]
fn b1_files_are_byte_for_byte_the_ones_juce_made() {
    for (step, juce) in common::observed() {
        let name = step.text("name");
        let now = match decode_key_file(&juce, &step.public_key()) {
            Ok(details) => details.created(),
            Err(_) if name == "invalid_key" => Time::from_millis(0),
            Err(err) => panic!("{name}: {err}"),
        };
        let ours = step.generate(now);
        assert_eq!(without_dates(&ours), without_dates(&juce), "{name}");
        assert_eq!(ours.lines().count(), juce.lines().count(), "{name}");
        if now.utc_offset_seconds() == 0 && step.expiry().is_none() && name != "invalid_key" {
            assert_eq!(ours, juce, "{name}");
        }
    }
}

#[test]
fn b1_same_inputs_and_time_give_the_same_text() {
    let (_, private) = RsaKey::create_key_pair(256, &[1, 2, 3]);
    let make = |ms| generate_key_file_at("A", "e", "u", "1", &private, Time::from_millis(ms));
    assert_eq!(make(5), make(5));
    assert_ne!(make(5), make(6));
}

#[test]
fn b1_the_clock_gives_the_creation_time() {
    let (public, private) = RsaKey::create_key_pair(256, &[1, 2, 3]);
    let expiry = Time::from_millis(7);
    let before = Time::now();
    for (text, expiry) in [
        (generate_key_file("A", "e", "u", "1", &private), None),
        (
            generate_expiring_key_file("A", "e", "u", "1", expiry, &private),
            Some(expiry),
        ),
    ] {
        let details = decode_key_file(&text, &public).unwrap();
        assert!((before..=Time::now()).contains(&details.created()));
        assert_eq!(details.expiry(), expiry);
    }
}

#[test]
fn b1_nul_characters_are_dropped() {
    let (public, private) = RsaKey::create_key_pair(256, &[1, 2, 3]);
    let text = generate_key_file("My\0App", "e", "u", "1", &private);
    assert_eq!(decode_key_file(&text, &public).unwrap().app_name(), "MyApp");
}
