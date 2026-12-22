// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `Mp3Reader`: decoding through symphonia's Layer III decoder with exact random access.

use symphonia_bundle_mp3::MpaDecoder;
use symphonia_core::audio::{Audio, GenericAudioBufferRef};
use symphonia_core::codecs::audio::well_known::CODEC_ID_MP3;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

use syrp_audio_api::ChannelSet;
use syrp_format_api::{
    AnyBlockMut, AudioReader, AudioSpec, FormatError, Metadata, ReadSeek, SampleKind,
};

use crate::error::Mp3Error;
use crate::scan::{Frame, Input, scan};

/// Largest main-data reservoir reference in bytes (the 9-bit field of MPEG-1).
const RESERVOIR_BYTES: u64 = 511;
/// Frames decoded after the reservoir is full, so overlap and filter-bank state are settled.
const SETTLE_FRAMES: usize = 2;

pub(crate) struct Mp3Reader {
    input: Input,
    spec: AudioSpec,
    metadata: Metadata,
    frames: Vec<Frame>,
    spf: usize,
    length: u64,
    decoder: MpaDecoder,
    packet: Vec<u8>,
    /// Decoded samples of frame `cur_index`, channel after channel.
    cur: Vec<f32>,
    cur_index: Option<usize>,
    /// The frame the decoder expects next, when its state is valid.
    next: Option<usize>,
}

fn new_decoder() -> Result<MpaDecoder, FormatError> {
    let mut params = AudioCodecParameters::new();
    params.for_codec(CODEC_ID_MP3);
    MpaDecoder::try_new(&params, &AudioDecoderOptions::default())
        .map_err(|_| FormatError::unsupported("MP3: the decoder could not start"))
}

impl Mp3Reader {
    pub(crate) fn open(input: Box<dyn ReadSeek>) -> Result<Self, FormatError> {
        let mut input = Input::new(input)?;
        let found = scan(&mut input)?;
        let header = found.header;
        let spf = header.samples_per_frame() as usize;
        let scanned = found.frames.len() as u64;
        let metadata = crate::id3::read_all(&mut input, found.tag_len)?;
        let counted = found.declared_frames.map_or(scanned, |n| n.min(scanned));
        let channels = if header.mono {
            ChannelSet::mono()
        } else {
            ChannelSet::stereo()
        };
        let spec = AudioSpec::new(
            f64::from(header.sample_rate),
            channels,
            32,
            SampleKind::Float,
        )?;
        Ok(Self {
            input,
            spec,
            metadata,
            frames: found.frames,
            spf,
            length: counted * spf as u64,
            decoder: new_decoder()?,
            packet: Vec::new(),
            cur: Vec::new(),
            cur_index: None,
            next: Some(0),
        })
    }

    /// Decodes frame `i` into `cur`.
    fn decode(&mut self, i: usize) -> Result<(), FormatError> {
        let f = self.frames[i];
        self.cur_index = None;
        self.packet.clear();
        self.packet.resize(f.len as usize, 0);
        let n = self.input.read_at(f.offset, &mut self.packet)?;
        if n < self.packet.len() {
            return Err(Mp3Error::Decode { frame: i as u64 }.into());
        }
        let packet = PacketRef::new(
            0,
            Timestamp::new(0),
            Duration::new(self.spf as u64),
            &self.packet,
        );
        self.next = None;
        let fail = || FormatError::from(Mp3Error::Decode { frame: i as u64 });
        let decoded = self.decoder.decode_ref(&packet).map_err(|_| fail())?;
        let GenericAudioBufferRef::F32(buf) = decoded else {
            return Err(fail());
        };
        let channels = self.spec.channel_count();
        if buf.frames() != self.spf || buf.num_planes() != channels {
            return Err(fail());
        }
        self.cur.clear();
        self.cur
            .try_reserve(self.spf * channels)
            .map_err(|_| Mp3Error::TooLarge)?;
        for ch in 0..channels {
            self.cur.extend_from_slice(buf.plane(ch).ok_or_else(fail)?);
        }
        self.cur_index = Some(i);
        self.next = Some(i + 1);
        Ok(())
    }

    /// Restarts the decoder far enough before `target` that its output from `target` on equals
    /// a read from the start, then decodes up to and including `target`.
    fn seek_decode(&mut self, target: usize) -> Result<(), FormatError> {
        let mut start = target;
        let mut bytes = 0u64;
        while start > 0 && bytes < RESERVOIR_BYTES {
            start -= 1;
            bytes += u64::from(self.frames[start].len);
        }
        start = start.saturating_sub(SETTLE_FRAMES);
        self.decoder = new_decoder()?;
        for i in start..target {
            // Frames before the reservoir is full may fail; their output is discarded anyway.
            let _ = self.decode(i);
        }
        self.decode(target)
    }

    fn copy(&self, dest: &mut AnyBlockMut<'_>, at: usize, from: usize, n: usize) {
        let spf = self.spf;
        let src = |ch: usize| &self.cur[ch * spf + from..ch * spf + from + n];
        match dest {
            AnyBlockMut::F32(b) => {
                for ch in 0..b.channels() {
                    b.channel_mut(ch)[at..at + n].copy_from_slice(src(ch));
                }
            }
            AnyBlockMut::F64(b) => {
                for ch in 0..b.channels() {
                    for (d, &s) in b.channel_mut(ch)[at..at + n].iter_mut().zip(src(ch)) {
                        *d = f64::from(s);
                    }
                }
            }
            _ => {}
        }
    }
}

impl AudioReader for Mp3Reader {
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
        if !matches!(dest, AnyBlockMut::F32(_) | AnyBlockMut::F64(_)) {
            return Err(FormatError::unsupported("MP3: this sample type"));
        }
        let wanted = dest.frames();
        let end = start
            .checked_add(wanted as u64)
            .filter(|&e| e <= self.length);
        if end.is_none() {
            return Err(FormatError::invalid_data(
                "MP3: read past the end of the stream",
            ));
        }
        let spf = self.spf as u64;
        let mut done = 0;
        while done < wanted {
            let s = start + done as u64;
            let frame = usize::try_from(s / spf).map_err(|_| Mp3Error::TooLarge)?;
            if self.cur_index != Some(frame) {
                if self.next == Some(frame) {
                    self.decode(frame)?;
                } else {
                    self.seek_decode(frame)?;
                }
            }
            let from = (s % spf) as usize;
            let n = (self.spf - from).min(wanted - done);
            self.copy(&mut dest, done, from, n);
            done += n;
        }
        Ok(())
    }
}
