// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Compiling: preparing nodes, building the plan and handing it to the audio thread.

use std::cell::RefCell;
use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use syrp_audio_api::{Precision, ProcessConfig};
use syrp_rt::{Collector, HandoffReader, RtHandoff};
use syrp_thread::WaitableEvent;

use super::cell::NodeCell;
use super::model::Shared;
use super::plan::{PlanNode, RenderPlan};
use super::work::{KeptLines, Work};
use super::{Connection, GraphError, NodeId};
use crate::ProcessorError;

/// How many plans the audio thread can replace between two collections. When they pile up it
/// keeps the plan it has until the message thread collects.
const REPLACED_PLANS: usize = 16;

/// A graph's nodes and connections at one moment, for a worker to compile.
pub(super) struct Snapshot {
    pub(super) revision: u64,
    pub(super) nodes: Vec<(PlanNode, Option<Arc<NodeCell>>)>,
    /// Those with ends that exist.
    pub(super) connections: Vec<Connection>,
}

/// A plan with the nodes it runs, as the audio thread gets it.
pub(super) struct LivePlan {
    pub(super) plan: Arc<RenderPlan>,
    /// In the plan's order; `None` for I/O nodes.
    pub(super) cells: Vec<Option<Arc<NodeCell>>>,
    /// The thread that renders the plan has it to itself.
    pub(super) work: RefCell<Work>,
}

/// The side of the graph that compiles, locked for as long as a compile takes.
pub(super) struct Compiler {
    /// What the graph's processor is prepared for.
    config: Option<ProcessConfig>,
    /// The last plan's delay lines, for the next plan to go on with.
    lines: KeptLines,
    writer: Option<RtHandoff<LivePlan>>,
}

impl Compiler {
    pub(super) fn new() -> Self {
        Self {
            config: None,
            lines: KeptLines::new(Precision::Single),
            writer: None,
        }
    }

    /// Compiles `snapshot` unless something at least as new has been compiled already.
    fn compile(&mut self, shared: &Shared, snapshot: Snapshot) -> Result<(), GraphError> {
        if shared.compiled.load(Ordering::Relaxed) >= snapshot.revision {
            return Ok(());
        }
        let live = self.build(shared, snapshot)?;
        if let (Some(writer), Some(live)) = (&self.writer, live) {
            writer.publish(Box::new(live));
        }
        Ok(())
    }

    /// The plan is live only if there is something to prepare it for.
    fn build(
        &mut self,
        shared: &Shared,
        snapshot: Snapshot,
    ) -> Result<Option<LivePlan>, GraphError> {
        let (mut nodes, mut cells) = (Vec::new(), Vec::new());
        for (mut node, cell) in snapshot.nodes {
            if let (Some(config), Some(cell)) = (&self.config, &cell)
                && let Some(prepared) = cell.prepare_if_needed(config)
            {
                (node.latency, node.tail) =
                    prepared.map_err(|error| GraphError::PrepareFailed {
                        node: node.id,
                        error,
                    })?;
                shared.model().prepared(node.id, node.latency, node.tail);
            }
            nodes.push(node);
            cells.push(cell);
        }
        let plan = Arc::new(RenderPlan::new(&nodes, &snapshot.connections));
        let index = |id: NodeId| nodes.binary_search_by_key(&id, |n| n.id).ok();
        let in_order = plan.nodes.iter();
        let live = match &self.config {
            Some(config) => Some(LivePlan {
                cells: in_order.map(|n| cells[index(n.node.id)?].clone()).collect(),
                work: RefCell::new(Work::new(&plan, config, &mut self.lines)?),
                plan: Arc::clone(&plan),
            }),
            None => None,
        };
        shared.model().plan = Some(plan);
        shared.compiled.store(snapshot.revision, Ordering::Relaxed);
        Ok(live)
    }
}

impl Shared {
    /// On any thread but the rendering one.
    pub(super) fn compile(&self, snapshot: Snapshot) -> Result<(), GraphError> {
        self.compiler().compile(self, snapshot)
    }

    /// Prepares every node and compiles, for a processor that is not rendering now, and
    /// returns where it finds its plans from now on.
    pub(super) fn prepare(
        &self,
        config: &ProcessConfig,
    ) -> Result<HandoffReader<LivePlan>, GraphError> {
        // Waits for a compile that is still running with the old configuration.
        let mut compiler = self.compiler();
        compiler.writer = None;
        compiler.config = Some(*config);
        compiler.lines = KeptLines::new(config.precision());
        let snapshot = self.model().snapshot();
        for (_, cell) in &snapshot.nodes {
            cell.iter().for_each(|cell| cell.needs_prepare());
        }
        let live = compiler.build(self, snapshot);
        let live = live.inspect_err(|_| compiler.config = None)?;
        // It is there: `build` had a configuration.
        let live = live.ok_or(GraphError::Processor(ProcessorError::NotPrepared))?;
        let defer = self.garbage().collector.handle(REPLACED_PLANS);
        let (writer, reader) = RtHandoff::new(Box::new(live), defer);
        compiler.writer = Some(writer);
        Ok(reader)
    }

    /// Stops preparing nodes and publishing plans.
    pub(super) fn unprepare(&self) {
        let mut compiler = self.compiler();
        (compiler.config, compiler.writer) = (None, None);
        compiler.lines = KeptLines::new(Precision::Single);
    }
}

/// A compile under way, from [`ProcessorGraph::compile_async`](crate::ProcessorGraph::compile_async).
///
/// Dropping the ticket does not stop the compile.
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// let mut graph = syrp_processors::ProcessorGraph::new(mt);
/// let ticket = graph.compile_async(mt);
/// assert_eq!(ticket.wait(None), Some(Ok(())));
/// # });
/// ```
#[derive(Debug, Clone)]
pub struct CompileTicket {
    state: Arc<TicketState>,
}

#[derive(Debug)]
struct TicketState {
    result: OnceLock<Result<(), GraphError>>,
    done: WaitableEvent,
}

impl CompileTicket {
    /// How the compile ended, or `None` while it has not.
    /// ```
    /// # fn f(ticket: &syrp_processors::CompileTicket) {
    /// if let Some(Err(error)) = ticket.result() { println!("{error}"); }
    /// # }
    /// ```
    #[must_use]
    pub fn result(&self) -> Option<Result<(), GraphError>> {
        self.state.result.get().copied()
    }

    /// Waits for the end of the compile, at most as long as `timeout` says, and returns
    /// [`result`](Self::result). It blocks, which a message thread should rarely do.
    /// ```
    /// # fn f(ticket: &syrp_processors::CompileTicket) {
    /// let result = ticket.wait(Some(std::time::Duration::from_secs(1)));
    /// # }
    /// ```
    pub fn wait(&self, timeout: Option<Duration>) -> Option<Result<(), GraphError>> {
        // Whether it timed out shows in the result.
        let _ = self.state.done.wait(timeout);
        self.result()
    }
}

/// The worker's end of a ticket. Dropped without a result, it reports the compile as cancelled.
pub(super) struct Job {
    shared: Arc<Shared>,
    snapshot: Option<Snapshot>,
    ticket: CompileTicket,
}

impl Job {
    pub(super) fn new(shared: Arc<Shared>, snapshot: Snapshot) -> (Self, CompileTicket) {
        let ticket = CompileTicket {
            state: Arc::new(TicketState {
                result: OnceLock::new(),
                // Stays signalled, for any number of waits.
                done: WaitableEvent::new(true),
            }),
        };
        let job = Self {
            shared,
            snapshot: Some(snapshot),
            ticket: ticket.clone(),
        };
        (job, ticket)
    }

    pub(super) fn run(&mut self) {
        if let Some(snapshot) = self.snapshot.take() {
            let result = self.shared.compile(snapshot);
            self.finish(result);
        }
    }

    fn finish(&self, result: Result<(), GraphError>) {
        // The first result stands.
        let _ = self.ticket.state.result.set(result);
        self.ticket.state.done.signal();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.finish(Err(GraphError::CompileCancelled));
    }
}

impl fmt::Debug for Compiler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Compiler")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Plans the audio thread is done with, and nodes that left the graph but may still be part of
/// a plan. Both are dropped on the message thread.
#[derive(Debug, Default)]
pub(super) struct Garbage {
    pub(super) collector: Collector,
    pub(super) removed: Vec<Arc<NodeCell>>,
}

impl Garbage {
    /// Drops the plans, and takes out the nodes no plan holds any more.
    pub(super) fn collect(&mut self) -> Vec<Arc<NodeCell>> {
        self.collector.collect();
        // Nobody can make a new reference to a node with only one, so the count cannot rise.
        let is_free = |cell: &mut Arc<NodeCell>| Arc::strong_count(cell) == 1;
        self.removed.extract_if(.., is_free).collect()
    }
}
