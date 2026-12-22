// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`CryptoError`] and its `SYRP-CRYPTO-*` codes (catalogued in `errors/crypto.toml`).

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_io::IoError;

/// The error type of this crate.
///
/// ```
/// use syrp_crypto::{BlowFish, CryptoError};
/// use syrp_error::Diagnostic;
/// let err = BlowFish::new(&[]).unwrap_err();
/// assert!(matches!(err, CryptoError::InvalidKeyLength { length: 0, .. }));
/// assert_eq!(err.code().as_str(), "SYRP-CRYPTO-0002");
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum CryptoError {
    /// The stream or file being hashed could not be read (`SYRP-CRYPTO-0001`). The [`IoError`] is also
    /// the [`source`](std::error::Error::source).
    Read(IoError),
    /// A Blowfish key is empty or longer than 72 bytes (`SYRP-CRYPTO-0002`).
    #[non_exhaustive]
    InvalidKeyLength {
        /// The rejected key's length in bytes.
        length: usize,
    },
    /// A buffer is not the output of [`BlowFish::encrypt`](crate::BlowFish::encrypt) with the
    /// same key: its length or its padding is wrong (`SYRP-CRYPTO-0003`).
    InvalidCiphertext,
    /// A buffer could not grow to hold its padding (`SYRP-CRYPTO-0004`).
    OutOfMemory,
    /// Text is not an [`RsaKey`](crate::RsaKey) (`SYRP-CRYPTO-0005`).
    InvalidKeyText,
    /// An [`RsaKey`](crate::RsaKey) that is not valid was used, or it was applied to a negative
    /// value (`SYRP-CRYPTO-0006`).
    InvalidRsaOperation,
}

impl From<IoError> for CryptoError {
    fn from(err: IoError) -> Self {
        Self::Read(err)
    }
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(err) => write!(f, "could not read the data to hash: {err}"),
            Self::InvalidKeyLength { length } => write!(
                f,
                "a Blowfish key must be 1 to 72 bytes long, but this one has {length}"
            ),
            Self::InvalidCiphertext => {
                f.write_str("the data is not Blowfish output for this key: bad length or padding")
            }
            Self::OutOfMemory => f.write_str("out of memory for the encrypted buffer"),
            Self::InvalidKeyText => f.write_str(
                "the text is not an RSA key: expected two hexadecimal numbers joined by a comma",
            ),
            Self::InvalidRsaOperation => {
                f.write_str("RSA needs a valid key and a value that is not negative")
            }
        }
    }
}

impl std::error::Error for CryptoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(err) => Some(err),
            _ => None,
        }
    }
}

impl Diagnostic for CryptoError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            Self::Read(_) => "SYRP-CRYPTO-0001",
            Self::InvalidKeyLength { .. } => "SYRP-CRYPTO-0002",
            Self::InvalidCiphertext => "SYRP-CRYPTO-0003",
            Self::OutOfMemory => "SYRP-CRYPTO-0004",
            Self::InvalidKeyText => "SYRP-CRYPTO-0005",
            Self::InvalidRsaOperation => "SYRP-CRYPTO-0006",
        })
    }
}
