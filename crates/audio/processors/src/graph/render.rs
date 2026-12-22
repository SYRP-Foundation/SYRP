// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`GraphProcessor`]: the graph as a processor, for the audio thread.

use std::fmt;
use std::sync::Arc;

use syrp_audio_api::{BusLayout, LayoutResponse, ProcessConfig};
use syrp_plugin_api::{Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx};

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
/// Rendering is not part of this version yet: the output is silence.
/// ```
/// # syrp_loop_api::ManualLoop::new().with_token(|mt| {
/// use syrp_processors::{ProcessorGraph, ProcessorRuntime};
/// let mut graph = ProcessorGraph::new(mt);
/// let runtime = ProcessorRuntime::new(graph.create_processor(mt).unwrap()).unwrap();
/// assert_eq!(runtime.layout(), &graph.layout());
/// # });
/// ```
pub struct GraphProcessor {
    shared: Arc<Shared>,
}

impl GraphProcessor {
    /// The caller has claimed the graph's one processor.
    pub(super) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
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

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn process(&mut self, io: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {
        if let Some(mut audio) = io.audio_f32() {
            audio.fill(0.0);
        } else if let Some(mut audio) = io.audio_f64() {
            audio.fill(0.0);
        }
    }
}

impl Drop for GraphProcessor {
    fn drop(&mut self) {
        self.shared.release_processor();
    }
}

impl fmt::Debug for GraphProcessor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GraphProcessor").finish_non_exhaustive()
    }
}
