// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Ogg pages and packets, from RFC 3533: page parsing with checksum, resynchronisation, and a
//! packet stream that survives lost pages.

use std::io::{ErrorKind, SeekFrom};

use syrp_format_api::ReadSeek;

use crate::error::{OpusError, alloc};
use crate::toc;

/// Continuation of a packet from the previous page.
const CONTINUED: u8 = 0x01;
/// Last page of its logical stream.
pub(crate) const END: u8 = 0x04;

static CRC: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut r = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            r = (r << 1) ^ if r >> 31 != 0 { 0x04C1_1DB7 } else { 0 };
            k += 1;
        }
        table[i] = r;
        i += 1;
    }
    table
};

/// Continues the Ogg page checksum (CRC-32, polynomial 0x04C11DB7, no reflection, start 0).
fn crc_update(crc: u32, bytes: &[u8]) -> u32 {
    bytes.iter().fold(crc, |crc, &b| {
        (crc << 8) ^ CRC[usize::from((crc >> 24) as u8 ^ b)]
    })
}

/// Builds a page from its lacing table and body, with the checksum filled in.
pub(crate) fn page_bytes(
    flags: u8,
    granule: u64,
    serial: u32,
    seq: u32,
    lacing: &[u8],
    body: &[u8],
) -> Vec<u8> {
    let mut out = b"OggS\0".to_vec();
    out.push(flags);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&serial.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(lacing.len() as u8);
    out.extend_from_slice(lacing);
    out.extend_from_slice(body);
    let sum = crc_update(0, &out);
    out[22..26].copy_from_slice(&sum.to_le_bytes());
    out
}

/// One checked Ogg page.
pub(crate) struct Page {
    /// Byte offset of the page in the input.
    pub(crate) offset: u64,
    /// Byte offset just after the page.
    pub(crate) end: u64,
    pub(crate) flags: u8,
    /// Granule position; `u64::MAX` (−1) when no packet ends on the page.
    pub(crate) granule: u64,
    pub(crate) serial: u32,
    pub(crate) seq: u32,
    lacing: Vec<u8>,
    pub(crate) data: Vec<u8>,
}

impl Page {
    pub(crate) fn continued(&self) -> bool {
        self.flags & CONTINUED != 0
    }

    /// The granule position, or `None` for −1.
    pub(crate) fn granule(&self) -> Option<u64> {
        (self.granule != u64::MAX).then_some(self.granule)
    }

    /// The packets that end on this page, as byte ranges of `data`. A packet continued from the
    /// previous page is left out when `skip_continued` is set, and otherwise has a range that
    /// starts at 0 (its earlier bytes are not here).
    pub(crate) fn completed(&self, skip_continued: bool) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let (mut start, mut run) = (0usize, 0usize);
        let mut first = true;
        for &l in &self.lacing {
            run += usize::from(l);
            if l < 255 {
                if !(first && skip_continued && self.continued()) {
                    out.push((start, start + run));
                }
                start += run;
                run = 0;
                first = false;
            }
        }
        out
    }
}

/// Reads and checks the page that starts at `at`, or `None` if no valid page starts there.
pub(crate) fn read_page(
    r: &mut dyn ReadSeek,
    at: u64,
    limit: u64,
) -> Result<Option<Page>, OpusError> {
    if limit.saturating_sub(at) < 27 {
        return Ok(None);
    }
    r.seek(SeekFrom::Start(at))?;
    let mut head = [0u8; 27];
    r.read_exact(&mut head)?;
    if &head[..4] != b"OggS" || head[4] != 0 {
        return Ok(None);
    }
    let nseg = usize::from(head[26]);
    let mut lacing = alloc(nseg)?;
    lacing.resize(nseg, 0);
    r.read_exact(&mut lacing)?;
    let body: usize = lacing.iter().map(|&l| usize::from(l)).sum();
    let end = at + 27 + nseg as u64 + body as u64;
    if end > limit {
        return Ok(None);
    }
    let mut data = alloc(body)?;
    data.resize(body, 0);
    r.read_exact(&mut data)?;
    // The checksum covers the header with its own field read as zero, then lacing and data.
    let mut sum = crc_update(crc_update(0, &head[..22]), &[0; 4]);
    for part in [&head[26..], &lacing, &data] {
        sum = crc_update(sum, part);
    }
    let stored = u32::from_le_bytes([head[22], head[23], head[24], head[25]]);
    if sum != stored {
        return Ok(None);
    }
    Ok(Some(Page {
        offset: at,
        end,
        flags: head[5],
        granule: u64::from_le_bytes(head[6..14].try_into().unwrap_or([0xFF; 8])),
        serial: u32::from_le_bytes([head[14], head[15], head[16], head[17]]),
        seq: u32::from_le_bytes([head[18], head[19], head[20], head[21]]),
        lacing,
        data,
    }))
}

/// Finds the first valid page that starts at or after `from` and before `limit`.
pub(crate) fn sync_page(
    r: &mut dyn ReadSeek,
    from: u64,
    limit: u64,
) -> Result<Option<Page>, OpusError> {
    let mut at = from;
    let mut chunk = vec![0u8; 8192];
    while at + 27 <= limit {
        let want = usize::try_from(limit - at)
            .unwrap_or(usize::MAX)
            .min(chunk.len());
        r.seek(SeekFrom::Start(at))?;
        match r.read_exact(&mut chunk[..want]) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let mut i = 0;
        while let Some(k) = chunk[i..want].windows(4).position(|w| w == b"OggS") {
            let cand = at + (i + k) as u64;
            if let Some(p) = read_page(r, cand, limit)? {
                return Ok(Some(p));
            }
            i += k + 1;
        }
        if want < 4 {
            break;
        }
        // Keep a 3-byte overlap so a capture pattern split across chunks is found.
        at += (want - 3) as u64;
    }
    Ok(None)
}

/// Finds the last valid page of `serial` in `[floor, limit)` whose granule position is set.
pub(crate) fn last_page(
    r: &mut dyn ReadSeek,
    floor: u64,
    limit: u64,
    serial: u32,
) -> Result<Option<Page>, OpusError> {
    const WINDOW: u64 = 64 * 1024;
    let mut hi = limit;
    while hi > floor {
        let lo = hi.saturating_sub(WINDOW).max(floor);
        let mut found = Vec::new();
        let mut from = lo;
        // Collect the page starts inside [lo, hi), then try them from the last.
        while let Some(p) = sync_page(r, from, hi)? {
            from = p.offset + 1;
            if p.serial == serial && p.granule().is_some() {
                found.push(p);
            }
            if from >= hi {
                break;
            }
        }
        if let Some(p) = found.pop() {
            return Ok(Some(p));
        }
        hi = lo;
    }
    Ok(None)
}

/// What [`Packets::next`] found.
pub(crate) enum Next {
    /// A packet is in the caller's buffer. After a lost page `after_gap` is set, and
    /// `start_pos` is the granule position the packet starts at, when the page says.
    Packet {
        after_gap: bool,
        start_pos: Option<u64>,
    },
    /// The stream ended (end-of-stream page, or no more valid pages).
    End,
}

/// The packets of one logical stream from a byte offset onward, with pages checked.
pub(crate) struct Packets {
    serial: u32,
    next_offset: u64,
    limit: u64,
    page: Option<Page>,
    seg: usize,
    pos: usize,
    pending: Vec<u8>,
    last_seq: Option<u32>,
    gap: bool,
    start_pos: Option<u64>,
    ended: bool,
    max_packet: usize,
}

impl Packets {
    /// Starts at the page boundary `offset`.
    pub(crate) fn new(serial: u32, offset: u64, limit: u64, max_packet: usize) -> Self {
        Self {
            serial,
            next_offset: offset,
            limit,
            page: None,
            seg: 0,
            pos: 0,
            pending: Vec::new(),
            last_seq: None,
            gap: false,
            start_pos: None,
            ended: false,
            max_packet,
        }
    }

    /// True when the packets of the current page are all consumed.
    pub(crate) fn at_page_end(&self) -> bool {
        self.pending.is_empty()
            && self
                .page
                .as_ref()
                .is_none_or(|p| self.seg >= p.lacing.len())
    }

    /// The byte offset of the next page to be read.
    pub(crate) fn next_offset(&self) -> u64 {
        self.next_offset
    }

    /// Reads the next whole packet into `out`.
    pub(crate) fn next(
        &mut self,
        r: &mut dyn ReadSeek,
        out: &mut Vec<u8>,
    ) -> Result<Next, OpusError> {
        loop {
            if let Some(page) = self.page.as_ref() {
                let mut run = 0usize;
                let mut seg = self.seg;
                while seg < page.lacing.len() {
                    let l = usize::from(page.lacing[seg]);
                    run += l;
                    seg += 1;
                    if l < 255 {
                        let bytes = &page.data[self.pos..self.pos + run];
                        if self.pending.len() + bytes.len() > self.max_packet {
                            return Err(OpusError::BadPacket {
                                reason: "packet longer than this reader accepts",
                            });
                        }
                        out.clear();
                        out.try_reserve_exact(self.pending.len() + bytes.len())
                            .map_err(|_| OpusError::OutOfMemory)?;
                        out.append(&mut self.pending);
                        out.extend_from_slice(bytes);
                        self.pos += run;
                        self.seg = seg;
                        let after_gap = std::mem::take(&mut self.gap);
                        return Ok(Next::Packet {
                            after_gap,
                            start_pos: self.start_pos.take(),
                        });
                    }
                }
                // The page ends inside a packet: carry the rest.
                let rest = &page.data[self.pos..self.pos + run];
                if self.pending.len() + rest.len() > self.max_packet {
                    return Err(OpusError::BadPacket {
                        reason: "packet longer than this reader accepts",
                    });
                }
                self.pending
                    .try_reserve_exact(rest.len())
                    .map_err(|_| OpusError::OutOfMemory)?;
                self.pending.extend_from_slice(rest);
                self.ended = page.flags & END != 0;
                self.page = None;
            }
            if self.ended {
                return Ok(Next::End);
            }
            let Some(p) = self.load(r)? else {
                return Ok(Next::End);
            };
            self.accept(p);
        }
    }

    /// The next valid page of this stream at or after `next_offset`.
    fn load(&mut self, r: &mut dyn ReadSeek) -> Result<Option<Page>, OpusError> {
        let mut from = self.next_offset;
        while let Some(p) = sync_page(r, from, self.limit)? {
            if p.serial == self.serial {
                return Ok(Some(p));
            }
            from = p.end;
        }
        self.next_offset = self.limit;
        Ok(None)
    }

    fn accept(&mut self, p: Page) {
        // A page that does not start where the last one ended means pages were lost.
        if p.offset != self.next_offset || self.last_seq.is_some_and(|s| p.seq != s.wrapping_add(1))
        {
            self.gap = self.last_seq.is_some();
        }
        self.next_offset = p.end;
        self.last_seq = Some(p.seq);
        let skip = p.continued() && (self.pending.is_empty() || self.gap);
        if self.gap || !p.continued() {
            self.pending.clear();
        }
        let (mut seg, mut pos) = (0usize, 0usize);
        if skip {
            // Drop the tail of a packet whose start was lost.
            for &l in &p.lacing {
                seg += 1;
                pos += usize::from(l);
                if l < 255 {
                    break;
                }
            }
        }
        if self.gap {
            self.start_pos = p.granule().and_then(|g| {
                let sum: u64 = p
                    .completed(skip)
                    .iter()
                    .map(|&(s, e)| toc::samples(&p.data[s..e]).map_or(0, u64::from))
                    .sum();
                g.checked_sub(sum)
            });
        }
        self.seg = seg;
        self.pos = pos;
        self.page = Some(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with the given fields, checksum filled in.
    pub(crate) fn page(
        flags: u8,
        granule: u64,
        serial: u32,
        seq: u32,
        packets: &[&[u8]],
    ) -> Vec<u8> {
        let mut lacing = Vec::new();
        let mut body = Vec::new();
        for p in packets {
            let mut n = p.len();
            while n >= 255 {
                lacing.push(255);
                n -= 255;
            }
            lacing.push(n as u8);
            body.extend_from_slice(p);
        }
        raw_page(flags, granule, serial, seq, &lacing, &body)
    }

    fn raw_page(
        flags: u8,
        granule: u64,
        serial: u32,
        seq: u32,
        lacing: &[u8],
        body: &[u8],
    ) -> Vec<u8> {
        let mut out = b"OggS\0".to_vec();
        out.push(flags);
        out.extend_from_slice(&granule.to_le_bytes());
        out.extend_from_slice(&serial.to_le_bytes());
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.push(lacing.len() as u8);
        out.extend_from_slice(lacing);
        out.extend_from_slice(body);
        let sum = crc_update(0, &out);
        out[22..26].copy_from_slice(&sum.to_le_bytes());
        out
    }

    fn cursor(b: Vec<u8>) -> std::io::Cursor<Vec<u8>> {
        std::io::Cursor::new(b)
    }

    #[test]
    fn b2_crc_matches_the_rfc_3533_check_value() {
        // The CRC-32 of "123456789" with this polynomial and no reflection is 0x89A1897F.
        assert_eq!(crc_update(0, b"123456789"), 0x89A1_897F);
    }

    #[test]
    fn b2_sync_finds_a_page_after_garbage_and_rejects_bad_checksums() {
        let mut bytes = b"junk OggS junk".to_vec();
        let mut bad = page(0, 0, 1, 0, &[b"xx"]);
        bad[29] ^= 1;
        bytes.extend_from_slice(&bad);
        let good_at = bytes.len() as u64;
        bytes.extend_from_slice(&page(0, 5, 1, 1, &[b"ok"]));
        let len = bytes.len() as u64;
        let p = sync_page(&mut cursor(bytes), 0, len).unwrap().unwrap();
        assert_eq!((p.offset, p.granule, p.seq), (good_at, 5, 1));
    }

    #[test]
    fn b2_packets_span_pages_and_report_a_lost_page() {
        let big = vec![7u8; 300];
        let mut bytes = raw_page(0, u64::MAX, 9, 0, &[255], &big[..255]);
        bytes.extend_from_slice(&page(CONTINUED, 960, 9, 1, &[&big[255..], &[0xF8, 1]]));
        bytes.extend_from_slice(&page(0, 1920, 9, 3, &[&[0xF8, 2]])); // page 2 lost
        let len = bytes.len() as u64;
        let mut r = cursor(bytes);
        let mut s = Packets::new(9, 0, len, 1 << 20);
        let mut out = Vec::new();
        let n = s.next(&mut r, &mut out).unwrap();
        assert!(matches!(
            n,
            Next::Packet {
                after_gap: false,
                ..
            }
        ));
        assert_eq!(out.len(), 300);
        s.next(&mut r, &mut out).unwrap();
        assert_eq!(out, [0xF8, 1]);
        let Next::Packet {
            after_gap,
            start_pos,
        } = s.next(&mut r, &mut out).unwrap()
        else {
            panic!("expected a packet");
        };
        assert!(after_gap);
        assert_eq!(start_pos, Some(1920 - 960));
        assert!(matches!(s.next(&mut r, &mut out).unwrap(), Next::End));
    }
}
