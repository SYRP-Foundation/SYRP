// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The OSC 1.0 wire format: big-endian, everything aligned to 4 bytes.

use crate::types::Value;
use crate::{
    OscAddressPattern, OscArgument, OscBundle, OscColour, OscError, OscMessage, OscPacket,
    OscTimeTag,
};

/// The deepest bundle nesting that is encoded or decoded, so that a hostile packet cannot
/// exhaust the stack (Syrp's choice). A bundle that holds only messages has depth 1.
///
/// ```
/// assert_eq!(syrp_osc::MAX_BUNDLE_DEPTH, 32);
/// ```
pub const MAX_BUNDLE_DEPTH: usize = 32;

const BUNDLE: &[u8] = b"#bundle\0";

impl OscMessage {
    /// The message as a packet's wire bytes.
    ///
    /// # Errors
    /// As [`OscPacket::encode`].
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscMessage::parse("/a")?.encode()?, b"/a\0\0,\0\0\0");
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn encode(&self) -> Result<Vec<u8>, OscError> {
        let mut out = Vec::new();
        encode_message(self, &mut out)?;
        Ok(out)
    }
}

impl OscBundle {
    /// The bundle as a packet's wire bytes.
    ///
    /// # Errors
    /// As [`OscPacket::encode`].
    ///
    /// ```
    /// assert_eq!(syrp_osc::OscBundle::default().encode()?.len(), 16);
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn encode(&self) -> Result<Vec<u8>, OscError> {
        let mut out = Vec::new();
        encode_bundle(self, 1, &mut out)?;
        Ok(out)
    }
}

impl OscPacket {
    /// The packet's wire bytes.
    ///
    /// # Errors
    /// [`OscError::Encode`] for a string holding NUL, a part too long for its 32-bit size,
    /// or bundles nested deeper than [`MAX_BUNDLE_DEPTH`]; [`OscError::OutOfMemory`].
    ///
    /// ```
    /// use syrp_osc::{OscMessage, OscPacket};
    /// let bytes = OscPacket::from(OscMessage::parse("/a")?).encode()?;
    /// assert_eq!(bytes, b"/a\0\0,\0\0\0");
    /// # Ok::<(), syrp_osc::OscError>(())
    /// ```
    pub fn encode(&self) -> Result<Vec<u8>, OscError> {
        match self {
            Self::Message(m) => m.encode(),
            Self::Bundle(b) => b.encode(),
        }
    }

    /// Reads one whole packet.
    ///
    /// # Errors
    /// [`OscError::Format`] when `bytes` is not a well-formed OSC 1.0 packet with the types
    /// of [`OscType`](crate::OscType): for example an unknown type tag, bad alignment or
    /// padding, truncation, trailing bytes, a missing type tag string or bundles nested
    /// deeper than [`MAX_BUNDLE_DEPTH`]. [`OscError::OutOfMemory`].
    ///
    /// ```
    /// use syrp_osc::OscPacket;
    /// assert!(OscPacket::decode(b"/a\0").is_err());
    /// ```
    pub fn decode(bytes: &[u8]) -> Result<Self, OscError> {
        decode_packet(Reader { bytes, at: 0 }, 1)
    }
}

fn reserve(out: &mut Vec<u8>, more: usize) -> Result<(), OscError> {
    out.try_reserve(more).map_err(|_| OscError::OutOfMemory)
}

fn put(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), OscError> {
    reserve(out, bytes.len())?;
    out.extend_from_slice(bytes);
    Ok(())
}

fn put_size(out: &mut Vec<u8>, size: usize) -> Result<(), OscError> {
    let size = i32::try_from(size).map_err(|_| OscError::Encode {
        reason: "a blob or element is larger than 2 GiB",
    })?;
    put(out, &size.to_be_bytes())
}

/// Zero-fills up to the next multiple of 4. Every item starts aligned, so the whole
/// buffer's length is what counts.
fn pad(out: &mut Vec<u8>) -> Result<(), OscError> {
    let zeros = out.len().next_multiple_of(4) - out.len();
    put(out, &[0; 3][..zeros])
}

fn put_string(out: &mut Vec<u8>, text: &str) -> Result<(), OscError> {
    if text.contains('\0') {
        return Err(OscError::Encode {
            reason: "a string holds a NUL character",
        });
    }
    put(out, text.as_bytes())?;
    put(out, &[0])?;
    pad(out)
}

fn encode_message(message: &OscMessage, out: &mut Vec<u8>) -> Result<(), OscError> {
    put_string(out, message.address_pattern().as_str())?;
    put(out, b",")?;
    for argument in message.arguments() {
        put(out, &[argument.osc_type().tag() as u8])?;
    }
    put(out, &[0])?;
    pad(out)?;
    for argument in message.arguments() {
        match &argument.0 {
            Value::Int32(v) => put(out, &v.to_be_bytes())?,
            Value::Float32(v) => put(out, &v.to_be_bytes())?,
            Value::String(v) => put_string(out, v)?,
            Value::Colour(v) => put(out, &v.to_u32().to_be_bytes())?,
            Value::Blob(v) => {
                put_size(out, v.len())?;
                put(out, v)?;
                pad(out)?;
            }
        }
    }
    Ok(())
}

fn encode_bundle(bundle: &OscBundle, depth: usize, out: &mut Vec<u8>) -> Result<(), OscError> {
    if depth > MAX_BUNDLE_DEPTH {
        return Err(OscError::Encode {
            reason: "bundles are nested too deeply",
        });
    }
    put(out, BUNDLE)?;
    put(out, &bundle.time_tag().to_raw().to_be_bytes())?;
    for element in bundle.elements() {
        let size_at = out.len();
        put(out, &[0; 4])?;
        match element {
            OscPacket::Message(m) => encode_message(m, out)?,
            OscPacket::Bundle(b) => encode_bundle(b, depth + 1, out)?,
        }
        let size = i32::try_from(out.len() - size_at - 4).map_err(|_| OscError::Encode {
            reason: "a blob or element is larger than 2 GiB",
        })?;
        out[size_at..size_at + 4].copy_from_slice(&size.to_be_bytes());
    }
    Ok(())
}

/// A cursor over one packet or bundle element. `at` counts from the start of the datagram.
#[derive(Clone, Copy)]
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn fail(&self, reason: &'static str) -> OscError {
        OscError::Format {
            offset: self.at,
            reason,
        }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], OscError> {
        let (head, tail) = self
            .bytes
            .split_at_checked(n)
            .ok_or_else(|| self.fail("the packet is truncated"))?;
        self.bytes = tail;
        self.at += n;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], OscError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    /// Consumes the zero bytes that align an item of `len` bytes.
    fn padding(&mut self, len: usize) -> Result<(), OscError> {
        let zeros = self.take(len.next_multiple_of(4) - len)?;
        match zeros.iter().all(|&b| b == 0) {
            true => Ok(()),
            false => Err(self.fail("padding is not zero")),
        }
    }

    fn string(&mut self) -> Result<&'a str, OscError> {
        let len = self.bytes.iter().position(|&b| b == 0);
        let len = len.ok_or_else(|| self.fail("a string has no terminating NUL"))?;
        let text =
            std::str::from_utf8(self.take(len)?).map_err(|_| self.fail("a string is not UTF-8"))?;
        self.take(1)?;
        self.padding(len + 1)?;
        Ok(text)
    }

    fn size(&mut self) -> Result<usize, OscError> {
        let size = i32::from_be_bytes(self.array()?);
        let size = usize::try_from(size).map_err(|_| self.fail("a size is negative"))?;
        match size <= self.bytes.len() {
            true => Ok(size),
            false => Err(self.fail("a size runs past the end of the packet")),
        }
    }
}

fn owned(bytes: &[u8]) -> Result<Vec<u8>, OscError> {
    let mut vec = Vec::new();
    vec.try_reserve_exact(bytes.len())
        .map_err(|_| OscError::OutOfMemory)?;
    vec.extend_from_slice(bytes);
    Ok(vec)
}

fn owned_text(text: &str) -> Result<String, OscError> {
    let mut string = String::new();
    string
        .try_reserve_exact(text.len())
        .map_err(|_| OscError::OutOfMemory)?;
    string.push_str(text);
    Ok(string)
}

fn decode_packet(reader: Reader<'_>, depth: usize) -> Result<OscPacket, OscError> {
    if !reader.bytes.len().is_multiple_of(4) {
        return Err(reader.fail("the size is not a multiple of 4"));
    }
    match reader.bytes.first() {
        Some(b'/') => decode_message(reader).map(OscPacket::Message),
        Some(b'#') => decode_bundle(reader, depth).map(OscPacket::Bundle),
        _ => Err(reader.fail("not a message or a bundle")),
    }
}

fn decode_message(mut reader: Reader<'_>) -> Result<OscMessage, OscError> {
    let start = reader.at;
    let pattern = OscAddressPattern::new(reader.string()?).map_err(|_| OscError::Format {
        offset: start,
        reason: "the address pattern is invalid",
    })?;
    let tags = reader.string()?;
    let tags = tags
        .strip_prefix(',')
        .ok_or_else(|| reader.fail("the type tag string is missing"))?;
    let mut message = OscMessage::new(pattern);
    for tag in tags.bytes() {
        let value = match tag {
            b'i' => Value::Int32(i32::from_be_bytes(reader.array()?)),
            b'f' => Value::Float32(f32::from_be_bytes(reader.array()?)),
            b's' => Value::String(owned_text(reader.string()?)?),
            b'r' => Value::Colour(OscColour::from_u32(u32::from_be_bytes(reader.array()?))),
            b'b' => {
                let size = reader.size()?;
                let blob = owned(reader.take(size)?)?;
                reader.padding(size)?;
                Value::Blob(blob)
            }
            _ => return Err(reader.fail("unknown type tag")),
        };
        message.add_argument(OscArgument(value));
    }
    match reader.bytes.is_empty() {
        true => Ok(message),
        false => Err(reader.fail("bytes follow the last argument")),
    }
}

fn decode_bundle(mut reader: Reader<'_>, depth: usize) -> Result<OscBundle, OscError> {
    if depth > MAX_BUNDLE_DEPTH {
        return Err(reader.fail("bundles are nested too deeply"));
    }
    if reader.take(BUNDLE.len())? != BUNDLE {
        return Err(reader.fail("not a bundle header"));
    }
    let mut bundle = OscBundle::new(OscTimeTag::from_raw(u64::from_be_bytes(reader.array()?)));
    while !reader.bytes.is_empty() {
        let size = reader.size()?;
        let at = reader.at;
        let bytes = reader.take(size)?;
        bundle.add_element(decode_packet(Reader { bytes, at }, depth + 1)?);
    }
    Ok(bundle)
}
