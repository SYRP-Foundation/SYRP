// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: raw RSA keys.

use proptest::prelude::*;
use syrp_crypto::{CryptoError, RsaKey};
use syrp_error::Diagnostic;
use syrp_maths::BigInteger;

fn applied(key: &RsaKey, value: &BigInteger) -> BigInteger {
    let mut value = value.clone();
    key.apply_to_value(&mut value).unwrap();
    value
}

/// The modulus, read back from the key's text.
fn modulus(key: &RsaKey) -> BigInteger {
    let text = key.to_string();
    BigInteger::parse(text.split_once(',').unwrap().1, 16).unwrap()
}

/// A fixed pair for the property tests, so that each case does not generate one.
fn pair() -> (RsaKey, RsaKey) {
    static PAIR: std::sync::OnceLock<(RsaKey, RsaKey)> = std::sync::OnceLock::new();
    PAIR.get_or_init(|| RsaKey::create_key_pair(256, &[4, 5, 6]))
        .clone()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn b5_either_key_undoes_the_other(bytes in proptest::collection::vec(any::<u8>(), 0..=32)) {
        let (public, private) = pair();
        let value = &BigInteger::from_le_bytes(&bytes) % &modulus(&public);
        let coded = applied(&public, &value);
        prop_assert!(coded < modulus(&public));
        prop_assert_eq!(applied(&private, &coded), value.clone());
        prop_assert_eq!(applied(&public, &applied(&private, &value)), value);
    }

    #[test]
    fn b5_values_above_the_modulus_round_trip(
        bytes in proptest::collection::vec(any::<u8>(), 33..=150),
    ) {
        let (public, private) = pair();
        let value = BigInteger::from_le_bytes(&bytes);
        prop_assume!(!(&value % &modulus(&public)).is_zero());
        prop_assert_eq!(applied(&public, &applied(&private, &value)), value);
    }

    #[test]
    fn b5_key_text_never_panics(text in "[0-9a-fA-F,\\- xg]{0,20}") {
        if let Ok(key) = RsaKey::from_string(&text) {
            prop_assert!(key.is_valid());
            prop_assert_eq!(RsaKey::from_string(&key.to_string()).unwrap(), key);
        }
    }
}

#[test]
fn b5_pairs_have_the_requested_size_and_work() {
    for bits in [0, 16, 17, 18, 24, 32, 33, 64, 129, 512] {
        let (public, private) = RsaKey::create_key_pair(bits, &[bits.cast_signed(), 2, 3]);
        assert_eq!(modulus(&public), modulus(&private));
        assert_eq!(modulus(&public).highest_bit(), Some(bits.max(16) - 1));
        for value in [0, 1, 2, 12_345] {
            let value = BigInteger::from(value);
            assert_eq!(applied(&private, &applied(&public, &value)), value);
        }
    }
}

#[test]
fn b5_seeded_generation_is_deterministic() {
    let pair = RsaKey::create_key_pair(128, &[1, 2, 3]);
    assert_eq!(pair, RsaKey::create_key_pair(128, &[1, 2, 3]));
    assert_ne!(pair, RsaKey::create_key_pair(128, &[1, 2, 4]));
    assert_ne!(
        RsaKey::create_key_pair(128, &[]),
        RsaKey::create_key_pair(128, &[])
    );
    assert!(pair.0.to_string().starts_with("10001,"));
}

#[test]
fn b5_matches_a_worked_example() {
    // The widely published textbook key: p = 61, q = 53, n = 3233, e = 17, d = 2753.
    let public = RsaKey::from_string("11,ca1").unwrap();
    let private = RsaKey::from_string("ac1,ca1").unwrap();
    assert_eq!(applied(&public, &65.into()), 2790.into());
    assert_eq!(applied(&private, &2790.into()), 65.into());
    // Two digits in base 3233: 65 (low) and 1 (high) swap places.
    assert_eq!(
        applied(&public, &(3233 + 65).into()),
        (2790 * 3233 + 1).into()
    );
}

/// Observed with JUCE 9.0.4 by the differential harness (SYRP issue 217).
#[test]
fn b5_values_match_observed_juce_output() {
    for (key, value, expected) in [
        ("11,ca1", 0x41_i64, 0xae6_i64),
        ("19d,ca1", 0xae6, 0x41),
        ("11,ca1", 0xca1, 0x1),
        ("11,ca1", 0xca2, 0xca2),
        ("11,ca1", 0x1_2345_6789, 0x7_12ec_b516),
    ] {
        let key = RsaKey::from_string(key).unwrap();
        assert_eq!(applied(&key, &value.into()), expected.into(), "{value:x}");
    }
}

#[test]
fn b5_multiples_of_the_modulus_lose_their_low_digit() {
    let (public, private) = pair();
    let n = modulus(&public);
    let value = &n * &BigInteger::from(7);
    assert_eq!(applied(&private, &applied(&public, &value)), 7.into());
    assert_eq!(applied(&public, &0.into()), 0.into());
}

#[test]
fn b5_key_text_matches_observed_juce_output() {
    for text in ["11,ca1", "11,CA1", "0011,0ca1"] {
        assert_eq!(RsaKey::from_string(text).unwrap().to_string(), "11,ca1");
    }
    assert_eq!(RsaKey::default().to_string(), "0,0");
    for key in [pair().0, pair().1] {
        assert_eq!(RsaKey::from_string(&key.to_string()).unwrap(), key);
    }
}

#[test]
fn b5_invalid_key_text_is_a_coded_error() {
    for text in [
        "", ",", "11", "11,", ",ca1", "11,ca1,", "11,ca1,2", "-11,ca1", "11,-ca1", "-0,ca1",
        "0,ca1", "11,0", "11,1", "11, ca1", " 11,ca1", "11,ca1\n", "0x11,ca1", "11;ca1", "11,cag",
        "+11,ca1", "é,ca1", "0,0",
    ] {
        let err = RsaKey::from_string(text).unwrap_err();
        assert!(matches!(err, CryptoError::InvalidKeyText), "{text:?}");
        assert_eq!(err.code().as_str(), "SYRP-CRYPTO-0005");
    }
}

#[test]
fn b5_bad_operations_change_nothing() {
    let (public, _) = pair();
    for (key, original) in [(RsaKey::default(), 5), (public, -5)] {
        let mut value = BigInteger::from(original);
        let err = key.apply_to_value(&mut value).unwrap_err();
        assert_eq!(err.code().as_str(), "SYRP-CRYPTO-0006");
        assert_eq!(value, BigInteger::from(original));
    }
    assert!(!RsaKey::default().is_valid());
}

#[test]
fn b5_debug_hides_the_key() {
    let key = RsaKey::from_string("ac1,ca1").unwrap();
    assert_eq!(format!("{key:?}"), "RsaKey { modulus_bits: 12, .. }");
}
