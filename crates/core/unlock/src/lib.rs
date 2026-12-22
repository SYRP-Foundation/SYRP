// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Licence key files (master plan §5.2, L2 Headless extras): the offline half of JUCE's
//! `juce_product_unlocking`.
//!
//! - [`key_generation`]: a vendor's server or tool makes a key file with its private RSA key.
//! - [`decode_key_file`]: the product reads it with the public key, giving [`KeyFileDetails`].
//! - [`KeyFileDetails::unlocks`]: whether the file is for this machine and still in date.
//! - [`UnlockError`]: the error type, with `SYRP-UNLOCK-*` codes.
//!
//! The files are JUCE's: products in the field that decode with JUCE's `OnlineUnlockStatus`
//! accept files made here, and files made with JUCE's `KeyGeneration` decode here. The
//! signature is therefore JUCE's unpadded RSA, see [`RsaKey`](syrp_crypto::RsaKey): use a key
//! of 1024 bits or more, and never ship the private one.
//!
//! ```
//! use syrp_crypto::RsaKey;
//! use syrp_sys::Time;
//! use syrp_unlock::{decode_key_file, key_generation::generate_key_file};
//!
//! // On the vendor's side:
//! let (public, private) = RsaKey::create_key_pair(256, &[11, 22, 33]);
//! let text = generate_key_file("MyApp", "joe@example.com", "Joe", "1234abcd,95432ff", &private);
//!
//! // In the product:
//! let details = decode_key_file(&text, &public)?;
//! let this_machine = ["95432FF".to_owned()];
//! assert!(details.app_name() == "MyApp" && details.unlocks(&this_machine, Time::now()));
//! # Ok::<(), syrp_unlock::UnlockError>(())
//! ```

mod decode;
mod details;
mod error;
pub mod key_generation;

pub use decode::decode_key_file;
pub use details::KeyFileDetails;
pub use error::UnlockError;
