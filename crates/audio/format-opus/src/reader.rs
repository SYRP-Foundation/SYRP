// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Ogg Opus reader: pages and packets from [`crate::ogg`], samples from libopus.

use std::io::SeekFrom;

use opus_codec::multistream::{Mapping, MultistreamDecoder};
use opus_codec::types::SampleRate;
use syrp_format_api::{
    AnyBlockMut, AudioReader, AudioSpec, FormatError, Metadata, ReadSeek, SampleKind,
};

use crate::error::{OpusError, alloc};
use crate::head::Head;
use crate::ogg::{self, Next, Packets};
use crate::tags;
use crate::toc;

/// The rate libopus decodes to, and the rate this reader reports (Syrp's choice).
pub(crate) const RATE: u32 = 48_000;
/// Samples decoded before a seek target so the decoder state converges: 240 ms. RFC 7845
/// section 4.6 asks for at least 80 ms, but measured on tones that leaves only about 20 to 26 dB
/// of agreement with a continuous decode; 240 ms gives over 45 dB.
const PREROLL: u64 = 11_520;
/// A read starting this far or less after the decoder's position decodes forward instead of
/// seeking: 1 s.
const FORWARD: u64 = 48_000;
/// The longest audio packet accepted, in bytes.
const MAX_PACKET: usize = 1 << 20;
/// The longest header packet accepted, in bytes (Syrp's choice).
pub(crate) const MAX_HEADER: usize = 16 << 20;
/// Samples of a lost stretch that libopus conceals; the rest of the gap is silence.
const CONCEAL: u64 = 5_760;

/// An open Ogg Opus stream.
pub(crate) struct OpusReader {
    input: Box<dyn ReadSeek>,
    len: u64,
    serial: u32,
    spec: AudioSpec,
    metadata: Metadata,
    length: u64,
    /// Byte offset of the first audio page.
    audio_start: u64,
    /// Granule position of the first sample of the first audio packet.
    start_offset: u64,
    pre_skip: u64,
    /// For each Syrp channel, its channel in the decoder's output.
    source: Vec<usize>,
    decoder: MultistreamDecoder,
    packets: Packets,
    /// The packet being decoded, and whether it still has to be.
    packet: Vec<u8>,
    held: bool,
    /// Granule position after the last chunk decoded.
    pos: u64,
    /// The last decoded chunk, interleaved, and where it starts.
    buf: Vec<f32>,
    buf_start: u64,
    buf_frames: usize,
    /// Samples lost between pages that still have to be filled.
    missing: u64,
    conceal_left: u64,
}

impl OpusReader {
    pub(crate) fn open(mut input: Box<dyn ReadSeek>) -> Result<Self, OpusError> {
        let len = input.seek(SeekFrom::End(0))?;
        let first = ogg::read_page(&mut *input, 0, len)?.ok_or(OpusError::NotOpus)?;
        let head_range = first.completed(false).first().copied();
        let head = match head_range {
            Some((s, e)) if first.data[s..e].starts_with(crate::head::MAGIC) => {
                Head::parse(&first.data[s..e])?
            }
            _ => return Err(OpusError::NotOpus),
        };
        let serial = first.serial;
        let mut packets = Packets::new(serial, first.end, len, MAX_HEADER);
        let mut tags = Vec::new();
        match packets.next(&mut *input, &mut tags)? {
            Next::Packet { .. } if tags.starts_with(tags::MAGIC) => {}
            _ => {
                return Err(OpusError::BadPages {
                    reason: "no OpusTags packet follows OpusHead",
                });
            }
        }
        let metadata = tags::parse(&tags)?;
        if !packets.at_page_end() {
            return Err(OpusError::BadPages {
                reason: "audio packets share a page with the headers",
            });
        }
        let audio_start = packets.next_offset();
        let (start_offset, length) = measure(&mut *input, audio_start, len, serial, &head)?;

        let channels = usize::from(head.channels);
        let set = head.channel_set();
        let spec = AudioSpec::new(f64::from(RATE), set, 32, SampleKind::Float).map_err(|_| {
            OpusError::BadHead {
                reason: "channel count",
            }
        })?;
        let mut decoder = MultistreamDecoder::new(
            SampleRate::Hz48000,
            Mapping {
                channels: head.channels,
                streams: head.streams,
                coupled_streams: head.coupled,
                mapping: &head.mapping,
            },
        )
        .map_err(map_codec)?;
        decoder
            .set_gain(i32::from(head.gain_q8))
            .map_err(map_codec)?;
        let mut source = vec![0usize; channels];
        for (decoded, &syrp) in head.syrp_index().iter().enumerate() {
            source[syrp] = decoded;
        }
        let mut buf = alloc(toc::MAX_SAMPLES as usize * channels)?;
        buf.resize(toc::MAX_SAMPLES as usize * channels, 0.0);
        Ok(Self {
            input,
            len,
            serial,
            spec,
            metadata,
            length,
            audio_start,
            start_offset,
            pre_skip: u64::from(head.pre_skip),
            source,
            decoder,
            packets: Packets::new(serial, audio_start, len, MAX_PACKET),
            packet: Vec::new(),
            held: false,
            pos: start_offset,
            buf,
            buf_start: start_offset,
            buf_frames: 0,
            missing: 0,
            conceal_left: 0,
        })
    }

    /// The first page of this stream that starts in `[from, to)`.
    fn page_from(&mut self, from: u64, to: u64) -> Result<Option<ogg::Page>, OpusError> {
        let mut at = from;
        while let Some(p) = ogg::sync_page(&mut *self.input, at, to)? {
            if p.serial == self.serial {
                return Ok(Some(p));
            }
            at = p.end;
        }
        Ok(None)
    }

    /// Finds where to start decoding for a target granule position: the byte offset of a page
    /// that begins with a whole packet, and the granule position that packet starts at.
    fn locate(&mut self, target: u64) -> Result<(u64, u64), OpusError> {
        let mut target = target.max(self.start_offset);
        loop {
            let (mut lo, mut lo_g, mut hi) = (self.audio_start, self.start_offset, self.len);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                match self.page_from(mid, hi)? {
                    None => hi = mid,
                    Some(p) => match p.granule() {
                        Some(g) if g > target => hi = p.offset,
                        Some(g) => (lo, lo_g) = (p.end, g),
                        None => lo = p.end,
                    },
                }
            }
            if lo == self.audio_start {
                return Ok((lo, lo_g));
            }
            let at = self.page_from(lo, self.len)?;
            if !at.is_some_and(|p| p.continued()) {
                return Ok((lo, lo_g));
            }
            // The page continues a packet that began earlier: start before it.
            if lo_g <= self.start_offset {
                return Ok((self.audio_start, self.start_offset));
            }
            target = lo_g - 1;
        }
    }

    fn seek_to(&mut self, granule: u64) -> Result<(), OpusError> {
        let (offset, pos) = self.locate(granule.saturating_sub(PREROLL))?;
        self.packets = Packets::new(self.serial, offset, self.len, MAX_PACKET);
        self.decoder.reset().map_err(map_codec)?;
        self.pos = pos;
        self.buf_start = pos;
        self.buf_frames = 0;
        self.held = false;
        self.missing = 0;
        Ok(())
    }

    /// Produces the next chunk of decoded samples. False at the end of the stream.
    fn step(&mut self) -> Result<bool, OpusError> {
        if self.missing == 0 && !self.held {
            let next = self.packets.next(&mut *self.input, &mut self.packet)?;
            let Next::Packet {
                after_gap,
                start_pos,
            } = next
            else {
                return Ok(false);
            };
            self.held = true;
            if let Some(at) = start_pos.filter(|&at| after_gap && at > self.pos) {
                self.missing = at - self.pos;
                self.conceal_left = CONCEAL;
            }
        }
        let channels = self.source.len();
        if self.missing > 0 {
            // Lost pages: let libopus conceal the first stretch, then fill with silence.
            let want = self.missing.min(CONCEAL);
            let n = want.min(self.conceal_left) / 120 * 120;
            let frames = if n > 0 { n } else { want } as usize;
            let out = &mut self.buf[..frames * channels];
            if n > 0 {
                self.decoder
                    .decode_float(&[], out, frames, false)
                    .map_err(map_codec)?;
                self.conceal_left -= n;
            } else {
                out.fill(0.0);
            }
            self.emit(frames);
            self.missing -= frames as u64;
            return Ok(true);
        }
        self.held = false;
        let frames = toc::samples(&self.packet).ok_or(OpusError::BadPacket {
            reason: "impossible table of contents",
        })? as usize;
        let out = &mut self.buf[..frames * channels];
        let n = self
            .decoder
            .decode_float(&self.packet, out, frames, false)
            .map_err(map_codec)?;
        if n != frames {
            return Err(OpusError::BadPacket {
                reason: "decoded length differs from the table of contents",
            });
        }
        self.emit(frames);
        Ok(true)
    }

    fn emit(&mut self, frames: usize) {
        self.buf_start = self.pos;
        self.buf_frames = frames;
        self.pos += frames as u64;
    }

    fn read(&mut self, dest: &mut AnyBlockMut<'_>, start: u64) -> Result<(), OpusError> {
        let frames = dest.frames();
        let origin = self.start_offset + self.pre_skip;
        let (mut c, end) = (origin + start, origin + start + frames as u64);
        let mut sought = false;
        while c < end {
            if c >= self.buf_start && c < self.pos && self.buf_frames > 0 {
                let from = (c - self.buf_start) as usize;
                let n = (self.buf_frames - from).min((end - c) as usize);
                self.copy(dest, (c - origin - start) as usize, from, n);
                c += n as u64;
            } else if c >= self.pos && (sought || c - self.pos <= FORWARD) {
                if !self.step()? {
                    break;
                }
            } else if sought {
                // A seek always lands at or before its target; anything else is a bug.
                return Err(OpusError::BadPages {
                    reason: "seek landed after its target",
                });
            } else {
                self.seek_to(c)?;
                sought = true;
            }
        }
        // Anything past the data that is really there is silence.
        let done = (c - origin - start) as usize;
        let mut rest = dest.slice_frames_mut(done..frames);
        rest.clear();
        Ok(())
    }

    fn copy(&self, dest: &mut AnyBlockMut<'_>, at: usize, from: usize, n: usize) {
        let channels = self.source.len();
        let sample = |ch: usize, i: usize| self.buf[(from + i) * channels + self.source[ch]];
        match dest {
            AnyBlockMut::F32(b) => {
                for ch in 0..b.channels().min(channels) {
                    for (i, d) in b.channel_mut(ch)[at..at + n].iter_mut().enumerate() {
                        *d = sample(ch, i);
                    }
                }
            }
            AnyBlockMut::F64(b) => {
                for ch in 0..b.channels().min(channels) {
                    for (i, d) in b.channel_mut(ch)[at..at + n].iter_mut().enumerate() {
                        *d = f64::from(sample(ch, i));
                    }
                }
            }
            _ => {}
        }
    }
}

/// The granule position the first audio sample has, and the stream length in samples.
fn measure(
    input: &mut dyn ReadSeek,
    audio_start: u64,
    len: u64,
    serial: u32,
    head: &Head,
) -> Result<(u64, u64), OpusError> {
    let mut first = None;
    let mut at = audio_start;
    while let Some(p) = ogg::sync_page(input, at, len)? {
        if p.serial == serial {
            first = Some(p);
            break;
        }
        at = p.end;
    }
    let Some(first) = first else {
        return Ok((0, 0));
    };
    if first.continued() {
        return Err(OpusError::BadPages {
            reason: "the first audio page continues a packet",
        });
    }
    // RFC 7845 section 4.5: a first page whose granule position exceeds its own packets'
    // duration says the stream starts that much after zero.
    let start = first.granule().map_or(0, |g| {
        let sum: u64 = first
            .completed(true)
            .iter()
            .map(|&(s, e)| toc::samples(&first.data[s..e]).map_or(0, u64::from))
            .sum();
        g.saturating_sub(sum)
    });
    let last = ogg::last_page(input, audio_start, len, serial)?.ok_or(OpusError::BadPages {
        reason: "no audio page has a granule position",
    })?;
    let end = last.granule().unwrap_or(0);
    Ok((
        start,
        end.saturating_sub(start)
            .saturating_sub(u64::from(head.pre_skip)),
    ))
}

fn map_codec(e: opus_codec::Error) -> OpusError {
    match e {
        opus_codec::Error::AllocFail => OpusError::OutOfMemory,
        opus_codec::Error::InvalidPacket => OpusError::BadPacket {
            reason: "libopus rejected the packet",
        },
        _ => OpusError::BadPacket {
            reason: "libopus failed to decode",
        },
    }
}

impl AudioReader for OpusReader {
    fn spec(&self) -> &AudioSpec {
        &self.spec
    }

    fn length(&self) -> u64 {
        self.length
    }

    fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    fn read_samples(&mut self, mut dest: AnyBlockMut<'_>, start: u64) -> Result<(), FormatError> {
        Ok(self.read(&mut dest, start)?)
    }
}
