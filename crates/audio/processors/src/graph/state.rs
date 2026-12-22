// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Saving a graph, and building it again through a [`NodeFactory`].

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use syrp_audio_api::{Bus, BusLayout, ChannelSet};
use syrp_loop_api::MessageThread;
use syrp_plugin_api::{PluginError, PluginState, Processor, StateEnvelope};

use super::cell::{NodeCell, NodeRuntime};
use super::model::Shared;
use super::{
    Connection, GraphError, GraphNode, GraphProcessor, IoNode, NodeChannel, NodeId, ProcessorGraph,
};
use crate::{ProcessorError, ProcessorRuntime};

/// The version of the payload layout, which `ProcessorGraph::save` documents.
const VERSION: u32 = 1;

/// Stands for MIDI where the channel of a connection is stored.
const MIDI: u32 = u32::MAX;

/// The most channels a stored layout may have each way, so that a damaged one cannot ask for
/// any amount of memory.
const MAX_CHANNELS: u64 = 1 << 16;

const MALFORMED: GraphError =
    GraphError::Processor(ProcessorError::Plugin(PluginError::StateMalformed));
const TOO_BIG: GraphError =
    GraphError::Processor(ProcessorError::Plugin(PluginError::AllocationFailed));

/// A node on its way into a graph: a [`ProcessorRuntime`] of any processor, made with `into()`.
/// ```
/// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
/// use syrp_processors::{NewNode, ProcessorRuntime};
/// let node: NewNode = ProcessorRuntime::new(P)?.into();
/// # Ok::<(), syrp_processors::ProcessorError>(())
/// ```
pub struct NewNode(Box<dyn NodeRuntime>);

impl<P: Processor + ?Sized> From<ProcessorRuntime<P>> for NewNode {
    fn from(runtime: ProcessorRuntime<P>) -> Self {
        Self(Box::new(runtime))
    }
}

impl fmt::Debug for NewNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NewNode")
    }
}

/// Makes the processors of a graph that is loaded, by the keys they were saved with.
///
/// What a key means is up to the application: the name of a built-in effect, or the identifier
/// of a plugin. Any `FnMut(&str) -> Result<Option<NewNode>, ProcessorError> + Send` is a factory.
/// ```
/// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct Gain; impl Processor for Gain { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_processors::{ProcessorGraph, ProcessorRuntime};
/// let mut graph = ProcessorGraph::new(mt);
/// graph.set_factory(mt, |key: &str| match key {
///     "gain" => Ok(Some(ProcessorRuntime::new(Gain)?.into())),
///     _ => Ok(None),
/// });
/// let id = graph.add_from_factory(mt, "gain").unwrap();
/// assert_eq!(graph.node(id).unwrap().key(), Some("gain"));
/// # });
/// ```
pub trait NodeFactory: Send {
    /// A new node for `key`, or `None` if there is no such key. Message thread.
    /// ```
    /// # fn f(factory: &mut dyn syrp_processors::NodeFactory) {
    /// assert!(matches!(factory.create("no such key"), Ok(None)));
    /// # }
    /// ```
    fn create(&mut self, key: &str) -> Result<Option<NewNode>, ProcessorError>;
}

impl<F> NodeFactory for F
where
    F: FnMut(&str) -> Result<Option<NewNode>, ProcessorError> + Send,
{
    fn create(&mut self, key: &str) -> Result<Option<NewNode>, ProcessorError> {
        self(key)
    }
}

/// Keys, positions and state.
impl ProcessorGraph {
    /// Sets what makes the nodes when a state is loaded, in place of the last factory.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, plugins: impl syrp_processors::NodeFactory + 'static) {
    /// graph.set_factory(mt, plugins);
    /// # }
    /// ```
    pub fn set_factory(&mut self, _: &MessageThread<'_>, factory: impl NodeFactory + 'static) {
        *self.shared.factory() = Some(Box::new(factory));
    }

    /// Has the factory make a node for `key` and adds it.
    ///
    /// Fails with [`GraphError::UnknownKey`], also if there is no factory, or with the
    /// factory's own error.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// let mut graph = syrp_processors::ProcessorGraph::new(mt);
    /// assert!(graph.add_from_factory(mt, "gain").is_err());
    /// # });
    /// ```
    pub fn add_from_factory(
        &mut self,
        mt: &MessageThread<'_>,
        key: &str,
    ) -> Result<NodeId, GraphError> {
        let id = self.shared.model().unused_id();
        let NewNode(runtime) = self.shared.create(id, key)?;
        self.insert(mt, id, runtime);
        self.set_node_key(mt, id, key)?;
        Ok(id)
    }

    /// Sets the key by which the factory can make this node again. A processor node needs one
    /// for the graph to be saved.
    ///
    /// Fails with [`GraphError::NodeNotFound`] if there is no such node.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::NodeId) {
    /// graph.set_node_key(mt, id, "reverb").unwrap();
    /// # }
    /// ```
    pub fn set_node_key(
        &mut self,
        _: &MessageThread<'_>,
        id: NodeId,
        key: &str,
    ) -> Result<(), GraphError> {
        self.shared.model().node_mut(id)?.set_key(key);
        Ok(())
    }

    /// Notes where an editor shows this node. The graph only keeps and saves it.
    ///
    /// Fails with [`GraphError::NodeNotFound`] if there is no such node.
    /// ```
    /// # fn f(graph: &mut syrp_processors::ProcessorGraph, mt: &syrp_loop_api::MessageThread<'_>, id: syrp_processors::NodeId) {
    /// graph.set_node_position(mt, id, (0.25, 0.5)).unwrap();
    /// assert_eq!(graph.node(id).unwrap().position(), Some((0.25, 0.5)));
    /// # }
    /// ```
    pub fn set_node_position(
        &mut self,
        _: &MessageThread<'_>,
        id: NodeId,
        position: (f64, f64),
    ) -> Result<(), GraphError> {
        self.shared.model().node_mut(id)?.set_position(position);
        Ok(())
    }

    /// Saves the graph: its layout, its nodes with their keys, positions, layouts, bypass and
    /// [state](ProcessorRuntime::save_state), and its connections.
    ///
    /// The result is a [`StateEnvelope`] at version 1. Its payload is little-endian without
    /// padding. Texts are a length (`u32`) and UTF-8. A layout is the number of input buses
    /// (`u32`) and for each its name, the name of its channel set and its channel count (`u32`),
    /// then the same for the outputs. The payload has:
    /// - the graph's layout;
    /// - the number of nodes (`u32`), and for each its id (`u64`), a byte for its kind (0 for a
    ///   processor, 1 to 4 for audio input, audio output, MIDI input and MIDI output), and a byte
    ///   that is 1 if its position (two `f64`) follows and 0 if not. A processor goes on with its
    ///   key, a byte that is 1 if it is bypassed, its layout, and the length (`u64`) and the bytes
    ///   of its own state;
    /// - the number of connections (`u32`), and for each the node (`u64`) and channel (`u32`) it
    ///   comes from and those it goes to. The highest channel number stands for MIDI.
    ///
    /// This is Syrp's format, not JUCE's. Listeners and the names given to runtimes are not
    /// part of it.
    ///
    /// Fails with [`GraphError::KeyMissing`] if a processor has no
    /// [key](Self::set_node_key), or if the state of one cannot be saved. Each processor is
    /// silent for the blocks rendered while its own state is being saved.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// use syrp_processors::{IoNode, ProcessorGraph};
    /// let mut graph = ProcessorGraph::new(mt);
    /// let input = graph.add_io(mt, IoNode::audio_input());
    /// let blob = graph.save().unwrap();
    /// let mut other = ProcessorGraph::new(mt);
    /// other.load(mt, &blob).unwrap();
    /// assert!(other.node(input).is_some());
    /// # });
    /// ```
    #[doc(alias = "getStateInformation")]
    pub fn save(&self) -> Result<Vec<u8>, GraphError> {
        let mut blob = Vec::new();
        StateEnvelope::write(VERSION, &self.shared.save()?, &mut blob);
        Ok(blob)
    }

    /// Replaces everything in the graph by what [`save`](Self::save) saved, with the ids the
    /// nodes had then. As after any edit, it takes a compile to hear it.
    ///
    /// Fails with [`PluginError::StateMalformed`] or [`PluginError::StateTooNew`], and then
    /// changes nothing, if `blob` cannot be read.
    ///
    /// Every other error leaves the graph loaded but for the part that failed, and only the
    /// first is returned:
    /// - [`GraphError::UnknownKey`] and [`GraphError::NodeFailed`] for a node the factory does
    ///   not know or could not make. The node and its connections are left out.
    /// - [`GraphError::NodeStateFailed`] for a node that refuses its layout or state. It is
    ///   there, with those it has by default.
    /// - The errors of [`connect`](Self::connect), for a connection that is left out.
    /// ```
    /// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
    /// let mut graph = syrp_processors::ProcessorGraph::new(mt);
    /// assert!(graph.load(mt, b"not a state").is_err());
    /// # });
    /// ```
    #[doc(alias = "setStateInformation")]
    pub fn load(&mut self, mt: &MessageThread<'_>, blob: &[u8]) -> Result<(), GraphError> {
        let envelope = StateEnvelope::parse(blob).map_err(ProcessorError::Plugin)?;
        let result = self.shared.load(envelope.version(), envelope.payload());
        self.watch_new_nodes(mt);
        result
    }
}

/// [`ProcessorGraph::save`] and [`load`](ProcessorGraph::load) for code that takes any
/// [`PluginState`]. A [`GraphError`] becomes the closest [`PluginError`].
impl PluginState for ProcessorGraph {
    fn state_version(&self) -> u32 {
        VERSION
    }

    fn save_state(&self, out: &mut Vec<u8>) -> Result<(), PluginError> {
        out.extend(self.shared.save()?);
        Ok(())
    }

    fn load_state(&mut self, version: u32, data: &[u8]) -> Result<(), PluginError> {
        Ok(self.shared.load(version, data)?)
    }
}

/// The state of the whole graph, so that a graph can be saved as a node of another, or as a
/// plugin: make its runtime with [`with_state`](ProcessorRuntime::with_state).
///
/// A processor that is prepared compiles the graph it has loaded right away.
impl PluginState for GraphProcessor {
    fn state_version(&self) -> u32 {
        VERSION
    }

    fn save_state(&self, out: &mut Vec<u8>) -> Result<(), PluginError> {
        out.extend(self.shared.save()?);
        Ok(())
    }

    fn load_state(&mut self, version: u32, data: &[u8]) -> Result<(), PluginError> {
        let result = self.shared.load(version, data);
        let snapshot = self.shared.model().snapshot();
        let compiled = self.shared.compile(snapshot);
        Ok(result.and(compiled)?)
    }
}

/// A processor as it was saved.
struct SavedProcessor<'a> {
    key: &'a str,
    bypassed: bool,
    layout: BusLayout,
    state: &'a [u8],
}

enum SavedKind<'a> {
    Io(IoNode),
    Processor(SavedProcessor<'a>),
}

struct SavedNode<'a> {
    id: NodeId,
    position: Option<(f64, f64)>,
    kind: SavedKind<'a>,
}

/// A payload checked from end to end.
struct Saved<'a> {
    layout: BusLayout,
    nodes: Vec<SavedNode<'a>>,
    connections: Vec<Connection>,
}

impl Shared {
    /// Has the factory make what is to be `node`.
    fn create(&self, node: NodeId, key: &str) -> Result<NewNode, GraphError> {
        let mut factory = self.factory();
        let factory = factory.as_mut().ok_or(GraphError::UnknownKey(node))?;
        let made = factory.create(key);
        made.map_err(|error| GraphError::NodeFailed { node, error })?
            .ok_or(GraphError::UnknownKey(node))
    }

    fn save(&self) -> Result<Vec<u8>, GraphError> {
        // The model is not locked while processors save, as they may take their time.
        let (layout, nodes, connections) = self.model().contents();
        let mut out = Vec::new();
        write_layout(&mut out, &layout)?;
        write_len(&mut out, nodes.len())?;
        for (info, cell) in nodes {
            out.extend(info.id().get().to_le_bytes());
            let kind = info.io().map_or(0, |io| 1 + io.kind() as u8);
            out.extend([kind, info.position().is_some().into()]);
            if let Some((x, y)) = info.position() {
                out.extend(x.to_le_bytes());
                out.extend(y.to_le_bytes());
            }
            if let Some(cell) = cell {
                let key = info.key().ok_or(GraphError::KeyMissing(info.id()))?;
                write_text(&mut out, key)?;
                out.push(info.is_bypassed().into());
                write_layout(&mut out, info.layout())?;
                let state = cell.lock().save_state()?;
                out.extend((state.len() as u64).to_le_bytes());
                out.extend(state);
            }
        }
        write_len(&mut out, connections.len())?;
        for wire in connections {
            for end in [wire.from(), wire.to()] {
                let channel = end.channel().map_or(Ok(MIDI), u32::try_from);
                out.extend(end.node().get().to_le_bytes());
                out.extend(channel.map_err(|_| TOO_BIG)?.to_le_bytes());
            }
        }
        Ok(out)
    }

    fn load(&self, version: u32, payload: &[u8]) -> Result<(), GraphError> {
        match version {
            VERSION => {}
            0 => return Err(MALFORMED),
            _ => return Err(ProcessorError::Plugin(PluginError::StateTooNew).into()),
        }
        let saved = parse(payload)?;
        let mut result = Ok(());
        let mut nodes = Vec::new();
        for node in saved.nodes {
            let (mut info, cell) = match node.kind {
                SavedKind::Io(io) => (GraphNode::new_io(node.id, io, &saved.layout), None),
                SavedKind::Processor(processor) => match self.build(node.id, &processor) {
                    Ok((info, cell, loaded)) => {
                        result = result.and(loaded);
                        (info, Some(cell))
                    }
                    Err(error) => {
                        result = result.and(Err(error));
                        continue;
                    }
                },
            };
            if let Some(position) = node.position {
                info.set_position(position);
            }
            nodes.push((info, cell));
        }
        let mut model = self.model();
        let (old, connected) = model.replace(saved.layout, nodes, saved.connections);
        drop(model);
        // A plan may still hold them.
        let mut garbage = self.garbage();
        garbage.removed.extend(old);
        let free = garbage.collect();
        drop(garbage);
        drop(free);
        result.and(connected)
    }

    /// The last result is that of the layout and state, without which the node still works.
    #[expect(clippy::type_complexity, reason = "one caller takes it apart at once")]
    fn build(
        &self,
        id: NodeId,
        saved: &SavedProcessor<'_>,
    ) -> Result<(GraphNode, Arc<NodeCell>, Result<(), GraphError>), GraphError> {
        let NewNode(mut runtime) = self.create(id, saved.key)?;
        let layout = runtime.set_layout(&saved.layout);
        let loaded = layout.and(runtime.load_state(saved.state));
        let mut info = GraphNode::new_processor(id, runtime.facts());
        info.set_key(saved.key);
        if let Some(bypass) = info.bypass() {
            bypass.set_bypassed(saved.bypassed);
        }
        let loaded = loaded.map_err(|error| GraphError::NodeStateFailed { node: id, error });
        Ok((info, Arc::new(NodeCell::new(runtime)), loaded))
    }
}

fn write_len(out: &mut Vec<u8>, len: usize) -> Result<(), GraphError> {
    let len = u32::try_from(len).map_err(|_| TOO_BIG)?;
    out.extend(len.to_le_bytes());
    Ok(())
}

fn write_text(out: &mut Vec<u8>, text: &str) -> Result<(), GraphError> {
    write_len(out, text.len())?;
    out.extend(text.as_bytes());
    Ok(())
}

fn write_layout(out: &mut Vec<u8>, layout: &BusLayout) -> Result<(), GraphError> {
    for buses in [layout.inputs(), layout.outputs()] {
        write_len(out, buses.len())?;
        for bus in buses {
            write_text(out, bus.name())?;
            write_text(out, bus.channel_set().name())?;
            write_len(out, bus.channel_count())?;
        }
    }
    Ok(())
}

/// Reads fields off the front of a payload; every read past the end is `MALFORMED`.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: u64) -> Result<&'a [u8], GraphError> {
        let len = usize::try_from(len).map_err(|_| MALFORMED)?;
        let (head, rest) = self.0.split_at_checked(len).ok_or(MALFORMED)?;
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], GraphError> {
        let (head, rest) = self.0.split_first_chunk().ok_or(MALFORMED)?;
        self.0 = rest;
        Ok(*head)
    }

    fn u32(&mut self) -> Result<u32, GraphError> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, GraphError> {
        self.array().map(u64::from_le_bytes)
    }

    fn flag(&mut self) -> Result<bool, GraphError> {
        match self.array()? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(MALFORMED),
        }
    }

    fn text(&mut self) -> Result<&'a str, GraphError> {
        let len = self.u32()?;
        std::str::from_utf8(self.bytes(len.into())?).map_err(|_| MALFORMED)
    }

    fn buses(&mut self) -> Result<Vec<Bus>, GraphError> {
        // Counts are not trusted for sizing: a wrong one runs into the end of the data.
        let (mut buses, mut total) = (Vec::new(), 0);
        for _ in 0..self.u32()? {
            let name = self.text()?;
            let set = channel_set(self.text()?, self.u32()?)?;
            total += set.channel_count() as u64;
            if total > MAX_CHANNELS {
                return Err(MALFORMED);
            }
            buses.push(Bus::new(name, set));
        }
        Ok(buses)
    }

    fn layout(&mut self) -> Result<BusLayout, GraphError> {
        let mut layout = BusLayout::new();
        for bus in self.buses()? {
            layout = layout.with_input(bus.name(), bus.channel_set());
        }
        for bus in self.buses()? {
            layout = layout.with_output(bus.name(), bus.channel_set());
        }
        Ok(layout)
    }

    fn node(&mut self) -> Result<SavedNode<'a>, GraphError> {
        let id = NodeId::new(self.u64()?);
        let [kind] = self.array()?;
        let position = if self.flag()? {
            let x = f64::from_le_bytes(self.array()?);
            Some((x, f64::from_le_bytes(self.array()?)))
        } else {
            None
        };
        let kind = match kind {
            0 => SavedKind::Processor(SavedProcessor {
                key: self.text()?,
                bypassed: self.flag()?,
                layout: self.layout()?,
                state: {
                    let len = self.u64()?;
                    self.bytes(len)?
                },
            }),
            1 => SavedKind::Io(IoNode::audio_input()),
            2 => SavedKind::Io(IoNode::audio_output()),
            3 => SavedKind::Io(IoNode::midi_input()),
            4 => SavedKind::Io(IoNode::midi_output()),
            _ => return Err(MALFORMED),
        };
        Ok(SavedNode { id, position, kind })
    }

    fn end(&mut self) -> Result<NodeChannel, GraphError> {
        let node = NodeId::new(self.u64()?);
        Ok(match self.u32()? {
            MIDI => NodeChannel::midi(node),
            channel => NodeChannel::audio(node, usize::try_from(channel).map_err(|_| MALFORMED)?),
        })
    }
}

fn channel_set(name: &str, channels: u32) -> Result<ChannelSet, GraphError> {
    let sets = [
        ChannelSet::disabled(),
        ChannelSet::mono(),
        ChannelSet::stereo(),
        ChannelSet::lcr(),
        ChannelSet::quadraphonic(),
        ChannelSet::surround_5_0(),
        ChannelSet::surround_5_1(),
        ChannelSet::surround_6_0(),
        ChannelSet::surround_6_1(),
        ChannelSet::surround_7_0(),
        ChannelSet::surround_7_1(),
        ChannelSet::surround_7_1_4(),
        ChannelSet::discrete(channels),
    ];
    let found = sets.into_iter().find(|set| set.name() == name);
    found
        .filter(|set| u32::try_from(set.channel_count()) == Ok(channels))
        .ok_or(MALFORMED)
}

fn parse(payload: &[u8]) -> Result<Saved<'_>, GraphError> {
    let mut reader = Reader(payload);
    let layout = reader.layout()?;
    let (mut nodes, mut ids) = (Vec::new(), BTreeSet::new());
    for _ in 0..reader.u32()? {
        let node = reader.node()?;
        if !ids.insert(node.id) {
            return Err(MALFORMED);
        }
        nodes.push(node);
    }
    let mut connections = Vec::new();
    for _ in 0..reader.u32()? {
        let wire = Connection::new(reader.end()?, reader.end()?);
        if !ids.contains(&wire.from().node()) || !ids.contains(&wire.to().node()) {
            return Err(MALFORMED);
        }
        connections.push(wire);
    }
    if !reader.0.is_empty() {
        return Err(MALFORMED);
    }
    Ok(Saved {
        layout,
        nodes,
        connections,
    })
}
