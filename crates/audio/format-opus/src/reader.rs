// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Ogg Opus reader: stream shape and length from the pages. Decoding arrives in the next
//! increment of WP-2.2-03.

use std::io::SeekFrom;

use syrp_format_api::{
    AnyBlockMut, AudioReader, AudioSpec, FormatError, Metadata, ReadSeek, SampleKind,
};

use crate::error::OpusError;
use crate::head::{self, Head};
use crate::ogg::{self, Next, Packets};
use crate::toc;

/// The rate libopus decodes to, and the rate this reader reports (Syrp's choice).
pub(crate) const RATE: u32 = 48_000;
/// The longest header packet accepted, in bytes (Syrp's choice).
const MAX_HEADER: usize = 16 << 20;

/// An open Ogg Opus stream.
pub(crate) struct OpusReader {
    spec: AudioSpec,
    metadata: Metadata,
    length: u64,
}

impl OpusReader {
    pub(crate) fn open(mut input: Box<dyn ReadSeek>) -> Result<Self, OpusError> {
        let len = input.seek(SeekFrom::End(0))?;
        let first = ogg::read_page(&mut *input, 0, len)?.ok_or(OpusError::NotOpus)?;
        let head = match first.completed(false).first() {
            Some(&(s, e)) if first.data[s..e].starts_with(head::MAGIC) => {
                Head::parse(&first.data[s..e])?
            }
            _ => return Err(OpusError::NotOpus),
        };
        let serial = first.serial;
        let mut packets = Packets::new(serial, first.end, len, MAX_HEADER);
        let mut tags = Vec::new();
        match packets.next(&mut *input, &mut tags)? {
            Next::Packet if tags.starts_with(b"OpusTags") => {}
            _ => {
                return Err(OpusError::BadPages {
                    reason: "no OpusTags packet follows OpusHead",
                });
            }
        }
        if !packets.at_page_end() {
            return Err(OpusError::BadPages {
                reason: "audio packets share a page with the headers",
            });
        }
        let length = measure(&mut *input, packets.next_offset(), len, serial, &head)?;
        let spec = AudioSpec::new(f64::from(RATE), head.channel_set(), 32, SampleKind::Float)
            .map_err(|_| OpusError::BadHead {
                reason: "channel count",
            })?;
        Ok(Self {
            spec,
            metadata: Metadata::new(),
            length,
        })
    }
}

/// The stream length in samples: the last granule position less the position of the first
/// sample and the pre-skip (RFC 7845 sections 4.4 and 4.5).
fn measure(
    input: &mut dyn ReadSeek,
    audio_start: u64,
    len: u64,
    serial: u32,
    head: &Head,
) -> Result<u64, OpusError> {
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
        return Ok(0);
    };
    if first.continued() {
        return Err(OpusError::BadPages {
            reason: "the first audio page continues a packet",
        });
    }
    // A first page whose granule position exceeds its own packets' duration says the stream
    // starts that much after zero. A first page with no granule position gives 0 (Syrp's choice).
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
    Ok(end
        .saturating_sub(start)
        .saturating_sub(u64::from(head.pre_skip)))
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

    fn read_samples(&mut self, _dest: AnyBlockMut<'_>, _start: u64) -> Result<(), FormatError> {
        Err(FormatError::unsupported(
            "Ogg Opus decoding is not implemented yet (WP-2.2-03, increment 2)",
        ))
    }
}
