// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! ID3v2.2, 2.3 and 2.4, ID3v1 and APEv2, from the id3.org informal standards and the public
//! APEv2 layout. Text frames become `Tag`s; every other frame is kept byte for byte.

use syrp_format_api::{FormatError, Metadata, MetadataItem, Tag};

use crate::error::Mp3Error;
use crate::scan::Input;

fn bad(what: &'static str) -> FormatError {
    Mp3Error::BadTag(what).into()
}

fn syncsafe(b: &[u8]) -> Option<u32> {
    b.iter()
        .all(|x| x & 0x80 == 0)
        .then(|| b.iter().fold(0, |a, &x| (a << 7) | u32::from(x)))
}

fn be(b: &[u8]) -> u32 {
    b.iter().fold(0, |a, &x| (a << 8) | u32::from(x))
}

/// Undoes unsynchronisation: `FF 00` becomes `FF`.
fn deunsync(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        out.push(b[i]);
        i += if b[i] == 0xFF && b.get(i + 1) == Some(&0) {
            2
        } else {
            1
        };
    }
    out
}

/// Decodes a text value. Invalid sequences become U+FFFD; the NULs that separate several values
/// become `/` and trailing NULs are dropped (Syrp's choice).
pub(crate) fn decode_text(encoding: u8, b: &[u8]) -> Result<String, FormatError> {
    let s = match encoding {
        0 => b.iter().map(|&c| char::from(c)).collect(),
        3 => String::from_utf8_lossy(b).into_owned(),
        1 | 2 => {
            let (big, b) = match (encoding, b) {
                (1, [0xFF, 0xFE, r @ ..]) => (false, r),
                (1, [0xFE, 0xFF, r @ ..]) => (true, r),
                (1, _) => return Err(bad("UTF-16 text has no byte order mark")),
                _ => (true, b),
            };
            let units = b.chunks_exact(2).map(|c| {
                if big {
                    u16::from_be_bytes([c[0], c[1]])
                } else {
                    u16::from_le_bytes([c[0], c[1]])
                }
            });
            char::decode_utf16(units)
                .map(|r| r.unwrap_or('\u{FFFD}'))
                .filter(|&c| c != '\u{FEFF}')
                .collect()
        }
        _ => return Err(bad("unknown text encoding")),
    };
    let s: String = s;
    Ok(s.trim_end_matches('\0').replace('\0', "/"))
}

fn tag_for(id: &str) -> Option<Tag> {
    Some(match id {
        "TIT2" | "TT2" => Tag::Title,
        "TPE1" | "TP1" => Tag::Artist,
        "TALB" | "TAL" => Tag::Album,
        "TCON" | "TCO" => Tag::Genre,
        "TDRC" | "TYER" | "TYE" => Tag::Date,
        "TRCK" | "TRK" => Tag::TrackNumber,
        "TCOP" | "TCR" => Tag::Copyright,
        "TSSE" | "TENC" | "TSS" | "TEN" => Tag::Encoder,
        _ => return None,
    })
}

/// Offset of the first NUL terminator in `b`, for an encoding with `unit`-byte code units.
fn terminator(b: &[u8], unit: usize) -> Option<usize> {
    (0..b.len().saturating_sub(unit - 1))
        .step_by(unit)
        .find(|&i| b[i..i + unit].iter().all(|&x| x == 0))
}

fn frame_item(id: &str, data: &[u8], meta: &mut Metadata) -> Result<(), FormatError> {
    let text = id.starts_with('T') && id != "TXXX" && id != "TXX";
    let (Some((&enc, rest)), true) = (
        data.split_first(),
        text || matches!(id, "COMM" | "COM" | "TXXX" | "TXX"),
    ) else {
        meta.push(MetadataItem::Other(id.to_owned(), data.to_vec()));
        return Ok(());
    };
    let unit = if matches!(enc, 1 | 2) { 2 } else { 1 };
    let item = if text {
        MetadataItem::Tag(
            tag_for(id).unwrap_or_else(|| Tag::Custom(id.to_owned())),
            decode_text(enc, rest)?,
        )
    } else if matches!(id, "COMM" | "COM") {
        let body = rest
            .get(3..)
            .ok_or_else(|| bad("COMM frame is too short"))?;
        let cut = terminator(body, unit).ok_or_else(|| bad("COMM frame has no description end"))?;
        MetadataItem::Tag(Tag::Comment, decode_text(enc, &body[cut + unit..])?)
    } else {
        let cut = terminator(rest, unit).ok_or_else(|| bad("TXXX frame has no description end"))?;
        MetadataItem::Tag(
            Tag::Custom(decode_text(enc, &rest[..cut])?),
            decode_text(enc, &rest[cut + unit..])?,
        )
    };
    meta.push(item);
    Ok(())
}

/// Parses the ID3v2 tag that fills `tag` (header included) and appends its items.
pub(crate) fn parse_v2(tag: &[u8], meta: &mut Metadata) -> Result<(), FormatError> {
    let version = tag[3];
    let flags = tag[5];
    let size = syncsafe(&tag[6..10]).ok_or_else(|| bad("tag size is not synchsafe"))? as usize;
    let footer = if version == 4 && flags & 0x10 != 0 {
        10
    } else {
        0
    };
    if tag.len() != 10 + size + footer {
        return Err(bad("tag size disagrees with the bytes present"));
    }
    let raw = &tag[10..10 + size];
    let whole;
    // Versions 2.2 and 2.3 unsynchronise the whole tag; 2.4 does it frame by frame.
    let mut body = if flags & 0x80 != 0 && version < 4 {
        whole = deunsync(raw);
        &whole[..]
    } else {
        raw
    };
    if version == 2 && flags & 0x40 != 0 {
        return Err(Mp3Error::UnsupportedTag("compressed ID3v2.2 tag").into());
    }
    if version >= 3 && flags & 0x40 != 0 {
        let skip = if version == 3 {
            4 + body.get(..4).map_or(0, |b| be(b) as usize)
        } else {
            body.get(..4)
                .and_then(syncsafe)
                .ok_or_else(|| bad("bad extended header size"))? as usize
        };
        body = body
            .get(skip..)
            .ok_or_else(|| bad("extended header runs past the tag"))?;
    }
    let (id_len, head) = if version == 2 { (3, 6) } else { (4, 10) };
    while body.len() >= head && body[0] != 0 {
        let id = std::str::from_utf8(&body[..id_len])
            .ok()
            .filter(|s| {
                s.bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            })
            .ok_or_else(|| bad("frame id is not A-Z or 0-9"))?;
        let len = match version {
            2 => be(&body[3..6]),
            3 => be(&body[4..8]),
            _ => syncsafe(&body[4..8]).ok_or_else(|| bad("frame size is not synchsafe"))?,
        } as usize;
        let fflags = if version == 2 {
            [0, 0]
        } else {
            [body[8], body[9]]
        };
        let data = body
            .get(head..)
            .and_then(|d| d.get(..len))
            .ok_or_else(|| bad("frame runs past the tag"))?;
        body = &body[head + len..];
        let mut data = data.to_vec();
        // Frame flags: 2.3 has compression/encryption in the high bits of the second byte, 2.4 in
        // the first byte's low bits. Such frames are kept as stored.
        let opaque = match version {
            3 => fflags[1] & 0xC0 != 0,
            4 => fflags[1] & 0x0C != 0,
            _ => false,
        };
        if version == 4 {
            if fflags[1] & 0x02 != 0 || flags & 0x80 != 0 {
                data = deunsync(&data);
            }
            if !opaque {
                // Extra bytes follow the flag order: group identity, then data length.
                if fflags[1] & 0x40 != 0 {
                    data.drain(..data.len().min(1));
                }
                if fflags[1] & 0x01 != 0 {
                    data.drain(..data.len().min(4));
                }
            }
        } else if version == 3 && fflags[1] & 0x20 != 0 && !opaque && !data.is_empty() {
            data.remove(0);
        }
        if opaque {
            meta.push(MetadataItem::Other(id.to_owned(), data));
        } else {
            frame_item(id, &data, meta)?;
        }
    }
    Ok(())
}

fn trim(b: &[u8]) -> String {
    let s: String = b.iter().map(|&c| char::from(c)).collect();
    s.trim_end_matches(['\0', ' ']).to_owned()
}

/// Appends the items of a 128-byte ID3v1 (or v1.1) tag.
pub(crate) fn parse_v1(b: &[u8; 128], meta: &mut Metadata) {
    let mut put = |tag, v: String| {
        if !v.is_empty() {
            meta.push(MetadataItem::Tag(tag, v));
        }
    };
    put(Tag::Title, trim(&b[3..33]));
    put(Tag::Artist, trim(&b[33..63]));
    put(Tag::Album, trim(&b[63..93]));
    put(Tag::Date, trim(&b[93..97]));
    let v11 = b[125] == 0 && b[126] != 0;
    put(Tag::Comment, trim(&b[97..if v11 { 125 } else { 127 }]));
    if v11 {
        put(Tag::TrackNumber, b[126].to_string());
    }
    if b[127] != 255 {
        put(Tag::Genre, b[127].to_string());
    }
}

/// Reads the tags: ID3v2 at `v2_len` bytes from the start, else ID3v1 at the end; an APEv2 tag
/// before the ID3v1 trailer (or at the very end) is kept as `Other("APE", bytes)`.
pub(crate) fn read_all(input: &mut Input, v2_len: u64) -> Result<Metadata, FormatError> {
    let mut meta = Metadata::new();
    let len = input.len;
    let mut at = 0;
    while at < v2_len.min(len) {
        let mut head = [0u8; 10];
        input.read_at(at, &mut head)?;
        let total =
            crate::header::id3v2_len(&head).ok_or_else(|| bad("tag header is malformed"))?;
        if at + total > len {
            return Err(bad("tag runs past the end of the file"));
        }
        let mut tag = Vec::new();
        tag.try_reserve_exact(total as usize)
            .map_err(|_| Mp3Error::TooLarge)?;
        tag.resize(total as usize, 0);
        input.read_at(at, &mut tag)?;
        parse_v2(&tag, &mut meta)?;
        at += total;
    }
    let mut v1 = [0u8; 128];
    let has_v1 = len >= 128 && input.read_at(len - 128, &mut v1)? == 128 && &v1[..3] == b"TAG";
    if has_v1 && v2_len == 0 {
        parse_v1(&v1, &mut meta);
    }
    let end = len - if has_v1 { 128 } else { 0 };
    if end >= 32 {
        let mut f = [0u8; 32];
        input.read_at(end - 32, &mut f)?;
        if &f[..8] == b"APETAGEX" {
            let size = u64::from(u32::from_le_bytes([f[12], f[13], f[14], f[15]]));
            let header = if u32::from_le_bytes([f[20], f[21], f[22], f[23]]) & 0x8000_0000 != 0 {
                32
            } else {
                0
            };
            if size >= 32 && size + header <= end {
                let n = (size + header) as usize;
                let mut ape = Vec::new();
                ape.try_reserve_exact(n).map_err(|_| Mp3Error::TooLarge)?;
                ape.resize(n, 0);
                input.read_at(end - size - header, &mut ape)?;
                meta.push(MetadataItem::Other("APE".to_owned(), ape));
            }
        }
    }
    Ok(meta)
}
