// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The audio path: checking, splitting and converting blocks, and calling the processor.

use syrp_audio_api::{AudioBlockMut, BusLayout, PlayHeadInfo, Precision, ProcessConfig};
use syrp_audio_basics::{AudioBuffer, BufferSample};
use syrp_midi::{MidiBuffer, MidiData, UmpBuffer};
use syrp_plugin_api::{
    ParamChange, ParamChanges, ParamLayout, Params, ProcessIo, Processor, RtCtx,
};
use syrp_simd::DenormalGuard;

use crate::bypass::DelayLine;
use crate::notify::ChangeFlags;
use crate::{ProcessorError, ProcessorRuntime};

/// Events per kind and direction that a block above the prepared size may carry.
const SPLIT_EVENTS: usize = 1024;
/// MIDI 1.0 bytes and UMP words reserved for those events.
const SPLIT_MIDI_BYTES: usize = 16 * 1024;
const SPLIT_UMP_WORDS: usize = 4 * 1024;

/// One block's event buffers: MIDI 1.0, Universal MIDI Packets, both or neither.
///
/// Pass output buffers empty, with the capacity the processor may fill.
/// ```
/// use syrp_midi::MidiBuffer;
/// use syrp_processors::EventIo;
/// let input = MidiBuffer::new();
/// let mut output = MidiBuffer::with_capacity(64, 256);
/// let events = EventIo::none().with_midi(&input, &mut output);
/// ```
#[derive(Debug, Default)]
pub struct EventIo<'a> {
    midi: Option<(&'a MidiBuffer, &'a mut MidiBuffer)>,
    ump: Option<(&'a UmpBuffer, &'a mut UmpBuffer)>,
}

impl<'a> EventIo<'a> {
    /// No event buffers.
    /// ```
    /// let events = syrp_processors::EventIo::none();
    /// ```
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// Adds MIDI 1.0 input and output.
    /// ```
    /// # use syrp_midi::MidiBuffer;
    /// let (input, mut output) = (MidiBuffer::new(), MidiBuffer::new());
    /// let events = syrp_processors::EventIo::none().with_midi(&input, &mut output);
    /// ```
    #[must_use]
    pub fn with_midi(mut self, input: &'a MidiBuffer, output: &'a mut MidiBuffer) -> Self {
        self.midi = Some((input, output));
        self
    }

    /// Adds Universal MIDI Packet input and output.
    /// ```
    /// # use syrp_midi::UmpBuffer;
    /// let (input, mut output) = (UmpBuffer::new(), UmpBuffer::new());
    /// let events = syrp_processors::EventIo::none().with_ump(&input, &mut output);
    /// ```
    #[must_use]
    pub fn with_ump(mut self, input: &'a UmpBuffer, output: &'a mut UmpBuffer) -> Self {
        self.ump = Some((input, output));
        self
    }

    /// Whether the inputs fit the buffers reserved for splitting.
    fn can_split(&self) -> bool {
        let midi_fits = self.midi.as_ref().is_none_or(|(input, _)| {
            let bytes: usize = input.iter().map(|event| event.bytes().len()).sum();
            input.len() <= SPLIT_EVENTS && bytes <= SPLIT_MIDI_BYTES
        });
        // A packet has at most four words, so counting packets is enough.
        midi_fits
            && self
                .ump
                .as_ref()
                .is_none_or(|(i, _)| i.len() <= SPLIT_EVENTS)
    }
}

/// The two sample types, with what differs between them on the audio path.
trait Native: BufferSample {
    fn io(audio: AudioBlockMut<'_, Self>, inputs: usize) -> ProcessIo<'_>;
    fn delay(engine: &mut Lines) -> &mut DelayLine<Self>;
}

impl Native for f32 {
    fn io(audio: AudioBlockMut<'_, f32>, inputs: usize) -> ProcessIo<'_> {
        ProcessIo::new(audio, inputs)
    }

    fn delay(lines: &mut Lines) -> &mut DelayLine<f32> {
        &mut lines.single
    }
}

impl Native for f64 {
    fn io(audio: AudioBlockMut<'_, f64>, inputs: usize) -> ProcessIo<'_> {
        ProcessIo::new_f64(audio, inputs)
    }

    fn delay(lines: &mut Lines) -> &mut DelayLine<f64> {
        &mut lines.double
    }
}

/// The bypass delay lines; only the one in the processor's precision has any memory.
#[derive(Debug)]
struct Lines {
    single: DelayLine<f32>,
    double: DelayLine<f64>,
    /// The longest delay the lines have room for.
    max_delay: u32,
}

/// Everything `process` needs besides the processor, allocated in `prepare`.
#[derive(Debug)]
pub(crate) struct Engine {
    max_block: usize,
    sample_rate: f64,
    inputs: usize,
    outputs: usize,
    lines: Lines,
    /// Present when `f64` blocks go through a single-precision processor.
    convert: Option<AudioBuffer<f32>>,
    split: SplitBuffers,
}

/// One sub-block's changes and events, with offsets counted from the sub-block's start.
#[derive(Debug)]
struct SplitBuffers {
    changes: ParamChanges,
    midi_in: MidiBuffer,
    midi_out: MidiBuffer,
    ump_in: UmpBuffer,
    ump_out: UmpBuffer,
}

impl Engine {
    /// `native` is the configuration the processor was prepared with, `latency` the longest
    /// delay bypass has to make up for.
    pub(crate) fn new(
        native: &ProcessConfig,
        converts: bool,
        layout: &BusLayout,
        latency: u32,
        changes: usize,
    ) -> Result<Self, ProcessorError> {
        let (inputs, outputs) = (layout.input_channels(), layout.output_channels());
        let max_block = native.max_block_size();
        let delay = usize::try_from(latency).map_err(|_| ProcessorError::OutOfMemory)?;
        let channels = inputs.min(outputs);
        let (single, double) = match native.precision() {
            Precision::Double => (0, delay),
            _ => (delay, 0),
        };
        let convert = if converts {
            let buffer = AudioBuffer::new(inputs.max(outputs), max_block);
            Some(buffer.map_err(|_| ProcessorError::OutOfMemory)?)
        } else {
            None
        };
        Ok(Self {
            max_block,
            sample_rate: native.sample_rate(),
            inputs,
            outputs,
            lines: Lines {
                single: DelayLine::new(channels, single, max_block)?,
                double: DelayLine::new(channels, double, max_block)?,
                max_delay: latency,
            },
            convert,
            split: SplitBuffers {
                changes: ParamChanges::with_capacity(changes)?,
                midi_in: MidiBuffer::with_capacity(SPLIT_EVENTS, SPLIT_MIDI_BYTES),
                midi_out: MidiBuffer::with_capacity(SPLIT_EVENTS, SPLIT_MIDI_BYTES),
                ump_in: UmpBuffer::with_capacity(SPLIT_EVENTS, SPLIT_UMP_WORDS),
                ump_out: UmpBuffer::with_capacity(SPLIT_EVENTS, SPLIT_UMP_WORDS),
            },
        })
    }

    /// Checks everything that can fail, so that a refused block is untouched.
    fn check(
        &self,
        channels: usize,
        frames: usize,
        events: &EventIo<'_>,
        changes: &ParamChanges,
    ) -> Result<(), ProcessorError> {
        if channels < self.inputs.max(self.outputs) {
            return Err(ProcessorError::TooFewChannels);
        }
        let fits = changes.len() <= self.split.changes.capacity() && events.can_split();
        if frames > self.max_block && !fits {
            return Err(ProcessorError::TooManyEvents);
        }
        Ok(())
    }
}

impl SplitBuffers {
    /// Loads the changes and input events of the sub-block starting at `start`. The last
    /// sub-block (`end` of `None`) also takes whatever lies past the end of the block.
    /// `Engine::check` made sure that everything fits.
    fn load(&mut self, start: u32, end: Option<u32>, events: &EventIo<'_>, changes: &ParamChanges) {
        let range = start..end.unwrap_or(u32::MAX);
        self.changes.clear();
        for c in changes.range(range.clone()) {
            let change = ParamChange::new(c.sample_offset() - start, c.index(), c.value());
            let _ = self.changes.try_push(change);
        }
        self.midi_in.clear();
        self.midi_out.clear();
        if let Some((input, _)) = &events.midi {
            for event in input.range(range.clone()) {
                let offset = event.sample_offset() - start;
                let _ = self.midi_in.try_add_event(event.bytes(), offset);
            }
        }
        self.ump_in.clear();
        self.ump_out.clear();
        if let Some((input, _)) = &events.ump {
            for event in input.range(range) {
                let offset = event.sample_offset() - start;
                let _ = self.ump_in.try_add(event.packet(), offset);
            }
        }
    }

    /// Appends the sub-block's output events to the block's. As when the processor writes
    /// there itself, events beyond the capacity are lost.
    fn store(&self, start: u32, events: &mut EventIo<'_>) {
        if let Some((_, output)) = &mut events.midi {
            for event in &self.midi_out {
                let _ = output.try_add_event(event.bytes(), start + event.sample_offset());
            }
        }
        if let Some((_, output)) = &mut events.ump {
            for event in &self.ump_out {
                let _ = output.try_add(event.packet(), start + event.sample_offset());
            }
        }
    }
}

/// The transport position `frames` later. Loops and bar lines inside the block are not
/// followed.
fn advance(mut info: PlayHeadInfo, frames: usize, sample_rate: f64) -> PlayHeadInfo {
    let seconds = frames as f64 / sample_rate;
    if let Some(ns) = info.host_time_ns() {
        info = info.with_host_time_ns(ns.saturating_add((seconds * 1e9) as u64));
    }
    if !info.is_playing() {
        return info;
    }
    if let Some(position) = info.sample_position() {
        info = info.with_sample_position(position.saturating_add(frames as i64));
    }
    if let (Some(ppq), Some(bpm)) = (info.ppq_position(), info.bpm()) {
        info = info.with_ppq_position(ppq + seconds * bpm / 60.0);
    }
    info
}

/// The processor and what it is called with, whatever the block's sample type.
struct Call<'r, P: ?Sized> {
    processor: &'r mut P,
    lines: &'r mut Lines,
    params: &'r Params,
    layout: &'r ParamLayout,
    changes: &'r ChangeFlags,
    outputs: usize,
    /// Whether to run `process_bypassed` in place of `process`.
    bypassed: bool,
}

impl<P: Processor + ?Sized> Call<'_, P> {
    /// Runs one block of at most the prepared size.
    fn run<T: Native>(
        &mut self,
        mut audio: AudioBlockMut<'_, T>,
        inputs: usize,
        events: EventIo<'_>,
        changes: &ParamChanges,
        play_head: Option<PlayHeadInfo>,
    ) {
        for change in changes.iter() {
            if let Some(spec) = self.layout.spec(change.index()) {
                let value = spec.range().snap(f64::from(change.value()));
                self.changes
                    .store(self.params, change.index(), value as f32);
            }
        }
        // Lossless: at most `max_delay`, which `Engine::new` checked.
        let delay = self.processor.latency_samples().min(self.lines.max_delay) as usize;
        let matched = inputs.min(self.outputs);
        T::delay(self.lines).run(&mut audio, matched, delay, self.bypassed);

        let mut io = T::io(audio, inputs).with_param_changes(changes);
        if let Some((input, output)) = events.midi {
            io = io.with_midi(input, output);
        }
        if let Some((input, output)) = events.ump {
            io = io.with_ump(input, output);
        }
        let mut rt = RtCtx::new();
        if let Some(info) = play_head {
            rt = rt.with_play_head(info);
        }
        if self.bypassed {
            self.processor
                .process_bypassed(&mut io, self.params, &mut rt);
        } else {
            self.processor.process(&mut io, self.params, &mut rt);
        }
    }
}

/// Processing. Audio thread.
impl<P: Processor + ?Sized> ProcessorRuntime<P> {
    /// Processes one block of `f32` audio in place.
    ///
    /// `audio` holds the inputs in its first `input_channels` channels and the outputs on
    /// return. It needs at least as many channels as the larger of the layout's input and
    /// output totals; channels beyond that are left alone. Zero frames are fine, and still
    /// deliver changes and events.
    ///
    /// Every entry of `changes` is limited to its parameter's range and stored in
    /// [`params`](Self::params) before the processor runs. The processor also gets the stream
    /// itself, as sent, to follow the changes sample by sample. Entries for unknown parameters
    /// are not stored.
    ///
    /// A block longer than the prepared maximum becomes several calls to the processor, with
    /// the offsets of changes and events and the transport position moved along. Loop and bar
    /// boundaries within such a block are not followed.
    ///
    /// The call never allocates, locks or does I/O, and runs the processor inside
    /// [`syrp_rt::no_alloc`]. Denormal floats are flushed to zero until it returns, so a
    /// processor's `unsafe` code must not rely on exact denormal results.
    ///
    /// Fails, without touching the audio, the parameters or the events, with
    /// [`NotPrepared`](ProcessorError::NotPrepared),
    /// [`PrecisionMismatch`](ProcessorError::PrecisionMismatch),
    /// [`TooFewChannels`](ProcessorError::TooFewChannels), or
    /// [`TooManyEvents`](ProcessorError::TooManyEvents) for a block that has to be split and
    /// carries more changes than [`param_change_capacity`](Self::param_change_capacity) or more
    /// than 1024 events or 16 KiB of MIDI.
    /// ```
    /// use syrp_audio_api::{AudioBlockMut, ProcessConfig};
    /// use syrp_plugin_api::*;
    /// use syrp_processors::{EventIo, ProcessorRuntime};
    /// struct Half;
    /// impl Processor for Half {
    ///     fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) }
    ///     fn process(&mut self, io: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {
    ///         let mut audio = io.audio_f32().unwrap();
    ///         audio.split_channels_mut().flatten().for_each(|s| *s *= 0.5);
    ///     }
    /// }
    /// let mut runtime = ProcessorRuntime::new(Half).unwrap();
    /// runtime.prepare(&ProcessConfig::new(48_000.0, 4).unwrap()).unwrap();
    /// let mut data = [1.0f32; 8];
    /// let audio = AudioBlockMut::new(&mut data, 2, 4, 4).unwrap();
    /// runtime.process_f32(audio, 2, EventIo::none(), &ParamChanges::new(), None).unwrap();
    /// assert_eq!(data, [0.5; 8]);
    /// ```
    #[doc(alias = "processBlock")]
    pub fn process_f32(
        &mut self,
        audio: AudioBlockMut<'_, f32>,
        input_channels: usize,
        events: EventIo<'_>,
        changes: &ParamChanges,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError> {
        self.process(
            audio,
            input_channels,
            events,
            changes,
            play_head,
            |call, _, sub| {
                call.run(
                    sub.audio,
                    sub.inputs,
                    sub.events,
                    sub.changes,
                    sub.play_head,
                );
            },
        )
    }

    /// Processes one block of `f64` audio in place; see [`process_f32`](Self::process_f32).
    ///
    /// A processor without double precision runs on a single-precision copy of the block, and
    /// only its output channels are copied back.
    /// ```
    /// # use syrp_audio_api::AudioBlockMut; use syrp_processors::EventIo;
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// use syrp_audio_api::Precision;
    /// let config = ProcessConfig::new(48_000.0, 4).unwrap().with_precision(Precision::Double);
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// runtime.prepare(&config).unwrap();
    /// let mut data = [0.25f64; 8];
    /// let audio = AudioBlockMut::new(&mut data, 2, 4, 4).unwrap();
    /// runtime.process_f64(audio, 2, EventIo::none(), &ParamChanges::new(), None).unwrap();
    /// ```
    #[doc(alias = "processBlock")]
    pub fn process_f64(
        &mut self,
        audio: AudioBlockMut<'_, f64>,
        input_channels: usize,
        events: EventIo<'_>,
        changes: &ParamChanges,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError> {
        self.process(
            audio,
            input_channels,
            events,
            changes,
            play_head,
            |call, convert, sub| {
                let Some(buffer) = convert else {
                    call.run(
                        sub.audio,
                        sub.inputs,
                        sub.events,
                        sub.changes,
                        sub.play_head,
                    );
                    return;
                };
                let (mut wide, outputs) = (sub.audio, call.outputs);
                let mut narrow = buffer.as_block_mut().into_slice_frames(0..wide.frames());
                for (ch, to) in narrow.split_channels_mut().enumerate() {
                    if ch < sub.inputs {
                        let from = wide.channel(ch);
                        to.iter_mut().zip(from).for_each(|(t, f)| *t = *f as f32);
                    } else {
                        to.fill(0.0);
                    }
                }
                call.run(
                    narrow.reborrow(),
                    sub.inputs,
                    sub.events,
                    sub.changes,
                    sub.play_head,
                );
                for (ch, to) in wide.split_channels_mut().enumerate().take(outputs) {
                    let from = narrow.channel(ch);
                    to.iter_mut()
                        .zip(from)
                        .for_each(|(t, f)| *t = f64::from(*f));
                }
            },
        )
    }

    /// Checks the block, then calls `run` for each part of it that fits the prepared size.
    fn process<T: Native>(
        &mut self,
        mut audio: AudioBlockMut<'_, T>,
        input_channels: usize,
        mut events: EventIo<'_>,
        changes: &ParamChanges,
        play_head: Option<PlayHeadInfo>,
        mut run: impl FnMut(&mut Call<'_, P>, Option<&mut AudioBuffer<f32>>, SubBlock<'_, T>),
    ) -> Result<(), ProcessorError> {
        let active = self.active.as_mut().ok_or(ProcessorError::NotPrepared)?;
        if active.config.precision() != T::PRECISION {
            return Err(ProcessorError::PrecisionMismatch);
        }
        let engine = &mut active.engine;
        let frames = audio.frames();
        engine.check(audio.channels(), frames, &events, changes)?;
        let inputs = input_channels.min(engine.inputs);
        let mut audio = audio.slice_channels_mut(0..engine.inputs.max(engine.outputs));
        let mut call = Call {
            processor: &mut *self.processor,
            lines: &mut engine.lines,
            params: &self.params,
            layout: &self.param_layout,
            changes: &self.changes,
            outputs: engine.outputs,
            bypassed: !self.bypass.has_param() && self.bypass.is_bypassed(),
        };
        // SAFETY: the guard is dropped at the end of this function, on this thread. Nothing in
        // this crate uses a float result as an index or length for an unchecked access. The
        // processor is documented (`process_f32`) to run with denormals flushed, and safe code
        // cannot turn a float result into a memory error.
        let _flush = unsafe { DenormalGuard::new() };
        syrp_rt::no_alloc(|| {
            if frames <= engine.max_block {
                let sub = SubBlock {
                    audio,
                    inputs,
                    events,
                    changes,
                    play_head,
                };
                run(&mut call, engine.convert.as_mut(), sub);
                call.changes.publish(&*call.processor);
                return;
            }
            for start in (0..frames).step_by(engine.max_block) {
                let end = frames.min(start + engine.max_block);
                let next = (end < frames).then_some(end as u32);
                let split = &mut engine.split;
                split.load(start as u32, next, &events, changes);
                let sub = SubBlock {
                    audio: audio.slice_frames_mut(start..end),
                    inputs,
                    events: EventIo {
                        midi: events
                            .midi
                            .is_some()
                            .then_some((&split.midi_in, &mut split.midi_out)),
                        ump: events
                            .ump
                            .is_some()
                            .then_some((&split.ump_in, &mut split.ump_out)),
                    },
                    changes: &split.changes,
                    play_head: play_head.map(|info| advance(info, start, engine.sample_rate)),
                };
                run(&mut call, engine.convert.as_mut(), sub);
                split.store(start as u32, &mut events);
            }
            call.changes.publish(&*call.processor);
        });
        Ok(())
    }
}

/// The part of a block that one call to the processor covers.
struct SubBlock<'a, T> {
    audio: AudioBlockMut<'a, T>,
    inputs: usize,
    events: EventIo<'a>,
    changes: &'a ParamChanges,
    play_head: Option<PlayHeadInfo>,
}
