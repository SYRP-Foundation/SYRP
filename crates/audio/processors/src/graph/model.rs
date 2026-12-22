// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ProcessorGraph`]: the nodes and connections, edited on the message thread.

use std::any::Any;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use syrp_audio_api::BusLayout;
use syrp_loop_api::MessageThread;
use syrp_plugin_api::{Processor, Tail};
use syrp_thread::{JobStatus, ThreadPool, ThreadPoolOptions};

use super::cell::{NodeCell, NodeRuntime};
use super::compile::{CompileTicket, Compiler, Garbage, Job, Snapshot};
use super::io::default_layout;
use super::listen::Listeners;
use super::plan::RenderPlan;
use super::{
    Connection, GraphError, GraphEvent, GraphNode, GraphProcessor, IoNode, NodeFactory, NodeId,
};
use crate::{DetailsChange, ProcessorListener, ProcessorNotifier, ProcessorRuntime};

/// A node, with its runtime unless it is an I/O node.
#[derive(Debug)]
struct Entry {
    info: GraphNode,
    cell: Option<Arc<NodeCell>>,
    /// Differs from that of every other node the graph has or had, also of one with the same id.
    serial: u64,
}

/// A node as it is saved and loaded.
type Contents = (GraphNode, Option<Arc<NodeCell>>);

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
    /// The last plan that was compiled.
    plan: Option<Arc<RenderPlan>>,
    /// What to tell the listeners, if there are any.
    pub(super) events: Vec<GraphEvent>,
    pub(super) has_listeners: bool,
}

impl Model {
    pub(super) fn unused_id(&self) -> NodeId {
        let last = self.used.last().map_or(0, |id| id.get());
        // After the highest id there is, it takes a search for a gap.
        let mut candidates = last.checked_add(1).into_iter().chain(1..=u64::MAX);
        let free = candidates.find(|id| !self.used.contains(&NodeId::new(*id)));
        NodeId::new(free.unwrap_or_default())
    }

    fn insert(&mut self, info: GraphNode, cell: Option<Arc<NodeCell>>) {
        let id = info.id();
        self.touch();
        let serial = self.revision;
        self.used.insert(id);
        self.nodes.insert(id, Entry { info, cell, serial });
        self.note(GraphEvent::NodeAdded(id));
    }

    /// The caller drops the runtime where that is safe.
    fn remove(&mut self, id: NodeId) -> Option<Entry> {
        self.retain_connections(|_, c| !c.touches(id));
        let removed = self.nodes.remove(&id)?;
        self.touch();
        self.note(GraphEvent::NodeRemoved(id));
        Some(removed)
    }

    fn connect(&mut self, c: Connection) -> Result<(), GraphError> {
        self.check(c)?;
        self.connections.insert(c);
        self.touch();
        self.note(GraphEvent::Connected(c));
        Ok(())
    }

    fn retain_connections(&mut self, keep: impl Fn(&Model, Connection) -> bool) -> usize {
        let connections = std::mem::take(&mut self.connections);
        let (kept, gone): (_, BTreeSet<_>) = connections.into_iter().partition(|c| keep(self, *c));
        self.connections = kept;
        for c in &gone {
            self.touch();
            self.note(GraphEvent::Disconnected(*c));
        }
        gone.len()
    }

    fn disconnect(&mut self, c: Connection) -> bool {
        let removed = self.connections.remove(&c);
        if removed {
            self.touch();
            self.note(GraphEvent::Disconnected(c));
        }
        removed
    }

    fn note(&mut self, event: GraphEvent) {
        if self.has_listeners {
            self.events.push(event);
        }
    }

    pub(super) fn set_plan(&mut self, plan: Arc<RenderPlan>) {
        let latency = |plan: &RenderPlan| plan.latency_samples();
        let (old, new) = (self.plan.as_deref().map_or(0, latency), latency(&plan));
        self.plan = Some(plan);
        self.note(GraphEvent::PlanCompiled);
        if old != new {
            self.note(GraphEvent::LatencyChanged(new));
        }
    }

    pub(super) fn node_mut(&mut self, id: NodeId) -> Result<&mut GraphNode, GraphError> {
        let node = self.nodes.get_mut(&id);
        node.map(|node| &mut node.info)
            .ok_or(GraphError::NodeNotFound(id))
    }

    /// A copy of all that is saved.
    pub(super) fn contents(&self) -> (BusLayout, Vec<Contents>, Vec<Connection>) {
        let nodes = self.nodes.values();
        (
            self.layout.clone(),
            nodes.map(|n| (n.info.clone(), n.cell.clone())).collect(),
            self.connections.iter().copied().collect(),
        )
    }

    /// Exchanges the whole contents. Returns the old runtimes, and the first error from the
    /// connections, those with an error being left out.
    pub(super) fn replace(
        &mut self,
        layout: BusLayout,
        nodes: Vec<Contents>,
        connections: Vec<Connection>,
    ) -> (Vec<Arc<NodeCell>>, Result<(), GraphError>) {
        let ids: Vec<_> = self.nodes.keys().copied().collect();
        let old = ids.into_iter().filter_map(|id| self.remove(id)?.cell);
        let old = old.collect();
        self.layout = layout;
        // Even if there was nothing before and is nothing now, the layout may be new.
        self.touch();
        for (info, cell) in nodes {
            self.insert(info, cell);
        }
        let mut result = Ok(());
        for c in connections {
            result = result.and(self.connect(c));
        }
        (old, result)
    }

    fn touch(&mut self) {
        self.revision += 1;
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        let nodes = self.nodes.values();
        let legal = |c: &&Connection| self.check_ends(**c).is_ok();
        Snapshot {
            revision: self.revision,
            nodes: nodes
                .map(|node| (node.info.plan_node(), node.cell.clone()))
                .collect(),
            connections: self.connections.iter().filter(legal).copied().collect(),
        }
    }

    /// Notes what a node said when it was prepared.
    pub(super) fn prepared(&mut self, id: NodeId, latency: u32, tail: Tail) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.info.set_timing(latency, tail);
        }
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
pub(super) struct Shared {
    /// Locked before all others.
    factory: Mutex<Option<Box<dyn NodeFactory>>>,
    /// Locked before `model` where both are needed.
    compiler: Mutex<Compiler>,
    model: Mutex<Model>,
    garbage: Mutex<Garbage>,
    has_processor: AtomicBool,
    /// The revision of the last plan, 0 before the first one.
    pub(super) compiled: AtomicU64,
}

impl Shared {
    /// Never on the rendering thread.
    pub(super) fn factory(&self) -> MutexGuard<'_, Option<Box<dyn NodeFactory>>> {
        self.factory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Never on the rendering thread.
    pub(super) fn model(&self) -> MutexGuard<'_, Model> {
        // No edit leaves the model half done when something in it panics.
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a compile to end. Never on the rendering thread.
    pub(super) fn compiler(&self) -> MutexGuard<'_, Compiler> {
        self.compiler.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Never on the rendering thread.
    pub(super) fn garbage(&self) -> MutexGuard<'_, Garbage> {
        self.garbage.lock().unwrap_or_else(PoisonError::into_inner)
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
/// Edits are not heard until the graph is compiled into a [`RenderPlan`], by
/// [`compile_async`](Self::compile_async). The first compile happens by itself when the
/// processor is prepared.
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
    /// Made for the first compile in the background. It is declared before `shared` so that it is
    /// dropped first and waits for its worker: otherwise that could be the last to hold the
    /// nodes, and would drop them on its own thread.
    pool: Option<ThreadPool>,
    pub(super) shared: Arc<Shared>,
    pub(super) listeners: Listeners,
    /// Not `Send`, which keeps the graph on the message thread.
    watched: BTreeMap<NodeId, Watched>,
}

/// A processor node's notifier, and what it said last.
struct Watched {
    /// The [`Entry::serial`] of the node.
    serial: u64,
    /// `None` if the runtime came with one made elsewhere.
    notifier: Option<ProcessorNotifier>,
    news: Rc<Cell<Option<DetailsChange>>>,
}

/// Leaves changed details for the graph to pick up.
struct Watch(Rc<Cell<Option<DetailsChange>>>);

impl ProcessorListener for Watch {
    fn details_changed(&mut self, _: &MessageThread<'_>, change: &DetailsChange) {
        self.0.set(Some(*change));
    }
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
            plan: None,
            events: Vec::new(),
            has_listeners: false,
        };
        Self {
            shared: Arc::new(Shared {
                factory: Mutex::default(),
                compiler: Mutex::new(Compiler::new()),
                model: Mutex::new(model),
                garbage: Mutex::default(),
                has_processor: AtomicBool::new(false),
                compiled: AtomicU64::new(0),
            }),
            listeners: Listeners::default(),
            pool: None,
            watched: BTreeMap::new(),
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
        mt: &MessageThread<'_>,
        id: NodeId,
        processor: Box<dyn Processor>,
    ) -> Result<(), GraphError> {
        // The graph is not shared for editing, so nobody takes the id in between.
        if self.shared.model().used.contains(&id) {
            return Err(GraphError::NodeIdInUse(id));
        }
        self.insert(mt, id, Box::new(ProcessorRuntime::from_box(processor)?));
        Ok(())
    }

    /// Adds a runtime made elsewhere, with its name, layout and parameter values. This is the
    /// way to add a processor with [state of its own](ProcessorRuntime::with_state).
    ///
    /// The graph prepares the runtime itself when needed, whether or not it is prepared now. It
    /// also takes the runtime's [`notifier`](Self::notifier), so drop one you made before.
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
        mt: &MessageThread<'_>,
        runtime: ProcessorRuntime<P>,
    ) -> NodeId {
        let id = self.shared.model().unused_id();
        self.insert(mt, id, Box::new(runtime));
        id
    }

    pub(super) fn insert(
        &mut self,
        mt: &MessageThread<'_>,
        id: NodeId,
        runtime: Box<dyn NodeRuntime>,
    ) {
        let info = GraphNode::new_processor(id, runtime.facts());
        let cell = Arc::new(NodeCell::new(runtime));
        self.shared.model().insert(info, Some(cell));
        self.watch_new_nodes(mt);
    }

    /// Takes the notifiers of nodes that have come since the last call, and drops those of
    /// nodes that are gone.
    pub(super) fn watch_new_nodes(&mut self, mt: &MessageThread<'_>) {
        let model = self.shared.model();
        let serial = |id: &NodeId| Some(model.nodes.get(id)?.serial);
        self.watched
            .retain(|id, watched| serial(id) == Some(watched.serial));
        let new = model.nodes.iter();
        let new = new.filter(|(id, _)| !self.watched.contains_key(id));
        let new: Vec<_> = new
            .filter_map(|(id, node)| Some((*id, node.serial, node.cell.clone()?)))
            .collect();
        drop(model);
        for (id, serial, cell) in new {
            let news = Rc::new(Cell::new(None));
            let notifier = cell.lock().notifier(mt);
            if let Some(notifier) = &notifier {
                notifier.add_listener(mt, Watch(Rc::clone(&news)));
            }
            let watched = Watched {
                serial,
                notifier,
                news,
            };
            self.watched.insert(id, watched);
        }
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
    ///
    /// The processor itself is dropped later, on the message thread, once no plan uses it: here
    /// or by [`dispatch_changes`](Self::dispatch_changes).
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::NodeId) {
    /// assert!(graph.remove(mt, id));
    /// assert!(!graph.remove(mt, id));
    /// # }
    /// ```
    #[doc(alias = "removeNode")]
    pub fn remove(&mut self, _: &MessageThread<'_>, id: NodeId) -> bool {
        let mut model = self.shared.model();
        let Some(removed) = model.remove(id) else {
            return false;
        };
        drop(model);
        self.watched.remove(&id);
        // A plan may still hold it.
        self.shared.garbage().removed.extend(removed.cell);
        self.collect_garbage();
        true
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
        let before = runtime.facts().config;
        let erased: &mut dyn Any = &mut **runtime;
        let result = f(erased.downcast_mut()?);
        let facts = runtime.facts();
        let config = facts.config;
        if config.is_none() || config != before {
            cell.needs_prepare();
        }
        drop(runtime);
        let mut model = self.shared.model();
        if let Some(node) = model.nodes.get_mut(&id) {
            let old = (node.info.layout().clone(), node.info.timing());
            node.info.update(facts);
            if config != before || old != (node.info.layout().clone(), node.info.timing()) {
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
        self.shared.model().connect(c)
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
        self.shared.model().disconnect(c)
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
        model.retain_connections(|_, c| !c.touches(id))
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
        let mut model = self.shared.model();
        model.retain_connections(|model, c| model.check_ends(c).is_ok())
    }

    /// Whether something has changed since the last plan, so that it takes another compile to
    /// hear it. An edit during a compile leaves this true.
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
        self.shared.model().revision > self.shared.compiled.load(Ordering::Relaxed)
    }

    /// Compiles the graph as it is now into a new plan, on a thread of its own, and hands the
    /// plan to the [`GraphProcessor`], which starts it with its next block.
    ///
    /// New nodes are prepared on that thread too, so [`Processor::prepare`] runs there and not
    /// on the message thread. Nodes that are playing already are left alone. If a node cannot be
    /// prepared, the ticket reports [`GraphError::PrepareFailed`] and the last plan plays on.
    ///
    /// While the graph's processor is not prepared, there is no configuration to prepare nodes
    /// for. The plan then shows how the graph would run, and preparing the processor compiles
    /// again.
    ///
    /// Calls [`dispatch_changes`](Self::dispatch_changes) first.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, wire: syrp_processors::Connection) -> Result<(), syrp_processors::GraphError> {
    /// graph.connect(mt, wire)?;
    /// let ticket = graph.compile_async(mt);
    /// # Ok(()) }
    /// ```
    #[doc(alias = "rebuild")]
    pub fn compile_async(&mut self, mt: &MessageThread<'_>) -> CompileTicket {
        self.dispatch_changes(mt);
        let snapshot = self.shared.model().snapshot();
        let (mut job, ticket) = Job::new(Arc::clone(&self.shared), snapshot);
        if self.pool.is_none() {
            let options = ThreadPoolOptions {
                num_threads: 1,
                thread_name: "Graph compiler".into(),
                ..ThreadPoolOptions::default()
            };
            self.pool = ThreadPool::new(options).ok();
        }
        match &self.pool {
            Some(pool) => {
                pool.add_fn(move |_| {
                    job.run();
                    JobStatus::Finished
                });
            }
            // Without a thread it has to happen here.
            None => job.run(),
        }
        ticket
    }

    /// [`compile_async`](Self::compile_async) on this thread, done when it returns. For tests
    /// and offline rendering.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// let mut graph = syrp_processors::ProcessorGraph::new(mt);
    /// assert!(graph.plan().is_none());
    /// graph.compile_now(mt).unwrap();
    /// assert!(graph.plan().is_some());
    /// # });
    /// ```
    pub fn compile_now(&mut self, mt: &MessageThread<'_>) -> Result<(), GraphError> {
        self.dispatch_changes(mt);
        let snapshot = self.shared.model().snapshot();
        self.shared.compile(snapshot)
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

    /// Does the graph's regular work on the message thread; call it often, for example from a
    /// timer.
    ///
    /// It has each node's [`notifier`](Self::notifier) tell its listeners what changed. A node
    /// whose latency or tail has changed makes the graph [need a compile](Self::needs_compile).
    /// Plans and nodes that the audio thread no longer uses are dropped. The graph's own
    /// [listeners](Self::add_listener) hear what has happened to it.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>) {
    /// graph.dispatch_changes(mt);
    /// if graph.needs_compile() { graph.compile_async(mt); }
    /// # }
    /// ```
    pub fn dispatch_changes(&mut self, mt: &MessageThread<'_>) {
        self.watch_new_nodes(mt);
        for (id, watched) in &self.watched {
            if let Some(notifier) = &watched.notifier {
                notifier.dispatch_changes(mt);
            }
            let Some(news) = watched.news.take() else {
                continue;
            };
            let mut model = self.shared.model();
            if let Some(node) = model.nodes.get_mut(id) {
                let before = node.info.timing();
                let (latency, tail): (u32, Tail) = (
                    news.latency().unwrap_or(before.0),
                    news.tail().unwrap_or(before.1),
                );
                // `prepare` changes them too, but the plan knows about that.
                if (latency, tail) != before {
                    node.info.set_timing(latency, tail);
                    model.touch();
                }
            }
        }
        self.collect_garbage();
        let events = std::mem::take(&mut self.shared.model().events);
        self.listeners.call(mt, &events);
    }

    fn collect_garbage(&self) {
        let free = self.shared.garbage().collect();
        // Outside the lock: this runs the processors' own `drop`.
        drop(free);
    }

    /// The notifier of a node's runtime, to add listeners to. The graph dispatches it, in
    /// [`dispatch_changes`](Self::dispatch_changes).
    ///
    /// `None` if there is no such node, for an I/O node, or if the runtime already had a
    /// notifier when it was added. The graph hears nothing of a changing latency in that case.
    /// ```
    /// # fn f(graph: &syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::NodeId, view: impl syrp_processors::ProcessorListener + 'static) {
    /// if let Some(notifier) = graph.notifier(id) { notifier.add_listener(mt, view); }
    /// # }
    /// ```
    #[must_use]
    pub fn notifier(&self, id: NodeId) -> Option<&ProcessorNotifier> {
        self.watched.get(&id)?.notifier.as_ref()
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
