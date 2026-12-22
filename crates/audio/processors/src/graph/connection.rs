// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Connection`] and what its ends are made of.

use std::fmt;

/// Names a node within its graph. A graph never gives an id to a second node, so an old id is
/// either the same node or none.
/// ```
/// use syrp_processors::NodeId;
/// assert_eq!(NodeId::new(3).get(), 3);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[doc(alias = "AudioProcessorGraph::NodeID")]
pub struct NodeId(u64);

impl NodeId {
    /// An id with a number of the caller's choice, for
    /// [`add_with_id`](crate::ProcessorGraph::add_with_id).
    /// ```
    /// assert_ne!(syrp_processors::NodeId::new(1), syrp_processors::NodeId::new(2));
    /// ```
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The number.
    /// ```
    /// assert_eq!(syrp_processors::NodeId::new(12).get(), 12);
    /// ```
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// One end of a [`Connection`]: an audio channel of a node, or its MIDI.
///
/// Channels count over all of a node's buses in order, as in the buffer it processes.
/// ```
/// use syrp_processors::{NodeChannel, NodeId};
/// let node = NodeId::new(1);
/// assert_eq!(NodeChannel::audio(node, 1).channel(), Some(1));
/// assert!(NodeChannel::midi(node).is_midi());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[doc(alias = "NodeAndChannel")]
pub struct NodeChannel {
    node: NodeId,
    /// `None`, for MIDI, sorts before every channel.
    channel: Option<usize>,
}

impl NodeChannel {
    /// Audio channel `channel` of `node`.
    /// ```
    /// let left = syrp_processors::NodeChannel::audio(syrp_processors::NodeId::new(1), 0);
    /// ```
    #[must_use]
    pub const fn audio(node: NodeId, channel: usize) -> Self {
        Self {
            node,
            channel: Some(channel),
        }
    }

    /// The MIDI of `node`.
    /// ```
    /// let midi = syrp_processors::NodeChannel::midi(syrp_processors::NodeId::new(1));
    /// ```
    #[doc(alias = "midiChannelIndex")]
    #[must_use]
    pub const fn midi(node: NodeId) -> Self {
        Self {
            node,
            channel: None,
        }
    }

    /// The node.
    /// ```
    /// # use syrp_processors::{NodeChannel, NodeId};
    /// assert_eq!(NodeChannel::midi(NodeId::new(4)).node(), NodeId::new(4));
    /// ```
    #[must_use]
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// The audio channel, or `None` for MIDI.
    /// ```
    /// # use syrp_processors::{NodeChannel, NodeId};
    /// assert_eq!(NodeChannel::midi(NodeId::new(4)).channel(), None);
    /// ```
    #[must_use]
    pub const fn channel(self) -> Option<usize> {
        self.channel
    }

    /// Whether this is the node's MIDI.
    /// ```
    /// # use syrp_processors::{NodeChannel, NodeId};
    /// assert!(!NodeChannel::audio(NodeId::new(4), 0).is_midi());
    /// ```
    #[doc(alias = "isMIDI")]
    #[must_use]
    pub const fn is_midi(self) -> bool {
        self.channel.is_none()
    }
}

impl fmt::Display for NodeChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.channel {
            Some(channel) => write!(f, "channel {channel} of node {}", self.node),
            None => write!(f, "MIDI of node {}", self.node),
        }
    }
}

/// A connection from an output of one node to an input of another.
///
/// Connections sort by where they come from, then by where they go; MIDI comes before audio.
/// ```
/// use syrp_processors::{Connection, NodeChannel, NodeId};
/// let (synth, delay) = (NodeId::new(1), NodeId::new(2));
/// let left = Connection::audio(synth, 0, delay, 0);
/// assert_eq!(left.from(), NodeChannel::audio(synth, 0));
/// assert_eq!(left.to_string(), "channel 0 of node 1 to channel 0 of node 2");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[doc(alias = "AudioProcessorGraph::Connection")]
pub struct Connection {
    from: NodeChannel,
    to: NodeChannel,
}

impl Connection {
    /// A connection between any two ends. The graph refuses one between audio and MIDI.
    /// ```
    /// # use syrp_processors::{Connection, NodeChannel, NodeId};
    /// # let (a, b) = (NodeId::new(1), NodeId::new(2));
    /// let same = Connection::new(NodeChannel::midi(a), NodeChannel::midi(b));
    /// assert_eq!(same, Connection::midi(a, b));
    /// ```
    #[must_use]
    pub const fn new(from: NodeChannel, to: NodeChannel) -> Self {
        Self { from, to }
    }

    /// Joins output `from_channel` of `from` to input `to_channel` of `to`.
    /// ```
    /// # use syrp_processors::{Connection, NodeId};
    /// let right = Connection::audio(NodeId::new(1), 1, NodeId::new(2), 1);
    /// ```
    #[must_use]
    pub const fn audio(from: NodeId, from_channel: usize, to: NodeId, to_channel: usize) -> Self {
        Self::new(
            NodeChannel::audio(from, from_channel),
            NodeChannel::audio(to, to_channel),
        )
    }

    /// Sends the MIDI output of `from` to the MIDI input of `to`.
    /// ```
    /// # use syrp_processors::{Connection, NodeId};
    /// assert!(Connection::midi(NodeId::new(1), NodeId::new(2)).to().is_midi());
    /// ```
    #[must_use]
    pub const fn midi(from: NodeId, to: NodeId) -> Self {
        Self::new(NodeChannel::midi(from), NodeChannel::midi(to))
    }

    /// The output it comes from.
    /// ```
    /// # use syrp_processors::{Connection, NodeId};
    /// assert_eq!(Connection::midi(NodeId::new(1), NodeId::new(2)).from().node(), NodeId::new(1));
    /// ```
    #[doc(alias = "source")]
    #[must_use]
    pub const fn from(self) -> NodeChannel {
        self.from
    }

    /// The input it goes to.
    /// ```
    /// # use syrp_processors::{Connection, NodeId};
    /// assert_eq!(Connection::midi(NodeId::new(1), NodeId::new(2)).to().node(), NodeId::new(2));
    /// ```
    #[doc(alias = "destination")]
    #[must_use]
    pub const fn to(self) -> NodeChannel {
        self.to
    }

    pub(super) fn touches(self, node: NodeId) -> bool {
        self.from.node == node || self.to.node == node
    }
}

impl fmt::Display for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} to {}", self.from, self.to)
    }
}
