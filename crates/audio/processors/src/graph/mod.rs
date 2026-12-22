// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The processor graph: processors joined by audio and MIDI connections.

mod cell;
mod connection;
mod error;
mod model;
mod node;

pub use connection::{Connection, NodeChannel, NodeId};
pub use error::GraphError;
pub use model::ProcessorGraph;
pub use node::GraphNode;
