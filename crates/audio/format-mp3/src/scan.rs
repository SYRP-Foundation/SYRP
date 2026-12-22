// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Frame scan: finds the audio start, indexes every Layer III frame and reads Xing, Info and
//! VBRI frame counts.

use std::io::{self, BufReader, Read, Seek, SeekFrom};

use crate::error::Mp3Error;
use crate::header::{Header, header_at, id3v2_len};
use syrp_format_api::{FormatError, ReadSeek};

/// One audio frame: where it starts and how long it is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame {
    pub(crate) offset: u64,
    pub(crate) len: u32,
}

/// What a scan learned.
pub(crate) struct Scan {
    /// Bytes of ID3v2 tags at the start of the input.
    pub(crate) tag_len: u64,
    pub(crate) header: Header,
    pub(crate) frames: Vec<Frame>,
    /// Frame count a Xing, Info or VBRI frame declares.
    pub(crate) declared_frames: Option<u64>,
}

/// A buffered input with random access by absolute position.
pub(crate) struct Input {
    inner: BufReader<Box<dyn ReadSeek>>,
    pos: u64,
    pub(crate) len: u64,
}

impl Input {
    pub(crate) fn new(mut input: Box<dyn ReadSeek>) -> io::Result<Self> {
        let len = input.seek(SeekFrom::End(0))?;
        input.seek(SeekFrom::Start(0))?;
        Ok(Self {
            inner: BufReader::with_capacity(8192, input),
            pos: 0,
            len,
        })
    }

    /// Reads up to `buf.len()` bytes at `at`; fewer only at the end of the input.
    pub(crate) fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        if at != self.pos {
            if at >= self.len {
                return Ok(0);
            }
            match i64::try_from(i128::from(at) - i128::from(self.pos)) {
                Ok(delta) => self.inner.seek_relative(delta)?,
                Err(_) => {
                    self.inner.seek(SeekFrom::Start(at))?;
                }
            }
            self.pos = at;
        }
        let mut done = 0;
        while done < buf.len() {
            match self.inner.read(&mut buf[done..]) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        self.pos += done as u64;
        Ok(done)
    }

    fn header_at(&mut self, at: u64) -> io::Result<Option<Header>> {
        let mut b = [0u8; 4];
        if self.read_at(at, &mut b)? < 4 {
            return Ok(None);
        }
        Ok(header_at(&b, 0))
    }
}

/// Offset of the first byte after any ID3v2 tags at the start.
fn audio_start(input: &mut Input) -> io::Result<u64> {
    let mut at = 0;
    loop {
        let mut head = [0u8; 10];
        let n = input.read_at(at, &mut head)?;
        match id3v2_len(&head[..n]) {
            Some(len) => at = at.saturating_add(len),
            None => return Ok(at),
        }
        if at >= input.len {
            return Ok(input.len);
        }
    }
}

/// Frame count in a Xing, Info or VBRI frame that starts at `offset`, if it is one.
fn declared_frames(input: &mut Input, offset: u64, h: &Header) -> io::Result<Option<Option<u64>>> {
    let mut buf = [0u8; 4 + 2 + 32 + 16];
    let n = input.read_at(offset, &mut buf)?;
    let buf = &buf[..n];
    let at = 4 + if h.crc { 2 } else { 0 } + h.side_info_len();
    if let Some(tag) = buf.get(at..at + 8)
        && (&tag[..4] == b"Xing" || &tag[..4] == b"Info")
    {
        let flags = u32::from_be_bytes([tag[4], tag[5], tag[6], tag[7]]);
        let count = (flags & 1 != 0)
            .then(|| buf.get(at + 8..at + 12))
            .flatten()
            .map(|c| u64::from(u32::from_be_bytes([c[0], c[1], c[2], c[3]])));
        return Ok(Some(count));
    }
    if let Some(tag) = buf.get(36..36 + 18)
        && &tag[..4] == b"VBRI"
    {
        let c = &tag[14..18];
        return Ok(Some(Some(u64::from(u32::from_be_bytes([
            c[0], c[1], c[2], c[3],
        ])))));
    }
    Ok(None)
}

/// Scans the whole input.
pub(crate) fn scan(input: &mut Input) -> Result<Scan, FormatError> {
    let io = FormatError::Io;
    let total = input.len;
    let mut pos = audio_start(input).map_err(io)?;
    let tag_len = pos;
    let mut first: Option<Header> = None;
    let mut frames: Vec<Frame> = Vec::new();
    let mut declared = None;
    let mut synced = false;
    let (mut saw_free, mut saw_layer) = (false, false);
    while pos + 4 <= total {
        let Some(h) = input.header_at(pos).map_err(FormatError::Io)? else {
            pos += 1;
            synced = false;
            continue;
        };
        if !h.layer3 {
            saw_layer = true;
            pos += 1;
            synced = false;
            continue;
        }
        let Some(len) = h.frame_len() else {
            saw_free = true;
            pos += 1;
            synced = false;
            continue;
        };
        let end = pos + len as u64;
        let known = first.is_some_and(|f| f.consistent_with(&h));
        if end > total {
            // A truncated last frame is dropped.
            pos += 1;
            synced = false;
            continue;
        }
        if !(synced && known) {
            let confirmed = end == total
                || input
                    .header_at(end)
                    .map_err(FormatError::Io)?
                    .is_some_and(|n| n.layer3 && n.consistent_with(&h));
            if !confirmed {
                pos += 1;
                synced = false;
                continue;
            }
            if first.is_some() && !known {
                return Err(Mp3Error::ParametersChange.into());
            }
        }
        if first.is_none() {
            first = Some(h);
            if let Some(count) = declared_frames(input, pos, &h).map_err(FormatError::Io)? {
                declared = count;
                pos = end;
                synced = true;
                continue;
            }
        }
        frames.try_reserve(1).map_err(|_| Mp3Error::TooLarge)?;
        frames.push(Frame {
            offset: pos,
            len: len as u32,
        });
        pos = end;
        synced = true;
    }
    match first {
        Some(header) => Ok(Scan {
            tag_len,
            header,
            frames,
            declared_frames: declared,
        }),
        None if saw_free => Err(Mp3Error::FreeFormat.into()),
        None if saw_layer => Err(Mp3Error::UnsupportedLayer.into()),
        None => Err(Mp3Error::NoFrames.into()),
    }
}
