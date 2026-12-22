// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MixerAudioSource`] and its control handle [`MixerInputs`].
//!
//! The audio thread never waits for the control side. Each change builds a new list of inputs
//! and publishes it through [`RtHandoff`]; the audio thread switches to it at its next block
//! and hands the old list to a [`Collector`], which the control side empties. Inputs are shared
//! between lists by [`Arc`], and since every list is dropped off the audio thread, so is every
//! input. A mutex orders changes against preparing and releasing; rendering never touches it.

use core::cell::UnsafeCell;
use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_rt::{Collector, HandoffReader, RtHandoff};

use super::{AudioSource, AudioSourceChannelInfo, MAX_CHANNELS, MAX_CHUNK};
use crate::AudioBuffer;

/// The scratch buffer holds this many channels at the full block size. More channels are
/// mixed in shorter pieces.
const FULL_SIZE_CHANNELS: usize = 8;
/// The channel stride of an [`AudioBuffer`] is a multiple of this many samples.
const STRIDE_STEP: usize = 16;
/// Every change empties the collector first, and the audio thread retires at most one list per
/// change, so this never fills up.
const RETIRED_LISTS: usize = 4;

/// Identifies one input of a mixer. No two inputs in a process share an id.
///
/// ```
/// use syrp_audio_basics::sources::{MixerAudioSource, ToneGeneratorAudioSource};
/// let (inputs, _mixer) = MixerAudioSource::new();
/// let a = inputs.add_input_source(Box::new(ToneGeneratorAudioSource::new()));
/// let b = inputs.add_input_source(Box::new(ToneGeneratorAudioSource::new()));
/// assert_ne!(a, b);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MixerInputId(u64);

struct Input {
    id: MixerInputId,
    source: UnsafeCell<Box<dyn AudioSource>>,
}

// SAFETY: a shared `Input` gives access to `source` in one place only, `for_each_source`, which
// needs the mixer's one `HandoffReader` exclusively. The control side reads nothing but `id`.
// So at most one thread at a time uses the source, and it is `Send`.
unsafe impl Sync for Input {}

impl Drop for Input {
    fn drop(&mut self) {
        self.source.get_mut().release_resources();
    }
}

type Inputs = Vec<Arc<Input>>;

/// Calls `f` on every source of the list `reader` holds.
fn for_each_source(
    reader: &mut HandoffReader<Inputs>,
    mut f: impl FnMut(usize, &mut dyn AudioSource),
) {
    for (i, input) in reader.current().iter().enumerate() {
        // SAFETY: an input only ever appears in the lists of one mixer, once per list, and
        // that mixer has one reader, borrowed exclusively here. This is the only place that
        // reaches a source through a shared `Input`, so no other reference to it exists.
        let source = unsafe { &mut *input.source.get() };
        f(i, source.as_mut());
    }
}

/// What the control handles and the mixer's prepare and release share.
struct Control {
    inputs: Inputs,
    writer: RtHandoff<Inputs>,
    collector: Collector,
    /// The arguments of the last prepare, while the mixer is prepared.
    prepared: Option<(usize, f64)>,
}

impl Control {
    fn publish(&mut self) {
        self.collector.collect();
        self.writer.publish(Box::new(self.inputs.clone()));
    }
}

/// Everything stays consistent if a source panics under the lock, so poisoning is ignored.
fn lock(control: &Mutex<Control>) -> MutexGuard<'_, Control> {
    control.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Adds and removes the inputs of a [`MixerAudioSource`] while it plays.
///
/// Use it from the message thread or any other thread except the audio thread: it locks,
/// allocates and frees. Clones control the same mixer. Dropping every handle leaves the mixer
/// playing the inputs it has.
///
/// ```
/// use syrp_audio_basics::sources::{MixerAudioSource, ToneGeneratorAudioSource};
/// let (inputs, _mixer) = MixerAudioSource::new();
/// let id = inputs.add_input_source(Box::new(ToneGeneratorAudioSource::new()));
/// assert!(inputs.remove_input_source(id));
/// assert!(inputs.is_empty());
/// ```
#[derive(Clone)]
pub struct MixerInputs {
    control: Arc<Mutex<Control>>,
}

impl MixerInputs {
    /// Adds an input, which the mixer plays from its next block on. If the mixer is prepared,
    /// the source is prepared first, in this call; otherwise the mixer prepares it later.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{MixerAudioSource, ToneGeneratorAudioSource};
    /// let (inputs, _mixer) = MixerAudioSource::new();
    /// inputs.add_input_source(Box::new(ToneGeneratorAudioSource::new()));
    /// assert_eq!(inputs.len(), 1);
    /// ```
    #[doc(alias = "addInputSource")]
    pub fn add_input_source(&self, mut source: Box<dyn AudioSource>) -> MixerInputId {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = MixerInputId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        let mut control = lock(&self.control);
        if let Some((samples_per_block_expected, sample_rate)) = control.prepared {
            source.prepare_to_play(samples_per_block_expected, sample_rate);
        }
        control.inputs.push(Arc::new(Input {
            id,
            source: UnsafeCell::new(source),
        }));
        control.publish();
        id
    }

    /// Removes an input, and returns whether the mixer had it. The mixer stops playing it from
    /// its next block on. The source is then released and dropped by the next call to a method
    /// that changes the inputs, to [`collect`](Self::collect), or to the mixer's prepare or
    /// release; never on the audio thread.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{MixerAudioSource, ToneGeneratorAudioSource};
    /// let (inputs, _mixer) = MixerAudioSource::new();
    /// let id = inputs.add_input_source(Box::new(ToneGeneratorAudioSource::new()));
    /// assert!(inputs.remove_input_source(id));
    /// assert!(!inputs.remove_input_source(id));
    /// ```
    #[doc(alias = "removeInputSource")]
    pub fn remove_input_source(&self, id: MixerInputId) -> bool {
        let mut control = lock(&self.control);
        let Some(index) = control.inputs.iter().position(|input| input.id == id) else {
            return false;
        };
        control.inputs.remove(index);
        control.publish();
        true
    }

    /// Removes every input, as [`remove_input_source`](Self::remove_input_source) does.
    ///
    /// ```
    /// use syrp_audio_basics::sources::{MixerAudioSource, ToneGeneratorAudioSource};
    /// let (inputs, _mixer) = MixerAudioSource::new();
    /// inputs.add_input_source(Box::new(ToneGeneratorAudioSource::new()));
    /// inputs.remove_all_inputs();
    /// assert!(inputs.is_empty());
    /// ```
    #[doc(alias = "removeAllInputs")]
    pub fn remove_all_inputs(&self) {
        let mut control = lock(&self.control);
        control.inputs.clear();
        control.publish();
    }

    /// Releases and drops the removed sources that the audio thread has stopped playing. Call
    /// it from a timer if removed sources should not wait for the next change.
    ///
    /// ```
    /// syrp_audio_basics::sources::MixerAudioSource::new().0.collect();
    /// ```
    pub fn collect(&self) {
        lock(&self.control).collector.collect();
    }

    /// How many inputs the mixer has, counting changes it has not picked up yet.
    ///
    /// ```
    /// assert_eq!(syrp_audio_basics::sources::MixerAudioSource::new().0.len(), 0);
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        lock(&self.control).inputs.len()
    }

    /// Whether the mixer has no inputs.
    ///
    /// ```
    /// assert!(syrp_audio_basics::sources::MixerAudioSource::new().0.is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl fmt::Debug for MixerInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MixerInputs").finish_non_exhaustive()
    }
}

/// Adds the output of any number of sources together.
///
/// [`new`](Self::new) returns the mixer, which goes to the audio thread, and a [`MixerInputs`]
/// handle that adds and removes inputs while it plays. Rendering never locks, allocates or
/// frees. Every input is handed a silent block to render into, and nothing limits or scales the sum.
/// Channels from [`MAX_CHANNELS`] up are silent, and so is an unprepared mixer. Drop the mixer
/// off the audio thread.
///
/// ```
/// use syrp_audio_basics::AudioBuffer;
/// use syrp_audio_basics::sources::{
///     AudioSource, AudioSourceChannelInfo, MemoryAudioSource, MixerAudioSource,
/// };
/// let (inputs, mut mixer) = MixerAudioSource::new();
/// mixer.prepare_to_play(4, 48_000.0);
/// for level in [0.25, 0.5] {
///     let mut clip = AudioBuffer::new(1, 4)?;
///     clip.channel_mut(0).fill(level);
///     inputs.add_input_source(Box::new(MemoryAudioSource::new(clip, true)));
/// }
/// let mut out = AudioBuffer::new(1, 4)?;
/// mixer.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out.as_block_mut()));
/// assert_eq!(out.channel(0), &[0.75; 4]);
/// # Ok::<(), syrp_audio_basics::BufferError>(())
/// ```
pub struct MixerAudioSource {
    reader: HandoffReader<Inputs>,
    control: Arc<Mutex<Control>>,
    scratch: AudioBuffer<f32>,
    /// Samples allocated in `scratch`; zero while unprepared.
    capacity: usize,
}

impl MixerAudioSource {
    /// A mixer without inputs, and the handle that controls it.
    ///
    /// ```
    /// use syrp_audio_basics::sources::MixerAudioSource;
    /// let (inputs, mixer) = MixerAudioSource::new();
    /// ```
    #[must_use]
    pub fn new() -> (MixerInputs, MixerAudioSource) {
        let mut collector = Collector::new();
        let (writer, reader) = RtHandoff::new(Box::default(), collector.handle(RETIRED_LISTS));
        let control = Arc::new(Mutex::new(Control {
            inputs: Inputs::new(),
            writer,
            collector,
            prepared: None,
        }));
        let mixer = MixerAudioSource {
            reader,
            control: Arc::clone(&control),
            scratch: AudioBuffer::default(),
            capacity: 0,
        };
        (MixerInputs { control }, mixer)
    }
}

impl fmt::Debug for MixerAudioSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MixerAudioSource").finish_non_exhaustive()
    }
}

impl AudioSource for MixerAudioSource {
    /// Also prepares every input.
    fn prepare_to_play(&mut self, samples_per_block_expected: usize, sample_rate: f64) {
        // At least STRIDE_STEP frames for each of MAX_CHANNELS channels.
        const MIN_CHUNK: usize = MAX_CHANNELS * STRIDE_STEP / FULL_SIZE_CHANNELS;
        let chunk = samples_per_block_expected.clamp(MIN_CHUNK, MAX_CHUNK);
        self.capacity = chunk.next_multiple_of(STRIDE_STEP) * FULL_SIZE_CHANNELS;
        self.scratch = AudioBuffer::new(1, self.capacity).expect("at most 65,536 samples");

        // Holding the lock means no input can be added with the previous settings and miss
        // these: `latest` sees every input there is.
        let mut control = lock(&self.control);
        control.prepared = Some((samples_per_block_expected, sample_rate));
        control.collector.collect();
        self.reader.latest();
        for_each_source(&mut self.reader, |_, source| {
            source.prepare_to_play(samples_per_block_expected, sample_rate);
        });
        control.collector.collect();
    }

    /// Also releases every input.
    fn release_resources(&mut self) {
        self.scratch = AudioBuffer::default();
        self.capacity = 0;
        let mut control = lock(&self.control);
        control.prepared = None;
        control.collector.collect();
        self.reader.latest();
        for_each_source(&mut self.reader, |_, source| source.release_resources());
        control.collector.collect();
    }

    fn get_next_audio_block(&mut self, info: &mut AudioSourceChannelInfo<'_>) {
        info.clear_active_region();
        if self.capacity == 0 {
            return;
        }
        self.reader.latest();
        let channels = info.channels().min(MAX_CHANNELS);
        let frames = info.frames();
        let chunk = self.capacity / channels.max(1) / STRIDE_STEP * STRIDE_STEP;
        let (scratch, mut out) = (&mut self.scratch, info.active_region());
        for_each_source(&mut self.reader, |i, source| {
            if i == 0 {
                // The output is still silent, so the first input can render straight into it.
                let out = out.slice_channels_mut(0..channels);
                source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(out));
                return;
            }
            let mut done = 0;
            while done < frames {
                let n = chunk.min(frames - done);
                scratch
                    .set_size(channels, n, false, true, true) // also clears it
                    .expect("smaller than the capacity");
                source.get_next_audio_block(&mut AudioSourceChannelInfo::whole(
                    scratch.as_block_mut(),
                ));
                for ch in 0..channels {
                    let sum = &mut out.channel_mut(ch)[done..done + n];
                    for (y, x) in sum.iter_mut().zip(scratch.channel(ch)) {
                        *y += x;
                    }
                }
                done += n;
            }
        });
    }
}
