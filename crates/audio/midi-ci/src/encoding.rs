// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! 7-bit encodings: little-endian number fields, message text, and the property body
//! encodings of the Common Rules for Property Exchange (M2-103-UM §6.1), as [`Encoding`].

use std::fmt;
use std::str::FromStr;

use crate::MidiCiError;

/// Packs a number below 2^14 as two 7-bit bytes, least significant first.
/// ```
/// assert_eq!(syrp_midi_ci::encoding::pack_u14(0x3FFE)?, [0x7E, 0x7F]);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
pub fn pack_u14(value: u16) -> Result<[u8; 2], MidiCiError> {
    if value >= 1 << 14 {
        return Err(MidiCiError::ValueOutOfRange);
    }
    Ok([(value & 0x7F) as u8, (value >> 7) as u8])
}

/// Reads what [`pack_u14`] wrote. A byte of `0x80` or above is an error.
/// ```
/// assert_eq!(syrp_midi_ci::encoding::unpack_u14([0x7E, 0x7F])?, 0x3FFE);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
pub fn unpack_u14(bytes: [u8; 2]) -> Result<u16, MidiCiError> {
    check_7bit(&bytes, MidiCiError::ValueOutOfRange)?;
    Ok(u16::from(bytes[0]) | u16::from(bytes[1]) << 7)
}

/// Packs a number below 2^28 as four 7-bit bytes, least significant first.
/// ```
/// assert_eq!(syrp_midi_ci::encoding::pack_u28(512)?, [0, 4, 0, 0]);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
pub fn pack_u28(value: u32) -> Result<[u8; 4], MidiCiError> {
    if value >= 1 << 28 {
        return Err(MidiCiError::ValueOutOfRange);
    }
    Ok([0, 7, 14, 21].map(|shift| (value >> shift & 0x7F) as u8))
}

/// Reads what [`pack_u28`] wrote. A byte of `0x80` or above is an error.
/// ```
/// assert_eq!(syrp_midi_ci::encoding::unpack_u28([0, 4, 0, 0])?, 512);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
pub fn unpack_u28(bytes: [u8; 4]) -> Result<u32, MidiCiError> {
    check_7bit(&bytes, MidiCiError::ValueOutOfRange)?;
    Ok((bytes.iter().rev()).fold(0, |value, &byte| value << 7 | u32::from(byte)))
}

pub(crate) fn check_7bit(bytes: &[u8], error: MidiCiError) -> Result<(), MidiCiError> {
    if bytes.is_ascii() { Ok(()) } else { Err(error) }
}

/// Text as the 7-bit bytes of an ACK or NAK message (M2-101-UM §5.10.4): ASCII stays as it is,
/// a backslash is doubled, and everything else becomes `\u` escapes of its UTF-16 units.
/// ```
/// use syrp_midi_ci::encoding::text_to_7bit;
/// assert_eq!(text_to_7bit("Accepted Beat ♪"), b"Accepted Beat \\u266a");
/// ```
#[must_use]
pub fn text_to_7bit(text: &str) -> Vec<u8> {
    escape_non_ascii(&text.replace('\\', "\\\\")).into_bytes()
}

/// Replaces every character that is not ASCII by the `\u` escapes of its UTF-16 units, which
/// makes any JSON text ready for a SysEx message without changing its meaning.
/// ```
/// use syrp_midi_ci::encoding::escape_non_ascii;
/// assert_eq!(escape_non_ascii(r#"{"title":"弦\n"}"#), r#"{"title":"\u5f26\n"}"#);
/// ```
#[must_use]
pub fn escape_non_ascii(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// Reads the text of an ACK or NAK message, undoing the JSON escapes. It is meant for people
/// to read, so it never fails: an escape that JSON does not define stays as written, and half
/// a surrogate pair or a byte of `0x80` or above becomes U+FFFD (Syrp's choice).
/// ```
/// use syrp_midi_ci::encoding::text_from_7bit;
/// assert_eq!(text_from_7bit(br"5\u30D0\u30a4\u30c8 1\/2 \q"), "5バイト 1/2 \\q");
/// ```
#[must_use]
pub fn text_from_7bit(bytes: &[u8]) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let [first, tail @ ..] = rest {
        let (unit, used) = match (first, tail.first()) {
            (b'\\', Some(b'u')) => match hex4(&tail[1..]) {
                Some(unit) => (unit, 6),
                None => (u16::from(b'\\'), 1),
            },
            (b'\\', Some(&c)) => match c {
                b'\\' | b'/' | b'"' => (u16::from(c), 2),
                b'n' => (0x0A, 2),
                b'r' => (0x0D, 2),
                b't' => (0x09, 2),
                b'b' => (0x08, 2),
                b'f' => (0x0C, 2),
                _ => (u16::from(b'\\'), 1),
            },
            (0x80.., _) => (0xFFFD, 1),
            (&c, _) => (u16::from(c), 1),
        };
        units.push(unit);
        rest = &rest[used..];
    }
    String::from_utf16_lossy(&units)
}

/// The value of four leading hexadecimal digits.
fn hex4(bytes: &[u8]) -> Option<u16> {
    bytes.get(..4)?.iter().try_fold(0, |value, &byte| {
        Some(value << 4 | char::from(byte).to_digit(16)? as u16)
    })
}

/// How a property body is made 7-bit: the `mutualEncoding` of the property exchange headers.
/// ```
/// use syrp_midi_ci::Encoding;
/// let encoding: Encoding = "Mcoded7".parse()?;
/// let sent = encoding.encode(&[0xFF, 0x01])?;
/// assert_eq!(sent, [0x40, 0x7F, 0x01]);
/// assert_eq!(encoding.decode(&sent, 1024)?, [0xFF, 0x01]);
/// # Ok::<(), syrp_midi_ci::MidiCiError>(())
/// ```
#[doc(alias = "Encodings")]
#[doc(alias = "midi_ci::EncodingUtils")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Encoding {
    /// `ASCII`: the bytes as they are, which must be below `0x80`.
    #[default]
    Ascii,
    /// `Mcoded7`: a byte with the top bits of up to seven bytes, then their low seven bits.
    Mcoded7,
    /// `zlib+Mcoded7`: compressed with zlib (RFC 1950), then Mcoded7. Needs the `zlib` feature.
    ZlibMcoded7,
}

impl Encoding {
    /// The name used in property exchange headers.
    /// ```
    /// assert_eq!(syrp_midi_ci::Encoding::ZlibMcoded7.name(), "zlib+Mcoded7");
    /// ```
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Ascii => "ASCII",
            Encoding::Mcoded7 => "Mcoded7",
            Encoding::ZlibMcoded7 => "zlib+Mcoded7",
        }
    }

    /// Encodes `data` as 7-bit bytes. [`Encoding::Ascii`] refuses bytes of `0x80` or above.
    /// ```
    /// use syrp_midi_ci::{Encoding, MidiCiError};
    /// assert_eq!(Encoding::Ascii.encode(&[0x80]), Err(MidiCiError::InvalidEncoding));
    /// ```
    pub fn encode(self, data: &[u8]) -> Result<Vec<u8>, MidiCiError> {
        match self {
            Encoding::Ascii => {
                check_7bit(data, MidiCiError::InvalidEncoding)?;
                Ok(data.to_vec())
            }
            Encoding::Mcoded7 => Ok(to_mcoded7(data)),
            Encoding::ZlibMcoded7 => Ok(to_mcoded7(&deflate(data)?)),
        }
    }

    /// Decodes what [`encode`](Self::encode) made. More than `limit` decoded bytes are a
    /// [`MidiCiError::TooLarge`] error, found without storing them.
    /// ```
    /// use syrp_midi_ci::{Encoding, MidiCiError};
    /// let sent = Encoding::Mcoded7.encode(&[0xFF; 1000])?;
    /// assert_eq!(Encoding::Mcoded7.decode(&sent, 1000)?, [0xFF; 1000]);
    /// assert_eq!(Encoding::Mcoded7.decode(&sent, 999), Err(MidiCiError::TooLarge));
    /// # Ok::<(), MidiCiError>(())
    /// ```
    pub fn decode(self, bytes: &[u8], limit: usize) -> Result<Vec<u8>, MidiCiError> {
        check_7bit(bytes, MidiCiError::InvalidEncoding)?;
        let data = match self {
            Encoding::Ascii if bytes.len() > limit => return Err(MidiCiError::TooLarge),
            Encoding::Ascii => bytes.to_vec(),
            Encoding::Mcoded7 if bytes.len() - bytes.len().div_ceil(8) > limit => {
                return Err(MidiCiError::TooLarge);
            }
            Encoding::Mcoded7 => from_mcoded7(bytes)?,
            Encoding::ZlibMcoded7 => inflate(&from_mcoded7(bytes)?, limit)?,
        };
        Ok(data)
    }
}

impl fmt::Display for Encoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Encoding {
    type Err = MidiCiError;

    fn from_str(name: &str) -> Result<Self, MidiCiError> {
        [Encoding::Ascii, Encoding::Mcoded7, Encoding::ZlibMcoded7]
            .into_iter()
            .find(|encoding| encoding.name() == name)
            .ok_or(MidiCiError::UnsupportedEncoding)
    }
}

fn to_mcoded7(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len().div_ceil(7));
    for group in data.chunks(7) {
        let tops = (group.iter().enumerate()).fold(0, |tops, (i, b)| tops | (b >> 7) << (6 - i));
        out.push(tops);
        out.extend(group.iter().map(|b| b & 0x7F));
    }
    out
}

/// `bytes` are all below `0x80`.
fn from_mcoded7(bytes: &[u8]) -> Result<Vec<u8>, MidiCiError> {
    let mut out = Vec::with_capacity(bytes.len());
    for group in bytes.chunks(8) {
        let (tops, low) = (group[0], &group[1..]);
        // The encoder never sends a lone header byte, nor top bits for bytes it does not send.
        if low.is_empty() || tops & (0x7F >> low.len()) != 0 {
            return Err(MidiCiError::InvalidEncoding);
        }
        out.extend((low.iter().enumerate()).map(|(i, b)| b | (tops << (i + 1) & 0x80)));
    }
    Ok(out)
}

#[cfg(feature = "zlib")]
fn deflate(data: &[u8]) -> Result<Vec<u8>, MidiCiError> {
    Ok(miniz_oxide::deflate::compress_to_vec_zlib(data, 6))
}

#[cfg(feature = "zlib")]
fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, MidiCiError> {
    use miniz_oxide::inflate::{TINFLStatus, decompress_to_vec_zlib_with_limit};
    decompress_to_vec_zlib_with_limit(data, limit).map_err(|e| match e.status {
        TINFLStatus::HasMoreOutput => MidiCiError::TooLarge,
        _ => MidiCiError::InvalidEncoding,
    })
}

#[cfg(not(feature = "zlib"))]
fn deflate(_: &[u8]) -> Result<Vec<u8>, MidiCiError> {
    Err(MidiCiError::UnsupportedEncoding)
}

#[cfg(not(feature = "zlib"))]
fn inflate(_: &[u8], _: usize) -> Result<Vec<u8>, MidiCiError> {
    Err(MidiCiError::UnsupportedEncoding)
}
