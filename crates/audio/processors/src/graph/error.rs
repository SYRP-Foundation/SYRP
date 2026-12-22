// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`GraphError`], catalogued in `errors/processor.toml`.

use std::fmt;

use syrp_error::{Diagnostic, ErrorCode};
use syrp_plugin_api::PluginError;

use super::{Connection, NodeChannel, NodeId};
use crate::ProcessorError;

/// Errors from a [`ProcessorGraph`](crate::ProcessorGraph). An edit that fails leaves the graph
/// as it was.
/// ```
/// use syrp_error::Diagnostic;
/// use syrp_processors::{GraphError, NodeId};
/// let error = GraphError::NodeNotFound(NodeId::new(7));
/// assert_eq!(error.code().as_str(), "SYRP-PROCESSOR-0100");
/// assert_eq!(error.to_string(), "the graph has no node 7");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GraphError {
    /// The graph has no such node (`SYRP-PROCESSOR-0100`).
    NodeNotFound(NodeId),
    /// The node has no such output, or for the second end of a connection no such input
    /// (`SYRP-PROCESSOR-0101`).
    ChannelNotFound(NodeChannel),
    /// One end of the connection is audio and the other is MIDI (`SYRP-PROCESSOR-0102`).
    AudioToMidi(Connection),
    /// The connection is there already (`SYRP-PROCESSOR-0103`).
    DuplicateConnection(Connection),
    /// The connection would make a node depend on its own output (`SYRP-PROCESSOR-0104`).
    Cycle(Connection),
    /// The id belongs to a node of this graph, or did before (`SYRP-PROCESSOR-0105`).
    NodeIdInUse(NodeId),
    /// The graph's processor exists already (`SYRP-PROCESSOR-0106`).
    ProcessorExists,
    /// A node could not be prepared, so the last plan stays in use (`SYRP-PROCESSOR-0107`).
    #[non_exhaustive]
    PrepareFailed {
        /// The node.
        node: NodeId,
        /// What went wrong.
        error: ProcessorError,
    },
    /// The graph was dropped before a compile was done (`SYRP-PROCESSOR-0108`).
    CompileCancelled,
    /// A new plan does not fit in memory, so the last one stays in use (`SYRP-PROCESSOR-0109`).
    OutOfMemory,
    /// A processor could not be made into a node; the code is the inner error's.
    Processor(ProcessorError),
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GraphError::NodeNotFound(id) => write!(f, "the graph has no node {id}"),
            GraphError::ChannelNotFound(end) => write!(f, "the graph has no {end}"),
            GraphError::AudioToMidi(c) => {
                write!(f, "cannot connect {c}: audio and MIDI do not mix")
            }
            GraphError::DuplicateConnection(c) => write!(f, "{c} is already connected"),
            GraphError::Cycle(c) => write!(f, "connecting {c} would make a cycle"),
            GraphError::NodeIdInUse(id) => write!(f, "node id {id} is or was already in use"),
            GraphError::ProcessorExists => f.write_str("the graph's processor exists already"),
            GraphError::PrepareFailed { node, error } => {
                write!(f, "node {node} could not be prepared: {error}")
            }
            GraphError::CompileCancelled => f.write_str("the graph was dropped while compiling"),
            GraphError::OutOfMemory => f.write_str("not enough memory to render the graph"),
            GraphError::Processor(inner) => inner.fmt(f),
        }
    }
}

impl std::error::Error for GraphError {}

impl Diagnostic for GraphError {
    fn code(&self) -> ErrorCode {
        ErrorCode::new(match self {
            GraphError::NodeNotFound(_) => "SYRP-PROCESSOR-0100",
            GraphError::ChannelNotFound(_) => "SYRP-PROCESSOR-0101",
            GraphError::AudioToMidi(_) => "SYRP-PROCESSOR-0102",
            GraphError::DuplicateConnection(_) => "SYRP-PROCESSOR-0103",
            GraphError::Cycle(_) => "SYRP-PROCESSOR-0104",
            GraphError::NodeIdInUse(_) => "SYRP-PROCESSOR-0105",
            GraphError::ProcessorExists => "SYRP-PROCESSOR-0106",
            GraphError::PrepareFailed { .. } => "SYRP-PROCESSOR-0107",
            GraphError::CompileCancelled => "SYRP-PROCESSOR-0108",
            GraphError::OutOfMemory => "SYRP-PROCESSOR-0109",
            GraphError::Processor(inner) => return inner.code(),
        })
    }
}

/// For [`Processor::prepare`](syrp_plugin_api::Processor::prepare), which can only return
/// contract errors.
impl From<GraphError> for PluginError {
    fn from(error: GraphError) -> Self {
        match error {
            GraphError::PrepareFailed { error, .. } => match error {
                ProcessorError::Plugin(inner) => inner,
                ProcessorError::OutOfMemory => PluginError::AllocationFailed,
                _ => PluginError::PrepareFailed,
            },
            GraphError::OutOfMemory => PluginError::AllocationFailed,
            _ => PluginError::PrepareFailed,
        }
    }
}

impl From<ProcessorError> for GraphError {
    fn from(error: ProcessorError) -> Self {
        GraphError::Processor(error)
    }
}
