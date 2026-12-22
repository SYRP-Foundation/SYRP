// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Ogg Vorbis reader: pages and packets from [`crate::page`], audio from `lewton`'s
//! packet decoder, exact random access by granule position.

use std::io::SeekFrom;
use std::panic::{AssertUnwindSafe, catch_unwind};

use lewton::audio::{PreviousWindowRight, get_decoded_sample_count, read_audio_packet_generic};
use lewton::header::{
    HeaderReadError, IdentHeader, SetupHeader, read_header_comment, read_header_ident,
    read_header_setup,
};
use syrp_audio_api::{ChannelSet, Speaker};
use syrp_format_api::{
    AnyBlockMut, AudioReader, AudioSpec, Metadata, MetadataItem, ReadSeek, SampleKind,
};

use crate::error::OggError;
use crate::page::{Assembler, FLAG_BOS, FLAG_EOS, Page, PageHead, find_page, head_at, read_page};
use crate::setup_check::codebooks_fit;
use crate::tags::tag_for;

/// A forward gap of fewer frames than this is decoded through; a larger one seeks.
const FORWARD_WINDOW: u64 = 1 << 16;

/// Whether every length in a comment header fits the packet. `lewton` allocates a field before
/// it reads it, so a damaged length of gigabytes would abort the process instead of failing.
fn comment_lengths_fit(packet: &[u8]) -> bool {
    let u32_at = |at: usize| {
        let bytes = packet.get(at..at.checked_add(4)?)?;
        usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    let Some(vendor) = u32_at(7) else {
        return false;
    };
    let Some(count) = vendor.checked_add(11).and_then(u32_at) else {
        return false;
    };
    let mut at = vendor + 15;
    for _ in 0..count {
        match u32_at(at).and_then(|n| at.checked_add(4)?.checked_add(n)) {
            Some(next) if next <= packet.len() => at = next,
            _ => return false,
        }
        if at > packet.len() {
            return false;
        }
    }
    at <= packet.len()
}

/// `lewton` is written to return errors, but a panic on hostile input must still never
/// reach the caller.
fn guarded<T>(f: impl FnOnce() -> Result<T, OggError>) -> Result<T, OggError> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err(OggError::BadPacket))
}

/// The last page in `lo.offset..hi` (page starts) for which `pred` holds, where `pred` is true
/// for a prefix of the pages. `lo` itself is taken to satisfy it. Costs O(log(hi - lo)) page
/// probes of at most one page of scanning each.
fn bisect(
    src: &mut dyn ReadSeek,
    mut lo: PageHead,
    mut hi: u64,
    pred: impl Fn(&PageHead) -> bool,
) -> Result<PageHead, OggError> {
    while lo.end() < hi {
        let mid = lo.end() + (hi - lo.end()) / 2;
        match find_page(src, mid, hi)? {
            Some(h) if pred(&h) => lo = h,
            _ => hi = mid,
        }
    }
    Ok(lo)
}

/// Vorbis I's channel order for 1 to 8 channels, by speaker (its section 4.3.9).
pub(crate) fn vorbis_order(n: usize) -> Option<(ChannelSet, &'static [Speaker])> {
    use Speaker::{
        Centre as C, CentreSurround as Cs, Left as L, LeftRearSurround as Lr, LeftSurround as Ls,
        Lfe, Right as R, RightRearSurround as Rr, RightSurround as Rs,
    };
    Some(match n {
        1 => (ChannelSet::mono(), &[C]),
        2 => (ChannelSet::stereo(), &[L, R]),
        3 => (ChannelSet::lcr(), &[L, C, R]),
        4 => (ChannelSet::quadraphonic(), &[L, R, Ls, Rs]),
        5 => (ChannelSet::surround_5_0(), &[L, C, R, Ls, Rs]),
        6 => (ChannelSet::surround_5_1(), &[L, C, R, Ls, Rs, Lfe]),
        7 => (ChannelSet::surround_6_1(), &[L, C, R, Ls, Rs, Cs, Lfe]),
        8 => (ChannelSet::surround_7_1(), &[L, C, R, Ls, Rs, Lr, Rr, Lfe]),
        _ => return None,
    })
}

pub(crate) struct OggReader {
    src: Box<dyn ReadSeek>,
    len: u64,
    serial: u32,
    ident: IdentHeader,
    setup: SetupHeader,
    spec: AudioSpec,
    metadata: Metadata,
    /// For each channel of the caller's layout, the Vorbis channel that feeds it.
    source_of: Vec<usize>,
    /// Absolute granule position of the first output sample (a stream may start above zero).
    g0: u64,
    length: u64,
    first_audio: Option<PageHead>,
    pwr: PreviousWindowRight,
    asm: Assembler,
    expect_seq: Option<u32>,
    next_off: Option<u64>,
    /// Absolute position after the last decoded sample.
    pos: u64,
    /// The last page's decoded audio, one vector per Vorbis channel, from `block_start`.
    block: Vec<Vec<f32>>,
    block_start: u64,
    /// The most `lewton`'s output can run ahead of a granule position (see `pending`).
    max_pending: u64,
    /// Packets decoded so far (tests check that forward reads decode each packet once).
    decoded: u64,
}

fn header_error(e: &HeaderReadError, what: &'static str) -> OggError {
    match e {
        HeaderReadError::UnsupportedVorbisVersion => {
            OggError::unsupported("a Vorbis version above I")
        }
        _ => OggError::header(what),
    }
}

impl OggReader {
    pub(crate) fn open(mut src: Box<dyn ReadSeek>) -> Result<Self, OggError> {
        let len = src.seek(SeekFrom::End(0))?;
        let first = head_at(&mut *src, 0)?
            .filter(|h| h.flags & FLAG_BOS != 0)
            .ok_or(OggError::NotOggVorbis)?;
        let serial = first.serial;
        let (mut asm, mut packets, mut off, mut seq) = (Assembler::default(), Vec::new(), 0, None);
        while packets.len() < 3 {
            let head = head_at(&mut *src, off)?.ok_or(if off >= len {
                OggError::Truncated
            } else {
                OggError::BadPage
            })?;
            let page = read_page(&mut *src, head, len)?;
            off = head.end();
            if head.serial != serial {
                continue;
            }
            if seq.is_some_and(|s| s != head.seq) {
                return Err(OggError::LostPage);
            }
            seq = Some(head.seq.wrapping_add(1));
            packets.extend(asm.push(&page, false)?);
            if packets
                .first()
                .is_some_and(|p| !p.starts_with(b"\x01vorbis"))
            {
                return Err(OggError::NotOggVorbis);
            }
        }
        if packets.len() > 3 || asm.has_partial() {
            return Err(OggError::header(
                "audio data shares a page with the headers",
            ));
        }
        let ident = read_header_ident(&packets[0])
            .map_err(|e| header_error(&e, "identification header"))?;
        // Fields keep file order; the vendor string comes first (Syrp's choice).
        if !comment_lengths_fit(&packets[1]) {
            return Err(OggError::header("comment header"));
        }
        let comments =
            read_header_comment(&packets[1]).map_err(|_| OggError::header("comment header"))?;
        let mut metadata = Metadata::default();
        metadata.push(MetadataItem::Other(
            "vendor".into(),
            comments.vendor.into_bytes(),
        ));
        for (name, value) in comments.comment_list {
            metadata.push(MetadataItem::Tag(tag_for(&name), value));
        }
        if !codebooks_fit(&packets[2]) {
            return Err(OggError::header("setup header codebooks"));
        }
        let setup = guarded(|| {
            read_header_setup(
                &packets[2],
                ident.audio_channels,
                (ident.blocksize_0, ident.blocksize_1),
            )
            .map_err(|e| header_error(&e, "setup header"))
        })?;
        let channels = usize::from(ident.audio_channels);
        if channels == 0 || ident.audio_sample_rate == 0 {
            return Err(OggError::header("zero channels or sample rate"));
        }
        let (set, order) =
            vorbis_order(channels).unwrap_or((ChannelSet::discrete(channels as u32), &[]));
        let source_of = (0..channels)
            .map(|d| {
                set.speaker(d)
                    .and_then(|s| order.iter().position(|&x| x == s))
                    .unwrap_or(d)
            })
            .collect();
        // Syrp's choice: a decoder that produces floats reports 32-bit float samples.
        let spec = AudioSpec::new(
            f64::from(ident.audio_sample_rate),
            set,
            32,
            SampleKind::Float,
        )
        .map_err(|_| OggError::header("stream shape"))?;
        let (ident_b0, ident_b1) = (ident.blocksize_0, ident.blocksize_1);
        let mut reader = Self {
            src,
            len,
            serial,
            ident,
            setup,
            spec,
            metadata,
            source_of,
            g0: 0,
            length: 0,
            first_audio: None,
            pwr: PreviousWindowRight::new(),
            asm: Assembler::default(),
            expect_seq: None,
            next_off: None,
            pos: 0,
            block: vec![Vec::new(); channels],
            block_start: 0,
            decoded: 0,
            max_pending: ((1u64 << ident_b1) - (1u64 << ident_b0)) / 4,
        };
        reader.find_audio(off)?;
        Ok(reader)
    }

    /// Locates the first audio page at or after `from`, anchors the stream there and finds the
    /// length. A stream with no audio page is empty.
    fn find_audio(&mut self, mut from: u64) -> Result<(), OggError> {
        let head = loop {
            match head_at(&mut *self.src, from)? {
                None if from >= self.len => return Ok(()),
                None => return Err(OggError::BadPage),
                Some(h) if h.serial == self.serial => break h,
                Some(h) => from = h.end(),
            }
        };
        self.first_audio = Some(head);
        self.decode_from(head)?;
        self.g0 = self.block_start;
        let mut hi = self.len;
        let last = loop {
            let found = bisect(&mut *self.src, head, hi, |h| h.serial == self.serial)?;
            if found.end() <= self.len && found.granule >= 0 {
                break found;
            }
            if found.offset == head.offset {
                return Err(OggError::NoLength);
            }
            hi = found.offset;
        };
        self.length = (last.granule as u64)
            .checked_sub(self.g0)
            .ok_or(OggError::BadGranule)?;
        Ok(())
    }

    /// Restarts decoding at page `head`: its first complete packet only primes the decoder, and
    /// the position is worked out backwards from the page's granule position.
    fn decode_from(&mut self, head: PageHead) -> Result<(), OggError> {
        self.pwr = PreviousWindowRight::new();
        self.asm.reset();
        self.expect_seq = None;
        let page = read_page(&mut *self.src, head, self.len)?;
        self.decode_page(&page, true)
    }

    fn count(&self, packet: &[u8]) -> Result<u64, OggError> {
        guarded(|| {
            get_decoded_sample_count(&self.ident, &self.setup, packet)
                .map(|n| n as u64)
                .map_err(|_| OggError::BadPacket)
        })
    }

    /// How far `lewton`'s output runs ahead of the granule position at the end of a page: a long
    /// window followed by a short one has a flat stretch `lewton` emits early, which the Vorbis
    /// granule position does not count. The window sizes come from `packets` (the page's
    /// complete packets) and the packet after them.
    fn pending(&mut self, head: &PageHead, packets: &[Vec<u8>]) -> Result<u64, OggError> {
        let (short, long) = (
            1u64 << self.ident.blocksize_0,
            1u64 << self.ident.blocksize_1,
        );
        let Some(last) = packets.last() else {
            return Ok(0);
        };
        if short == long || self.count(last)? == short / 2 {
            return Ok(0);
        }
        let next = if self.asm.has_partial() {
            Some(self.asm.partial_bytes().to_vec())
        } else if head.flags & FLAG_EOS != 0 {
            None
        } else {
            match head_at(&mut *self.src, head.end())? {
                Some(h) if h.serial == self.serial => {
                    let page = read_page(&mut *self.src, h, self.len)?;
                    Assembler::default().push(&page, false)?.into_iter().next()
                }
                _ => None,
            }
        };
        match next {
            Some(p) if self.count(&p)? == short / 2 => Ok((long - short) / 4),
            _ => Ok(0),
        }
    }

    /// Decodes every packet that ends on `page` into `block`. With `anchor`, the position is
    /// not known yet and comes from the granule position (the decoder must be fresh).
    fn decode_page(&mut self, page: &Page, anchor: bool) -> Result<(), OggError> {
        let head = page.head;
        if self.expect_seq.is_some_and(|s| s != head.seq) {
            return Err(OggError::LostPage);
        }
        self.expect_seq = Some(head.seq.wrapping_add(1));
        let packets = self.asm.push(page, anchor)?;
        self.next_off = (head.flags & FLAG_EOS == 0).then(|| head.end());
        if anchor {
            if head.granule < 0 || packets.is_empty() {
                return Err(OggError::BadGranule);
            }
            let mut later = 0u64;
            for p in &packets[1..] {
                later += self.count(p)?;
            }
            // The last page's granule position may trim its final packet, so it cannot give the
            // start. A stream that is one page long starts at 0 (Syrp's choice).
            self.pos = if head.flags & FLAG_EOS != 0 {
                0
            } else {
                let end = (head.granule as u64) + self.pending(&head, &packets)?;
                end.checked_sub(later).ok_or(OggError::BadGranule)?
            };
        }
        self.block_start = self.pos;
        self.block.iter_mut().for_each(Vec::clear);
        let channels = self.block.len();
        for p in &packets {
            let out: Vec<Vec<f32>> = guarded(|| {
                read_audio_packet_generic(&self.ident, &self.setup, p, &mut self.pwr)
                    .map_err(|_| OggError::BadPacket)
            })?;
            self.decoded += 1;
            if out.len() != channels || out.iter().any(|c| c.len() != out[0].len()) {
                return Err(OggError::BadPacket);
            }
            for (dst, src) in self.block.iter_mut().zip(&out) {
                dst.try_reserve(src.len())
                    .map_err(|_| OggError::OutOfMemory)?;
                dst.extend_from_slice(src);
            }
            self.pos += out[0].len() as u64;
        }
        if head.granule >= 0 {
            let g = head.granule as u64;
            let last = head.flags & FLAG_EOS != 0 || head.end() >= self.len;
            let excess = self.pos.checked_sub(g).ok_or(OggError::BadGranule)?;
            if last && excess <= self.block[0].len() as u64 {
                // The last page's granule position trims the final block.
                let keep = self.block[0].len() - excess as usize;
                self.block.iter_mut().for_each(|c| c.truncate(keep));
                self.pos = g;
            } else if excess > self.max_pending {
                return Err(OggError::BadGranule);
            }
        }
        Ok(())
    }

    /// Reads and decodes the next page. Returns false at the end of the logical stream.
    fn feed(&mut self) -> Result<bool, OggError> {
        let Some(off) = self.next_off else {
            return Ok(false);
        };
        match head_at(&mut *self.src, off)? {
            Some(h) if h.serial == self.serial => {
                let page = read_page(&mut *self.src, h, self.len)?;
                self.decode_page(&page, false)?;
                Ok(true)
            }
            _ => {
                self.next_off = None;
                Ok(false)
            }
        }
    }

    /// Restarts decoding at the last page that ends before frame `t`, so that the page after
    /// it holds `t`.
    fn seek_to(&mut self, t: u64) -> Result<(), OggError> {
        let first = self.first_audio.ok_or(OggError::BadGranule)?;
        let target = self.g0 + t;
        let serial = self.serial;
        let page = bisect(&mut *self.src, first, self.len, |h| {
            h.serial == serial && h.granule >= 0 && (h.granule as u64) < target
        })?;
        self.decode_from(page)
    }

    fn copy(
        &self,
        dest: &mut AnyBlockMut<'_>,
        at: usize,
        from: usize,
        n: usize,
    ) -> Result<(), OggError> {
        let chan = |d: usize| &self.block[self.source_of[d]][from..from + n];
        match dest {
            AnyBlockMut::F32(b) => {
                for d in 0..b.channels() {
                    b.channel_mut(d)[at..at + n].copy_from_slice(chan(d));
                }
            }
            AnyBlockMut::F64(b) => {
                for d in 0..b.channels() {
                    for (o, &v) in b.channel_mut(d)[at..at + n].iter_mut().zip(chan(d)) {
                        *o = f64::from(v);
                    }
                }
            }
            _ => {
                return Err(OggError::unsupported("this sample type"));
            }
        }
        Ok(())
    }

    pub(crate) fn read_range(
        &mut self,
        dest: &mut AnyBlockMut<'_>,
        start: u64,
    ) -> Result<(), OggError> {
        let frames = dest.frames();
        let (mut done, mut sought) = (0, false);
        while done < frames {
            let s = start + done as u64;
            let from_abs = self.g0 + s;
            let block_end = self.block_start + self.block[0].len() as u64;
            if (self.block_start..block_end).contains(&from_abs) {
                let from = (from_abs - self.block_start) as usize;
                let n = (self.block[0].len() - from).min(frames - done);
                self.copy(dest, done, from, n)?;
                done += n;
            } else if from_abs >= block_end && (sought || from_abs - block_end < FORWARD_WINDOW) {
                if !self.feed()? {
                    return Err(OggError::Truncated);
                }
            } else if sought {
                return Err(OggError::BadGranule);
            } else {
                self.seek_to(s)?;
                sought = true;
            }
        }
        Ok(())
    }
}

impl AudioReader for OggReader {
    fn spec(&self) -> &AudioSpec {
        &self.spec
    }

    fn length(&self) -> u64 {
        self.length
    }

    fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    fn read_samples(
        &mut self,
        mut dest: AnyBlockMut<'_>,
        start: u64,
    ) -> Result<(), syrp_format_api::FormatError> {
        Ok(self.read_range(&mut dest, start)?)
    }
}

#[cfg(test)]
impl OggReader {
    pub(crate) fn packets_decoded(&self) -> u64 {
        self.decoded
    }
}
