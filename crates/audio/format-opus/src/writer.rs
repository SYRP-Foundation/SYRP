// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Ogg Opus writer: 20 ms libopus frames, paged as they are produced.

use std::io::Write;

use opus_codec::multistream::MultistreamEncoder;
use opus_codec::types::{Application, Bitrate, SampleRate};
use syrp_format_api::{
    AnyBlock, AudioSpec, AudioWriter, FormatError, MetadataItem, WriteSeek, WriterOptions,
};

use crate::error::OpusError;
use crate::head::{FAMILY1, VORBIS_TO_SYRP, canonical};
use crate::ogg::{END, page_bytes};
use crate::tags::{MAGIC, base64_encode, field_name};

/// Target bitrates in bits per second, in [`quality_options`](crate::OpusAudioFormat) order.
pub(crate) const BITRATES: [i32; 8] = [
    24_000, 32_000, 48_000, 64_000, 96_000, 128_000, 192_000, 256_000,
];
/// The bitrate index used when the options name none.
const DEFAULT_QUALITY: usize = 4;
/// The stream serial number: the same for every file, so output is reproducible (Syrp's
/// choice).
const SERIAL: u32 = 0x5359_5250;
/// Packets per page before a page is written.
const PAGE_PACKETS: usize = 50;
/// Samples at 48 kHz in one 20 ms packet.
const PACKET: u64 = 960;
/// The vendor string written into every `OpusTags` packet.
const VENDOR: &str = concat!("Syrp syrp-format-opus ", env!("CARGO_PKG_VERSION"));

fn encode_error(reason: &'static str) -> FormatError {
    OpusError::Encode { reason }.into()
}

/// The rate libopus takes for `hz`, if it encodes at that rate.
pub(crate) fn sample_rate(hz: f64) -> Option<SampleRate> {
    [
        SampleRate::Hz8000,
        SampleRate::Hz12000,
        SampleRate::Hz16000,
        SampleRate::Hz24000,
        SampleRate::Hz48000,
    ]
    .into_iter()
    .find(|r| f64::from(r.as_i32()) == hz)
}

/// The `OpusTags` body for the tags in `options`, in their order.
fn tags_packet(options: &WriterOptions) -> Vec<u8> {
    let mut fields = Vec::new();
    for item in options.metadata().items() {
        match item {
            // Syrp's choice: a tag Vorbis comments cannot name is skipped, not an error.
            MetadataItem::Tag(tag, value) => {
                if let Some(name) = field_name(tag) {
                    fields.push(format!("{name}={value}"));
                }
            }
            MetadataItem::Other(key, bytes) if key == "METADATA_BLOCK_PICTURE" => {
                fields.push(format!("{key}={}", base64_encode(bytes)));
            }
            _ => {}
        }
    }
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(VENDOR.len() as u32).to_le_bytes());
    out.extend_from_slice(VENDOR.as_bytes());
    out.extend_from_slice(&(fields.len() as u32).to_le_bytes());
    for f in &fields {
        out.extend_from_slice(&(f.len() as u32).to_le_bytes());
        out.extend_from_slice(f.as_bytes());
    }
    out
}

pub(crate) struct OpusWriter {
    out: Option<Box<dyn WriteSeek>>,
    spec: AudioSpec,
    encoder: MultistreamEncoder,
    /// For each encoder channel (Vorbis order), the Syrp channel it takes.
    order: Vec<usize>,
    /// Samples per frame at the input rate, and 48 kHz samples per input sample.
    frame: usize,
    up: u64,
    pre_skip: u64,
    /// The frame being filled, interleaved in encoder order.
    pending: Vec<f32>,
    packet: Vec<u8>,
    /// The page being filled.
    lacing: Vec<u8>,
    body: Vec<u8>,
    page_packets: usize,
    seq: u32,
    /// Packets encoded, and input samples taken.
    packets: u64,
    input_frames: u64,
}

impl OpusWriter {
    pub(crate) fn create(
        mut out: Box<dyn WriteSeek>,
        options: &WriterOptions,
    ) -> Result<Self, FormatError> {
        let spec = *options.spec();
        let rate = sample_rate(spec.sample_rate())
            .ok_or_else(|| FormatError::unsupported("Opus sample rate"))?;
        let quality = options.quality().map_or(Some(DEFAULT_QUALITY), |q| {
            usize::try_from(q).ok().filter(|&q| q < BITRATES.len())
        });
        let bitrate = quality
            .map(|q| BITRATES[q])
            .ok_or_else(|| FormatError::unsupported("Opus quality index"))?;
        let channels = spec.channel_count();
        let n = u8::try_from(channels)
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| FormatError::unsupported("Opus takes 1 to 255 channels"))?;
        // Layouts Opus names are family 0 or 1 in Vorbis order; others go out as discrete.
        let named = n <= 8 && canonical(n) == spec.channels();
        let family = match (named, n) {
            (true, 1 | 2) => 0u8,
            (true, _) => 1,
            _ => 255,
        };
        let (encoder, mapping) =
            MultistreamEncoder::new_surround(rate, n, i32::from(family), Application::Audio)
                .map_err(|_| encode_error("cannot create the encoder"))?;
        let mut encoder = encoder;
        encoder
            .set_bitrate(Bitrate::Custom(bitrate))
            .map_err(|_| encode_error("cannot set the bitrate"))?;
        let hz = u64::from(rate.as_i32().unsigned_abs());
        let up = 48_000 / hz;
        let lookahead = encoder
            .lookahead()
            .map_err(|_| encode_error("no lookahead"))?;
        let pre_skip = u64::try_from(lookahead).unwrap_or(0) * up;
        let pre_skip_field = u16::try_from(pre_skip)
            .map_err(|_| encode_error("lookahead does not fit the pre-skip field"))?;
        let (streams, coupled) = match family {
            0 => (1, n - 1),
            1 => FAMILY1[usize::from(n) - 1],
            _ => (n, 0),
        };
        let mut head = b"OpusHead\x01".to_vec();
        head.push(n);
        head.extend_from_slice(&pre_skip_field.to_le_bytes());
        head.extend_from_slice(&(hz as u32).to_le_bytes());
        head.extend_from_slice(&0i16.to_le_bytes());
        head.push(family);
        if family != 0 {
            head.extend_from_slice(&[streams, coupled]);
            head.extend_from_slice(&mapping);
        }
        let tags = tags_packet(options);
        let mut lacing = vec![255u8; tags.len() / 255];
        lacing.push((tags.len() % 255) as u8);
        if lacing.len() > 255 {
            return Err(FormatError::unsupported(
                "Opus tags do not fit one page (about 65 kB)",
            ));
        }
        out.write_all(&page_bytes(2, 0, SERIAL, 0, &[head.len() as u8], &head))?;
        out.write_all(&page_bytes(0, 0, SERIAL, 1, &lacing, &tags))?;
        let order = if family == 1 {
            VORBIS_TO_SYRP[usize::from(n) - 1].to_vec()
        } else {
            (0..channels).collect()
        };
        let frame = (hz / 50) as usize;
        let mut pending = Vec::new();
        pending
            .try_reserve_exact(frame * channels)
            .map_err(|_| OpusError::OutOfMemory)?;
        Ok(Self {
            out: Some(out),
            spec,
            encoder,
            order,
            frame,
            up,
            pre_skip,
            pending,
            packet: vec![0; 1276 * usize::from(streams)],
            lacing: Vec::new(),
            body: Vec::new(),
            page_packets: 0,
            seq: 2,
            packets: 0,
            input_frames: 0,
        })
    }

    /// Writes the page being filled, with `granule` as its position.
    fn emit(&mut self, flags: u8, granule: u64) -> Result<(), FormatError> {
        let page = page_bytes(flags, granule, SERIAL, self.seq, &self.lacing, &self.body);
        self.seq += 1;
        self.lacing.clear();
        self.body.clear();
        self.page_packets = 0;
        let out = self
            .out
            .as_mut()
            .ok_or_else(|| FormatError::unsupported("Opus: the writer has finished"))?;
        Ok(out.write_all(&page)?)
    }

    /// Encodes the pending frame as one packet and adds it to the current page.
    fn encode_pending(&mut self) -> Result<(), FormatError> {
        let n = self
            .encoder
            .encode_float(&self.pending, self.frame, &mut self.packet)
            .map_err(|_| encode_error("cannot encode a frame"))?;
        self.pending.clear();
        let segments = n / 255 + 1;
        if self.page_packets == PAGE_PACKETS || self.lacing.len() + segments > 255 {
            self.emit(0, self.packets * PACKET)?;
        }
        self.lacing.extend(std::iter::repeat_n(255u8, n / 255));
        self.lacing.push((n % 255) as u8);
        self.body.extend_from_slice(&self.packet[..n]);
        self.page_packets += 1;
        self.packets += 1;
        Ok(())
    }

    fn finish_inner(&mut self) -> Result<(), FormatError> {
        if self.out.is_none() {
            return Ok(());
        }
        if !self.pending.is_empty() {
            self.pending.resize(self.frame * self.order.len(), 0.0);
            self.encode_pending()?;
        }
        // The decoder drops `pre_skip` samples, so the stream must run that far past the audio.
        let total = self.input_frames * self.up + self.pre_skip;
        while self.packets * PACKET < total.max(1) {
            self.pending.resize(self.frame * self.order.len(), 0.0);
            self.encode_pending()?;
        }
        self.emit(END, total)?;
        let mut out = self.out.take().ok_or_else(|| encode_error("no output"))?;
        out.flush()?;
        Ok(())
    }
}

impl AudioWriter for OpusWriter {
    fn spec(&self) -> &AudioSpec {
        &self.spec
    }

    fn write_samples(&mut self, block: AnyBlock<'_>) -> Result<(), FormatError> {
        if self.out.is_none() {
            return Err(FormatError::unsupported("Opus: the writer has finished"));
        }
        if block.channels() < self.order.len() {
            return Err(FormatError::invalid_data(format!(
                "Opus: the block has {} channels but the writer takes {}",
                block.channels(),
                self.order.len()
            )));
        }
        let want = self.frame * self.order.len();
        for i in 0..block.frames() {
            for &ch in &self.order {
                let x = match block {
                    AnyBlock::F32(b) => b.channel(ch)[i],
                    AnyBlock::F64(b) => b.channel(ch)[i] as f32,
                    _ => return Err(FormatError::unsupported("Opus: this sample type")),
                };
                self.pending.push(if x.is_nan() { 0.0 } else { x });
            }
            self.input_frames += 1;
            if self.pending.len() == want {
                self.encode_pending()?;
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), FormatError> {
        let out = self
            .out
            .as_mut()
            .ok_or_else(|| FormatError::unsupported("Opus: the writer has finished"))?;
        Ok(out.flush()?)
    }

    fn finish(mut self: Box<Self>) -> Result<(), FormatError> {
        self.finish_inner()
    }
}

impl Drop for OpusWriter {
    fn drop(&mut self) {
        let _ = self.finish_inner();
    }
}
