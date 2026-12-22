// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Ogg Vorbis writer: float blocks go to `vorbis_rs` (libvorbis, VBR) as they arrive.

use std::num::{NonZeroU8, NonZeroU32};

use syrp_format_api::{
    AnyBlock, AudioSpec, AudioWriter, FormatError, MetadataItem, WriteSeek, WriterOptions,
};
use vorbis_rs::{VorbisBitrateManagementStrategy, VorbisEncoder, VorbisEncoderBuilder};

use crate::error::OggError;
use crate::reader::vorbis_order;
use crate::tags::name_for;

/// Frames handed to the encoder at a time, so memory stays one chunk plus the encoder's own
/// buffering whatever the block size.
const CHUNK: usize = 4096;

/// The stream serial every writer uses unless told otherwise, so equal input gives equal bytes
/// (Syrp's choice).
const SERIAL: i32 = 0x5359_5250;

/// The VBR quality of each entry of [`OggVorbisAudioFormat::quality_options`], on libvorbis's
/// -0.1 to 1.0 scale (Xiph's quality 0 to 10, with -1 below them).
///
/// [`OggVorbisAudioFormat::quality_options`]: crate::OggVorbisAudioFormat::quality_options
pub(crate) const QUALITIES: [f32; 12] =
    [-0.1, 0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];

/// The default index: quality 0.4, about 128 kbit/s for 44.1 kHz stereo (Syrp's choice).
pub(crate) const DEFAULT_QUALITY: usize = 5;

/// `vorbis_rs` holds libvorbis state behind raw pointers, so the compiler cannot see that the
/// encoder may move between threads.
struct SendEncoder(VorbisEncoder<Box<dyn WriteSeek>>);

// SAFETY: the libvorbis encoder state is owned by this value alone (nothing else holds a pointer
// to it), has no thread-local data and is only used through `&mut self`, so moving it to
// another thread is sound. The sink inside is `Send` by `WriteSeek`.
unsafe impl Send for SendEncoder {}

pub(crate) struct OggWriter {
    spec: AudioSpec,
    enc: Option<SendEncoder>,
    /// For each Vorbis channel, the channel of the caller's block that feeds it.
    source_of: Vec<usize>,
    scratch: Vec<Vec<f32>>,
}

fn encode_error(_: vorbis_rs::VorbisError) -> OggError {
    OggError::Encode
}

impl OggWriter {
    pub(crate) fn create(
        output: Box<dyn WriteSeek>,
        options: &WriterOptions,
    ) -> Result<Self, OggError> {
        let spec = *options.spec();
        let index = options
            .quality()
            .map_or(Some(DEFAULT_QUALITY), |q| usize::try_from(q).ok())
            .filter(|&i| i < QUALITIES.len())
            .ok_or(OggError::BadQuality)?;
        let channels = spec.channel_count();
        let (rate, count) = (spec.sample_rate() as u32, u8::try_from(channels).ok());
        let too_wide = || OggError::unsupported("more than 8 channels");
        let mut builder = VorbisEncoderBuilder::new_with_serial(
            NonZeroU32::new(rate).ok_or_else(|| OggError::unsupported("this sample rate"))?,
            count.and_then(NonZeroU8::new).ok_or_else(too_wide)?,
            output,
            SERIAL,
        );
        builder.bitrate_management_strategy(VorbisBitrateManagementStrategy::QualityVbr {
            target_quality: QUALITIES[index],
        });
        for item in options.metadata().items() {
            if let MetadataItem::Tag(tag, value) = item
                && let Some(name) = name_for(tag)
            {
                builder
                    .comment_tag(name, value.as_str())
                    .map_err(encode_error)?;
            }
        }
        let enc = builder.build().map_err(encode_error)?;
        // Vorbis channel v carries the speaker `order[v]`; find it in the caller's layout.
        let source_of = match vorbis_order(channels) {
            Some((set, order)) if set == spec.channels() => order
                .iter()
                .map(|s| set.index_of(*s).unwrap_or(0))
                .collect(),
            _ => (0..channels).collect(),
        };
        Ok(Self {
            spec,
            enc: Some(SendEncoder(enc)),
            source_of,
            scratch: vec![Vec::new(); channels],
        })
    }

    fn encode(&mut self, block: &AnyBlock<'_>, from: usize, n: usize) -> Result<(), OggError> {
        for (v, buf) in self.scratch.iter_mut().enumerate() {
            let ch = self.source_of[v];
            buf.clear();
            buf.try_reserve(n).map_err(|_| OggError::OutOfMemory)?;
            // Non-finite samples would poison the encoder's analysis: write silence instead.
            let clean = |x: f32| if x.is_finite() { x } else { 0.0 };
            match block {
                AnyBlock::F32(b) => {
                    buf.extend(b.channel(ch)[from..from + n].iter().map(|&x| clean(x)))
                }
                AnyBlock::F64(b) => {
                    buf.extend(
                        b.channel(ch)[from..from + n]
                            .iter()
                            .map(|&x| clean(x as f32)),
                    );
                }
                _ => return Err(OggError::unsupported("this sample type")),
            }
        }
        let enc = self.enc.as_mut().ok_or(OggError::Encode)?;
        enc.0
            .encode_audio_block(&self.scratch)
            .map_err(encode_error)
    }
}

impl AudioWriter for OggWriter {
    fn spec(&self) -> &AudioSpec {
        &self.spec
    }

    fn write_samples(&mut self, block: AnyBlock<'_>) -> Result<(), FormatError> {
        let frames = block.frames();
        for from in (0..frames).step_by(CHUNK) {
            self.encode(&block, from, CHUNK.min(frames - from))?;
        }
        Ok(())
    }

    /// The encoder emits a page when it has one; there is nothing to push earlier.
    fn flush(&mut self) -> Result<(), FormatError> {
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<(), FormatError> {
        let enc = self.enc.take().ok_or(OggError::Encode)?;
        enc.0.finish().map_err(encode_error)?;
        Ok(())
    }
}
