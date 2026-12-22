// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-04 B7: saving and loading a graph, and its listeners.

use std::path::Path;

use proptest::prelude::*;
use syrp_audio_api::{BusLayout, ChannelSet, LayoutResponse, ProcessConfig};
use syrp_error::Diagnostic;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{
    ParamIndex, ParamLayout, ParamRange, ParamSpec, Params, PluginError, PluginState, PrepareCtx,
    ProcessIo, Processor, RtCtx,
};
use syrp_processors::{
    Connection, GraphError, IoNode, NewNode, NodeId, ProcessorError, ProcessorGraph,
    ProcessorRuntime,
};

/// Has a parameter, a latency that is state of its own, and any layout.
struct Unit(u8);

impl Processor for Unit {
    fn supports_layout(&self, _: &BusLayout) -> LayoutResponse {
        LayoutResponse::Accepted
    }

    fn register_params(&mut self, params: &mut ParamLayout) -> Result<(), PluginError> {
        let range = ParamRange::new(0.0, 2.0);
        params.register(ParamSpec::new("gain", "Gain", range).with_default(1.0))?;
        Ok(())
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn latency_samples(&self) -> u32 {
        self.0.into()
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
}

impl PluginState for Unit {
    fn state_version(&self) -> u32 {
        1
    }

    fn save_state(&self, out: &mut Vec<u8>) -> Result<(), PluginError> {
        out.push(self.0);
        Ok(())
    }

    /// 99 stands for state it does not understand.
    fn load_state(&mut self, _: u32, data: &[u8]) -> Result<(), PluginError> {
        match data {
            [99] | [] => Err(PluginError::StateMalformed),
            [latency, ..] => {
                self.0 = *latency;
                Ok(())
            }
        }
    }
}

fn unit(latency: u8) -> ProcessorRuntime<Unit> {
    ProcessorRuntime::with_state(Unit(latency)).unwrap()
}

/// Knows "unit", and fails for "broken".
fn factory(key: &str) -> Result<Option<NewNode>, ProcessorError> {
    match key {
        "unit" => Ok(Some(unit(0).into())),
        "broken" => Err(ProcessorError::Plugin(PluginError::InvalidParamSpec)),
        _ => Ok(None),
    }
}

fn new_graph(mt: &MessageThread<'_>) -> ProcessorGraph {
    let mut graph = ProcessorGraph::new(mt);
    graph.set_factory(mt, factory);
    graph
}

/// Input 1, two units 2 and 3 in a row, output 4, MIDI input 5 into unit 3.
fn sample(mt: &MessageThread<'_>) -> ProcessorGraph {
    let mut graph = new_graph(mt);
    let input = graph.add_io(mt, IoNode::audio_input());
    let first = graph.add_runtime(mt, unit(7));
    let second = graph.add_from_factory(mt, "unit").unwrap();
    let output = graph.add_io(mt, IoNode::audio_output());
    let keys = graph.add_io(mt, IoNode::midi_input());
    graph.set_node_key(mt, first, "unit").unwrap();
    graph.set_node_position(mt, first, (0.25, -1.5)).unwrap();
    graph.set_node_position(mt, output, (1.0, 0.0)).unwrap();
    graph.set_node_bypassed(mt, second, true).unwrap();
    let node = graph.node(first).unwrap();
    node.params().unwrap().set(ParamIndex::new(0), 1.5);
    let mono = BusLayout::new()
        .with_input("In", ChannelSet::mono())
        .with_output("Out", ChannelSet::discrete(3));
    graph
        .with_runtime::<Unit, _>(mt, first, |unit| unit.set_layout(&mono))
        .unwrap()
        .unwrap();
    for wire in [
        Connection::audio(input, 0, first, 0),
        Connection::audio(first, 2, second, 1),
        Connection::audio(second, 1, output, 0),
        Connection::midi(keys, second),
    ] {
        graph.connect(mt, wire).unwrap();
    }
    graph
}

fn with_graph(test: impl FnOnce(&MessageThread<'_>, ProcessorGraph)) {
    ManualLoop::new().with_token(|mt| test(mt, sample(mt)));
}

#[test]
fn b7_a_saved_graph_is_pinned() {
    with_graph(|_, graph| {
        let blob = graph.save().unwrap();
        let rows = blob.chunks(16);
        let rows = rows.map(|row| row.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>());
        let text: Vec<_> = rows.map(|row| row.join(" ")).collect();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/graph/state.hex");
        if std::env::var_os("SYRP_BLESS").is_some() {
            std::fs::write(&path, text.join("\n") + "\n").unwrap();
        }
        let golden = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, golden.lines().collect::<Vec<_>>());
    });
}

#[test]
fn b7_loading_brings_everything_back() {
    with_graph(|mt, mut graph| {
        let blob = graph.save().unwrap();
        let mut other = new_graph(mt);
        // Its id is one of those in the saved graph, which replaces it.
        other.add_runtime(mt, unit(0));
        other.load(mt, &blob).unwrap();
        assert!(other.needs_compile());

        assert_eq!(other.connections(), graph.connections());
        assert_eq!(other.nodes().len(), 5);
        for (new, old) in other.nodes().iter().zip(graph.nodes()) {
            assert_eq!((new.id(), new.io()), (old.id(), old.io()));
            assert_eq!((new.key(), new.position()), (old.key(), old.position()));
            assert_eq!(new.layout(), old.layout());
            assert_eq!(new.is_bypassed(), old.is_bypassed());
            assert_eq!(new.latency_samples(), old.latency_samples());
        }
        let first = other.node(NodeId::new(2)).unwrap();
        assert_eq!(first.params().unwrap().get(ParamIndex::new(0)), 1.5);
        assert_eq!(other.save().unwrap(), blob);

        // New nodes get ids of their own, and the loaded ones are watched like any other.
        assert_eq!(other.add_io(mt, IoNode::midi_output()), NodeId::new(6));
        assert!(other.notifier(NodeId::new(2)).is_some());
        for graph in [&mut graph, &mut other] {
            graph.compile_now(mt).unwrap();
            assert_eq!(graph.latency_samples(), 7);
        }
    });
}

#[test]
fn b7_plugin_state_saves_the_same_and_a_graph_is_a_node_with_state() {
    with_graph(|mt, mut graph| {
        let blob = graph.save().unwrap();
        assert_eq!(syrp_plugin_api::save_state(&graph).unwrap(), blob);
        let mut other = new_graph(mt);
        syrp_plugin_api::load_state(&mut other, &blob).unwrap();
        assert_eq!(other.save().unwrap(), blob);
        other.dispatch_changes(mt);
        assert!(other.notifier(NodeId::new(2)).is_some());

        let runtime = ProcessorRuntime::with_state(graph.create_processor(mt).unwrap()).unwrap();
        let nested = runtime.save_state().unwrap();
        let mut empty = new_graph(mt);
        let processor = empty.create_processor(mt).unwrap();
        let mut runtime = ProcessorRuntime::with_state(processor).unwrap();
        let config = ProcessConfig::new(48_000.0, 16).unwrap();
        runtime.prepare(&config).unwrap();
        runtime.load_state(&nested).unwrap();
        assert_eq!(empty.save().unwrap(), blob);
        // It has compiled what it loaded.
        assert!(!empty.needs_compile());
        assert_eq!(empty.latency_samples(), 7);
    });
}

#[test]
fn b7_unknown_keys_are_left_out_and_the_rest_is_loaded_syrp_choice() {
    with_graph(|mt, mut graph| {
        for (key, code) in [
            ("missing", "SYRP-PROCESSOR-0111"),
            ("broken", "SYRP-PROCESSOR-0112"),
        ] {
            graph.set_node_key(mt, NodeId::new(2), key).unwrap();
            let mut other = new_graph(mt);
            let error = other.load(mt, &graph.save().unwrap()).unwrap_err();
            assert_eq!(error.code().as_str(), code);
            assert!(error.to_string().contains("node 2"), "{error}");
            let ids: Vec<_> = other.nodes().iter().map(|n| n.id().get()).collect();
            assert_eq!(ids, [1, 3, 4, 5]);
            let kept: Vec<_> = graph.connections();
            let kept = kept.into_iter().filter(|c| {
                let ends = [c.from().node(), c.to().node()];
                !ends.contains(&NodeId::new(2))
            });
            assert_eq!(other.connections(), kept.collect::<Vec<_>>());
            other.compile_now(mt).unwrap();
        }
        // Without a factory every key is unknown.
        let mut other = ProcessorGraph::new(mt);
        let error = other.load(mt, &graph.save().unwrap());
        assert_eq!(error, Err(GraphError::UnknownKey(NodeId::new(2))));
        assert_eq!(other.nodes().len(), 3);
    });
}

#[test]
fn b7_a_node_that_refuses_its_state_stays_with_its_defaults_syrp_choice() {
    with_graph(|mt, mut graph| {
        let bad = NodeId::new(2);
        graph.with_runtime::<Unit, _>(mt, bad, |unit| unit.processor_mut().0 = 99);
        let mut other = new_graph(mt);
        let error = other.load(mt, &graph.save().unwrap()).unwrap_err();
        assert!(matches!(error, GraphError::NodeStateFailed { node, .. } if node == bad));
        assert_eq!(error.code().as_str(), "SYRP-PROCESSOR-0113");
        assert_eq!(other.connections(), graph.connections());
        let params = other.node(bad).unwrap();
        assert_eq!(params.params().unwrap().get(ParamIndex::new(0)), 1.0);
    });
}

#[test]
fn b7_a_processor_without_a_key_cannot_be_saved() {
    with_graph(|mt, mut graph| {
        let id = graph.add_runtime(mt, unit(0));
        let error = graph.save().unwrap_err();
        assert_eq!(error, GraphError::KeyMissing(id));
        assert_eq!(error.code().as_str(), "SYRP-PROCESSOR-0110");
    });
}

#[test]
fn b7_a_state_that_cannot_be_read_changes_nothing() {
    with_graph(|_, mut graph| {
        let blob = graph.save().unwrap();
        let payload = &blob[20..];
        for len in 0..payload.len() {
            let result = PluginState::load_state(&mut graph, 1, &payload[..len]);
            assert_eq!(result, Err(PluginError::StateMalformed), "{len}");
        }
        for (version, error) in [
            (0, PluginError::StateMalformed),
            (2, PluginError::StateTooNew),
        ] {
            let result = PluginState::load_state(&mut graph, version, payload);
            assert_eq!(result, Err(error));
        }
        assert_eq!(graph.save().unwrap(), blob);
    });
}

proptest! {
    #[test]
    fn b7_damaged_states_never_panic(at in 0usize..2000, value: u8) {
        with_graph(|mt, mut graph| {
            let mut blob = graph.save().unwrap();
            let at = at % blob.len();
            blob[at] = value;
            // Whatever it makes of it, the graph can still be compiled.
            let _ = graph.load(mt, &blob);
            graph.compile_now(mt).unwrap();
        });
    }
}
