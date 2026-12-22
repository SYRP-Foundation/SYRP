//! Test files and readers shared by the integration tests.
#![allow(dead_code)]

use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use syrp_audio_api::{AudioBlock, AudioBlockMut, ChannelSet};
use syrp_format_api::{
    AnyBlockMut, AudioFormat, AudioReader, AudioSpec, FormatError, Metadata, SampleKind,
    WriterOptions,
};

/// A sink whose bytes stay reachable after the writer took it.
#[derive(Clone, Default)]
pub struct SharedFile(Arc<Mutex<Cursor<Vec<u8>>>>);

impl Write for SharedFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for SharedFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.lock().unwrap().seek(pos)
    }
}

/// A 16-bit value that differs between neighbouring frames and between channels.
pub fn sample(ch: usize, frame: u64) -> f32 {
    let v = (frame.wrapping_mul(7919) + ch as u64 * 4001) % 65_536;
    (v as f32 - 32_768.0) / 32_768.0
}

/// A 16-bit file of [`sample`]s at 48 kHz written by `format`.
pub fn encode(format: &dyn AudioFormat, channels: usize, frames: usize) -> Vec<u8> {
    encode_with(format, 48_000.0, channels, frames, sample)
}

/// A 16-bit file written by `format`, with `signal(channel, frame)` in every frame.
pub fn encode_with(
    format: &dyn AudioFormat,
    rate: f64,
    channels: usize,
    frames: usize,
    signal: impl Fn(usize, u64) -> f32,
) -> Vec<u8> {
    let set = if channels == 1 {
        ChannelSet::mono()
    } else {
        ChannelSet::stereo()
    };
    let spec = AudioSpec::new(rate, set, 16, SampleKind::Int).unwrap();
    let signal = &signal;
    let data: Vec<f32> = (0..channels)
        .flat_map(|ch| (0..frames as u64).map(move |i| signal(ch, i)))
        .collect();
    let out = SharedFile::default();
    let mut writer = format
        .create_writer(Box::new(out.clone()), &WriterOptions::new(spec))
        .unwrap();
    let block = AudioBlock::new(&data, channels, frames, frames).unwrap();
    writer.write(block.into()).unwrap();
    writer.finish().unwrap();
    out.0.lock().unwrap().get_ref().clone()
}

/// Reads `frames` frames from `start`, channel after channel.
pub fn read(
    r: &mut dyn AudioReader,
    channels: usize,
    start: i64,
    frames: usize,
) -> Result<Vec<f32>, FormatError> {
    let mut out = vec![f32::NAN; channels * frames];
    let block = AudioBlockMut::new(&mut out, channels, frames, frames).unwrap();
    r.read(block.into(), start)?;
    Ok(out)
}

/// What a read of a `length`-frame [`sample`] file gives: zero outside it.
pub fn expected(channels: usize, start: i64, frames: usize, length: u64) -> Vec<f32> {
    let at = |ch, i: i64| match u64::try_from(start + i) {
        Ok(p) if p < length => sample(ch, p),
        _ => 0.0,
    };
    (0..channels)
        .flat_map(|ch| (0..frames as i64).map(move |i| at(ch, i)))
        .collect()
}

/// A reader of [`sample`]s made up on the spot, with a hook that runs before each read and may
/// fail it.
pub struct FakeReader {
    pub spec: AudioSpec,
    pub length: u64,
    pub metadata: Metadata,
    pub before_read: Box<dyn FnMut(u64) -> Result<(), FormatError> + Send>,
}

impl FakeReader {
    pub fn new(channels: u32, length: u64) -> Self {
        let set = ChannelSet::discrete(channels);
        Self {
            spec: AudioSpec::new(48_000.0, set, 16, SampleKind::Int).unwrap(),
            length,
            metadata: Metadata::new(),
            before_read: Box::new(|_| Ok(())),
        }
    }

    pub fn with_hook(
        mut self,
        hook: impl FnMut(u64) -> Result<(), FormatError> + Send + 'static,
    ) -> Self {
        self.before_read = Box::new(hook);
        self
    }
}

impl AudioReader for FakeReader {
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
        assert!(start + dest.frames() as u64 <= self.length);
        assert!(dest.channels() <= self.spec.channel_count() && dest.frames() > 0);
        (self.before_read)(start)?;
        for ch in 0..dest.channels() {
            match &mut dest {
                AnyBlockMut::F32(b) => {
                    for (i, x) in b.channel_mut(ch).iter_mut().enumerate() {
                        *x = sample(ch, start + i as u64);
                    }
                }
                AnyBlockMut::F64(b) => {
                    for (i, x) in b.channel_mut(ch).iter_mut().enumerate() {
                        // Below what `f32` can tell apart, so tests notice a narrow buffer.
                        *x = f64::from(sample(ch, start + i as u64)) + 1e-12;
                    }
                }
                _ => unreachable!(),
            }
        }
        Ok(())
    }
}

/// A stream over `data` that fails every read past `fail_from`.
pub struct FailingStream {
    pub inner: Cursor<Vec<u8>>,
    pub fail_from: u64,
}

impl Read for FailingStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let at = self.inner.position();
        if at >= self.fail_from {
            return Err(io::Error::other("the disk went away"));
        }
        let n = buf.len().min((self.fail_from - at) as usize);
        self.inner.read(&mut buf[..n])
    }
}

impl Seek for FailingStream {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}
