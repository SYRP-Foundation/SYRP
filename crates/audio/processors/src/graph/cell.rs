// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`NodeCell`]: a node's runtime, shared by the message thread and the thread that renders.

use std::any::Any;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

use syrp_audio_api::{AudioBlockMut, BusLayout, PlayHeadInfo, ProcessConfig};
use syrp_loop_api::MessageThread;
use syrp_plugin_api::{ParamChanges, ParamHandles, Processor, Tail};
use syrp_thread::{SpinLock, SpinLockGuard};

use crate::{BypassSwitch, EventIo, ProcessorError, ProcessorNotifier, ProcessorRuntime};

/// A `ProcessorRuntime<P>` with `P` erased, so that nodes with and without state of their own
/// can share a graph.
pub(super) trait NodeRuntime: Any + Send {
    /// What the graph keeps a copy of.
    fn facts(&self) -> Facts;

    /// The runtime's one notifier, unless there is one already.
    fn notifier(&self, mt: &MessageThread<'_>) -> Option<ProcessorNotifier>;

    fn prepare(&mut self, config: &ProcessConfig) -> Result<(), ProcessorError>;

    fn process_f32(
        &mut self,
        audio: AudioBlockMut<'_, f32>,
        inputs: usize,
        events: EventIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError>;

    fn process_f64(
        &mut self,
        audio: AudioBlockMut<'_, f64>,
        inputs: usize,
        events: EventIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError>;

    fn set_layout(&mut self, layout: &BusLayout) -> Result<(), ProcessorError>;

    fn save_state(&self) -> Result<Vec<u8>, ProcessorError>;

    fn load_state(&mut self, blob: &[u8]) -> Result<(), ProcessorError>;

    /// Clears the processor's memory of what it has heard.
    fn reset(&mut self);

    /// For how many frames after its input the processor may still sound, latency included;
    /// `None` if there is no end to it.
    fn rings_for(&self) -> Option<u64>;
}

/// A runtime's properties, copied so that reading them needs no lock.
pub(super) struct Facts {
    pub(super) name: String,
    pub(super) layout: BusLayout,
    pub(super) latency: u32,
    pub(super) tail: Tail,
    pub(super) config: Option<ProcessConfig>,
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
            config: self.config(),
            params: self.handles(),
            bypass: self.bypass_switch(),
        }
    }

    fn notifier(&self, mt: &MessageThread<'_>) -> Option<ProcessorNotifier> {
        ProcessorRuntime::notifier(self, mt)
    }

    fn prepare(&mut self, config: &ProcessConfig) -> Result<(), ProcessorError> {
        ProcessorRuntime::prepare(self, config)
    }

    fn process_f32(
        &mut self,
        audio: AudioBlockMut<'_, f32>,
        inputs: usize,
        events: EventIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError> {
        ProcessorRuntime::process_f32(self, audio, inputs, events, &ParamChanges::new(), play_head)
    }

    fn process_f64(
        &mut self,
        audio: AudioBlockMut<'_, f64>,
        inputs: usize,
        events: EventIo<'_>,
        play_head: Option<PlayHeadInfo>,
    ) -> Result<(), ProcessorError> {
        ProcessorRuntime::process_f64(self, audio, inputs, events, &ParamChanges::new(), play_head)
    }

    fn set_layout(&mut self, layout: &BusLayout) -> Result<(), ProcessorError> {
        if self.layout().same_channel_sets(layout) {
            return Ok(());
        }
        ProcessorRuntime::set_layout(self, layout).map(|_| ())
    }

    fn save_state(&self) -> Result<Vec<u8>, ProcessorError> {
        ProcessorRuntime::save_state(self)
    }

    fn load_state(&mut self, blob: &[u8]) -> Result<(), ProcessorError> {
        ProcessorRuntime::load_state(self, blob)
    }

    fn reset(&mut self) {
        self.processor_mut().reset();
    }

    fn rings_for(&self) -> Option<u64> {
        let tail = match self.tail() {
            Tail::None => 0,
            Tail::Samples(samples) => samples,
            _ => return None,
        };
        Some(tail.saturating_add(self.latency_samples().into()))
    }
}

/// Holds a node's runtime. The rendering thread only ever tries the lock, and leaves the node
/// out of the block if somebody else has it.
pub(super) struct NodeCell {
    runtime: SpinLock<Box<dyn NodeRuntime>>,
    /// Whether the runtime has yet to be prepared as the graph wants it.
    unprepared: AtomicBool,
}

impl NodeCell {
    pub(super) fn new(runtime: Box<dyn NodeRuntime>) -> Self {
        Self {
            runtime: SpinLock::new(runtime),
            unprepared: AtomicBool::new(true),
        }
    }

    /// Waits for the runtime. Never on the rendering thread.
    pub(super) fn lock(&self) -> SpinLockGuard<'_, Box<dyn NodeRuntime>> {
        self.runtime.lock()
    }

    /// The runtime, unless somebody else has it. For the rendering thread.
    pub(super) fn try_lock(&self) -> Option<SpinLockGuard<'_, Box<dyn NodeRuntime>>> {
        self.runtime.try_lock()
    }

    /// Has the next compile prepare the runtime.
    pub(super) fn needs_prepare(&self) {
        self.unprepared.store(true, Ordering::Relaxed);
    }

    /// Prepares the runtime if that is due, and returns its latency and tail. A runtime that is
    /// in use needs nothing, and then its lock is not touched.
    pub(super) fn prepare_if_needed(
        &self,
        config: &ProcessConfig,
    ) -> Option<Result<(u32, Tail), ProcessorError>> {
        if !self.unprepared.load(Ordering::Relaxed) {
            return None;
        }
        let mut runtime = self.lock();
        let result = runtime.prepare(config);
        // Under the lock, so that a change made after this asks for another `prepare`.
        self.unprepared.store(result.is_err(), Ordering::Relaxed);
        let facts = runtime.facts();
        Some(result.map(|()| (facts.latency, facts.tail)))
    }
}

impl fmt::Debug for NodeCell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeCell").finish_non_exhaustive()
    }
}
