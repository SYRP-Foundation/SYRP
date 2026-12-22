// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`RenderPlan`]: a graph's topology turned into a flat list of steps.

use std::fmt::Write;
use std::ops::Range;

use syrp_plugin_api::Tail;

use super::{Connection, IoKind, IoNode, NodeId};

/// What the plan needs to know about a node.
#[derive(Debug, Clone, Copy)]
pub(super) struct PlanNode {
    pub(super) id: NodeId,
    pub(super) io: Option<IoNode>,
    pub(super) inputs: usize,
    pub(super) outputs: usize,
    pub(super) latency: u32,
    pub(super) tail: Tail,
}

impl PlanNode {
    /// Slots the node works in: its inputs, replaced by its outputs.
    fn width(&self) -> usize {
        self.inputs.max(self.outputs)
    }

    pub(super) fn is_io(&self, kind: IoKind) -> bool {
        self.io.is_some_and(|io| io.kind() == kind)
    }

    fn is_output(&self) -> bool {
        self.is_io(IoKind::AudioOutput) || self.is_io(IoKind::MidiOutput)
    }
}

/// One thing to do. Slots hold one channel of one block each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// Silences a slot.
    Clear { to: usize },
    /// Copies a slot, or adds it to what is there, through a delay line if there is one.
    Mix {
        from: usize,
        to: usize,
        add: bool,
        delay: Option<usize>,
    },
    /// Copies the events of a MIDI buffer, or adds them to those that are there, through a MIDI
    /// delay line if there is one.
    Midi {
        from: usize,
        to: usize,
        add: bool,
        delay: Option<usize>,
    },
    /// Runs the node at this place in the plan.
    Run { node: usize },
}

/// A node's place in the plan.
#[derive(Debug, Clone, Copy)]
pub(super) struct PlannedNode {
    pub(super) node: PlanNode,
    pub(super) level: usize,
    /// The first of the node's slots.
    pub(super) first: usize,
    /// Its MIDI buffers, where something is connected.
    pub(super) midi_in: Option<usize>,
    pub(super) midi_out: Option<usize>,
    /// Whether any audio is connected to it.
    pub(super) has_audio_in: bool,
}

impl PlannedNode {
    pub(super) fn slots(&self) -> Range<usize> {
        self.first..self.first + self.node.width()
    }
}

/// A delay line, named by the connection it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Delay {
    pub(super) wire: Connection,
    pub(super) samples: u32,
}

/// The steps that render a graph once, worked out from its nodes and connections.
///
/// The steps are in an order in which every node runs after the nodes it depends on. Nodes are
/// grouped by level, the length of the longest chain leading to them, and ordered by id within
/// one, so the same graph always gives the same plan. Audio lives in numbered *slots*, one
/// channel each, that are used again once no later level reads them. Nodes of one level never
/// share slots, so they could run in parallel; for now they run one after the other.
///
/// Where paths of different latency meet, the shorter ones are delayed to line up with the
/// longest.
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_processors::{Connection, IoNode, ProcessorGraph};
/// let mut graph = ProcessorGraph::new(mt);
/// let input = graph.add_io(mt, IoNode::audio_input());
/// let output = graph.add_io(mt, IoNode::audio_output());
/// graph.connect(mt, Connection::audio(input, 0, output, 0)).unwrap();
/// graph.compile_now(mt).unwrap();
/// let plan = graph.plan().unwrap();
/// assert_eq!((plan.levels(), plan.latency_samples()), (vec![vec![input], vec![output]], 0));
/// # });
/// ```
#[derive(Debug)]
#[doc(alias = "RenderSequence")]
pub struct RenderPlan {
    pub(super) nodes: Vec<PlannedNode>,
    pub(super) steps: Vec<Step>,
    pub(super) slots: usize,
    pub(super) midi_buffers: usize,
    pub(super) delays: Vec<Delay>,
    pub(super) midi_delays: Vec<Delay>,
    latency: u32,
    tail: Tail,
}

/// Hands out runs of neighbouring slots, lowest first.
#[derive(Default)]
struct Slots {
    used: Vec<bool>,
}

impl Slots {
    fn take(&mut self, width: usize) -> usize {
        let mut first = 0;
        while let Some(i) = (first..self.used.len().min(first + width)).rfind(|i| self.used[*i]) {
            first = i + 1;
        }
        let end = first + width;
        self.used.resize(self.used.len().max(end), false);
        self.used[first..end].fill(true);
        first
    }

    fn give_back(&mut self, slots: Range<usize>) {
        self.used[slots].fill(false);
    }
}

fn add_tails(a: Tail, b: Tail) -> Tail {
    match (a, b) {
        (Tail::None, other) | (other, Tail::None) => other,
        (Tail::Samples(a), Tail::Samples(b)) => Tail::Samples(a.saturating_add(b)),
        _ => Tail::Infinite,
    }
}

fn longer_tail(a: Tail, b: Tail) -> Tail {
    match (a, b) {
        (Tail::None, other) | (other, Tail::None) => other,
        (Tail::Samples(a), Tail::Samples(b)) => Tail::Samples(a.max(b)),
        _ => Tail::Infinite,
    }
}

/// The connections of a graph with nodes given as indices, and what follows from them alone.
struct Wiring<'a> {
    nodes: &'a [PlanNode],
    /// By target node, then target channel (MIDI first), then source.
    wires: Vec<(usize, usize, Connection)>,
    level: Vec<usize>,
    /// Node indices by level, then id.
    order: Vec<usize>,
    /// The latency and tail of what arrives at each node, at the latest path.
    arrives: Vec<(u32, Tail)>,
}

impl<'a> Wiring<'a> {
    fn new(nodes: &'a [PlanNode], connections: &[Connection]) -> Self {
        let index = |id| nodes.binary_search_by_key(&id, |n: &PlanNode| n.id).ok();
        let mut wires: Vec<_> = connections
            .iter()
            .filter_map(|c| Some((index(c.from().node())?, index(c.to().node())?, *c)))
            .collect();
        wires.sort_by_key(|(_, _, c)| (c.to(), c.from()));

        // A node is ready once every wire into it has been followed.
        let mut level = vec![0; nodes.len()];
        let mut waiting = vec![0usize; nodes.len()];
        let mut targets = vec![Vec::new(); nodes.len()];
        for &(from, to, _) in &wires {
            waiting[to] += 1;
            targets[from].push(to);
        }
        let mut ready: Vec<_> = (0..nodes.len()).filter(|n| waiting[*n] == 0).collect();
        let mut arrives = vec![(0, Tail::None); nodes.len()];
        while let Some(from) = ready.pop() {
            let leaves = leaving(arrives[from], &nodes[from]);
            for &to in &targets[from] {
                level[to] = level[to].max(level[from] + 1);
                arrives[to].0 = arrives[to].0.max(leaves.0);
                arrives[to].1 = longer_tail(arrives[to].1, leaves.1);
                waiting[to] -= 1;
                if waiting[to] == 0 {
                    ready.push(to);
                }
            }
        }
        // `nodes` is sorted by id, so its indices are too.
        let mut order: Vec<_> = (0..nodes.len()).collect();
        order.sort_by_key(|n| (level[*n], *n));
        Self {
            nodes,
            wires,
            level,
            order,
            arrives,
        }
    }

    fn into(&self, node: usize) -> &[(usize, usize, Connection)] {
        let start = self.wires.partition_point(|(_, to, _)| *to < node);
        let len = self.wires[start..].partition_point(|(_, to, _)| *to == node);
        &self.wires[start..start + len]
    }
}

/// Latency and tail at a node's output.
fn leaving((latency, tail): (u32, Tail), node: &PlanNode) -> (u32, Tail) {
    (
        latency.saturating_add(node.latency),
        add_tails(tail, node.tail),
    )
}

impl RenderPlan {
    /// `nodes` in the order of their ids; `connections` without cycles and with ends that exist.
    pub(super) fn new(nodes: &[PlanNode], connections: &[Connection]) -> Self {
        let wiring = Wiring::new(nodes, connections);
        let (mut latency, mut tail) = (0, Tail::None);
        for (node, arrives) in nodes.iter().zip(&wiring.arrives) {
            if node.is_output() {
                latency = latency.max(arrives.0);
                tail = longer_tail(tail, arrives.1);
            }
        }
        let mut plan = RenderPlan {
            nodes: Vec::with_capacity(nodes.len()),
            steps: Vec::new(),
            slots: 0,
            midi_buffers: 0,
            delays: Vec::new(),
            midi_delays: Vec::new(),
            latency,
            tail,
        };
        plan.lay_out(&wiring);
        plan
    }

    fn lay_out(&mut self, wiring: &Wiring<'_>) {
        let count = wiring.nodes.len();
        // The last level that reads each node's audio and MIDI.
        let mut audio_until = wiring.level.clone();
        let mut midi_until: Vec<Option<usize>> = vec![None; count];
        let mut audio_readers = vec![0usize; count];
        for &(from, to, wire) in &wiring.wires {
            let level = wiring.level[to];
            if wire.from().is_midi() {
                midi_until[from] = midi_until[from].max(Some(level));
            } else {
                audio_until[from] = audio_until[from].max(level);
                audio_readers[from] += 1;
            }
        }
        let (mut slots, mut midi) = (Slots::default(), Slots::default());
        // What to give back after which level.
        let levels = wiring.order.last().map_or(0, |n| wiring.level[*n] + 1);
        let mut free_midi: Vec<Vec<usize>> = vec![Vec::new(); levels];
        let mut free_audio: Vec<Vec<usize>> = vec![Vec::new(); levels];
        // Each node's slots; empty once another node has taken them over.
        let mut owned: Vec<Range<usize>> = vec![0..0; count];
        let mut place = vec![0; count];

        for level in wiring
            .order
            .chunk_by(|a, b| wiring.level[*a] == wiring.level[*b])
        {
            for &n in level {
                let (node, wires) = (wiring.nodes[n], wiring.into(n));
                let (midi_wires, audio_wires) =
                    wires.split_at(wires.partition_point(|(_, _, c)| c.to().is_midi()));
                // Everything that reaches the graph's outputs leaves in time with the latest.
                let due = if node.is_output() {
                    self.latency
                } else {
                    wiring.arrives[n].0
                };
                let lag = |from: usize| due - leaving(wiring.arrives[from], &wiring.nodes[from]).0;

                let in_place = takes_over(&node, audio_wires, &audio_readers)
                    .filter(|from| lag(*from) == 0 && owned[*from].len() >= node.width());
                owned[n] = match in_place {
                    Some(from) => std::mem::take(&mut owned[from]),
                    None => {
                        let first = slots.take(node.width());
                        first..first + node.width()
                    }
                };
                let first = owned[n].start;
                let mut wires = audio_wires.iter().peekable();
                for channel in 0..node.width() {
                    let to = first + channel;
                    let mut add = false;
                    while let Some(&(from, _, wire)) =
                        wires.next_if(|(_, _, c)| c.to().channel() == Some(channel))
                    {
                        if in_place.is_none() {
                            let source: &PlannedNode = &self.nodes[place[from]];
                            let from_slot = source.first + wire.from().channel().unwrap_or(0);
                            let delay = delay_line(&mut self.delays, wire, lag(from));
                            self.steps.push(Step::Mix {
                                from: from_slot,
                                to,
                                add,
                                delay,
                            });
                        }
                        add = true;
                    }
                    if !add && node.io.is_none_or(|io| io.kind() != IoKind::AudioInput) {
                        self.steps.push(Step::Clear { to });
                    }
                }
                // Whatever the graph returns stays until the end of the block.
                if !node.is_io(IoKind::AudioOutput) {
                    free_audio[audio_until[n]].push(n);
                }

                let midi_in = (!midi_wires.is_empty()).then(|| midi.take(1));
                for (i, &(from, _, wire)) in midi_wires.iter().enumerate() {
                    if let (Some(from_buffer), Some(to)) =
                        (self.nodes[place[from]].midi_out, midi_in)
                    {
                        let delay = delay_line(&mut self.midi_delays, wire, lag(from));
                        self.steps.push(Step::Midi {
                            from: from_buffer,
                            to,
                            add: i > 0,
                            delay,
                        });
                    }
                }
                free_midi[wiring.level[n]].extend(midi_in);
                let midi_out = midi_until[n].map(|until| {
                    let buffer = midi.take(1);
                    free_midi[until].push(buffer);
                    buffer
                });

                place[n] = self.nodes.len();
                self.steps.push(Step::Run { node: place[n] });
                self.nodes.push(PlannedNode {
                    node,
                    level: wiring.level[n],
                    first,
                    midi_in,
                    midi_out,
                    has_audio_in: !audio_wires.is_empty(),
                });
            }
            // Only now, so that no slot changes hands within a level.
            let level = wiring.level[level[0]];
            for &n in &free_audio[level] {
                slots.give_back(std::mem::take(&mut owned[n]));
            }
            for &buffer in &free_midi[level] {
                midi.give_back(buffer..buffer + 1);
            }
        }
        self.slots = slots.used.len();
        self.midi_buffers = midi.used.len();
    }

    /// The graph's latency: that of the longest path to one of its output nodes.
    /// ```
    /// # fn f(plan: &syrp_processors::RenderPlan) -> u32 { plan.latency_samples() }
    /// ```
    #[must_use]
    pub fn latency_samples(&self) -> u32 {
        self.latency
    }

    /// The graph's tail: the largest sum of tails along a path to one of its output nodes.
    /// ```
    /// # fn f(plan: &syrp_processors::RenderPlan) -> syrp_plugin_api::Tail { plan.tail() }
    /// ```
    #[must_use]
    pub fn tail(&self) -> Tail {
        self.tail
    }

    /// How many channels of audio, one block long each, the plan needs to hold at once.
    /// ```
    /// # fn f(plan: &syrp_processors::RenderPlan) -> usize { plan.slot_count() }
    /// ```
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots
    }

    /// The nodes in the order they run, grouped by level. The nodes of one level do not depend
    /// on each other.
    /// ```
    /// # fn f(plan: &syrp_processors::RenderPlan) {
    /// for (level, nodes) in plan.levels().iter().enumerate() { println!("{level}: {nodes:?}"); }
    /// # }
    /// ```
    #[must_use]
    pub fn levels(&self) -> Vec<Vec<NodeId>> {
        let groups = self.nodes.chunk_by(|a, b| a.level == b.level);
        groups
            .map(|group| group.iter().map(|n| n.node.id).collect())
            .collect()
    }

    /// The whole plan as JSON, one step per line, for tests and tools.
    ///
    /// Its fields may change between versions.
    /// ```
    /// # fn f(plan: &syrp_processors::RenderPlan) { println!("{}", plan.describe()); }
    /// ```
    #[must_use]
    pub fn describe(&self) -> String {
        let mut out = String::new();
        // Writing to a `String` cannot fail. Everything here is a number or a fixed word, so
        // nothing needs escaping.
        let _ = self.write_json(&mut out);
        out
    }

    fn write_json(&self, out: &mut String) -> std::fmt::Result {
        let levels: Vec<Vec<u64>> = self
            .levels()
            .iter()
            .map(|level| level.iter().map(|id| id.get()).collect())
            .collect();
        writeln!(
            out,
            r#"{{"latency": {}, "slots": {}, "midi_buffers": {}, "levels": {levels:?}, "steps": ["#,
            self.latency, self.slots, self.midi_buffers,
        )?;
        for (i, step) in self.steps.iter().enumerate() {
            let samples =
                |delays: &[Delay], line: Option<usize>| line.map_or(0, |line| delays[line].samples);
            match *step {
                Step::Clear { to } => write!(out, r#"  {{"do": "clear", "to": {to}}}"#)?,
                Step::Mix {
                    from,
                    to,
                    add,
                    delay,
                } => {
                    let what = if add { "add" } else { "copy" };
                    let delay = samples(&self.delays, delay);
                    write!(
                        out,
                        r#"  {{"do": "{what}", "from": {from}, "to": {to}, "delay": {delay}}}"#
                    )?;
                }
                Step::Midi {
                    from,
                    to,
                    add,
                    delay,
                } => {
                    let what = if add { "midi_add" } else { "midi_copy" };
                    let delay = samples(&self.midi_delays, delay);
                    write!(
                        out,
                        r#"  {{"do": "{what}", "from": {from}, "to": {to}, "delay": {delay}}}"#
                    )?;
                }
                Step::Run { node } => {
                    let planned = &self.nodes[node];
                    let (id, slots) = (planned.node.id, planned.slots());
                    write!(
                        out,
                        r#"  {{"do": "run", "node": {id}, "slots": [{}, {}]"#,
                        slots.start, slots.end
                    )?;
                    if let Some(buffer) = planned.midi_in {
                        write!(out, r#", "midi_in": {buffer}"#)?;
                    }
                    if let Some(buffer) = planned.midi_out {
                        write!(out, r#", "midi_out": {buffer}"#)?;
                    }
                    out.push('}');
                }
            }
            out.push_str(if i + 1 < self.steps.len() {
                ",\n"
            } else {
                "\n"
            });
        }
        out.push_str("]}\n");
        Ok(())
    }
}

/// The node whose slots `node` can simply go on with: every input comes from the same channel
/// of that node and nothing else, and nobody else reads it.
fn takes_over(
    node: &PlanNode,
    wires: &[(usize, usize, Connection)],
    readers: &[usize],
) -> Option<usize> {
    let from = wires.first()?.0;
    let straight = wires.len() == node.inputs
        && wires.iter().enumerate().all(|(channel, (source, _, c))| {
            let ends = (c.from().channel(), c.to().channel());
            *source == from && ends == (Some(channel), Some(channel))
        });
    (straight && readers[from] == wires.len()).then_some(from)
}

/// Adds a delay line to `delays` if one is needed, and returns its index.
fn delay_line(delays: &mut Vec<Delay>, wire: Connection, samples: u32) -> Option<usize> {
    (samples > 0).then(|| {
        delays.push(Delay { wire, samples });
        delays.len() - 1
    })
}
