// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: every error has a code in the catalogue.

use syrp_crypto::RsaKey;
use syrp_error::Diagnostic;
use syrp_unlock::{UnlockError, decode_key_file};

/// Encodes `xml` as the only line of a key file.
fn file_with(xml: &str, private: &RsaKey) -> String {
    let mut number = syrp_maths::BigInteger::from_le_bytes(xml.as_bytes());
    private.apply_to_value(&mut number).unwrap();
    format!("#{number:x}")
}

#[test]
fn b5_every_error_code_is_catalogued() {
    let codes: Vec<String> = include_str!("../../../../errors/unlock.toml")
        .lines()
        .filter_map(|l| l.strip_prefix("code = \""))
        .map(|l| l.trim_end_matches('"').to_owned())
        .collect();
    let (public, private) = RsaKey::create_key_pair(256, &[1, 2, 3]);
    let errors: Vec<UnlockError> = [
        ("", &public),
        ("#12", &RsaKey::default()),
        ("#12", &public),
        (&file_with("<key user=\"Joe\"/>", &private), &public),
    ]
    .into_iter()
    .map(|(text, key)| decode_key_file(text, key).unwrap_err())
    .collect();
    let emitted: Vec<&str> = errors.iter().map(|e| e.code().as_str()).collect();
    assert_eq!(codes, emitted);
    for error in &errors {
        assert!(!error.to_string().is_empty());
    }
}
