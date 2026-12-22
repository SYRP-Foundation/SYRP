// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Work`]: the memory a plan is rendered in, and the rendering itself.

use std::ops::{AddAssign, Range};
use std::sync::Arc;

use syrp_audio_api::{AudioBlockMut, PlayHeadInfo, Precision, ProcessConfig};
use syrp_audio_basics::{AudioBuffer, BufferSample};
use syrp_midi::MidiBuffer;
use syrp_plugin_api::ProcessIo;

use super::cell::{NodeCell, NodeRuntime};
use super::delay::{AudioDelay, Line, Lines, MidiDelay, add_events, midi_buffer};
use super::plan::{RenderPlan, Step};
use super::{GraphError, IoKind};
use crate::{EventIo, ProcessorError};

/// The delay lines to go on with, in the precision the graph is prepared for.
#[derive(Debug)]
pub(super) enum KeptLines {
    Single(Lines<f32>),
    Double(Lines<f64>),
}

impl KeptLines {
    pub(super) fn new(precision: Precision) -> Self {
        match precision {
            Precision::Double => Self::Double(Lines::default()),
            _ => Self::Single(Lines::default()),
        }
    }
}

/// Everything rendering writes to, sized for one plan.
#[derive(Debug)]
pub(super) enum Work {
    Single(Pool<f32>),
    Double(Pool<f64>),
}

impl Work {
    pub(super) fn new(
        plan: &RenderPlan,
        config: &ProcessConfig,
        lines: &mut KeptLines,
    ) -> Result<Self, GraphError> {
        let frames = config.max_block_size();
        Ok(match lines {
            KeptLines::Single(lines) => Self::Single(Pool::new(plan, frames, lines)?),
            KeptLines::Double(lines) => Self::Double(Pool::new(plan, frames, lines)?),
        })
    }

    /// Renders one block. `cells` are in the order of the plan's nodes.
    pub(super) fn render(
        &mut self,
        plan: &RenderPlan,
        cells: &[Option<Arc<NodeCell>>],
        io: &mut ProcessIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) {
        match self {
            Self::Single(pool) => pool.render(plan, cells, io, play_head),
            Self::Double(pool) => pool.render(plan, cells, io, play_head),
        }
    }

    /// Forgets everything heard so far.
    pub(super) fn reset(&mut self) {
        match self {
            Self::Single(pool) => pool.reset(),
            Self::Double(pool) => pool.reset(),
        }
    }
}

/// A sample type a graph can render in.
pub(super) trait Audio: BufferSample + AddAssign {
    fn block<'a>(io: &'a mut ProcessIo<'_>) -> Option<AudioBlockMut<'a, Self>>;

    fn process(
        runtime: &mut dyn NodeRuntime,
        audio: AudioBlockMut<'_, Self>,
        inputs: usize,
        events: EventIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError>;
}

impl Audio for f32 {
    fn block<'a>(io: &'a mut ProcessIo<'_>) -> Option<AudioBlockMut<'a, f32>> {
        io.audio_f32()
    }

    fn process(
        runtime: &mut dyn NodeRuntime,
        audio: AudioBlockMut<'_, f32>,
        inputs: usize,
        events: EventIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError> {
        runtime.process_f32(audio, inputs, events, play_head)
    }
}

impl Audio for f64 {
    fn block<'a>(io: &'a mut ProcessIo<'_>) -> Option<AudioBlockMut<'a, f64>> {
        io.audio_f64()
    }

    fn process(
        runtime: &mut dyn NodeRuntime,
        audio: AudioBlockMut<'_, f64>,
        inputs: usize,
        events: EventIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError> {
        runtime.process_f64(audio, inputs, events, play_head)
    }
}

/// How close a node is to being skipped.
#[derive(Debug, Clone, Copy, Default)]
struct Rest {
    /// For how many frames its input has been silent.
    silent_for: u64,
    asleep: bool,
}

#[derive(Debug)]
pub(super) struct Pool<T: BufferSample> {
    max_block: usize,
    /// One channel per slot.
    slots: AudioBuffer<T>,
    midi: Vec<MidiBuffer>,
    /// For nodes without MIDI connections: what they read, and what they write to.
    no_midi: MidiBuffer,
    unheard_midi: MidiBuffer,
    delays: Vec<Line<AudioDelay<T>>>,
    midi_delays: Vec<Line<MidiDelay>>,
    /// In the plan's order.
    rest: Vec<Rest>,
}

impl<T: Audio> Pool<T> {
    fn new(plan: &RenderPlan, frames: usize, lines: &mut Lines<T>) -> Result<Self, GraphError> {
        let slots = AudioBuffer::new(plan.slots, frames).map_err(|_| GraphError::OutOfMemory)?;
        Ok(Self {
            max_block: frames,
            slots,
            midi: (0..plan.midi_buffers).map(|_| midi_buffer()).collect(),
            no_midi: MidiBuffer::new(),
            unheard_midi: midi_buffer(),
            delays: lines.audio(&plan.delays)?,
            midi_delays: lines.midi(&plan.midi_delays)?,
            rest: vec![Rest::default(); plan.nodes.len()],
        })
    }

    fn reset(&mut self) {
        // Nobody else locks a line.
        for mut line in self.delays.iter().filter_map(|line| line.try_lock()) {
            line.clear();
        }
        for mut line in self.midi_delays.iter().filter_map(|line| line.try_lock()) {
            line.clear();
        }
        self.rest.fill(Rest::default());
    }

    fn render(
        &mut self,
        plan: &RenderPlan,
        cells: &[Option<Arc<NodeCell>>],
        io: &mut ProcessIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) {
        let frames = io.frames();
        // The runtime around the graph splits longer blocks.
        if frames <= self.max_block {
            for step in &plan.steps {
                match *step {
                    Step::Clear { to } => self.slot(to, frames).fill(T::default()),
                    Step::Mix {
                        from,
                        to,
                        add,
                        delay,
                    } => self.mix(from, to, add, delay, frames),
                    Step::Midi {
                        from,
                        to,
                        add,
                        delay,
                    } => self.mix_midi(from, to, add, delay, frames),
                    Step::Run { node } => match (&cells[node], plan.nodes[node].node.io) {
                        (Some(cell), _) => self.run(plan, node, cell, frames, play_head),
                        (None, Some(node_io)) => self.run_io(plan, node, node_io.kind(), io),
                        (None, None) => {}
                    },
                }
            }
        }
        self.write_output(plan, io);
    }

    fn slot(&mut self, slot: usize, frames: usize) -> &mut [T] {
        &mut self.slots.channel_mut(slot)[..frames]
    }

    fn mix(&mut self, from: usize, to: usize, add: bool, delay: Option<usize>, frames: usize) {
        let mut block = self.slots.as_block_mut().into_slice_frames(0..frames);
        let mut slots = block.slice_channels_mut(from.min(to)..from.max(to) + 1);
        let mut slots = slots.split_channels_mut();
        // They are never the same: a node's sources are still in use when it gets its slots.
        let (Some(low), Some(high)) = (slots.next(), slots.last()) else {
            return;
        };
        let (from, to) = if from < to { (low, high) } else { (high, low) };
        if let Some(delay) = delay {
            // Nobody else locks a line.
            match self.delays[delay].try_lock() {
                Some(mut line) => line.run(from, to, add),
                None if add => {}
                None => to.fill(T::default()),
            }
        } else if add {
            to.iter_mut().zip(from).for_each(|(to, from)| *to += *from);
        } else {
            to.copy_from_slice(from);
        }
    }

    fn mix_midi(&mut self, from: usize, to: usize, add: bool, delay: Option<usize>, frames: usize) {
        // The buffer left in its place is empty, and nothing is allocated for it.
        let mut target = std::mem::take(&mut self.midi[to]);
        if !add {
            target.clear();
        }
        let from = &self.midi[from];
        match delay.map(|delay| self.midi_delays[delay].try_lock()) {
            // Lossless: block lengths are far below 2^32.
            Some(Some(mut line)) => line.run(from, &mut target, frames as u32),
            Some(None) => {}
            None => add_events(from, 0..u32::MAX, 0, &mut target),
        }
        self.midi[to] = target;
    }

    fn run(
        &mut self,
        plan: &RenderPlan,
        index: usize,
        cell: &NodeCell,
        frames: usize,
        play_head: Option<PlayHeadInfo>,
    ) {
        let planned = &plan.nodes[index];
        let (inputs, outputs) = (planned.node.inputs, planned.node.outputs);
        let mut block = self.slots.as_block_mut().into_slice_frames(0..frames);
        let mut audio = block.slice_channels_mut(planned.slots());

        let mut midi_out = std::mem::take(match planned.midi_out {
            Some(buffer) => &mut self.midi[buffer],
            None => &mut self.unheard_midi,
        });
        midi_out.clear();

        let hears_only_audio = planned.has_audio_in && planned.midi_in.is_none();
        let silent = hears_only_audio && is_silent(&audio, 0..inputs);
        let rest = &mut self.rest[index];
        if !silent {
            *rest = Rest::default();
        }
        // The slots of a node that sleeps are silent already: its inputs are, and the plan
        // clears the others.
        if !rest.asleep {
            let midi_in = planned.midi_in.map_or(&self.no_midi, |b| &self.midi[b]);
            let events = EventIo::none().with_midi(midi_in, &mut midi_out);
            // While somebody else has the runtime, the node is silent.
            let rings_for = cell.try_lock().and_then(|mut runtime| {
                let audio = audio.reborrow();
                let done = T::process(&mut **runtime, audio, inputs, events, play_head);
                done.is_ok().then(|| runtime.rings_for())
            });
            match rings_for {
                None => {
                    audio.fill(T::default());
                    midi_out.clear();
                    *rest = Rest::default();
                }
                Some(rings_for) if silent => {
                    rest.silent_for = rest.silent_for.saturating_add(frames as u64);
                    rest.asleep = rings_for.is_some_and(|end| rest.silent_for >= end)
                        && midi_out.is_empty()
                        && is_silent(&audio, 0..outputs);
                }
                Some(_) => {}
            }
        }
        match planned.midi_out {
            Some(buffer) => self.midi[buffer] = midi_out,
            None => self.unheard_midi = midi_out,
        }
    }

    /// Lets the graph's input in, and its MIDI out. Its audio leaves at the end, because the
    /// host's outputs may be the memory of its inputs.
    fn run_io(&mut self, plan: &RenderPlan, index: usize, kind: IoKind, io: &mut ProcessIo<'_>) {
        let planned = &plan.nodes[index];
        match kind {
            IoKind::AudioInput => {
                let (frames, given) = (io.frames(), io.input_channels());
                let host = T::block(io);
                for (channel, slot) in planned.slots().enumerate() {
                    let to = self.slot(slot, frames);
                    match &host {
                        Some(host) if channel < given => to.copy_from_slice(host.channel(channel)),
                        _ => to.fill(T::default()),
                    }
                }
            }
            IoKind::MidiInput => {
                if let Some(buffer) = planned.midi_out {
                    let to = &mut self.midi[buffer];
                    to.clear();
                    if let Some(host) = io.midi_in() {
                        add_events(host, 0..u32::MAX, 0, to);
                    }
                }
            }
            IoKind::MidiOutput => {
                if let (Some(buffer), Some(host)) = (planned.midi_in, io.midi_out()) {
                    add_events(&self.midi[buffer], 0..u32::MAX, 0, host);
                }
            }
            IoKind::AudioOutput => {}
        }
    }

    /// Adds up what arrived at the audio output nodes.
    fn write_output(&self, plan: &RenderPlan, io: &mut ProcessIo<'_>) {
        let Some(mut host) = T::block(io) else {
            return;
        };
        host.fill(T::default());
        if host.frames() > self.max_block {
            return;
        }
        for planned in &plan.nodes {
            if planned.node.is_io(IoKind::AudioOutput) {
                for (slot, to) in planned.slots().zip(host.split_channels_mut()) {
                    let from = self.slots.channel(slot);
                    to.iter_mut().zip(from).for_each(|(to, from)| *to += *from);
                }
            }
        }
    }
}

fn is_silent<T: BufferSample>(audio: &AudioBlockMut<'_, T>, mut channels: Range<usize>) -> bool {
    channels.all(|ch| audio.channel(ch).iter().all(|x| *x == T::default()))
}
