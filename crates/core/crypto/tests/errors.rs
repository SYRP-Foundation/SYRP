// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: every error has a code in the catalogue.

use syrp_crypto::{BlowFish, CryptoError, RsaKey};
use syrp_error::Diagnostic;
use syrp_io::{IoError, IoErrorKind};

#[test]
fn b6_every_error_code_is_catalogued() {
    let codes: Vec<String> = include_str!("../../../../errors/crypto.toml")
        .lines()
        .filter_map(|l| l.strip_prefix("code = \""))
        .map(|l| l.trim_end_matches('"').to_owned())
        .collect();
    let errors = [
        CryptoError::from(IoError::new(IoErrorKind::Io)),
        BlowFish::new(&[]).unwrap_err(),
        CryptoError::InvalidCiphertext,
        CryptoError::OutOfMemory,
        RsaKey::from_string("").unwrap_err(),
        RsaKey::default().apply_to_value(&mut 1.into()).unwrap_err(),
    ];
    let emitted: Vec<&str> = errors.iter().map(|e| e.code().as_str()).collect();
    assert_eq!(codes, emitted);
    for error in &errors {
        assert!(!error.to_string().is_empty());
    }
}
