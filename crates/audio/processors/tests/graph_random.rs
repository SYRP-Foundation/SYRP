// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-04 B7 and B8: what listeners hear, random edits, and random graphs against a
//! reference that renders one node after the other over the whole signal.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use proptest::prelude::*;
use syrp_audio_api::{AudioBlockMut, Precision, ProcessConfig};
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{ParamChanges, Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx};
use syrp_processors::{
    Connection, EventIo, GraphEvent, GraphListener, IoNode, NodeId, ProcessorGraph,
    ProcessorRuntime,
};

/// Multiplies the two channels by `gain` and delays them by its latency.
#[derive(Debug, Clone)]
struct Unit {
    gain: f64,
    latency: usize,
    lines: [VecDeque<f64>; 2],
}

impl Unit {
    fn new(gain: f64, latency: usize) -> Self {
        let line = VecDeque::from(vec![0.0; latency]);
        Self {
            gain,
            latency,
            lines: [line.clone(), line],
        }
    }

    fn next(&mut self, channel: usize, sample: f64) -> f64 {
        let line = &mut self.lines[channel];
        line.push_back(sample);
        line.pop_front().unwrap_or_default() * self.gain
    }
}

impl Processor for Unit {
    fn supports_double_precision(&self) -> bool {
        true
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        self.lines.iter_mut().for_each(|line| line.reserve(1));
        Ok(())
    }

    fn latency_samples(&self) -> u32 {
        self.latency as u32
    }

    fn process(&mut self, io: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {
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
    }
}

/// Writes down what it hears.
struct Log(Rc<RefCell<Vec<GraphEvent>>>);

impl GraphListener for Log {
    fn graph_changed(&mut self, _: &MessageThread<'_>, event: &GraphEvent) {
        self.0.borrow_mut().push(*event);
    }
}

#[test]
fn b7_listeners_hear_edits_and_compiles_in_order() {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let log = Rc::new(RefCell::new(Vec::new()));
        let early = graph.add_io(mt, IoNode::audio_input());
        let listener = graph.add_listener(mt, Log(Rc::clone(&log)));
        let heard = |graph: &mut ProcessorGraph| {
            graph.dispatch_changes(mt);
            log.take()
        };

        let node = graph.add(mt, Box::new(Unit::new(1.0, 12))).unwrap();
        let output = graph.add_io(mt, IoNode::audio_output());
        let wires = [
            Connection::audio(early, 0, node, 0),
            Connection::audio(node, 0, output, 0),
        ];
        for wire in wires {
            graph.connect(mt, wire).unwrap();
        }
        assert!(graph.connect(mt, wires[0]).is_err());
        assert!(log.borrow().is_empty());
        assert_eq!(
            heard(&mut graph),
            [
                GraphEvent::NodeAdded(node),
                GraphEvent::NodeAdded(output),
                GraphEvent::Connected(wires[0]),
                GraphEvent::Connected(wires[1]),
            ]
        );

        graph.compile_async(mt).wait(None).unwrap().unwrap();
        let compiled = [GraphEvent::PlanCompiled, GraphEvent::LatencyChanged(12)];
        assert_eq!(heard(&mut graph), compiled);
        graph.compile_now(mt).unwrap();
        assert_eq!(heard(&mut graph), []);

        graph.remove(mt, node);
        assert_eq!(
            heard(&mut graph),
            [
                GraphEvent::Disconnected(wires[0]),
                GraphEvent::Disconnected(wires[1]),
                GraphEvent::NodeRemoved(node),
            ]
        );
        assert!(graph.remove_listener(mt, listener));
        assert!(!graph.remove_listener(mt, listener));
        graph.remove(mt, output);
        assert_eq!(heard(&mut graph), []);
    });
}

/// An edit; numbers pick a node or connection by its place, wrapped around.
#[derive(Debug, Clone)]
enum Edit {
    Add(usize),
    AddIo(IoNode),
    Remove(usize),
    Connect(usize, Option<usize>, usize, Option<usize>),
    Disconnect(usize),
    DisconnectNode(usize),
}

fn any_edit() -> impl Strategy<Value = Edit> {
    // `None` is MIDI. Channel 2 does not exist.
    let channel = || prop_oneof![1 => Just(None), 6 => (0usize..3).prop_map(Some)];
    let io = prop::sample::select(vec![
        IoNode::audio_input(),
        IoNode::audio_output(),
        IoNode::midi_input(),
        IoNode::midi_output(),
    ]);
    prop_oneof![
        3 => (0usize..50).prop_map(Edit::Add),
        2 => io.prop_map(Edit::AddIo),
        1 => (0usize..99).prop_map(Edit::Remove),
        12 => (0usize..99, channel(), 0usize..99, channel())
            .prop_map(|(from, a, to, b)| Edit::Connect(from, a, to, b)),
        1 => (0usize..99).prop_map(Edit::Disconnect),
        1 => (0usize..99).prop_map(Edit::DisconnectNode),
    ]
}

fn apply(mt: &MessageThread<'_>, graph: &mut ProcessorGraph, edit: &Edit) {
    let nodes = graph.nodes();
    let node = |i: usize| nodes.get(i % nodes.len().max(1)).map(|node| node.id());
    match *edit {
        Edit::Add(latency) => {
            graph.add(mt, Box::new(Unit::new(1.0, latency))).unwrap();
        }
        Edit::AddIo(io) => {
            graph.add_io(mt, io);
        }
        Edit::Remove(i) => {
            if let Some(id) = node(i) {
                assert!(graph.remove(mt, id));
            }
        }
        Edit::Connect(from, a, to, b) => {
            if let (Some(from), Some(to)) = (node(from), node(to)) {
                let wire = match (a, b) {
                    (Some(a), Some(b)) => Connection::audio(from, a, to, b),
                    _ => Connection::midi(from, to),
                };
                let allowed = graph.can_connect(wire);
                assert_eq!(graph.connect(mt, wire), allowed);
            }
        }
        Edit::Disconnect(i) => {
            let wires = graph.connections();
            if let Some(wire) = wires.get(i % wires.len().max(1)) {
                assert!(graph.disconnect(mt, *wire));
            }
        }
        Edit::DisconnectNode(i) => {
            if let Some(id) = node(i) {
                graph.disconnect_node(mt, id);
            }
        }
    }
}

/// Takes away nodes nothing leads to until there are none; what is left is on a cycle.
fn has_cycle(graph: &ProcessorGraph) -> bool {
    let mut nodes: Vec<_> = graph.nodes().iter().map(|node| node.id()).collect();
    let mut wires = graph.connections();
    loop {
        let fed: Vec<_> = wires.iter().map(|wire| wire.to().node()).collect();
        let before = nodes.len();
        nodes.retain(|node| fed.contains(node));
        wires.retain(|wire| nodes.contains(&wire.from().node()));
        if nodes.len() == before {
            return !nodes.is_empty();
        }
    }
}

proptest! {
    #[test]
    fn b8_edits_never_leave_a_cycle_and_always_compile(
        edits in prop::collection::vec(any_edit(), 1..60),
        compile_every in 1usize..10,
    ) {
        ManualLoop::new().with_token(|mt| {
            let mut graph = ProcessorGraph::new(mt);
            let processor = graph.create_processor(mt).unwrap();
            let mut host = ProcessorRuntime::new(processor).unwrap();
            host.prepare(&ProcessConfig::new(48_000.0, 16).unwrap()).unwrap();
            for (i, edit) in edits.iter().enumerate() {
                apply(mt, &mut graph, edit);
                assert!(!has_cycle(&graph), "after {edit:?}");
                if i % compile_every == 0 {
                    assert_eq!(graph.compile_now(mt), Ok(()));
                    assert!(!graph.needs_compile());
                    // The nodes of a plan can go while it plays.
                    render::<f32>(&mut host, &[1.0; 20], &[16, 4]);
                }
            }
        });
    }
}

/// Nodes between the input (0) and the output (the last one), and connections from earlier to
/// later ones as (from, channel, to, channel).
#[derive(Debug, Clone)]
struct RandomGraph {
    units: Vec<(f64, usize)>,
    wires: Vec<(usize, usize, usize, usize)>,
    /// In which order the nodes are added, so that ids do not follow the signal.
    order: Vec<usize>,
}

fn any_graph() -> impl Strategy<Value = RandomGraph> {
    let unit = (-1.0f64..1.0, prop_oneof![Just(0usize), 1usize..100]);
    prop::collection::vec(unit, 1..12).prop_flat_map(|units| {
        let last = units.len() + 1;
        let wire = (0..last)
            .prop_flat_map(move |from| (Just(from), 0usize..2, from + 1..=last, 0usize..2));
        let wires = prop::collection::btree_set(wire, 0..40);
        let order = Just((0..=last).collect::<Vec<_>>()).prop_shuffle();
        (Just(units), wires, order).prop_map(|(units, wires, order)| RandomGraph {
            units,
            wires: wires.into_iter().collect(),
            order,
        })
    })
}

impl RandomGraph {
    fn build(&self, mt: &MessageThread<'_>, graph: &mut ProcessorGraph) {
        let mut ids: BTreeMap<usize, NodeId> = BTreeMap::new();
        for &node in &self.order {
            let id = match node.checked_sub(1).map(|i| self.units.get(i)) {
                None => graph.add_io(mt, IoNode::audio_input()),
                Some(None) => graph.add_io(mt, IoNode::audio_output()),
                Some(Some(&(gain, latency))) => {
                    graph.add(mt, Box::new(Unit::new(gain, latency))).unwrap()
                }
            };
            ids.insert(node, id);
        }
        for &(from, a, to, b) in &self.wires {
            let wire = Connection::audio(ids[&from], a, ids[&to], b);
            graph.connect(mt, wire).unwrap();
        }
    }

    /// The output and latency by the definition: each node as a whole signal, its inputs
    /// shifted to the latest of them.
    fn reference(&self, input: &[f64]) -> (Vec<f64>, usize) {
        let last = self.units.len() + 1;
        let shift = |signal: &[f64], by: usize| -> Vec<f64> {
            let len = signal.len();
            std::iter::repeat_n(0.0, by)
                .chain(signal.iter().copied())
                .take(len)
                .collect()
        };
        // What leaves each node, and when.
        let mut left: Vec<([Vec<f64>; 2], usize)> =
            vec![([input.to_vec(), input.iter().map(|x| -x).collect()], 0)];
        for node in 1..=last {
            let wires = || self.wires.iter().filter(|wire| wire.2 == node);
            let due = wires().map(|wire| left[wire.0].1).max().unwrap_or(0);
            let mut sums = [vec![0.0; input.len()], vec![0.0; input.len()]];
            for &(from, a, _, b) in wires() {
                let (signal, at) = &left[from];
                let signal = shift(&signal[a], due - at);
                sums[b]
                    .iter_mut()
                    .zip(signal)
                    .for_each(|(sum, x)| *sum += x);
            }
            let (gain, latency) = self.units.get(node - 1).copied().unwrap_or((1.0, 0));
            let out = sums.map(|sum| shift(&sum, latency).iter().map(|x| x * gain).collect());
            left.push((out, due + latency));
        }
        let ([mut out, right], latency) = left.swap_remove(last);
        out.extend(right);
        (out, latency)
    }
}

trait Sample: Copy + Into<f64> {
    const PRECISION: Precision;
    fn cast(x: f64) -> Self;
    fn process<P: Processor>(host: &mut ProcessorRuntime<P>, data: &mut [Self], frames: usize);
}

impl Sample for f32 {
    const PRECISION: Precision = Precision::Single;

    fn cast(x: f64) -> f32 {
        x as f32
    }

    fn process<P: Processor>(host: &mut ProcessorRuntime<P>, data: &mut [f32], frames: usize) {
        let audio = AudioBlockMut::new(data, 2, frames, frames).unwrap();
        host.process_f32(audio, 2, EventIo::none(), &ParamChanges::new(), None)
            .unwrap();
    }
}

impl Sample for f64 {
    const PRECISION: Precision = Precision::Double;

    fn cast(x: f64) -> f64 {
        x
    }

    fn process<P: Processor>(host: &mut ProcessorRuntime<P>, data: &mut [f64], frames: usize) {
        let audio = AudioBlockMut::new(data, 2, frames, frames).unwrap();
        host.process_f64(audio, 2, EventIo::none(), &ParamChanges::new(), None)
            .unwrap();
    }
}

/// Renders `input` on the left and negated on the right, in blocks of the lengths given over
/// and over. Returns the left output followed by the right one.
fn render<S: Sample>(
    host: &mut ProcessorRuntime<impl Processor>,
    input: &[f64],
    blocks: &[usize],
) -> Vec<f64> {
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let (mut rest, mut lengths) = (input, blocks.iter().cycle());
    while !rest.is_empty() {
        let (block, more) = rest.split_at((*lengths.next().unwrap()).min(rest.len()));
        rest = more;
        let both = block.iter().copied().chain(block.iter().map(|x| -x));
        let mut data: Vec<S> = both.map(S::cast).collect();
        S::process(host, &mut data, block.len());
        let (l, r) = data.split_at(block.len());
        left.extend(l.iter().map(|x| (*x).into()));
        right.extend(r.iter().map(|x| (*x).into()));
    }
    left.extend(right);
    left
}

fn check<S: Sample>(random: &RandomGraph, input: &[f64], blocks: &[usize]) {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        random.build(mt, &mut graph);
        let processor = graph.create_processor(mt).unwrap();
        let mut host = ProcessorRuntime::new(processor).unwrap();
        let config = ProcessConfig::new(48_000.0, 64).unwrap();
        host.prepare(&config.with_precision(S::PRECISION)).unwrap();
        let (expected, latency) = random.reference(input);
        assert_eq!(host.latency_samples() as usize, latency);
        let actual = render::<S>(&mut host, input, blocks);
        // Many paths add up to more than 1, and rounding errors grow with them.
        let peak = expected.iter().fold(1.0f64, |peak, x| peak.max(x.abs()));
        for (at, (a, b)) in actual.iter().zip(&expected).enumerate() {
            assert!(
                (a - b).abs() <= 1e-6 * peak,
                "sample {at}: {a} instead of {b}"
            );
        }
    });
}

proptest! {
    #[test]
    fn b8_random_graphs_sound_like_the_reference(
        random in any_graph(),
        input in prop::collection::vec(-1.0f64..1.0, 1..600),
        blocks in prop::collection::vec(1usize..=64, 1..5),
    ) {
        check::<f32>(&random, &input, &blocks);
        check::<f64>(&random, &input, &blocks);
    }
}
