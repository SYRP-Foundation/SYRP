// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Ogg pages (RFC 3533): header parsing, resynchronisation, checksums, packet assembly.

// The reader that uses the whole page layer arrives in the next increment of WP-2.2-01.
#![allow(dead_code)]

use std::io::SeekFrom;

use syrp_format_api::ReadSeek;

use crate::error::OggError;

pub(crate) const FLAG_CONTINUED: u8 = 1;
pub(crate) const FLAG_BOS: u8 = 2;
pub(crate) const FLAG_EOS: u8 = 4;

/// RFC 3533's checksum: CRC-32, polynomial 0x04C11DB7, zero start, no reflection.
fn crc32(data: &[u8]) -> u32 {
    data.iter().fold(0, |mut c, &b| {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = if c >> 31 == 1 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
        }
        c
    })
}

/// A parsed page header.
#[derive(Clone, Copy)]
pub(crate) struct PageHead {
    pub offset: u64,
    pub flags: u8,
    pub granule: i64,
    pub serial: u32,
    pub seq: u32,
    nsegs: u8,
    lacing: [u8; 255],
}

impl PageHead {
    pub(crate) fn header_len(&self) -> usize {
        27 + usize::from(self.nsegs)
    }
    pub(crate) fn body_len(&self) -> usize {
        self.lacing[..usize::from(self.nsegs)]
            .iter()
            .map(|&l| usize::from(l))
            .sum()
    }
    pub(crate) fn end(&self) -> u64 {
        self.offset + (self.header_len() + self.body_len()) as u64
    }
}

/// Reads up to `buf.len()` bytes at `offset`; fewer only at the end of the input.
fn read_at(src: &mut dyn ReadSeek, offset: u64, buf: &mut [u8]) -> Result<usize, OggError> {
    src.seek(SeekFrom::Start(offset))?;
    let mut n = 0;
    while n < buf.len() {
        match src.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(n)
}

/// The page header at exactly `offset`, or `None` when no valid header starts there.
pub(crate) fn head_at(src: &mut dyn ReadSeek, offset: u64) -> Result<Option<PageHead>, OggError> {
    let mut raw = [0u8; 27 + 255];
    if read_at(src, offset, &mut raw[..27])? < 27 || &raw[..4] != b"OggS" || raw[4] != 0 {
        return Ok(None);
    }
    let n = usize::from(raw[26]);
    if read_at(src, offset + 27, &mut raw[27..27 + n])? < n {
        return Ok(None);
    }
    let field = |a: usize, b: usize| &raw[a..b];
    let mut lacing = [0u8; 255];
    lacing[..n].copy_from_slice(&raw[27..27 + n]);
    Ok(Some(PageHead {
        offset,
        flags: raw[5],
        granule: i64::from_le_bytes(field(6, 14).try_into().expect("8 bytes")),
        serial: u32::from_le_bytes(field(14, 18).try_into().expect("4 bytes")),
        seq: u32::from_le_bytes(field(18, 22).try_into().expect("4 bytes")),
        nsegs: raw[26],
        lacing,
    }))
}

/// The first page header that starts at or after `from` and before `limit`.
pub(crate) fn find_page(
    src: &mut dyn ReadSeek,
    from: u64,
    limit: u64,
) -> Result<Option<PageHead>, OggError> {
    let mut pos = from;
    let mut buf = [0u8; 4096];
    while pos < limit {
        let n = read_at(src, pos, &mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        for i in 0..n.saturating_sub(3) {
            let at = pos + i as u64;
            if at >= limit {
                return Ok(None);
            }
            if &buf[i..i + 4] == b"OggS"
                && let Some(h) = head_at(src, at)?
            {
                return Ok(Some(h));
            }
        }
        pos += n.saturating_sub(3).max(1) as u64;
    }
    Ok(None)
}

/// A page read in full: header and body, checksum verified.
pub(crate) struct Page {
    pub head: PageHead,
    pub body: Vec<u8>,
}

/// Reads the page `head` describes, checking its length against `len` (the input length)
/// before allocating, and its checksum.
pub(crate) fn read_page(
    src: &mut dyn ReadSeek,
    head: PageHead,
    len: u64,
) -> Result<Page, OggError> {
    if head.end() > len {
        return Err(OggError::Truncated);
    }
    let total = head.header_len() + head.body_len();
    let mut raw = Vec::new();
    raw.try_reserve_exact(total)
        .map_err(|_| OggError::OutOfMemory)?;
    raw.resize(total, 0);
    if read_at(src, head.offset, &mut raw)? < total {
        return Err(OggError::Truncated);
    }
    let stored = u32::from_le_bytes(raw[22..26].try_into().expect("4 bytes"));
    raw[22..26].fill(0);
    if crc32(&raw) != stored {
        return Err(OggError::BadPage);
    }
    let body = raw.split_off(head.header_len());
    Ok(Page { head, body })
}

/// Turns pages into packets, carrying a packet that continues on the next page.
#[derive(Default)]
pub(crate) struct Assembler {
    partial: Vec<u8>,
    /// A continued packet whose start is missing is skipped up to its end.
    skipping: bool,
}

impl Assembler {
    /// Forgets any carried bytes; the next page starts a fresh packet (or skips its
    /// continued fragment).
    pub(crate) fn reset(&mut self) {
        self.partial.clear();
        self.skipping = false;
    }

    /// Splits `page`'s body into the packets that end on it. A fragment continued from a page
    /// the assembler never saw is dropped. Returns the finished packets.
    pub(crate) fn push(&mut self, page: &Page, fresh: bool) -> Result<Vec<Vec<u8>>, OggError> {
        let continued = page.head.flags & FLAG_CONTINUED != 0;
        if fresh && continued {
            self.partial.clear();
            self.skipping = true;
        } else if !continued {
            self.partial.clear();
            self.skipping = false;
        }
        let mut out = Vec::new();
        let mut at = 0;
        for &lace in &page.head.lacing[..usize::from(page.head.nsegs)] {
            let seg = &page.body[at..at + usize::from(lace)];
            at += usize::from(lace);
            if !self.skipping {
                self.partial
                    .try_reserve(seg.len())
                    .map_err(|_| OggError::OutOfMemory)?;
                self.partial.extend_from_slice(seg);
            }
            if lace < 255 {
                if self.skipping {
                    self.skipping = false;
                } else {
                    out.try_reserve(1).map_err(|_| OggError::OutOfMemory)?;
                    out.push(std::mem::take(&mut self.partial));
                }
            }
        }
        Ok(out)
    }

    /// The bytes of the packet that has begun but not yet ended.
    pub(crate) fn partial_bytes(&self) -> &[u8] {
        &self.partial
    }

    /// Whether a packet is half-way across pages.
    pub(crate) fn has_partial(&self) -> bool {
        !self.partial.is_empty() || self.skipping
    }
}
