// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-04 B1: editing the graph's nodes and connections.

use proptest::prelude::*;
use syrp_audio_api::{BusLayout, ChannelSet, LayoutResponse, ProcessConfig};
use syrp_error::Diagnostic;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{
    ParamLayout, ParamRange, ParamSpec, Params, PluginError, PrepareCtx, ProcessIo, Processor,
    RtCtx,
};
use syrp_processors::{
    Connection, GraphError, NodeChannel, NodeId, ProcessorGraph, ProcessorRuntime,
};

/// Stereo in and out, with one parameter registered as many times as asked.
struct Plugin {
    params: usize,
}

impl Processor for Plugin {
    fn register_params(&mut self, layout: &mut ParamLayout) -> Result<(), PluginError> {
        for _ in 0..self.params {
            let range = ParamRange::new(0.0, 1.0);
            layout.register(ParamSpec::new("gain", "Gain", range).with_default(0.5))?;
        }
        Ok(())
    }

    fn default_layout(&self) -> BusLayout {
        BusLayout::new()
            .with_input("In", ChannelSet::stereo())
            .with_output("Out", ChannelSet::stereo())
            .with_output("Aux", ChannelSet::mono())
    }

    /// Mono, or the default.
    fn supports_layout(&self, layout: &BusLayout) -> LayoutResponse {
        if layout.input_channels() == 1 || *layout == self.default_layout() {
            return LayoutResponse::Accepted;
        }
        LayoutResponse::Rejected
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}

    fn latency_samples(&self) -> u32 {
        32
    }
}

fn plugin() -> Box<dyn Processor> {
    Box::new(Plugin { params: 1 })
}

/// Runs `test` with a graph of `N` nodes that are not connected.
fn with_nodes<const N: usize>(test: impl FnOnce(&MessageThread<'_>, ProcessorGraph, [NodeId; N])) {
    ManualLoop::new().with_token(|mt| {
        let mut graph = ProcessorGraph::new(mt);
        let nodes = [(); N].map(|()| graph.add(mt, plugin()).unwrap());
        test(mt, graph, nodes);
    });
}

#[test]
fn b1_nodes_report_their_processor() {
    with_nodes(|mt, mut graph, [a]| {
        let mut runtime = ProcessorRuntime::new(Plugin { params: 1 }).unwrap();
        runtime.set_name("Lead");
        let b = graph.add_runtime(mt, runtime);

        let nodes = graph.nodes();
        assert_eq!([nodes[0].id(), nodes[1].id()], [a, b]);
        let lead = graph.node(b).unwrap();
        assert_eq!((lead.name(), lead.latency_samples()), ("Lead", 32));
        assert_eq!(lead.layout().output_channels(), 3);

        // The parameters are the processor's own, not a copy.
        let params = lead.params().unwrap();
        let gain = params.index_of("gain").unwrap();
        params.set(gain, 0.75);
        assert_eq!(graph.node(b).unwrap().params().unwrap().get(gain), 0.75);
        assert_eq!(graph.node(a).unwrap().params().unwrap().get(gain), 0.5);
    });
}

#[test]
fn b1_a_processor_that_cannot_register_is_not_added() {
    with_nodes(|mt, mut graph, []| {
        let broken = Box::new(Plugin { params: 2 });
        let error = graph.add(mt, broken).unwrap_err();
        assert_eq!(error.code(), PluginError::DuplicateParamId.code());
        assert!(graph.nodes().is_empty());
    });
}

#[test]
fn b1_node_ids_are_never_reused() {
    with_nodes(|mt, mut graph, [a, b]| {
        assert!(graph.remove(mt, b));
        assert!(!graph.remove(mt, b));
        assert!(graph.node(b).is_none());
        let error = graph.add_with_id(mt, b, plugin()).unwrap_err();
        assert_eq!(error, GraphError::NodeIdInUse(b));
        assert_eq!(error.code().as_str(), "SYRP-PROCESSOR-0105");
        let c = graph.add(mt, plugin()).unwrap();
        assert!(c != a && c != b);

        // The highest id does not stop the graph from finding free ones.
        let last = NodeId::new(u64::MAX);
        graph.add_with_id(mt, last, plugin()).unwrap();
        let d = graph.add(mt, plugin()).unwrap();
        let ids: Vec<_> = graph.nodes().iter().map(|n| n.id()).collect();
        assert_eq!(ids, [a, c, d, last]);
        assert_ne!(d, b);
    });
}

#[test]
fn b1_connections_are_listed_in_a_stable_order() {
    with_nodes(|mt, mut graph, [a, b, c]| {
        let sorted = [
            Connection::midi(a, b),
            Connection::audio(a, 0, b, 0),
            Connection::audio(a, 0, c, 1),
            Connection::audio(a, 2, b, 0),
            Connection::midi(b, c),
        ];
        for i in [3, 0, 4, 2, 1] {
            graph.connect(mt, sorted[i]).unwrap();
        }
        assert_eq!(graph.connections(), sorted);
        assert!(graph.is_connected(sorted[2]));

        assert!(graph.disconnect(mt, sorted[2]));
        assert!(!graph.disconnect(mt, sorted[2]));
        assert!(!graph.is_connected(sorted[2]));
        assert_eq!(graph.disconnect_node(mt, c), 1);
        assert_eq!(graph.connections().len(), 3);
        assert!(graph.remove(mt, b));
        assert_eq!(graph.connections(), []);
    });
}

#[test]
fn b1_bad_connections_are_refused_and_change_nothing() {
    with_nodes(|mt, mut graph, [a, b, c]| {
        graph.connect(mt, Connection::audio(a, 0, b, 0)).unwrap();
        graph.connect(mt, Connection::midi(b, c)).unwrap();
        let before = graph.connections();
        let gone = NodeId::new(99);
        let mixed = Connection::new(NodeChannel::midi(a), NodeChannel::audio(b, 0));
        let (audio, midi) = (Connection::audio, Connection::midi);
        let cases = [
            (audio(gone, 0, b, 0), GraphError::NodeNotFound(gone), "0100"),
            (midi(a, gone), GraphError::NodeNotFound(gone), "0100"),
            (
                audio(a, 3, b, 0),
                GraphError::ChannelNotFound(NodeChannel::audio(a, 3)),
                "0101",
            ),
            (
                audio(a, 2, b, 2),
                GraphError::ChannelNotFound(NodeChannel::audio(b, 2)),
                "0101",
            ),
            (mixed, GraphError::AudioToMidi(mixed), "0102"),
            (
                before[0],
                GraphError::DuplicateConnection(before[0]),
                "0103",
            ),
            (
                audio(c, 0, a, 0),
                GraphError::Cycle(audio(c, 0, a, 0)),
                "0104",
            ),
            (midi(a, a), GraphError::Cycle(midi(a, a)), "0104"),
        ];
        for (connection, error, code) in cases {
            assert_eq!(graph.can_connect(connection), Err(error));
            assert_eq!(graph.connect(mt, connection), Err(error));
            assert_eq!(error.code().as_str(), format!("SYRP-PROCESSOR-{code}"));
            assert_eq!(graph.connections(), before);
        }
        assert_eq!(graph.can_connect(audio(a, 1, b, 1)), Ok(()));
        assert_eq!(graph.connections(), before);
    });
}

#[test]
fn b1_with_runtime_reaches_the_processor() {
    with_nodes(|mt, mut graph, [a]| {
        let only_mono = BusLayout::new().with_input("In", ChannelSet::mono());
        let layout = graph.with_runtime::<dyn Processor, _>(mt, a, |runtime| {
            runtime.set_name("Renamed");
            runtime.set_bypassed(true);
            runtime.set_layout(&only_mono).unwrap()
        });
        let node = graph.node(a).unwrap();
        assert_eq!(Some(node.layout()), layout.as_ref());
        assert_eq!((node.name(), node.is_bypassed()), ("Renamed", true));

        // Neither a wrong type nor a missing node runs the closure.
        for id in [a, NodeId::new(99)] {
            let ran = graph.with_runtime::<Plugin, _>(mt, id, |_| unreachable!());
            assert_eq!(ran, None::<()>);
        }
    });
}

proptest! {
    /// Against the definition: a cycle is a path from the target back to the source.
    #[test]
    fn b1_connect_refuses_exactly_the_cycles(edges in prop::collection::vec((0..6usize, 0..6usize), 0..40)) {
        with_nodes(|mt, mut graph, ids: [NodeId; 6]| {
            let mut reaches = [[false; 6]; 6];
            (0..6).for_each(|i| reaches[i][i] = true);
            for (from, to) in edges {
                let wire = Connection::midi(ids[from], ids[to]);
                let known = graph.is_connected(wire);
                let result = graph.connect(mt, wire);
                if known {
                    assert_eq!(result, Err(GraphError::DuplicateConnection(wire)));
                } else if reaches[to][from] {
                    assert_eq!(result, Err(GraphError::Cycle(wire)));
                } else {
                    assert_eq!(result, Ok(()));
                    for a in 0..6 {
                        for b in 0..6 {
                            reaches[a][b] |= reaches[a][from] && reaches[to][b];
                        }
                    }
                }
            }
        });
    }
}
