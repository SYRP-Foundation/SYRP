// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-04 B3 and B4: the plan a graph compiles into.

use proptest::prelude::*;
use syrp_audio_api::{BusLayout, ChannelSet, ProcessConfig};
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx, Tail};
use syrp_processors::{Connection, IoNode, NodeId, ProcessorGraph, RenderPlan};

/// Discrete channels, with a latency and a tail.
struct Node(u32, u32, u32, Tail);

impl Processor for Node {
    fn default_layout(&self) -> BusLayout {
        BusLayout::new()
            .with_input("In", ChannelSet::discrete(self.0))
            .with_output("Out", ChannelSet::discrete(self.1))
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}

    fn latency_samples(&self) -> u32 {
        self.2
    }

    fn tail(&self) -> Tail {
        self.3
    }
}

/// A graph under construction; ids count from 1 in the order nodes are added.
struct Builder<'a, 'b> {
    mt: &'a MessageThread<'b>,
    graph: ProcessorGraph,
}

impl Builder<'_, '_> {
    fn node(&mut self, inputs: u32, outputs: u32, latency: u32) -> NodeId {
        let node = Node(inputs, outputs, latency, Tail::None);
        self.graph.add(self.mt, Box::new(node)).unwrap()
    }

    fn io(&mut self, io: IoNode) -> NodeId {
        self.graph.add_io(self.mt, io)
    }

    /// Joins the first `channels` channels.
    fn audio(&mut self, from: NodeId, to: NodeId, channels: usize) {
        for ch in 0..channels {
            let wire = Connection::audio(from, ch, to, ch);
            self.graph.connect(self.mt, wire).unwrap();
        }
    }

    fn midi(&mut self, from: NodeId, to: NodeId) {
        let wire = Connection::midi(from, to);
        self.graph.connect(self.mt, wire).unwrap();
    }

    fn compile(&mut self) -> std::sync::Arc<RenderPlan> {
        self.graph.compile_now(self.mt).unwrap();
        self.graph.plan().unwrap()
    }
}

fn build<R>(f: impl FnOnce(&mut Builder<'_, '_>) -> R) -> R {
    ManualLoop::new().with_token(|mt| {
        let graph = ProcessorGraph::new(mt);
        f(&mut Builder { mt, graph })
    })
}

/// Set `SYRP_BLESS=1` to write the files again after an intended change.
fn check_golden(name: &str, plan: &RenderPlan) {
    let path = format!(
        "{}/tests/golden/graph/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let actual = plan.describe();
    if std::env::var_os("SYRP_BLESS").is_some() {
        std::fs::write(&path, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap();
    // Git may have changed the line ends on Windows.
    assert!(actual.lines().eq(expected.lines()), "{name}: {actual}");
}

#[test]
fn b3_plans_of_five_topologies_are_pinned() {
    // One stereo effect after another: they all work in the same two slots.
    build(|b| {
        let input = b.io(IoNode::audio_input());
        let (first, second) = (b.node(2, 2, 0), b.node(2, 2, 0));
        let output = b.io(IoNode::audio_output());
        b.audio(input, first, 2);
        b.audio(first, second, 2);
        b.audio(second, output, 2);
        check_golden("chain", &b.compile());
    });
    // Two branches, one of them 64 samples late.
    build(|b| {
        let input = b.io(IoNode::audio_input());
        let (dry, wet) = (b.node(1, 1, 0), b.node(1, 1, 64));
        let output = b.io(IoNode::audio_output());
        b.audio(input, dry, 1);
        b.audio(input, wet, 1);
        b.audio(dry, output, 1);
        b.audio(wet, output, 1);
        check_golden("diamond", &b.compile());
    });
    // Three sources into one channel, with inputs left open.
    build(|b| {
        let sources = [b.node(0, 1, 0), b.node(0, 1, 0), b.node(0, 1, 0)];
        let mixer = b.node(2, 1, 0);
        let output = b.io(IoNode::audio_output());
        for source in sources {
            b.audio(source, mixer, 1);
        }
        b.audio(mixer, output, 1);
        check_golden("sum", &b.compile());
    });
    // MIDI from two places into a synth, and on to the graph's output; one place is late.
    build(|b| {
        let keys = b.io(IoNode::midi_input());
        let arpeggiator = b.node(0, 0, 32);
        let synth = b.node(0, 2, 0);
        let (midi_out, output) = (b.io(IoNode::midi_output()), b.io(IoNode::audio_output()));
        b.midi(keys, arpeggiator);
        b.midi(keys, synth);
        b.midi(arpeggiator, synth);
        b.midi(synth, midi_out);
        b.audio(synth, output, 2);
        check_golden("midi", &b.compile());
    });
    // A node nothing is connected to still runs, and no output means nothing to line up with.
    build(|b| {
        let input = b.io(IoNode::audio_input());
        let (_alone, meter) = (b.node(1, 2, 8), b.node(2, 0, 16));
        b.audio(input, meter, 2);
        check_golden("no_output", &b.compile());
    });
}

#[test]
fn b3_the_plan_does_not_depend_on_the_order_of_edits() {
    let plan = |order: [usize; 5]| {
        build(|b| {
            let nodes = [
                b.node(1, 1, 0),
                b.node(1, 1, 3),
                b.node(1, 1, 0),
                b.node(1, 1, 0),
            ];
            let wires = [(0, 1), (0, 2), (1, 3), (2, 3), (0, 3)];
            for i in order {
                b.audio(nodes[wires[i].0], nodes[wires[i].1], 1);
            }
            b.compile().describe()
        })
    };
    assert_eq!(plan([0, 1, 2, 3, 4]), plan([4, 2, 0, 3, 1]));
}

#[test]
fn b3_edits_call_for_a_compile() {
    build(|b| {
        assert!(b.graph.needs_compile() && b.graph.plan().is_none());
        let (a, c) = (b.node(1, 1, 0), b.node(1, 1, 0));
        b.compile();
        let mt = b.mt;
        let wire = Connection::audio(a, 0, c, 0);
        type Edit<'a> = &'a dyn Fn(&mut ProcessorGraph) -> bool;
        let edits: [Edit<'_>; 4] = [
            &|graph| graph.connect(mt, wire).is_ok(),
            &|graph| graph.disconnect(mt, wire),
            &|graph| graph.set_node_bypassed(mt, a, true).is_err(),
            &|graph| graph.remove(mt, a),
        ];
        for (i, edit) in edits.into_iter().enumerate() {
            // Once with effect, once without; bypass has none on the plan.
            for changes in [i != 2, false] {
                assert_eq!(edit(&mut b.graph), changes, "edit {i}");
                assert_eq!(b.graph.needs_compile(), changes, "edit {i}");
                b.compile();
            }
        }
        b.graph.set_layout(mt, BusLayout::new());
        assert!(b.graph.needs_compile());
        b.compile();
        assert!(!b.graph.needs_compile());
    });
}

#[test]
fn b3_connections_without_a_channel_are_left_out() {
    build(|b| {
        let (input, node) = (b.io(IoNode::audio_input()), b.node(2, 2, 0));
        b.audio(input, node, 2);
        let mono = BusLayout::new().with_input("In", ChannelSet::mono());
        b.graph.set_layout(b.mt, mono);
        let plan = b.compile().describe();
        assert_eq!(plan.matches("copy").count(), 1);
        assert_eq!(plan.matches("clear").count(), 1);
    });
}

#[test]
fn b4_shorter_paths_wait_for_the_longest() {
    build(|b| {
        let input = b.io(IoNode::audio_input());
        let (early, late, last) = (b.node(1, 1, 10), b.node(1, 1, 64), b.node(1, 1, 5));
        let output = b.io(IoNode::audio_output());
        b.audio(input, early, 1);
        b.audio(input, late, 1);
        b.audio(input, last, 1);
        b.audio(early, last, 1);
        b.audio(late, last, 1);
        b.audio(last, output, 1);
        b.audio(early, output, 1);
        let plan = b.compile();
        assert_eq!(plan.latency_samples(), 69);
        assert_eq!(b.graph.latency_samples(), 69);
        let mut delays: Vec<_> = plan
            .describe()
            .lines()
            .filter_map(|line| Some(line.split_once("\"delay\": ")?.1))
            .map(|rest| rest.trim_end_matches(['}', ',']).parse::<u32>().unwrap())
            .filter(|delay| *delay > 0)
            .collect();
        delays.sort_unstable();
        // Input and `early` into `last`, and `early` into the output.
        assert_eq!(delays, [54, 59, 64]);
    });
}

#[test]
fn b4_tails_add_up_along_a_path() {
    build(|b| {
        let input = b.io(IoNode::audio_input());
        let output = b.io(IoNode::audio_output());
        let mut add = |tail| b.graph.add(b.mt, Box::new(Node(1, 1, 0, tail))).unwrap();
        let echo = add(Tail::Samples(100));
        let reverb = add(Tail::Samples(1000));
        let drone = add(Tail::Infinite);
        b.audio(input, echo, 1);
        b.audio(echo, reverb, 1);
        b.audio(reverb, output, 1);
        b.audio(echo, output, 1);
        assert_eq!(b.compile().tail(), Tail::Samples(1100));
        b.audio(drone, output, 1);
        assert_eq!(b.compile().tail(), Tail::Infinite);
    });
}

/// `(from, to, delay)` of a step that moves audio, or the slots a node runs in.
fn numbers(line: &str) -> Vec<usize> {
    let digits = line.split(|c: char| !c.is_ascii_digit());
    digits.filter_map(|n| n.parse().ok()).collect()
}

proptest! {
    /// Follows the plan with the set of nodes heard in each slot, instead of sound, and
    /// compares what every node gets with what its connections say.
    #[test]
    fn b3_slots_hold_what_the_connections_say(
        sizes in prop::collection::vec((0..4u32, 0..4u32), 1..12),
        edges in prop::collection::vec((0..12usize, 0..4usize, 0..12usize, 0..4usize), 0..40),
    ) {
        build(|b| {
            let ids: Vec<_> = sizes.iter().map(|(i, o)| b.node(*i, *o, 0)).collect();
            for (from, from_ch, to, to_ch) in edges {
                if let (Some(from), Some(to)) = (ids.get(from), ids.get(to)) {
                    let _ = b.graph.connect(b.mt, Connection::audio(*from, from_ch, *to, to_ch));
                }
            }
            let plan = b.compile();
            let mut slots = vec![Vec::new(); plan.slot_count()];
            for line in plan.describe().lines() {
                let n = numbers(line);
                if line.contains("clear") {
                    slots[n[0]].clear();
                } else if line.contains("copy") {
                    slots[n[1]] = slots[n[0]].clone();
                } else if line.contains("add") {
                    let more = slots[n[0]].clone();
                    slots[n[1]].extend(more);
                } else if line.contains("run") {
                    let id = NodeId::new(n[0] as u64);
                    let node = b.graph.node(id).unwrap();
                    for ch in 0..node.layout().input_channels() {
                        let mut heard = std::mem::take(&mut slots[n[1] + ch]);
                        heard.sort_unstable();
                        let wires = b.graph.connections();
                        let wires = wires.iter().filter(|c| {
                            (c.to().node(), c.to().channel()) == (id, Some(ch))
                        });
                        let expected: Vec<_> =
                            wires.map(|c| (c.from().node(), c.from().channel().unwrap())).collect();
                        assert_eq!(heard, expected);
                    }
                    for ch in 0..node.layout().output_channels() {
                        slots[n[1] + ch] = vec![(id, ch)];
                    }
                }
            }
        });
    }
}
