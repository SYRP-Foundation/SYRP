// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`GraphNode`]: what the graph knows about a node.

use std::sync::Arc;

use syrp_audio_api::BusLayout;
use syrp_plugin_api::{ParamHandles, Tail};

use super::cell::Facts;
use super::plan::PlanNode;
use super::{IoKind, IoNode, NodeChannel, NodeId};
use crate::BypassSwitch;

/// What a graph knows about one of its nodes, from [`ProcessorGraph::node`](crate::ProcessorGraph::node).
///
/// It is a copy: later edits do not show in it. The parameters and the bypass state are live.
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_processors::{IoNode, ProcessorGraph};
/// let mut graph = ProcessorGraph::new(mt);
/// let id = graph.add_io(mt, IoNode::audio_output());
/// let node = graph.node(id).unwrap();
/// assert_eq!((node.id(), node.layout().input_channels()), (id, 2));
/// # });
/// ```
#[derive(Debug, Clone)]
#[doc(alias = "AudioProcessorGraph::Node")]
pub struct GraphNode {
    id: NodeId,
    kind: NodeKind,
    name: String,
    layout: BusLayout,
    key: Option<Arc<str>>,
    position: Option<(f64, f64)>,
}

#[derive(Debug, Clone)]
enum NodeKind {
    Io(IoNode),
    Processor(ProcessorNode),
}

#[derive(Debug, Clone)]
struct ProcessorNode {
    latency: u32,
    tail: Tail,
    params: ParamHandles,
    bypass: BypassSwitch,
}

impl GraphNode {
    /// The node's id.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> syrp_processors::NodeId { node.id() }
    /// ```
    #[must_use]
    pub fn id(&self) -> NodeId {
        self.id
    }

    /// The [name](crate::ProcessorRuntime::name) of the node's runtime, or what kind of I/O node it is.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) { println!("{}", node.name()); }
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The node's bus layout. For an audio I/O node these are the graph's own buses, inputs
    /// seen as outputs and the other way round.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> usize { node.layout().output_channels() }
    /// ```
    #[must_use]
    pub fn layout(&self) -> &BusLayout {
        &self.layout
    }

    /// The latency in samples that the node's processor reports; 0 for an I/O node.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> u32 { node.latency_samples() }
    /// ```
    #[must_use]
    pub fn latency_samples(&self) -> u32 {
        self.processor().map_or(0, |p| p.latency)
    }

    /// Whether the node is bypassed. I/O nodes never are.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> bool { node.is_bypassed() }
    /// ```
    #[must_use]
    pub fn is_bypassed(&self) -> bool {
        self.processor().is_some_and(|p| p.bypass.is_bypassed())
    }

    /// The parameters of the node's processor, shared with it; `None` for an I/O node.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) {
    /// if let Some(params) = node.params() { println!("{} parameters", params.len()); }
    /// # }
    /// ```
    #[doc(alias = "getProcessor")]
    #[must_use]
    pub fn params(&self) -> Option<&ParamHandles> {
        self.processor().map(|p| &p.params)
    }

    /// Which I/O node this is, or `None` for a processor.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> bool { node.io().is_some() }
    /// ```
    #[must_use]
    pub fn io(&self) -> Option<IoNode> {
        match self.kind {
            NodeKind::Io(io) => Some(io),
            NodeKind::Processor(_) => None,
        }
    }

    /// The [key](crate::ProcessorGraph::set_node_key) by which a factory can make the node again.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) { println!("{:?}", node.key()); }
    /// ```
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Where an editor [shows](crate::ProcessorGraph::set_node_position) the node, if noted.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> (f64, f64) { node.position().unwrap_or_default() }
    /// ```
    #[must_use]
    pub fn position(&self) -> Option<(f64, f64)> {
        self.position
    }

    pub(super) fn set_key(&mut self, key: &str) {
        self.key = Some(key.into());
    }

    pub(super) fn set_position(&mut self, position: (f64, f64)) {
        self.position = Some(position);
    }

    /// Takes over what its runtime now says, which leaves the key and the position.
    pub(super) fn update(&mut self, facts: Facts) {
        let new = Self::new_processor(self.id, facts);
        (self.kind, self.name, self.layout) = (new.kind, new.name, new.layout);
    }

    fn processor(&self) -> Option<&ProcessorNode> {
        match &self.kind {
            NodeKind::Io(_) => None,
            NodeKind::Processor(p) => Some(p),
        }
    }

    /// How many audio channels go in and out, and whether MIDI does.
    pub(super) fn ports(&self) -> Ports {
        let (midi_in, midi_out) = match self.kind {
            NodeKind::Io(io) => (
                io.kind() == IoKind::MidiOutput,
                io.kind() == IoKind::MidiInput,
            ),
            NodeKind::Processor(_) => (true, true),
        };
        Ports {
            inputs: self.layout.input_channels(),
            outputs: self.layout.output_channels(),
            midi_in,
            midi_out,
        }
    }

    pub(super) fn new_io(id: NodeId, io: IoNode, graph: &BusLayout) -> Self {
        Self {
            id,
            kind: NodeKind::Io(io),
            name: io.name().to_owned(),
            layout: io.layout(graph),
            key: None,
            position: None,
        }
    }

    pub(super) fn new_processor(id: NodeId, facts: Facts) -> Self {
        Self {
            id,
            name: facts.name,
            layout: facts.layout,
            key: None,
            position: None,
            kind: NodeKind::Processor(ProcessorNode {
                latency: facts.latency,
                tail: facts.tail,
                params: facts.params,
                bypass: facts.bypass,
            }),
        }
    }

    pub(super) fn plan_node(&self) -> PlanNode {
        let (latency, tail) = self.timing();
        PlanNode {
            id: self.id,
            io: self.io(),
            inputs: self.layout.input_channels(),
            outputs: self.layout.output_channels(),
            latency,
            tail,
        }
    }

    pub(super) fn timing(&self) -> (u32, Tail) {
        self.processor()
            .map_or((0, Tail::None), |p| (p.latency, p.tail))
    }

    /// Notes the processor's present latency and tail.
    pub(super) fn set_timing(&mut self, latency: u32, tail: Tail) {
        if let NodeKind::Processor(p) = &mut self.kind {
            (p.latency, p.tail) = (latency, tail);
        }
    }

    /// `None` for an I/O node.
    pub(super) fn bypass(&self) -> Option<&BypassSwitch> {
        self.processor().map(|p| &p.bypass)
    }

    /// Gives an I/O node the channels of the graph's new layout.
    pub(super) fn follow_layout(&mut self, graph: &BusLayout) {
        if let NodeKind::Io(io) = self.kind {
            self.layout = io.layout(graph);
        }
    }
}

/// What a node can be connected by.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ports {
    inputs: usize,
    outputs: usize,
    midi_in: bool,
    midi_out: bool,
}

impl Ports {
    pub(super) fn has_output(self, end: NodeChannel) -> bool {
        end.channel().map_or(self.midi_out, |ch| ch < self.outputs)
    }

    pub(super) fn has_input(self, end: NodeChannel) -> bool {
        end.channel().map_or(self.midi_in, |ch| ch < self.inputs)
    }
}
