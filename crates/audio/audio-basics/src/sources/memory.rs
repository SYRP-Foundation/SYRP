// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MemoryAudioSource`].

use super::{AudioSource, AudioSourceChannelInfo, PositionableAudioSource};
use crate::AudioBuffer;

/// Plays an [`AudioBuffer`] it owns, once or in a loop.
///
/// Outside a loop, positions before the start and past the end are silent, and the read
/// position keeps counting past the end, so `next_read_position() >= total_length()` means the
/// clip has finished. In a loop, positions wrap into the buffer. Channels the buffer does not
/// have are silent. Preparing does not move the read position.
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::sources::{AudioSource, AudioSourceChannelInfo, MemoryAudioSource};
/// let mut clip = AudioBuffer::new(1, 3)?;
/// clip.channel_mut(0).copy_from_slice(&[1.0, 2.0, 3.0]);
/// let mut source = MemoryAudioSource::new(clip, true);
/// source.prepare_to_play(5, 48_000.0);
/// let mut out = AudioBuffer::new(1, 5)?;
/// source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
/// assert_eq!(out.channel(0), &[1.0, 2.0, 3.0, 1.0, 2.0]);
/// # Ok::<(), syrp_audio_basics::BufferError>(())
/// ```
#[derive(Debug)]
pub struct MemoryAudioSource {
    buffer: AudioBuffer<f32>,
    /// Always inside the buffer while a non-empty buffer loops.
    position: i64,
    looping: bool,
}

impl MemoryAudioSource {
    /// Plays `buffer` from its start. Clone the buffer first to keep a copy.
    ///
    /// ```
    /// use syrp_audio_basics::AudioBuffer;
    /// use syrp_audio_basics::sources::{MemoryAudioSource, PositionableAudioSource};
    /// let source = MemoryAudioSource::new(AudioBuffer::new(2, 100)?, false);
    /// assert_eq!((source.total_length(), source.is_looping()), (100, false));
    /// # Ok::<(), syrp_audio_basics::BufferError>(())
    /// ```
    #[must_use]
    pub fn new(buffer: AudioBuffer<f32>, should_loop: bool) -> Self {
        Self {
            buffer,
            position: 0,
            looping: should_loop,
        }
    }

    fn move_to(&mut self, position: i64) {
        let length = self.total_length();
        self.position = if self.looping && length > 0 {
            position.rem_euclid(length)
        } else {
            position
        };
    }
}

impl AudioSource for MemoryAudioSource {
    fn prepare_to_play(&mut self, _samples_per_block_expected: usize, _sample_rate: f64) {}

    fn release_resources(&mut self) {}

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        let length = self.buffer.frames();
        let frames = info.frames();
        let mut done = 0;
        while done < frames {
            // One run of frames that are contiguous in the buffer, or silent.
            let wanted = frames - done;
            let (run, from) = match usize::try_from(self.position) {
                Ok(start) if start < length => (wanted.min(length - start), Some(start)),
                Ok(_) => (wanted, None),
                Err(_) => {
                    let lead = usize::try_from(self.position.unsigned_abs()).unwrap_or(usize::MAX);
                    (wanted.min(lead), None)
                }
            };
            let mut part = info.slice(done..done + run);
            for ch in 0..part.channels() {
                let out = part.channel_mut(ch);
                match from {
                    Some(start) if ch < self.buffer.channels() => {
                        out.copy_from_slice(&self.buffer.channel(ch)[start..start + run]);
                    }
                    _ => out.fill(0.0),
                }
            }
            self.move_to(self.position.saturating_add(run as i64));
            done += run;
        }
    }
}

impl PositionableAudioSource for MemoryAudioSource {
    fn set_next_read_position(&mut self, position: i64) {
        self.move_to(position);
    }

    fn next_read_position(&self) -> i64 {
        self.position
    }

    fn total_length(&self) -> i64 {
        self.buffer.frames() as i64
    }

    fn is_looping(&self) -> bool {
        self.looping
    }

    fn set_looping(&mut self, should_loop: bool) {
        self.looping = should_loop;
        self.move_to(self.position);
    }
}
