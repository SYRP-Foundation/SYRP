// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-04 B2: the graph's own inputs and outputs, and its layout as a processor.

use syrp_audio_api::{
    AudioBlockMut, BusLayout, ChannelSet, LayoutResponse, Precision, ProcessConfig,
};
use syrp_error::Diagnostic;
use syrp_loop_api::ManualLoop;
use syrp_plugin_api::{ParamChanges, Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx};
use syrp_processors::{
    Connection, EventIo, GraphError, IoKind, IoNode, NodeChannel, NodeId, ProcessorGraph,
    ProcessorRuntime,
};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

/// As many channels out as in, up to stereo.
struct Plugin;

impl Processor for Plugin {
    fn supports_layout(&self, layout: &BusLayout) -> LayoutResponse {
        let channels = layout.input_channels();
        if channels <= 2 && channels == layout.output_channels() {
            LayoutResponse::Accepted
        } else {
            LayoutResponse::Rejected
        }
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
}

fn buses(input: ChannelSet, output: ChannelSet) -> BusLayout {
    BusLayout::new()
        .with_input("In", input)
        .with_output("Out", output)
}

#[test]
fn b2_io_nodes_follow_the_graphs_layout() {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let input = graph.add_io(mt, IoNode::audio_input());
        let output = graph.add_io(mt, IoNode::audio_output());
        let channels = |graph: &ProcessorGraph, id: NodeId| {
            let node = graph.node(id).unwrap();
            (
                node.layout().input_channels(),
                node.layout().output_channels(),
            )
        };
        assert_eq!(channels(&graph, input), (0, 2));
        assert_eq!(channels(&graph, output), (2, 0));

        let wires = [0, 1].map(|ch| Connection::audio(input, ch, output, ch));
        for wire in wires {
            graph.connect(mt, wire).unwrap();
        }
        graph.set_layout(mt, buses(ChannelSet::mono(), ChannelSet::surround_5_1()));
        assert_eq!(channels(&graph, input), (0, 1));
        assert_eq!(channels(&graph, output), (6, 0));

        // The wire from the lost channel stays until it is asked to go.
        assert_eq!(graph.connections(), wires);
        assert_eq!(graph.remove_illegal_connections(mt), 1);
        assert_eq!(graph.connections(), [wires[0]]);
        assert_eq!(graph.remove_illegal_connections(mt), 0);
    });
}

#[test]
fn b2_io_nodes_have_only_their_own_side() {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let plugin = graph.add(mt, Box::new(Plugin)).unwrap();
        for (io, kind, is_input, is_midi) in [
            (IoNode::audio_input(), IoKind::AudioInput, true, false),
            (IoNode::audio_output(), IoKind::AudioOutput, false, false),
            (IoNode::midi_input(), IoKind::MidiInput, true, true),
            (IoNode::midi_output(), IoKind::MidiOutput, false, true),
        ] {
            let id = graph.add_io(mt, io);
            let node = graph.node(id).unwrap();
            assert_eq!((node.io(), io.kind()), (Some(io), kind));
            assert!(node.params().is_none() && !node.is_bypassed());
            let mut allowed = Vec::new();
            for midi in [false, true] {
                let end = |id| {
                    if midi {
                        NodeChannel::midi(id)
                    } else {
                        NodeChannel::audio(id, 0)
                    }
                };
                for (from, to) in [(id, plugin), (plugin, id)] {
                    if graph
                        .can_connect(Connection::new(end(from), end(to)))
                        .is_ok()
                    {
                        allowed.push((from == id, midi));
                    }
                }
            }
            assert_eq!(allowed, [(is_input, is_midi)], "{kind:?}");
            let bypass = graph.set_node_bypassed(mt, id, true);
            assert_eq!(bypass, Err(GraphError::NodeNotFound(id)));
        }
    });
}

#[test]
fn b2_layouts_with_at_most_the_graphs_channels_are_accepted_syrp_choice() {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let wide = buses(ChannelSet::stereo(), ChannelSet::quadraphonic());
        graph.set_layout(mt, wide.clone());
        let mut runtime = ProcessorRuntime::new(graph.create_processor(mt).unwrap()).unwrap();
        assert_eq!(runtime.layout(), &wide);

        for (input, output) in [
            (ChannelSet::mono(), ChannelSet::stereo()),
            (ChannelSet::disabled(), ChannelSet::quadraphonic()),
            // Totals count, not the shape of the buses.
            (ChannelSet::discrete(2), ChannelSet::discrete(3)),
        ] {
            let smaller = buses(input, output);
            assert_eq!(runtime.set_layout(&smaller).unwrap(), smaller);
        }
        // Too many channels: the graph proposes what it has.
        let wider = buses(ChannelSet::lcr(), ChannelSet::stereo());
        assert_eq!(runtime.set_layout(&wider).unwrap(), wide);
        // The graph's own layout is not changed by its host's.
        assert_eq!(graph.layout(), wide);
    });
}

#[test]
fn b2_a_graph_without_output_node_is_silent() {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        graph.add_io(mt, IoNode::audio_input());
        let mut runtime = ProcessorRuntime::new(graph.create_processor(mt).unwrap()).unwrap();
        let config = ProcessConfig::new(48_000.0, 16).unwrap();
        let none = ParamChanges::new();

        runtime.prepare(&config).unwrap();
        let mut data = [1.0f32; 32];
        let audio = AudioBlockMut::new(&mut data, 2, 16, 16).unwrap();
        let events = EventIo::none();
        runtime.process_f32(audio, 2, events, &none, None).unwrap();
        assert_eq!(data, [0.0; 32]);

        runtime
            .prepare(&config.with_precision(Precision::Double))
            .unwrap();
        let mut data = [1.0f64; 32];
        let audio = AudioBlockMut::new(&mut data, 2, 16, 16).unwrap();
        let events = EventIo::none();
        runtime.process_f64(audio, 2, events, &none, None).unwrap();
        assert_eq!(data, [0.0; 32]);
    });
}

#[test]
fn b2_a_graph_has_one_processor_at_a_time() {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let first = graph.create_processor(mt).unwrap();
        let error = graph.create_processor(mt).unwrap_err();
        assert_eq!(error, GraphError::ProcessorExists);
        assert_eq!(error.code().as_str(), "SYRP-PROCESSOR-0106");
        // It can be dropped anywhere, and outlives the graph.
        std::thread::spawn(move || drop(first)).join().unwrap();
        let second = graph.create_processor(mt).unwrap();
        drop(graph);
        assert_eq!(second.default_layout().input_channels(), 2);
    });
}

#[test]
fn b2_node_layouts_change_through_the_runtime() {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let plugin = graph.add(mt, Box::new(Plugin)).unwrap();
        let input = graph.add_io(mt, IoNode::audio_input());
        for ch in 0..2 {
            let wire = Connection::audio(input, ch, plugin, ch);
            graph.connect(mt, wire).unwrap();
        }
        let mono = buses(ChannelSet::mono(), ChannelSet::mono());
        let agreed = graph.with_runtime::<dyn Processor, _>(mt, plugin, |runtime| {
            runtime.set_layout(&mono).unwrap()
        });
        assert_eq!(agreed, Some(mono.clone()));
        assert_eq!(graph.node(plugin).unwrap().layout(), &mono);
        assert_eq!(graph.remove_illegal_connections(mt), 1);

        // Neither a wrong type nor an I/O node nor a missing one runs the closure.
        for id in [plugin, input, NodeId::new(99)] {
            let ran = graph.with_runtime::<Plugin, _>(mt, id, |_| unreachable!());
            assert_eq!(ran, None::<()>);
        }
        graph.set_node_bypassed(mt, plugin, true).unwrap();
        assert!(graph.node(plugin).unwrap().is_bypassed());
    });
}
