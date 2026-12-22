// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`IoNode`]: nodes that stand for the graph's own inputs and outputs.

use syrp_audio_api::{BusLayout, ChannelSet};

/// Which of the graph's own inputs or outputs an [`IoNode`] stands for.
/// ```
/// assert_eq!(syrp_processors::IoNode::midi_input().kind(), syrp_processors::IoKind::MidiInput);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "IODeviceType")]
pub enum IoKind {
    /// The audio passed to the graph.
    AudioInput,
    /// The audio the graph returns.
    AudioOutput,
    /// The MIDI passed to the graph.
    MidiInput,
    /// The MIDI the graph returns.
    MidiOutput,
}

/// A node that stands for one of the graph's own inputs or outputs, for
/// [`ProcessorGraph::add_io`](crate::ProcessorGraph::add_io).
///
/// Seen from inside, the graph's input is a node with outputs only, and the graph's output one
/// with inputs only. The audio nodes have as many channels as the graph's
/// [layout](crate::ProcessorGraph::layout) has on that side.
///
/// A graph may have several nodes of one kind. Input nodes then all give out the same signal,
/// and what reaches the output nodes is added together.
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_processors::{Connection, IoNode, ProcessorGraph};
/// let mut graph = ProcessorGraph::new(mt);
/// let input = graph.add_io(mt, IoNode::audio_input());
/// let output = graph.add_io(mt, IoNode::audio_output());
/// graph.connect(mt, Connection::audio(input, 0, output, 1)).unwrap();
/// # });
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[doc(alias = "AudioGraphIOProcessor")]
pub struct IoNode {
    kind: IoKind,
}

impl IoNode {
    /// The graph's audio input: a node whose outputs are the channels passed to the graph.
    /// ```
    /// let node = syrp_processors::IoNode::audio_input();
    /// ```
    #[must_use]
    pub const fn audio_input() -> Self {
        Self {
            kind: IoKind::AudioInput,
        }
    }

    /// The graph's audio output: a node whose inputs are the channels the graph returns.
    /// ```
    /// let node = syrp_processors::IoNode::audio_output();
    /// ```
    #[must_use]
    pub const fn audio_output() -> Self {
        Self {
            kind: IoKind::AudioOutput,
        }
    }

    /// The graph's MIDI input.
    /// ```
    /// let node = syrp_processors::IoNode::midi_input();
    /// ```
    #[must_use]
    pub const fn midi_input() -> Self {
        Self {
            kind: IoKind::MidiInput,
        }
    }

    /// The graph's MIDI output.
    /// ```
    /// let node = syrp_processors::IoNode::midi_output();
    /// ```
    #[must_use]
    pub const fn midi_output() -> Self {
        Self {
            kind: IoKind::MidiOutput,
        }
    }

    /// Which input or output this is.
    /// ```
    /// use syrp_processors::{IoKind, IoNode};
    /// assert_eq!(IoNode::audio_output().kind(), IoKind::AudioOutput);
    /// ```
    #[doc(alias = "getType")]
    #[must_use]
    pub const fn kind(self) -> IoKind {
        self.kind
    }

    pub(super) fn name(self) -> &'static str {
        match self.kind {
            IoKind::AudioInput => "Audio input",
            IoKind::AudioOutput => "Audio output",
            IoKind::MidiInput => "MIDI input",
            IoKind::MidiOutput => "MIDI output",
        }
    }

    /// The node's own layout: the graph's buses, on the opposite side.
    pub(super) fn layout(self, graph: &BusLayout) -> BusLayout {
        let empty = BusLayout::new();
        match self.kind {
            IoKind::AudioInput => graph.inputs().iter().fold(empty, |layout, bus| {
                layout.with_output(bus.name(), bus.channel_set())
            }),
            IoKind::AudioOutput => graph.outputs().iter().fold(empty, |layout, bus| {
                layout.with_input(bus.name(), bus.channel_set())
            }),
            _ => empty,
        }
    }
}

/// One stereo bus each way, like a processor's default layout.
pub(super) fn default_layout() -> BusLayout {
    BusLayout::new()
        .with_input("Input", ChannelSet::stereo())
        .with_output("Output", ChannelSet::stereo())
}
