// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`GraphListener`]: hearing what happens to a graph.

use syrp_loop_api::MessageThread;

use super::{Connection, NodeId, ProcessorGraph};

/// Something that happened to a [`ProcessorGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum GraphEvent {
    /// There is a new node.
    NodeAdded(NodeId),
    /// The node is gone. Its connections went before it, each with an event of its own.
    NodeRemoved(NodeId),
    /// There is a new connection.
    Connected(Connection),
    /// The connection is gone.
    Disconnected(Connection),
    /// A compile has ended with a new [`plan`](ProcessorGraph::plan).
    PlanCompiled,
    /// The last compiled plan has this latency in samples, and the one before had another.
    LatencyChanged(u32),
}

/// Hears what happens to a [`ProcessorGraph`], on the message thread.
/// ```
/// use syrp_loop_api::MessageThread;
/// use syrp_processors::{GraphEvent, GraphListener};
/// struct Log;
/// impl GraphListener for Log {
///     fn graph_changed(&mut self, _: &MessageThread<'_>, event: &GraphEvent) { println!("{event:?}"); }
/// }
/// ```
pub trait GraphListener {
    /// Called from [`ProcessorGraph::dispatch_changes`], once for each event and in the order
    /// in which they happened. The graph may have changed further since.
    /// ```
    /// # use syrp_processors::{GraphEvent, GraphListener, NodeId};
    /// # fn f(listener: &mut dyn GraphListener, mt: &syrp_loop_api::MessageThread<'_>) {
    /// listener.graph_changed(mt, &GraphEvent::NodeAdded(NodeId::new(1)));
    /// # }
    /// ```
    fn graph_changed(&mut self, mt: &MessageThread<'_>, event: &GraphEvent);
}

/// Names a listener for [`ProcessorGraph::remove_listener`]. Unique within its graph.
/// ```
/// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::GraphListenerId) {
/// graph.remove_listener(mt, id);
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GraphListenerId(u64);

/// A graph's listeners, in the order they were added.
#[derive(Default)]
pub(super) struct Listeners {
    list: Vec<(GraphListenerId, Box<dyn GraphListener>)>,
    next_id: u64,
}

impl Listeners {
    pub(super) fn call(&mut self, mt: &MessageThread<'_>, events: &[GraphEvent]) {
        for event in events {
            for (_, listener) in &mut self.list {
                listener.graph_changed(mt, event);
            }
        }
    }
}

impl ProcessorGraph {
    /// Adds a listener for what happens to the graph from now on. It is called from
    /// [`dispatch_changes`](Self::dispatch_changes), which delivers what came before to the
    /// listeners there are.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, view: impl syrp_processors::GraphListener + 'static) {
    /// let id = graph.add_listener(mt, view);
    /// graph.remove_listener(mt, id);
    /// # }
    /// ```
    pub fn add_listener(
        &mut self,
        mt: &MessageThread<'_>,
        listener: impl GraphListener + 'static,
    ) -> GraphListenerId {
        self.dispatch_changes(mt);
        let listeners = &mut self.listeners;
        let id = GraphListenerId(listeners.next_id);
        listeners.next_id += 1;
        listeners.list.push((id, Box::new(listener)));
        self.shared.model().has_listeners = true;
        id
    }

    /// Drops a listener, and returns whether it was there.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::GraphListenerId) {
    /// graph.remove_listener(mt, id);
    /// assert!(!graph.remove_listener(mt, id));
    /// # }
    /// ```
    pub fn remove_listener(&mut self, _: &MessageThread<'_>, id: GraphListenerId) -> bool {
        let list = &mut self.listeners.list;
        let Some(at) = list.iter().position(|(other, _)| *other == id) else {
            return false;
        };
        list.remove(at);
        if list.is_empty() {
            let mut model = self.shared.model();
            model.has_listeners = false;
            model.events.clear();
        }
        true
    }
}
