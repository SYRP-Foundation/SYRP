// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`UnlockError`] and its `SYRP-UNLOCK-*` codes (catalogued in `errors/unlock.toml`).

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};

/// Why [`decode_key_file`](crate::decode_key_file) rejected a key file.
///
/// ```
/// use syrp_crypto::RsaKey;
/// use syrp_error::Diagnostic;
/// use syrp_unlock::{UnlockError, decode_key_file};
/// let (public, _) = RsaKey::create_key_pair(128, &[1, 2, 3]);
/// let err = decode_key_file("not a key file", &public).unwrap_err();
/// assert_eq!(err, UnlockError::NoKeyBlock);
/// assert_eq!(err.code().as_str(), "SYRP-UNLOCK-0001");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnlockError {
    /// The text has no encoded block, or the block is not a number (`SYRP-UNLOCK-0001`).
    NoKeyBlock,
    /// The public key is not a usable [`RsaKey`](syrp_crypto::RsaKey) (`SYRP-UNLOCK-0002`).
    InvalidKey,
    /// The block does not decode to key-file details with this public key: the key belongs to
    /// another pair, or the block was edited (`SYRP-UNLOCK-0003`).
    WrongKeyOrEdited,
    /// The block decodes with this key, but a detail is missing or malformed
    /// (`SYRP-UNLOCK-0004`).
    #[non_exhaustive]
    BadDetail {
        /// The name of the detail in the decoded block.
        name: &'static str,
    },
}

impl fmt::Display for UnlockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoKeyBlock => f.write_str("the text does not contain an encoded key block"),
            Self::InvalidKey => f.write_str("the public key is not a valid RSA key"),
            Self::WrongKeyOrEdited => f.write_str(
                "the key block does not decode with this public key: wrong key or edited text",
            ),
            Self::BadDetail { name } => {
                write!(f, "the key block's `{name}` detail is missing or malformed")
            }
        }
    }
}

impl std::error::Error for UnlockError {}

impl Diagnostic for UnlockError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::NoKeyBlock => "SYRP-UNLOCK-0001",
            Self::InvalidKey => "SYRP-UNLOCK-0002",
            Self::WrongKeyOrEdited => "SYRP-UNLOCK-0003",
            Self::BadDetail { .. } => "SYRP-UNLOCK-0004",
        })
    }
}
