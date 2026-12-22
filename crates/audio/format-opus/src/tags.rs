// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `OpusTags` (RFC 7845 section 5.2): Vorbis-comment style fields and the vendor string.

use syrp_format_api::{Metadata, MetadataItem, Tag};

use crate::error::OpusError;

/// The leading bytes of the comment packet.
pub(crate) const MAGIC: &[u8; 8] = b"OpusTags";
/// The picture field: a base64 FLAC `PICTURE` block.
const PICTURE: &str = "METADATA_BLOCK_PICTURE";

/// The standard tag a field name stands for, whatever its case.
fn tag_for(name: &str) -> Tag {
    match name.to_ascii_uppercase().as_str() {
        "TITLE" => Tag::Title,
        "ARTIST" => Tag::Artist,
        "ALBUM" => Tag::Album,
        "GENRE" => Tag::Genre,
        "DATE" => Tag::Date,
        "COMMENT" | "DESCRIPTION" => Tag::Comment,
        "TRACKNUMBER" => Tag::TrackNumber,
        "COPYRIGHT" => Tag::Copyright,
        "ENCODER" => Tag::Encoder,
        _ => Tag::Custom(name.to_owned()),
    }
}

/// The field name written for `tag`, or `None` when Vorbis comments cannot hold it.
pub(crate) fn field_name(tag: &Tag) -> Option<&str> {
    Some(match tag {
        Tag::Title => "TITLE",
        Tag::Artist => "ARTIST",
        Tag::Album => "ALBUM",
        Tag::Genre => "GENRE",
        Tag::Date => "DATE",
        Tag::Comment => "COMMENT",
        Tag::TrackNumber => "TRACKNUMBER",
        Tag::Copyright => "COPYRIGHT",
        Tag::Encoder => "ENCODER",
        Tag::Custom(name) => name.as_str(),
        _ => return None,
    })
    .filter(|n| !n.is_empty() && n.bytes().all(|c| (0x20..=0x7D).contains(&c) && c != b'='))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = u32::from(c[0]) << 16
            | u32::from(*c.get(1).unwrap_or(&0)) << 8
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(char::from(B64[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 with padding, or `None` if `text` is not exactly that.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let t = text.as_bytes();
    if !t.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(t.len() / 4 * 3);
    for (i, quad) in t.chunks(4).enumerate() {
        let last = i == t.len() / 4 - 1;
        let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for &c in &quad[..4 - pad] {
            n = n << 6 | u32::try_from(B64.iter().position(|&b| b == c)?).ok()?;
        }
        n <<= 6 * pad as u32;
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    Some(out)
}

/// A little-endian `u32` length and that many bytes from `p`, advancing it.
fn take<'a>(p: &mut &'a [u8]) -> Result<&'a [u8], OpusError> {
    let bad = OpusError::BadTags {
        reason: "a length runs past the packet",
    };
    let (len, rest) = p.split_first_chunk::<4>().ok_or(bad)?;
    let len = usize::try_from(u32::from_le_bytes(*len)).unwrap_or(usize::MAX);
    if len > rest.len() {
        return Err(OpusError::BadTags {
            reason: "a length runs past the packet",
        });
    }
    let (field, rest) = rest.split_at(len);
    *p = rest;
    Ok(field)
}

/// Parses an `OpusTags` packet into metadata: the vendor string first, then the fields in
/// order. A field without `=` is skipped (Syrp's choice).
pub(crate) fn parse(packet: &[u8]) -> Result<Metadata, OpusError> {
    let mut p = packet.strip_prefix(MAGIC).ok_or(OpusError::BadTags {
        reason: "missing the OpusTags marker",
    })?;
    let mut meta = Metadata::new();
    meta.push(MetadataItem::Other("vendor".into(), take(&mut p)?.to_vec()));
    let count = p
        .split_first_chunk::<4>()
        .map(|(c, _)| u32::from_le_bytes(*c))
        .ok_or(OpusError::BadTags {
            reason: "no comment count",
        })?;
    p = &p[4..];
    // Each comment takes at least its 4-byte length, so a larger count cannot be honest.
    if usize::try_from(count).unwrap_or(usize::MAX) > p.len() / 4 {
        return Err(OpusError::BadTags {
            reason: "more comments than the packet can hold",
        });
    }
    for _ in 0..count {
        let field = String::from_utf8_lossy(take(&mut p)?).into_owned();
        let Some((name, value)) = field.split_once('=') else {
            continue;
        };
        if name.eq_ignore_ascii_case(PICTURE) {
            let bytes = base64_decode(value).unwrap_or_else(|| value.as_bytes().to_vec());
            meta.push(MetadataItem::Other(PICTURE.into(), bytes));
        } else {
            meta.push(MetadataItem::Tag(tag_for(name), value.to_owned()));
        }
    }
    Ok(meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b3_base64_round_trips_every_padding() {
        for n in 0..8 {
            let data: Vec<u8> = (0..n).map(|i| (i * 37 + 5) as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&data)), Some(data));
        }
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_decode("TQ=="), Some(b"M".to_vec()));
        assert_eq!(base64_decode("T=Q="), None);
        assert_eq!(base64_decode("TWF"), None);
    }
}
