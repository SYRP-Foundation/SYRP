// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Hashes and compatibility ciphers (master plan §4.13, L2 Headless extras): the classes of
//! JUCE's `juce_cryptography`.
//!
//! - [`Md5`], [`Sha256`] and [`Whirlpool`]: message digests of bytes, text, streams and files.
//! - [`BlowFish`]: the Blowfish block cipher, on single blocks and padded buffers.
//! - [`Primes`] and [`RsaKey`]: prime numbers, and raw RSA for key files.
//! - [`CryptoError`]: the error type, with `SYRP-CRYPTO-*` codes.
//!
//! These exist to read and write data that JUCE applications already use. MD5 and Blowfish are
//! obsolete and the RSA is unpadded: use them for compatibility, not to protect new data. Nothing here is real-time
//! safe or promises constant-time execution.
//!
//! ```
//! use syrp_crypto::Sha256;
//! let hash = Sha256::from_utf8("abc");
//! assert!(hash.to_hex_string().starts_with("ba7816bf"));
//! ```

mod blowfish;
mod error;
mod hash;
mod primes;
mod random_bits;
mod rsa;

pub use blowfish::BlowFish;
pub use error::CryptoError;
pub use hash::{Md5, Sha256, Whirlpool};
pub use primes::Primes;
pub use rsa::RsaKey;
