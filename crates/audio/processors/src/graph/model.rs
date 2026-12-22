// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ProcessorGraph`]: the nodes and connections, edited on the message thread.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_loop_api::MessageThread;
use syrp_plugin_api::Processor;

use super::cell::{NodeCell, NodeRuntime};
use super::{Connection, GraphError, GraphNode, NodeId};
use crate::ProcessorRuntime;

/// A node with its runtime.
#[derive(Debug)]
struct Entry {
    info: GraphNode,
    cell: Arc<NodeCell>,
}

/// The nodes and connections.
#[derive(Debug)]
pub(super) struct Model {
    nodes: BTreeMap<NodeId, Entry>,
    connections: BTreeSet<Connection>,
    /// Every id a node has or had.
    used: BTreeSet<NodeId>,
}

impl Model {
    fn unused_id(&self) -> NodeId {
        let last = self.used.last().map_or(0, |id| id.get());
        // After the highest id there is, it takes a search for a gap.
        let mut candidates = last.checked_add(1).into_iter().chain(1..=u64::MAX);
        let free = candidates.find(|id| !self.used.contains(&NodeId::new(*id)));
        NodeId::new(free.unwrap_or_default())
    }

    fn insert(&mut self, info: GraphNode, cell: Arc<NodeCell>) {
        self.used.insert(info.id());
        self.nodes.insert(info.id(), Entry { info, cell });
    }

    /// Whether both ends exist and are of one kind.
    fn check_ends(&self, c: Connection) -> Result<(), GraphError> {
        let node = |id| self.nodes.get(&id).ok_or(GraphError::NodeNotFound(id));
        let (from, to) = (node(c.from().node())?, node(c.to().node())?);
        if !from.info.has_output(c.from()) {
            return Err(GraphError::ChannelNotFound(c.from()));
        }
        if !to.info.has_input(c.to()) {
            return Err(GraphError::ChannelNotFound(c.to()));
        }
        if c.from().is_midi() != c.to().is_midi() {
            return Err(GraphError::AudioToMidi(c));
        }
        Ok(())
    }

    fn check(&self, c: Connection) -> Result<(), GraphError> {
        self.check_ends(c)?;
        if self.connections.contains(&c) {
            return Err(GraphError::DuplicateConnection(c));
        }
        if self.reaches(c.to().node(), c.from().node()) {
            return Err(GraphError::Cycle(c));
        }
        Ok(())
    }

    /// Whether signal from `start` arrives at `target`, which it does if they are the same.
    fn reaches(&self, start: NodeId, target: NodeId) -> bool {
        let (mut seen, mut todo) = (BTreeSet::from([start]), vec![start]);
        while let Some(node) = todo.pop() {
            if node == target {
                return true;
            }
            for c in self.connections_from(node) {
                if seen.insert(c.to().node()) {
                    todo.push(c.to().node());
                }
            }
        }
        false
    }

    /// The connections out of `node`, which follow each other in the set.
    fn connections_from(&self, node: NodeId) -> impl Iterator<Item = &Connection> {
        // MIDI of node 0 is the lowest end there is, and MIDI sorts before audio.
        let first = Connection::midi(node, NodeId::new(0));
        let from_here = self.connections.range(first..);
        from_here.take_while(move |c| c.from().node() == node)
    }
}

/// What a graph will share with the processor that renders it.
#[derive(Debug)]
pub(super) struct Shared {
    model: Mutex<Model>,
}

impl Shared {
    /// Never on the rendering thread.
    pub(super) fn model(&self) -> MutexGuard<'_, Model> {
        // No edit leaves the model half done when something in it panics.
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Processors joined by audio and MIDI connections, which together act as one processor.
///
/// The graph is edited on the message thread. It cannot be rendered yet.
///
/// A connection joins one output channel to one input channel, or the MIDI output of a node to
/// the MIDI input of another. Outputs may feed several inputs, and what arrives at one input is
/// added together. Connections never form a cycle.
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_audio_api::ProcessConfig;
/// use syrp_plugin_api::*;
/// use syrp_processors::{Connection, ProcessorGraph};
///
/// struct Effect;
/// impl Processor for Effect {
///     fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) }
///     fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
/// }
///
/// let mut graph = ProcessorGraph::new(mt);
/// let chorus = graph.add(mt, Box::new(Effect)).unwrap();
/// let reverb = graph.add(mt, Box::new(Effect)).unwrap();
/// for channel in 0..2 {
///     graph.connect(mt, Connection::audio(chorus, channel, reverb, channel)).unwrap();
/// }
/// // Back into the chorus would be a cycle.
/// assert!(graph.connect(mt, Connection::audio(reverb, 0, chorus, 0)).is_err());
/// # });
/// ```
#[doc(alias = "AudioProcessorGraph")]
pub struct ProcessorGraph {
    shared: Arc<Shared>,
    /// Edits belong to the message thread, so the graph stays there.
    _not_send: PhantomData<*const ()>,
}

impl ProcessorGraph {
    /// An empty graph.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// let graph = syrp_processors::ProcessorGraph::new(mt);
    /// assert!(graph.nodes().is_empty());
    /// # });
    /// ```
    #[must_use]
    pub fn new(_: &MessageThread<'_>) -> Self {
        let model = Model {
            nodes: BTreeMap::new(),
            connections: BTreeSet::new(),
            used: BTreeSet::new(),
        };
        Self {
            shared: Arc::new(Shared {
                model: Mutex::new(model),
            }),
            _not_send: PhantomData,
        }
    }

    /// Adds a processor as a node and returns the node's id.
    ///
    /// Fails like [`ProcessorRuntime::from_box`], for example if the processor's parameters are
    /// invalid.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut graph = syrp_processors::ProcessorGraph::new(mt);
    /// let id = graph.add(mt, Box::new(P)).unwrap();
    /// assert!(graph.node(id).is_some());
    /// # });
    /// ```
    #[doc(alias = "addNode")]
    pub fn add(
        &mut self,
        mt: &MessageThread<'_>,
        processor: Box<dyn Processor>,
    ) -> Result<NodeId, GraphError> {
        Ok(self.add_runtime(mt, ProcessorRuntime::from_box(processor)?))
    }

    /// [`add`](Self::add) with an id of the caller's choice.
    ///
    /// Fails with [`GraphError::NodeIdInUse`] for the id of a node that is, or once was, in
    /// this graph.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// use syrp_processors::{NodeId, ProcessorGraph};
    /// let mut graph = ProcessorGraph::new(mt);
    /// graph.add_with_id(mt, NodeId::new(9), Box::new(P)).unwrap();
    /// assert!(graph.add_with_id(mt, NodeId::new(9), Box::new(P)).is_err());
    /// # });
    /// ```
    pub fn add_with_id(
        &mut self,
        _: &MessageThread<'_>,
        id: NodeId,
        processor: Box<dyn Processor>,
    ) -> Result<(), GraphError> {
        // The graph is not shared for editing, so nobody takes the id in between.
        if self.shared.model().used.contains(&id) {
            return Err(GraphError::NodeIdInUse(id));
        }
        self.insert(id, Box::new(ProcessorRuntime::from_box(processor)?));
        Ok(())
    }

    /// Adds a runtime made elsewhere, with its name, layout and parameter values. This is the
    /// way to add a processor with [state of its own](ProcessorRuntime::with_state).
    ///
    /// The runtime need not be prepared: that is up to the graph.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// use syrp_processors::{ProcessorGraph, ProcessorRuntime};
    /// let mut runtime = ProcessorRuntime::new(P).unwrap();
    /// runtime.set_name("Chorus");
    /// let mut graph = ProcessorGraph::new(mt);
    /// let id = graph.add_runtime(mt, runtime);
    /// assert_eq!(graph.node(id).unwrap().name(), "Chorus");
    /// # });
    /// ```
    pub fn add_runtime<P: Processor + ?Sized>(
        &mut self,
        _: &MessageThread<'_>,
        runtime: ProcessorRuntime<P>,
    ) -> NodeId {
        let id = self.shared.model().unused_id();
        self.insert(id, Box::new(runtime));
        id
    }

    fn insert(&mut self, id: NodeId, runtime: Box<dyn NodeRuntime>) {
        let info = GraphNode::new_processor(id, runtime.facts());
        let cell = Arc::new(NodeCell::new(runtime));
        self.shared.model().insert(info, cell);
    }

    /// Removes a node and its connections, and returns whether it was there.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::NodeId) {
    /// assert!(graph.remove(mt, id));
    /// assert!(!graph.remove(mt, id));
    /// # }
    /// ```
    #[doc(alias = "removeNode")]
    pub fn remove(&mut self, _: &MessageThread<'_>, id: NodeId) -> bool {
        let mut model = self.shared.model();
        let removed = model.nodes.remove(&id);
        model.connections.retain(|c| !c.touches(id));
        // The processor's own `drop` must not run under the lock.
        drop(model);
        removed.is_some()
    }

    /// The node with this id.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_processors::{NodeId, ProcessorGraph};
    /// assert!(ProcessorGraph::new(mt).node(NodeId::new(1)).is_none());
    /// # });
    /// ```
    #[doc(alias = "getNodeForId")]
    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<GraphNode> {
        Some(self.shared.model().nodes.get(&id)?.info.clone())
    }

    /// Every node, in the order of their ids.
    /// ```
    /// # fn f(graph: &syrp_processors::ProcessorGraph) {
    /// for node in graph.nodes() { println!("{}: {}", node.id(), node.name()); }
    /// # }
    /// ```
    #[doc(alias = "getNodes")]
    #[must_use]
    pub fn nodes(&self) -> Vec<GraphNode> {
        let model = self.shared.model();
        model.nodes.values().map(|node| node.info.clone()).collect()
    }

    /// Lends a node's runtime to `f`, for everything the graph has no method for: changing its
    /// layout or name, saving its state, or reaching the processor itself.
    ///
    /// `P` is the type the runtime was added with: `dyn Processor` for a node from
    /// [`add`](Self::add). Returns `None`, without calling `f`, if there is no such node or its
    /// type is another one.
    ///
    /// As always, a layout can only be changed after [`release`](ProcessorRuntime::release).
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut graph = syrp_processors::ProcessorGraph::new(mt);
    /// let id = graph.add(mt, Box::new(P)).unwrap();
    /// graph.with_runtime::<dyn Processor, _>(mt, id, |runtime| runtime.set_name("Flanger"));
    /// assert_eq!(graph.node(id).unwrap().name(), "Flanger");
    /// # });
    /// ```
    pub fn with_runtime<P: Processor + ?Sized, R>(
        &mut self,
        _: &MessageThread<'_>,
        id: NodeId,
        f: impl FnOnce(&mut ProcessorRuntime<P>) -> R,
    ) -> Option<R> {
        let cell = self.shared.model().nodes.get(&id)?.cell.clone();
        let mut runtime = cell.lock();
        let erased: &mut dyn Any = &mut **runtime;
        let result = f(erased.downcast_mut()?);
        let facts = runtime.facts();
        drop(runtime);
        if let Some(node) = self.shared.model().nodes.get_mut(&id) {
            node.info = GraphNode::new_processor(id, facts);
        }
        Some(result)
    }

    /// Adds a connection.
    ///
    /// Fails, leaving the graph as it was, with [`NodeNotFound`](GraphError::NodeNotFound),
    /// [`ChannelNotFound`](GraphError::ChannelNotFound),
    /// [`AudioToMidi`](GraphError::AudioToMidi),
    /// [`DuplicateConnection`](GraphError::DuplicateConnection) or [`Cycle`](GraphError::Cycle).
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, keys: syrp_processors::NodeId, synth: syrp_processors::NodeId) {
    /// use syrp_processors::Connection;
    /// graph.connect(mt, Connection::midi(keys, synth)).unwrap();
    /// assert!(graph.connect(mt, Connection::midi(synth, keys)).is_err());
    /// # }
    /// ```
    #[doc(alias = "addConnection")]
    pub fn connect(&mut self, _: &MessageThread<'_>, c: Connection) -> Result<(), GraphError> {
        let mut model = self.shared.model();
        model.check(c)?;
        model.connections.insert(c);
        Ok(())
    }

    /// What [`connect`](Self::connect) would answer, without connecting anything.
    /// ```
    /// # fn f(graph: &syrp_processors::ProcessorGraph, wire: syrp_processors::Connection) {
    /// if let Err(why) = graph.can_connect(wire) { println!("{why}"); }
    /// # }
    /// ```
    pub fn can_connect(&self, c: Connection) -> Result<(), GraphError> {
        self.shared.model().check(c)
    }

    /// Whether this very connection exists.
    /// ```
    /// # fn f(graph: &syrp_processors::ProcessorGraph, wire: syrp_processors::Connection) -> bool {
    /// graph.is_connected(wire)
    /// # }
    /// ```
    #[must_use]
    pub fn is_connected(&self, c: Connection) -> bool {
        self.shared.model().connections.contains(&c)
    }

    /// Removes a connection, and returns whether it was there.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, wire: syrp_processors::Connection) {
    /// graph.disconnect(mt, wire);
    /// assert!(!graph.is_connected(wire));
    /// # }
    /// ```
    #[doc(alias = "removeConnection")]
    pub fn disconnect(&mut self, _: &MessageThread<'_>, c: Connection) -> bool {
        self.shared.model().connections.remove(&c)
    }

    /// Removes every connection to and from a node, and returns how many there were.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::NodeId) {
    /// graph.disconnect_node(mt, id);
    /// assert_eq!(graph.disconnect_node(mt, id), 0);
    /// # }
    /// ```
    pub fn disconnect_node(&mut self, _: &MessageThread<'_>, id: NodeId) -> usize {
        let mut model = self.shared.model();
        let before = model.connections.len();
        model.connections.retain(|c| !c.touches(id));
        before - model.connections.len()
    }

    /// Every connection, in their sort order.
    /// ```
    /// # fn f(graph: &syrp_processors::ProcessorGraph) {
    /// for wire in graph.connections() { println!("{wire}"); }
    /// # }
    /// ```
    #[doc(alias = "getConnections")]
    #[must_use]
    pub fn connections(&self) -> Vec<Connection> {
        self.shared.model().connections.iter().copied().collect()
    }
}

impl fmt::Debug for ProcessorGraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let model = self.shared.model();
        f.debug_struct("ProcessorGraph")
            .field("nodes", &model.nodes)
            .field("connections", &model.connections)
            .finish_non_exhaustive()
    }
}
