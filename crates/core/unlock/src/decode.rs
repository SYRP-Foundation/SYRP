// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Reading key files with the public key: [`decode_key_file`].

use syrp_crypto::RsaKey;
use syrp_maths::BigInteger;
use syrp_sys::Time;
use syrp_var::xml::{XmlDocument, XmlElement};

use crate::{KeyFileDetails, UnlockError};

/// Reads a key file made by [`key_generation`](crate::key_generation) or JUCE's
/// `KeyGeneration`, using the public half of the key that made it.
///
/// Decoding proves who made the file, not that it is for this product, this machine or today:
/// check [`KeyFileDetails::app_name`] and [`KeyFileDetails::unlocks`] too.
///
/// Only the encoded block counts, which is everything after the last `#`. The readable lines
/// before it are ignored, so editing them changes nothing. Spaces and line breaks within the
/// block are skipped and its digits may be in either case, because files get reformatted on
/// their way through e-mail; JUCE 9.0.4 was observed to accept the same changes. Anything else
/// after the `#` is an error, as is text added after the block.
///
/// Attributes that the layout does not name are ignored, as JUCE was observed to do. In other
/// ways this is stricter than JUCE 9.0.4 (`parity/scenarios/unlock/key_file/crafted.json`),
/// which skips some characters that are not digits and accepts another XML tag, a missing or
/// malformed `date`, a missing `app`, and `mach` together with `expiryTime`. JUCE in turn
/// refuses a file with an empty user name or e-mail address, which decodes here.
///
/// The work grows with the square of the block's length, so limit the size of files that come
/// from strangers: a real one is a few kilobytes.
///
/// # Errors
/// - [`UnlockError::InvalidKey`]: `public_key` is not [valid](RsaKey::is_valid).
/// - [`UnlockError::NoKeyBlock`]: no `#`, or something other than hexadecimal digits after it.
/// - [`UnlockError::WrongKeyOrEdited`]: the block does not decode to key-file details.
/// - [`UnlockError::BadDetail`]: it does, but a detail is missing or malformed.
///
/// ```
/// use syrp_crypto::RsaKey;
/// use syrp_unlock::{UnlockError, decode_key_file, key_generation::generate_key_file};
/// let (public, private) = RsaKey::create_key_pair(128, &[1, 2, 3]);
/// let text = generate_key_file("MyApp", "joe@example.com", "Joe", "1234abcd", &private);
/// let details = decode_key_file(&text, &public)?;
/// assert_eq!((details.app_name(), details.expiry()), ("MyApp", None));
///
/// let (other, _) = RsaKey::create_key_pair(128, &[4, 5, 6]);
/// assert_eq!(decode_key_file(&text, &other), Err(UnlockError::WrongKeyOrEdited));
/// # Ok::<(), UnlockError>(())
/// ```
pub fn decode_key_file(text: &str, public_key: &RsaKey) -> Result<KeyFileDetails, UnlockError> {
    if !public_key.is_valid() {
        return Err(UnlockError::InvalidKey);
    }
    let mut number = read_block(text).ok_or(UnlockError::NoKeyBlock)?;
    public_key
        .apply_to_value(&mut number)
        .map_err(|_| UnlockError::InvalidKey)?;
    let key = String::from_utf8(number.to_le_bytes())
        .ok()
        .and_then(|xml| XmlDocument::parse(&xml).ok())
        .filter(|xml| xml.has_tag_name("key"))
        .ok_or(UnlockError::WrongKeyOrEdited)?;
    read_details(&key)
}

/// The number after the last `#`.
fn read_block(text: &str) -> Option<BigInteger> {
    let (_, block) = text.rsplit_once('#')?;
    let digits: String = block.split_ascii_whitespace().collect();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    BigInteger::parse(&digits, 16).ok()
}

fn read_details(key: &XmlElement) -> Result<KeyFileDetails, UnlockError> {
    let text = |name| {
        key.string_attribute(name)
            .map(str::to_owned)
            .ok_or(UnlockError::BadDetail { name })
    };
    let time = |name| {
        key.string_attribute(name)
            .and_then(parse_time)
            .ok_or(UnlockError::BadDetail { name })
    };
    let expires = key.has_attribute("expiryTime") || key.has_attribute("expiring_mach");
    if expires && key.has_attribute("mach") {
        return Err(UnlockError::BadDetail { name: "mach" });
    }
    Ok(KeyFileDetails {
        app_name: text("app")?,
        user_email: text("email")?,
        user_name: text("user")?,
        machine_numbers: text(if expires { "expiring_mach" } else { "mach" })?,
        created: time("date")?,
        expiry: if expires {
            Some(time("expiryTime")?)
        } else {
            None
        },
    })
}

/// Milliseconds since 1970 in hexadecimal, two's complement when negative.
fn parse_time(hex: &str) -> Option<Time> {
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bits = u64::from_str_radix(hex, 16).ok()?;
    Some(Time::from_millis(bits.cast_signed()))
}
