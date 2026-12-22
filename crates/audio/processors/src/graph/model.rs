// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ProcessorGraph`]: the nodes and connections, edited on the message thread.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_audio_api::BusLayout;
use syrp_loop_api::MessageThread;
use syrp_plugin_api::Processor;

use super::cell::{NodeCell, NodeRuntime};
use super::io::default_layout;
use super::plan::RenderPlan;
use super::{Connection, GraphError, GraphNode, GraphProcessor, IoNode, NodeId};
use crate::ProcessorRuntime;

/// A node, with its runtime unless it is an I/O node.
#[derive(Debug)]
struct Entry {
    info: GraphNode,
    cell: Option<Arc<NodeCell>>,
}

/// The nodes and connections.
#[derive(Debug)]
pub(super) struct Model {
    pub(super) layout: BusLayout,
    nodes: BTreeMap<NodeId, Entry>,
    connections: BTreeSet<Connection>,
    /// Every id a node has or had.
    used: BTreeSet<NodeId>,
    /// Goes up with every edit that calls for a new plan.
    revision: u64,
    /// The revision of the last plan, 0 before the first one.
    compiled: u64,
    /// The last plan that was compiled.
    plan: Option<Arc<RenderPlan>>,
}

impl Model {
    fn unused_id(&self) -> NodeId {
        let last = self.used.last().map_or(0, |id| id.get());
        // After the highest id there is, it takes a search for a gap.
        let mut candidates = last.checked_add(1).into_iter().chain(1..=u64::MAX);
        let free = candidates.find(|id| !self.used.contains(&NodeId::new(*id)));
        NodeId::new(free.unwrap_or_default())
    }

    fn insert(&mut self, info: GraphNode, cell: Option<Arc<NodeCell>>) {
        self.used.insert(info.id());
        self.nodes.insert(info.id(), Entry { info, cell });
        self.touch();
    }

    fn touch(&mut self) {
        self.revision += 1;
    }

    /// Whether both ends exist and are of one kind.
    fn check_ends(&self, c: Connection) -> Result<(), GraphError> {
        let node = |id| self.nodes.get(&id).ok_or(GraphError::NodeNotFound(id));
        let (from, to) = (node(c.from().node())?, node(c.to().node())?);
        if !from.info.ports().has_output(c.from()) {
            return Err(GraphError::ChannelNotFound(c.from()));
        }
        if !to.info.ports().has_input(c.to()) {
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

/// What a graph shares with its processor.
#[derive(Debug)]
pub(super) struct Shared {
    model: Mutex<Model>,
    has_processor: AtomicBool,
}

impl Shared {
    /// Never on the rendering thread.
    pub(super) fn model(&self) -> MutexGuard<'_, Model> {
        // No edit leaves the model half done when something in it panics.
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn release_processor(&self) {
        self.has_processor.store(false, Ordering::Release);
    }
}

/// Processors joined by audio and MIDI connections, which together act as one processor.
///
/// The graph is edited on the message thread. The sound comes from its [`GraphProcessor`],
/// made by [`create_processor`](Self::create_processor), which a host moves to the audio
/// thread.
///
/// A connection joins one output channel to one input channel, or the MIDI output of a node to
/// the MIDI input of another. Outputs may feed several inputs, and what arrives at one input is
/// added together. Connections never form a cycle.
///
/// Dropping the graph leaves its processor as it is; it only cannot be edited any more.
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_audio_api::ProcessConfig;
/// use syrp_plugin_api::*;
/// use syrp_processors::{Connection, IoNode, ProcessorGraph};
///
/// struct Reverb;
/// impl Processor for Reverb {
///     fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) }
///     fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
/// }
///
/// let mut graph = ProcessorGraph::new(mt);
/// let input = graph.add_io(mt, IoNode::audio_input());
/// let reverb = graph.add(mt, Box::new(Reverb)).unwrap();
/// let output = graph.add_io(mt, IoNode::audio_output());
/// for channel in 0..2 {
///     graph.connect(mt, Connection::audio(input, channel, reverb, channel)).unwrap();
///     graph.connect(mt, Connection::audio(reverb, channel, output, channel)).unwrap();
/// }
/// // Back into the reverb would be a cycle.
/// assert!(graph.connect(mt, Connection::audio(reverb, 0, reverb, 1)).is_err());
/// # });
/// ```
#[doc(alias = "AudioProcessorGraph")]
pub struct ProcessorGraph {
    shared: Arc<Shared>,
    /// Edits belong to the message thread, so the graph stays there.
    _not_send: PhantomData<*const ()>,
}

impl ProcessorGraph {
    /// An empty graph with a stereo input and a stereo output bus. It has no nodes yet, not
    /// even for its own inputs and outputs: add those with [`add_io`](Self::add_io).
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// let graph = syrp_processors::ProcessorGraph::new(mt);
    /// assert!(graph.nodes().is_empty());
    /// # });
    /// ```
    #[must_use]
    pub fn new(_: &MessageThread<'_>) -> Self {
        let model = Model {
            layout: default_layout(),
            nodes: BTreeMap::new(),
            connections: BTreeSet::new(),
            used: BTreeSet::new(),
            revision: 1,
            compiled: 0,
            plan: None,
        };
        Self {
            shared: Arc::new(Shared {
                model: Mutex::new(model),
                has_processor: AtomicBool::new(false),
            }),
            _not_send: PhantomData,
        }
    }

    /// Makes the processor that renders this graph.
    ///
    /// There is one at a time: fails with [`GraphError::ProcessorExists`] until the last one
    /// has been dropped.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// let mut graph = syrp_processors::ProcessorGraph::new(mt);
    /// let processor = graph.create_processor(mt).unwrap();
    /// assert!(graph.create_processor(mt).is_err());
    /// drop(processor);
    /// assert!(graph.create_processor(mt).is_ok());
    /// # });
    /// ```
    pub fn create_processor(
        &mut self,
        _: &MessageThread<'_>,
    ) -> Result<GraphProcessor, GraphError> {
        // `Acquire` pairs with the `Release` in `release_processor`.
        if self.shared.has_processor.swap(true, Ordering::Acquire) {
            return Err(GraphError::ProcessorExists);
        }
        Ok(GraphProcessor::new(Arc::clone(&self.shared)))
    }

    /// The graph's own buses.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// assert_eq!(syrp_processors::ProcessorGraph::new(mt).layout().input_channels(), 2);
    /// # });
    /// ```
    #[must_use]
    pub fn layout(&self) -> BusLayout {
        self.shared.model().layout.clone()
    }

    /// Changes the graph's own buses, and with them the channels of its audio I/O nodes.
    ///
    /// Connections to channels that are gone stay in place without effect, and work again if the
    /// channels come back. [`remove_illegal_connections`](Self::remove_illegal_connections)
    /// drops them.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_audio_api::{BusLayout, ChannelSet};
    /// use syrp_processors::{IoNode, ProcessorGraph};
    /// let mut graph = ProcessorGraph::new(mt);
    /// let output = graph.add_io(mt, IoNode::audio_output());
    /// graph.set_layout(mt, BusLayout::new().with_output("Out", ChannelSet::surround_5_1()));
    /// assert_eq!(graph.node(output).unwrap().layout().input_channels(), 6);
    /// # });
    /// ```
    #[doc(alias = "setPlayConfigDetails")]
    pub fn set_layout(&mut self, _: &MessageThread<'_>, layout: BusLayout) {
        let mut model = self.shared.model();
        for node in model.nodes.values_mut() {
            node.info.follow_layout(&layout);
        }
        model.layout = layout;
        model.touch();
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
    /// The graph prepares the runtime itself when needed, whether or not it is prepared now.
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
        self.shared.model().insert(info, Some(cell));
    }

    /// Adds a node for one of the graph's own inputs or outputs.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_processors::{IoNode, ProcessorGraph};
    /// let mut graph = ProcessorGraph::new(mt);
    /// let keys = graph.add_io(mt, IoNode::midi_input());
    /// assert_eq!(graph.node(keys).unwrap().io(), Some(IoNode::midi_input()));
    /// # });
    /// ```
    pub fn add_io(&mut self, _: &MessageThread<'_>, io: IoNode) -> NodeId {
        let mut model = self.shared.model();
        let id = model.unused_id();
        let info = GraphNode::new_io(id, io, &model.layout);
        model.insert(info, None);
        id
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
        if removed.is_some() {
            model.touch();
        }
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

    /// Turns a node's bypass on or off, from the next block on.
    ///
    /// Fails with [`GraphError::NodeNotFound`] if there is no such node or it is an I/O node.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::NodeId) {
    /// graph.set_node_bypassed(mt, id, true).unwrap();
    /// assert!(graph.node(id).unwrap().is_bypassed());
    /// # }
    /// ```
    #[doc(alias = "setBypassed")]
    pub fn set_node_bypassed(
        &mut self,
        _: &MessageThread<'_>,
        id: NodeId,
        bypassed: bool,
    ) -> Result<(), GraphError> {
        let model = self.shared.model();
        let bypass = model.nodes.get(&id).and_then(|node| node.info.bypass());
        bypass
            .ok_or(GraphError::NodeNotFound(id))?
            .set_bypassed(bypassed);
        Ok(())
    }

    /// Lends a node's runtime to `f`, for everything the graph has no method for: changing its
    /// layout or name, saving its state, or reaching the processor itself.
    ///
    /// `P` is the type the runtime was added with: `dyn Processor` for a node from
    /// [`add`](Self::add). Returns `None`, without calling `f`, if there is no such node or its
    /// type is another one.
    ///
    /// The node does not take part in blocks that are rendered while `f` runs, so be quick. As
    /// always, a layout can only be changed after [`release`](ProcessorRuntime::release); the
    /// graph prepares the runtime again.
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
        let cell = self.shared.model().nodes.get(&id)?.cell.clone()?;
        let mut runtime = cell.lock();
        let erased: &mut dyn Any = &mut **runtime;
        let result = f(erased.downcast_mut()?);
        let info = GraphNode::new_processor(id, runtime.facts());
        drop(runtime);
        let mut model = self.shared.model();
        if let Some(node) = model.nodes.get_mut(&id) {
            let same_plan =
                info.layout() == node.info.layout() && info.timing() == node.info.timing();
            node.info = info;
            if !same_plan {
                model.touch();
            }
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
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_processors::{Connection, IoNode, ProcessorGraph};
    /// let mut graph = ProcessorGraph::new(mt);
    /// let (input, output) = (IoNode::midi_input(), IoNode::midi_output());
    /// let (input, output) = (graph.add_io(mt, input), graph.add_io(mt, output));
    /// graph.connect(mt, Connection::midi(input, output)).unwrap();
    /// assert!(graph.connect(mt, Connection::midi(output, input)).is_err());
    /// # });
    /// ```
    #[doc(alias = "addConnection")]
    pub fn connect(&mut self, _: &MessageThread<'_>, c: Connection) -> Result<(), GraphError> {
        let mut model = self.shared.model();
        model.check(c)?;
        model.connections.insert(c);
        model.touch();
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
        let mut model = self.shared.model();
        let removed = model.connections.remove(&c);
        if removed {
            model.touch();
        }
        removed
    }

    /// Removes every connection to and from a node, and returns how many there were.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::NodeId) {
    /// graph.disconnect_node(mt, id);
    /// assert_eq!(graph.disconnect_node(mt, id), 0);
    /// # }
    /// ```
    pub fn disconnect_node(&mut self, _: &MessageThread<'_>, id: NodeId) -> usize {
        self.retain_connections(|_, c| !c.touches(id))
    }

    /// Removes the connections whose channels a layout change took away, and returns how many
    /// there were.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// let mut graph = syrp_processors::ProcessorGraph::new(mt);
    /// assert_eq!(graph.remove_illegal_connections(mt), 0);
    /// # });
    /// ```
    pub fn remove_illegal_connections(&mut self, _: &MessageThread<'_>) -> usize {
        self.retain_connections(|model, c| model.check_ends(c).is_ok())
    }

    fn retain_connections(&mut self, keep: impl Fn(&Model, Connection) -> bool) -> usize {
        let mut model = self.shared.model();
        let mut connections = std::mem::take(&mut model.connections);
        let before = connections.len();
        connections.retain(|c| keep(&model, *c));
        let removed = before - connections.len();
        model.connections = connections;
        if removed > 0 {
            model.touch();
        }
        removed
    }

    /// Whether something has changed since the last plan.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_processors::{IoNode, ProcessorGraph};
    /// let mut graph = ProcessorGraph::new(mt);
    /// graph.compile_now(mt).unwrap();
    /// assert!(!graph.needs_compile());
    /// graph.add_io(mt, IoNode::audio_input());
    /// assert!(graph.needs_compile());
    /// # });
    /// ```
    #[must_use]
    pub fn needs_compile(&self) -> bool {
        let model = self.shared.model();
        model.revision > model.compiled
    }

    /// Compiles the graph as it is now into a new [`plan`](Self::plan).
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// let mut graph = syrp_processors::ProcessorGraph::new(mt);
    /// assert!(graph.plan().is_none());
    /// graph.compile_now(mt).unwrap();
    /// assert!(graph.plan().is_some());
    /// # });
    /// ```
    #[doc(alias = "rebuild")]
    pub fn compile_now(&mut self, _: &MessageThread<'_>) -> Result<(), GraphError> {
        let mut model = self.shared.model();
        let nodes: Vec<_> = model.nodes.values().map(|n| n.info.plan_node()).collect();
        let legal = |c: &&Connection| model.check_ends(**c).is_ok();
        let connections: Vec<_> = model.connections.iter().filter(legal).copied().collect();
        model.plan = Some(Arc::new(RenderPlan::new(&nodes, &connections)));
        model.compiled = model.revision;
        Ok(())
    }

    /// The last plan that was compiled.
    /// ```
    /// # fn f(graph: &syrp_processors::ProcessorGraph) {
    /// if let Some(plan) = graph.plan() { println!("{}", plan.describe()); }
    /// # }
    /// ```
    #[must_use]
    pub fn plan(&self) -> Option<Arc<RenderPlan>> {
        self.shared.model().plan.clone()
    }

    /// The latency of the last plan, 0 before the first one.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// assert_eq!(syrp_processors::ProcessorGraph::new(mt).latency_samples(), 0);
    /// # });
    /// ```
    #[must_use]
    pub fn latency_samples(&self) -> u32 {
        self.plan().map_or(0, |plan| plan.latency_samples())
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
