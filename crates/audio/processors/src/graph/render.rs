// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`GraphProcessor`]: the graph as a processor, for the audio thread.

use std::fmt;
use std::sync::Arc;

use syrp_audio_api::{BusLayout, LayoutResponse, ProcessConfig};
use syrp_plugin_api::{Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx, Tail};
use syrp_rt::HandoffReader;

use super::compile::LivePlan;
use super::model::Shared;

/// The side of a [`ProcessorGraph`](crate::ProcessorGraph) that makes sound, from
/// [`create_processor`](crate::ProcessorGraph::create_processor).
///
/// It is a [`Processor`] like any other: put it in a [`ProcessorRuntime`](crate::ProcessorRuntime)
/// and move that to the audio thread, or add it to another graph as a node. The
/// `ProcessorGraph` stays on the message thread, where it can be edited in the meantime.
///
/// Its default layout is the graph's [layout](crate::ProcessorGraph::layout), and it accepts
/// every layout with at most as many channels each way. Channels the host leaves out are
/// silent at the graph's input and dropped at its output.
///
/// If it outlives the graph, the nodes are its own and are dropped with it, so drop it on the
/// message thread.
///
/// It renders in the precision it is prepared for; nodes without double precision are converted
/// to and from it. The audio thread takes a new plan at the start of a block and never waits:
/// a node whose runtime is in use elsewhere, as in
/// [`with_runtime`](crate::ProcessorGraph::with_runtime), is silent for that block. So is the
/// whole graph while it has no audio output node.
///
/// A node *sleeps*, which means it is not called, once its audio input has been exactly 0 for
/// as long as its latency and [tail](Processor::tail) and its output was exactly 0 in the last
/// block. The first other sample at its input wakes it. Nodes without an audio connection to
/// their input, or with one for MIDI, never sleep. A processor that can sound by itself has to
/// report [`Tail::Infinite`].
///
/// Each MIDI buffer in the graph holds 1,024 events and 16 KiB for one block. Events beyond
/// that are dropped.
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_processors::{ProcessorGraph, ProcessorRuntime};
/// let mut graph = ProcessorGraph::new(mt);
/// let runtime = ProcessorRuntime::new(graph.create_processor(mt).unwrap()).unwrap();
/// assert_eq!(runtime.layout(), &graph.layout());
/// # });
/// ```
pub struct GraphProcessor {
    pub(super) shared: Arc<Shared>,
    /// The plans to render, once prepared.
    plans: Option<HandoffReader<LivePlan>>,
}

impl GraphProcessor {
    fn plan(&self) -> Option<&LivePlan> {
        self.plans.as_ref().map(HandoffReader::current)
    }

    /// The caller has claimed the graph's one processor.
    pub(super) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            plans: None,
        }
    }
}

impl Processor for GraphProcessor {
    fn default_layout(&self) -> BusLayout {
        self.shared.model().layout.clone()
    }

    fn supports_layout(&self, layout: &BusLayout) -> LayoutResponse {
        let own = self.default_layout();
        if layout.input_channels() <= own.input_channels()
            && layout.output_channels() <= own.output_channels()
        {
            LayoutResponse::Accepted
        } else {
            LayoutResponse::Proposed(own)
        }
    }

    fn supports_double_precision(&self) -> bool {
        true
    }

    /// Prepares every node and compiles the graph as it is now.
    fn prepare(
        &mut self,
        config: &ProcessConfig,
        _: &mut PrepareCtx<'_>,
    ) -> Result<(), PluginError> {
        self.plans = None;
        self.plans = Some(self.shared.prepare(config)?);
        Ok(())
    }

    /// The latency of the plan that is playing, 0 before `prepare`.
    fn latency_samples(&self) -> u32 {
        self.plan().map_or(0, |live| live.plan.latency_samples())
    }

    fn tail(&self) -> Tail {
        self.plan().map_or(Tail::None, |live| live.plan.tail())
    }

    /// Clears the delay lines between the nodes, and every node that is not in use elsewhere.
    fn reset(&mut self) {
        if let Some(live) = self.plan() {
            live.work.borrow_mut().reset();
            for cell in live.cells.iter().flatten() {
                if let Some(mut runtime) = cell.try_lock() {
                    runtime.reset();
                }
            }
        }
    }

    fn process(&mut self, io: &mut ProcessIo<'_>, _: &Params, rt: &mut RtCtx<'_>) {
        if let Some(plans) = &mut self.plans {
            // A new plan starts with a block, never within one.
            let live = plans.latest();
            let mut work = live.work.borrow_mut();
            work.render(&live.plan, &live.cells, io, rt.play_head());
        } else if let Some(mut audio) = io.audio_f32() {
            audio.fill(0.0);
        } else if let Some(mut audio) = io.audio_f64() {
            audio.fill(0.0);
        }
    }
}

impl Drop for GraphProcessor {
    fn drop(&mut self) {
        self.shared.unprepare();
        self.shared.release_processor();
    }
}

impl fmt::Debug for GraphProcessor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GraphProcessor").finish_non_exhaustive()
    }
}
