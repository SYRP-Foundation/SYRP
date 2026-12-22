// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-04 B4, B5 and B6: what a graph sounds like. The runtime around the graph renders in a
//! `no_alloc` section, and the guarded allocator aborts the test if anything in it allocates.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use syrp_audio_api::{AudioBlockMut, BusLayout, ChannelSet, Precision, ProcessConfig};
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_midi::{MidiBuffer, MidiData};
use syrp_plugin_api::{
    ParamChanges, Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx, Tail,
};
use syrp_processors::{
    Connection, EventIo, GraphProcessor, IoNode, NodeId, ProcessorError, ProcessorGraph,
    ProcessorRuntime,
};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const BLOCK: usize = 32;

/// Multiplies by `gain` and delays by its latency, in stereo; MIDI passes in time.
struct Unit {
    gain: f64,
    latency: usize,
    tail: Tail,
    double: bool,
    lines: [VecDeque<f64>; 2],
    calls: Arc<AtomicU32>,
}

impl Unit {
    fn new(gain: f64, latency: usize) -> Self {
        let line = VecDeque::from(vec![0.0; latency]);
        Self {
            gain,
            latency,
            tail: Tail::None,
            double: true,
            lines: [line.clone(), line],
            calls: Arc::default(),
        }
    }

    fn next(&mut self, channel: usize, sample: f64) -> f64 {
        let line = &mut self.lines[channel];
        // Swapping in place never grows the queue.
        let out = line.pop_front().unwrap_or(sample);
        if self.latency > 0 {
            line.push_back(sample);
        }
        out * self.gain
    }
}

impl Processor for Unit {
    fn supports_double_precision(&self) -> bool {
        self.double
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn latency_samples(&self) -> u32 {
        self.latency as u32
    }

    fn tail(&self) -> Tail {
        self.tail
    }

    fn reset(&mut self) {
        self.lines.iter_mut().flatten().for_each(|x| *x = 0.0);
    }

    fn process(&mut self, io: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        for channel in 0..2 {
            if let Some(mut audio) = io.audio_f32() {
                for x in audio.channel_mut(channel) {
                    *x = self.next(channel, f64::from(*x)) as f32;
                }
            } else if let Some(mut audio) = io.audio_f64() {
                for x in audio.channel_mut(channel) {
                    *x = self.next(channel, *x);
                }
            }
        }
        let input = io.midi_in();
        if let (Some(input), Some(output)) = (input, io.midi_out()) {
            for event in input {
                output
                    .try_add_event(event.bytes(), event.sample_offset())
                    .unwrap();
            }
        }
    }
}

struct Setup<'a, 'b> {
    mt: &'a MessageThread<'b>,
    graph: ProcessorGraph,
    host: ProcessorRuntime<GraphProcessor>,
    input: NodeId,
    output: NodeId,
}

impl Setup<'_, '_> {
    fn unit(&mut self, unit: Unit) -> NodeId {
        self.graph.add(self.mt, Box::new(unit)).unwrap()
    }

    fn wire(&mut self, from: NodeId, to: NodeId) {
        for ch in 0..2 {
            let wire = Connection::audio(from, ch, to, ch);
            self.graph.connect(self.mt, wire).unwrap();
        }
    }

    /// Connects `nodes` in a row, from the graph's input to its output.
    fn chain(&mut self, nodes: &[NodeId]) {
        let mut from = self.input;
        for node in nodes.iter().copied().chain([self.output]) {
            self.wire(from, node);
            from = node;
        }
    }

    fn prepare(&mut self, precision: Precision) {
        let config = ProcessConfig::new(48_000.0, BLOCK).unwrap();
        let config = config.with_precision(precision);
        self.host.prepare(&config).unwrap();
    }

    /// Renders `input` on both channels, the second one negated, in blocks of different
    /// length, and returns what comes out of the first.
    fn play(&mut self, input: &[f32]) -> Vec<f32> {
        let mut output = Vec::new();
        for (i, block) in blocks(input) {
            let frames = block.len();
            let mut data: Vec<f32> = block.to_vec();
            data.extend(block.iter().map(|x| -x));
            let audio = AudioBlockMut::new(&mut data, 2, frames, frames).unwrap();
            let changes = ParamChanges::new();
            self.host
                .process_f32(audio, 2, EventIo::none(), &changes, None)
                .unwrap();
            for (l, r) in data[..frames].iter().zip(&data[frames..]) {
                assert_eq!(*l, -r, "block {i}");
            }
            output.extend_from_slice(&data[..frames]);
        }
        output
    }
}

/// Cuts `input` into blocks of 32, 1, 32, 1...
fn blocks<T>(mut input: &[T]) -> impl Iterator<Item = (usize, &[T])> {
    (0..).map_while(move |i| {
        let len = if i % 2 == 0 { BLOCK } else { 1 };
        let (block, rest) = input.split_at(len.min(input.len()));
        input = rest;
        (!block.is_empty()).then_some((i, block))
    })
}

fn setup(test: impl FnOnce(&mut Setup<'_, '_>)) {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let input = graph.add_io(mt, IoNode::audio_input());
        let output = graph.add_io(mt, IoNode::audio_output());
        let host = ProcessorRuntime::new(graph.create_processor(mt).unwrap()).unwrap();
        test(&mut Setup {
            mt,
            graph,
            host,
            input,
            output,
        });
    });
}

/// `len` samples, 0 except for the given ones.
fn sparse(len: usize, samples: &[(usize, f32)]) -> Vec<f32> {
    let mut data = vec![0.0; len];
    for (at, value) in samples {
        data[*at] = *value;
    }
    data
}

fn ramp(len: usize) -> Vec<f32> {
    (1..=len).map(|x| x as f32).collect()
}

#[test]
fn b4_a_diamond_sums_an_impulse_to_one_aligned_impulse() {
    setup(|s| {
        let (slow, fast) = (s.unit(Unit::new(1.0, 64)), s.unit(Unit::new(2.0, 0)));
        s.chain(&[slow]);
        s.chain(&[fast]);
        s.prepare(Precision::Single);
        assert_eq!(s.host.latency_samples(), 64);
        let out = s.play(&sparse(200, &[(5, 1.0)]));
        assert_eq!(out, sparse(200, &[(69, 3.0)]));
    });
}

#[test]
fn b4_reset_clears_what_is_still_on_its_way() {
    setup(|s| {
        let slow = s.unit(Unit::new(1.0, 64));
        s.chain(&[slow]);
        s.chain(&[]);
        s.prepare(Precision::Single);
        s.play(&[1.0; 40]);
        s.host.processor_mut().reset();
        assert_eq!(s.play(&[0.0; 100]), [0.0; 100]);
    });
}

#[test]
fn b5_audio_flows_through_nodes_and_sums() {
    setup(|s| {
        let (a, b, c) = (
            s.unit(Unit::new(2.0, 0)),
            s.unit(Unit::new(3.0, 0)),
            s.unit(Unit::new(0.5, 0)),
        );
        s.chain(&[a, c]);
        s.chain(&[b]);
        // A node nobody listens to changes nothing.
        let unheard = s.unit(Unit::new(100.0, 0));
        s.wire(s.input, unheard);
        s.prepare(Precision::Single);
        let input = ramp(100);
        let expected: Vec<_> = input.iter().map(|x| x * 4.0).collect();
        assert_eq!(s.play(&input), expected);
    });
}

#[test]
fn b5_a_new_plan_starts_with_a_block_and_delays_go_on() {
    setup(|s| {
        let slow = s.unit(Unit::new(1.0, 40));
        s.chain(&[slow]);
        s.chain(&[]);
        s.prepare(Precision::Single);
        let input = ramp(300);
        let delayed = |at: usize| if at < 40 { 0.0 } else { input[at - 40] };

        let first = s.play(&input[..100]);
        let expected: Vec<_> = (0..100).map(|at| 2.0 * delayed(at)).collect();
        assert_eq!(first, expected);

        // A third path, compiled but not yet heard until the next block.
        let extra = s.unit(Unit::new(10.0, 0));
        s.wire(slow, extra);
        s.wire(extra, s.output);
        s.graph.compile_now(s.mt).unwrap();
        let second = s.play(&input[100..200]);
        let expected: Vec<_> = (100..200).map(|at| 12.0 * delayed(at)).collect();
        assert_eq!(second, expected);

        s.graph.remove(s.mt, extra);
        s.graph.compile_now(s.mt).unwrap();
        let third = s.play(&input[200..]);
        let expected: Vec<_> = (200..300).map(|at| 2.0 * delayed(at)).collect();
        assert_eq!(third, expected);
        s.graph.dispatch_changes(s.mt);
    });
}

#[test]
fn b5_a_nonsense_latency_is_an_error() {
    setup(|s| {
        let mut unit = Unit::new(1.0, 0);
        unit.latency = 1 << 25;
        let mut runtime = ProcessorRuntime::new(unit).unwrap();
        // The runtime's own delay line for bypass is not what this is about.
        runtime.set_delays_bypass(false);
        let node = s.graph.add_runtime(s.mt, runtime);
        s.chain(&[node]);
        s.chain(&[]);
        let config = ProcessConfig::new(48_000.0, BLOCK).unwrap();
        let error = ProcessorError::Plugin(PluginError::AllocationFailed);
        assert_eq!(s.host.prepare(&config), Err(error));
    });
}

#[test]
fn b5_missing_host_channels_are_silent_and_extra_ones_dropped() {
    setup(|s| {
        let unit = s.unit(Unit::new(2.0, 0));
        s.wire(s.input, unit);
        // The graph's right input, which the host does not have, goes to its left output.
        let left = Connection::audio(unit, 0, s.output, 0);
        let right = Connection::audio(unit, 1, s.output, 0);
        s.graph.connect(s.mt, left).unwrap();
        s.graph.connect(s.mt, right).unwrap();
        let mono = BusLayout::new()
            .with_input("In", ChannelSet::mono())
            .with_output("Out", ChannelSet::mono());
        assert_eq!(s.host.set_layout(&mono), Ok(mono));
        s.prepare(Precision::Single);
        let mut data = ramp(8);
        let audio = AudioBlockMut::new(&mut data, 1, 8, 8).unwrap();
        s.host
            .process_f32(audio, 1, EventIo::none(), &ParamChanges::new(), None)
            .unwrap();
        assert_eq!(data, [2.0, 4.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0]);
    });
}

#[test]
fn b5_midi_is_merged_in_time_order_and_delayed_like_audio() {
    setup(|s| {
        let keys = s.graph.add_io(s.mt, IoNode::midi_input());
        let out = s.graph.add_io(s.mt, IoNode::midi_output());
        // It passes MIDI on at once although it reports a latency, so its events come out
        // earlier than those of the direct path, which is delayed to match.
        let unit = s.unit(Unit::new(1.0, 40));
        for (from, to) in [(keys, unit), (unit, out), (keys, out)] {
            s.graph.connect(s.mt, Connection::midi(from, to)).unwrap();
        }
        s.prepare(Precision::Single);

        let mut heard = Vec::new();
        for block in 0..4u32 {
            let mut input = MidiBuffer::new();
            if block == 0 {
                input.add_event(&[0x90, 60, 100], 3).unwrap();
                input.add_event(&[0x80, 60, 0], 30).unwrap();
            }
            let mut output = MidiBuffer::with_capacity(16, 64);
            let mut data = [0.0f32; 2 * BLOCK];
            let audio = AudioBlockMut::new(&mut data, 2, BLOCK, BLOCK).unwrap();
            let io = EventIo::none().with_midi(&input, &mut output);
            s.host
                .process_f32(audio, 2, io, &ParamChanges::new(), None)
                .unwrap();
            let start = block * BLOCK as u32;
            let events = output.iter();
            heard.extend(events.map(|e| (start + e.sample_offset(), e.bytes().to_vec())));
        }
        let (on, off) = (vec![0x90, 60, 100], vec![0x80, 60, 0]);
        let expected = [(3, on.clone()), (30, off.clone()), (43, on), (70, off)];
        assert_eq!(heard, expected);
    });
}

#[test]
fn b5_nodes_sleep_once_input_latency_and_tail_are_over_syrp_choice() {
    setup(|s| {
        let mut unit = Unit::new(1.0, 10);
        unit.tail = Tail::Samples(60);
        let calls = Arc::clone(&unit.calls);
        let count = move || calls.swap(0, Ordering::Relaxed);
        let node = s.unit(unit);
        s.chain(&[node]);
        s.prepare(Precision::Single);
        let block = |s: &mut Setup<'_, '_>, value: f32| s.play(&sparse(BLOCK, &[(31, value)]));

        block(s, 1.0);
        assert_eq!(count(), 1);
        // 70 frames of silence are over in the third block.
        for _ in 0..3 {
            block(s, 0.0);
        }
        assert_eq!(count(), 3);
        for _ in 0..5 {
            assert_eq!(block(s, -0.0), [0.0; BLOCK]);
        }
        assert_eq!(count(), 0);
        // The smallest sample wakes it, in the same block.
        block(s, f32::MIN_POSITIVE);
        block(s, 0.0);
        assert_eq!(count(), 2);
    });
}

#[test]
fn b5_nodes_that_may_sound_by_themselves_never_sleep_syrp_choice() {
    setup(|s| {
        let calls: [Arc<AtomicU32>; 4] = Default::default();
        let mut nodes = Vec::new();
        for calls in &calls {
            let mut unit = Unit::new(1.0, 0);
            unit.calls = Arc::clone(calls);
            if nodes.is_empty() {
                unit.tail = Tail::Infinite;
            }
            nodes.push(s.unit(unit));
        }
        // One without audio input, one that hears MIDI too, and one that can sleep.
        s.wire(nodes[1], s.output);
        let keys = s.graph.add_io(s.mt, IoNode::midi_input());
        let midi = Connection::midi(keys, nodes[2]);
        s.graph.connect(s.mt, midi).unwrap();
        for node in [nodes[0], nodes[2], nodes[3]] {
            s.chain(&[node]);
        }
        s.prepare(Precision::Single);
        for _ in 0..5 {
            s.play(&[0.0; BLOCK]);
        }
        let counts = calls.map(|calls| calls.load(Ordering::Relaxed));
        assert_eq!(counts, [5, 5, 5, 1]);
    });
}

#[test]
fn b5_a_node_in_use_elsewhere_is_silent_for_the_block_syrp_choice() {
    setup(|s| {
        let node = s.unit(Unit::new(2.0, 0));
        s.chain(&[node]);
        s.chain(&[]);
        s.prepare(Precision::Single);
        let (mt, host) = (s.mt, &mut s.host);
        let mut render = || {
            let mut data = [1.0f32; 2 * BLOCK];
            let audio = AudioBlockMut::new(&mut data, 2, BLOCK, BLOCK).unwrap();
            host.process_f32(audio, 2, EventIo::none(), &ParamChanges::new(), None)
                .unwrap();
            data[0]
        };
        let busy = s
            .graph
            .with_runtime::<dyn Processor, _>(mt, node, |_| render());
        assert_eq!((busy, render()), (Some(1.0), 3.0));
    });
}

#[test]
fn b5_a_graph_can_be_a_node_of_another() {
    setup(|s| {
        let mut inner = ProcessorGraph::new(s.mt);
        let input = inner.add_io(s.mt, IoNode::audio_input());
        let output = inner.add_io(s.mt, IoNode::audio_output());
        let unit = inner.add(s.mt, Box::new(Unit::new(3.0, 8))).unwrap();
        for ch in 0..2 {
            for (from, to) in [(input, unit), (unit, output)] {
                let wire = Connection::audio(from, ch, to, ch);
                inner.connect(s.mt, wire).unwrap();
            }
        }
        let processor = inner.create_processor(s.mt).unwrap();
        let node = s.graph.add(s.mt, Box::new(processor)).unwrap();
        s.chain(&[node]);
        s.chain(&[]);
        s.prepare(Precision::Single);
        assert_eq!(s.host.latency_samples(), 8);
        assert_eq!(s.play(&sparse(50, &[(20, 1.0)])), sparse(50, &[(28, 4.0)]));
    });
}

#[test]
fn b6_double_precision_renders_and_converts_single_precision_nodes() {
    setup(|s| {
        let mut single = Unit::new(1.0, 5);
        single.double = false;
        let (single, double) = (s.unit(single), s.unit(Unit::new(1.0, 0)));
        // The left channel goes through one, the right through the other.
        for (ch, node) in [(0, single), (1, double)] {
            for (from, to) in [(s.input, node), (node, s.output)] {
                let wire = Connection::audio(from, ch, to, ch);
                s.graph.connect(s.mt, wire).unwrap();
            }
        }
        s.prepare(Precision::Double);
        let third = 1.0f64 / 3.0;
        let mut out = [Vec::new(), Vec::new()];
        for _ in 0..3 {
            let mut data = [third; 2 * BLOCK];
            let audio = AudioBlockMut::new(&mut data, 2, BLOCK, BLOCK).unwrap();
            s.host
                .process_f64(audio, 2, EventIo::none(), &ParamChanges::new(), None)
                .unwrap();
            out[0].extend_from_slice(&data[..BLOCK]);
            out[1].extend_from_slice(&data[BLOCK..]);
        }
        for (out, value) in out.iter().zip([f64::from(third as f32), third]) {
            assert!(out[..5].iter().all(|x| *x == 0.0));
            assert!(out[5..].iter().all(|x| *x == value));
        }
    });
}

#[test]
fn b6_a_bypassed_node_passes_audio_in_time() {
    setup(|s| {
        let node = s.unit(Unit::new(5.0, 64));
        s.chain(&[node]);
        s.chain(&[]);
        s.prepare(Precision::Single);
        s.graph.set_node_bypassed(s.mt, node, true).unwrap();
        assert!(!s.graph.needs_compile());
        assert!(s.graph.node(node).unwrap().is_bypassed());
        assert_eq!(s.host.latency_samples(), 64);
        let input = sparse(200, &[(5, 1.0)]);
        assert_eq!(s.play(&input), sparse(200, &[(69, 2.0)]));
        s.graph.set_node_bypassed(s.mt, node, false).unwrap();
        assert_eq!(s.play(&input), sparse(200, &[(69, 6.0)]));
    });
}
