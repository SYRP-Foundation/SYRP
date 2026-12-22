// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`GraphNode`]: what the graph knows about a node.

use syrp_audio_api::BusLayout;
use syrp_plugin_api::ParamHandles;

use super::cell::Facts;
use super::{NodeChannel, NodeId};
use crate::BypassSwitch;

/// What a graph knows about one of its nodes, from [`ProcessorGraph::node`](crate::ProcessorGraph::node).
///
/// It is a copy: later edits do not show in it. The parameters and the bypass state are live.
/// ```
/// # fn f(graph: &syrp_processors::ProcessorGraph, id: syrp_processors::NodeId) {
/// if let Some(node) = graph.node(id) { println!("{} has {} samples of latency", node.name(), node.latency_samples()); }
/// # }
/// ```
#[derive(Debug, Clone)]
#[doc(alias = "AudioProcessorGraph::Node")]
pub struct GraphNode {
    id: NodeId,
    name: String,
    layout: BusLayout,
    latency: u32,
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

    /// The [name](crate::ProcessorRuntime::name) of the node's runtime.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) { println!("{}", node.name()); }
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The node's bus layout.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> usize { node.layout().output_channels() }
    /// ```
    #[must_use]
    pub fn layout(&self) -> &BusLayout {
        &self.layout
    }

    /// The latency in samples that the node's processor reports.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> u32 { node.latency_samples() }
    /// ```
    #[must_use]
    pub fn latency_samples(&self) -> u32 {
        self.latency
    }

    /// Whether the node is bypassed.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) -> bool { node.is_bypassed() }
    /// ```
    #[must_use]
    pub fn is_bypassed(&self) -> bool {
        self.bypass.is_bypassed()
    }

    /// The parameters of the node's processor, shared with it.
    /// ```
    /// # fn f(node: &syrp_processors::GraphNode) {
    /// println!("{} parameters", node.params().len());
    /// # }
    /// ```
    #[doc(alias = "getProcessor")]
    #[must_use]
    pub fn params(&self) -> &ParamHandles {
        &self.params
    }

    /// Whether the node has this output. Every node can send MIDI.
    pub(super) fn has_output(&self, end: NodeChannel) -> bool {
        end.channel()
            .is_none_or(|ch| ch < self.layout.output_channels())
    }

    /// Whether the node has this input. Every node can receive MIDI.
    pub(super) fn has_input(&self, end: NodeChannel) -> bool {
        end.channel()
            .is_none_or(|ch| ch < self.layout.input_channels())
    }

    pub(super) fn new_processor(id: NodeId, facts: Facts) -> Self {
        Self {
            id,
            name: facts.name,
            layout: facts.layout,
            latency: facts.latency,
            params: facts.params,
            bypass: facts.bypass,
        }
    }
}
