// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ReaderSource`].

use std::fmt;

use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo, PositionableAudioSource};
use syrp_format_api::{AudioReader, FormatError};

/// Plays an [`AudioReader`], once or in a loop.
///
/// **Not real-time safe on its own.** Every block is read from the reader inside
/// [`get_next_audio_block`](AudioSource::get_next_audio_block), so it does file I/O and decoding
/// on the thread that asks. Use it directly for offline work, and wrap it in a
/// [`BufferingAudioSource`](crate::BufferingAudioSource) to play it on the audio thread.
///
/// The audio is not resampled: the file plays at its own rate only on a device of that rate.
/// Output channels the file does not have get a copy of its last channel, so a mono file plays
/// on every channel (Syrp's choice). Positions behave as in
/// [`MemoryAudioSource`](syrp_audio_basics::sources::MemoryAudioSource): outside a loop, playing
/// stops at the end and everything beyond is silent; in a loop the audio wraps while the
/// position keeps counting. A block the reader fails to read is silent, and
/// [`take_error`](Self::take_error) says why.
///
/// ```
/// use std::path::Path;
/// use syrp_formats::{AudioFormatManager, FormatsError, ReaderSource};
/// fn play(formats: &AudioFormatManager, file: &Path) -> Result<Option<ReaderSource>, FormatsError> {
///     Ok(formats.create_reader_for_path(file)?.map(ReaderSource::new))
/// }
/// ```
#[doc(alias = "AudioFormatReaderSource")]
pub struct ReaderSource {
    reader: Box<dyn AudioReader>,
    position: i64,
    looping: bool,
    error: Option<FormatError>,
}

impl fmt::Debug for ReaderSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReaderSource")
            .field("position", &self.position)
            .field("looping", &self.looping)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

impl ReaderSource {
    /// Plays `reader` from its start, without looping.
    ///
    /// ```
    /// use syrp_format_api::AudioReader;
    /// use syrp_formats::ReaderSource;
    /// fn from_file(file: Box<dyn AudioReader>) -> ReaderSource { ReaderSource::new(file) }
    /// ```
    #[must_use]
    pub fn new(reader: Box<dyn AudioReader>) -> Self {
        Self {
            reader,
            position: 0,
            looping: false,
            error: None,
        }
    }

    /// The reader being played, for its spec and metadata.
    ///
    /// ```
    /// use syrp_formats::ReaderSource;
    /// fn rate(source: &ReaderSource) -> f64 { source.reader().spec().sample_rate() }
    /// ```
    #[doc(alias = "getAudioFormatReader")]
    #[must_use]
    pub fn reader(&self) -> &dyn AudioReader {
        &*self.reader
    }

    /// The first error the reader returned since the last call, if any.
    ///
    /// ```
    /// use syrp_formats::ReaderSource;
    /// fn report(source: &mut ReaderSource) {
    ///     if let Some(e) = source.take_error() { eprintln!("playback failed: {e}") }
    /// }
    /// ```
    pub fn take_error(&mut self) -> Option<FormatError> {
        self.error.take()
    }

    /// Where the read position is in the file: wrapped into it while looping.
    fn place(&self) -> i64 {
        let length = self.total_length();
        if self.looping && length > 0 {
            self.position.rem_euclid(length)
        } else {
            self.position
        }
    }

    fn advance(&mut self, frames: usize) {
        let frames = frames as i64;
        let length = self.total_length();
        if self.looping {
            let next = self.position.checked_add(frames);
            self.position = next.unwrap_or_else(|| self.place() + frames);
        } else if self.position < length {
            self.position = self.position.saturating_add(frames).min(length);
        }
    }
}

impl AudioSource for ReaderSource {
    fn prepare_to_play(&mut self, _samples_per_block_expected: usize, _sample_rate: f64) {}

    fn release_resources(&mut self) {}

    /// Reads the block from the file. Not real-time safe; see [`ReaderSource`].
    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        let frames = info.frames();
        let from_file = self.reader.spec().channel_count();
        let mut done = 0;
        while done < frames {
            // The reader is silent outside the file, so only a loop has to be cut into runs.
            let place = self.place();
            let left = self.total_length() - place.max(0);
            let run = match usize::try_from(left) {
                Ok(left) if self.looping && left > 0 => left.min(frames - done),
                _ => frames - done,
            };
            let mut part = info.slice(done..done + run);
            if let Err(error) = self.reader.read(part.active_region().into(), place) {
                part.clear_active_region();
                self.error.get_or_insert(error);
            }
            for ch in from_file..part.channels() {
                for i in 0..run {
                    let x = part.channel(from_file - 1)[i];
                    part.channel_mut(ch)[i] = x;
                }
            }
            self.advance(run);
            done += run;
        }
    }
}

impl PositionableAudioSource for ReaderSource {
    fn set_next_read_position(&mut self, position: i64) {
        self.position = position;
    }

    fn next_read_position(&self) -> i64 {
        self.position
    }

    fn total_length(&self) -> i64 {
        i64::try_from(self.reader.length()).unwrap_or(i64::MAX)
    }

    fn is_looping(&self) -> bool {
        self.looping
    }

    fn set_looping(&mut self, should_loop: bool) {
        if self.looping && !should_loop {
            self.position = self.place();
        }
        self.looping = should_loop;
    }
}
