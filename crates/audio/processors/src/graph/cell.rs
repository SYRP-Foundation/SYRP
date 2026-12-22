// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`NodeCell`]: a node's runtime, shared by the message thread and the thread that renders.

use std::any::Any;
use std::fmt;

use syrp_audio_api::BusLayout;
use syrp_plugin_api::{ParamHandles, Processor, Tail};
use syrp_thread::{SpinLock, SpinLockGuard};

use crate::{BypassSwitch, ProcessorRuntime};

/// A `ProcessorRuntime<P>` with `P` erased, so that nodes with and without state of their own
/// can share a graph.
pub(super) trait NodeRuntime: Any + Send {
    /// What the graph keeps a copy of.
    fn facts(&self) -> Facts;
}

/// A runtime's properties, copied so that reading them needs no lock.
pub(super) struct Facts {
    pub(super) name: String,
    pub(super) layout: BusLayout,
    pub(super) latency: u32,
    pub(super) tail: Tail,
    pub(super) params: ParamHandles,
    pub(super) bypass: BypassSwitch,
}

impl<P: Processor + ?Sized> NodeRuntime for ProcessorRuntime<P> {
    fn facts(&self) -> Facts {
        Facts {
            name: self.name().to_owned(),
            layout: self.layout().clone(),
            latency: self.latency_samples(),
            tail: self.tail(),
            params: self.handles(),
            bypass: self.bypass_switch(),
        }
    }
}

/// Holds a node's runtime. The rendering thread only ever tries the lock, and leaves the node
/// out of the block if somebody else has it.
pub(super) struct NodeCell {
    runtime: SpinLock<Box<dyn NodeRuntime>>,
}

impl NodeCell {
    pub(super) fn new(runtime: Box<dyn NodeRuntime>) -> Self {
        Self {
            runtime: SpinLock::new(runtime),
        }
    }

    /// Waits for the runtime. Never on the rendering thread.
    pub(super) fn lock(&self) -> SpinLockGuard<'_, Box<dyn NodeRuntime>> {
        self.runtime.lock()
    }
}

impl fmt::Debug for NodeCell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeCell").finish_non_exhaustive()
    }
}
