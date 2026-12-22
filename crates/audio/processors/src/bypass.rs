// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Bypass: the switch any thread can flip, and the delay line that keeps timing steady.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use syrp_audio_api::{AudioBlockMut, AudioSample};
use syrp_plugin_api::{ParamIndex, ParamLayout, Params, Processor};

use crate::{ProcessorError, ProcessorRuntime};

/// Turns a runtime's bypass on and off from any thread, from [`ProcessorRuntime::bypass_switch`].
///
/// Clones act on the same runtime. Both methods are RT-safe.
/// ```
/// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
/// let runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
/// let switch = runtime.bypass_switch();
/// std::thread::spawn(move || switch.set_bypassed(true)).join().unwrap();
/// assert!(runtime.is_bypassed());
/// ```
#[derive(Debug, Clone)]
pub struct BypassSwitch {
    flag: Arc<AtomicBool>,
    params: Arc<Params>,
    param: Option<BypassParam>,
}

/// The processor's own bypass parameter, with the values that switch it.
#[derive(Debug, Clone, Copy)]
struct BypassParam {
    index: ParamIndex,
    off: f32,
    on: f32,
}

impl BypassSwitch {
    /// An index outside `layout` counts as no parameter.
    pub(crate) fn new(
        index: Option<ParamIndex>,
        layout: &ParamLayout,
        params: &Arc<Params>,
    ) -> Self {
        let param = index.and_then(|index| {
            let range = layout.spec(index)?.range();
            Some(BypassParam {
                index,
                off: range.snap(0.0) as f32,
                on: range.snap(1.0) as f32,
            })
        });
        Self {
            flag: Arc::new(AtomicBool::new(false)),
            params: Arc::clone(params),
            param,
        }
    }

    pub(crate) fn has_param(&self) -> bool {
        self.param.is_some()
    }

    /// Turns bypass on or off. The audio thread sees it from its next block.
    /// ```
    /// # fn f(switch: &syrp_processors::BypassSwitch) {
    /// switch.set_bypassed(true);
    /// # }
    /// ```
    pub fn set_bypassed(&self, bypassed: bool) {
        match self.param {
            Some(p) => self
                .params
                .set(p.index, if bypassed { p.on } else { p.off }),
            None => self.flag.store(bypassed, Ordering::Relaxed),
        }
    }

    /// Whether bypass is on: the processor's bypass parameter if it has one (on from 0.5
    /// upwards), otherwise the last value set.
    /// ```
    /// # fn f(switch: &syrp_processors::BypassSwitch) {
    /// if switch.is_bypassed() { println!("bypassed"); }
    /// # }
    /// ```
    #[must_use]
    pub fn is_bypassed(&self) -> bool {
        match self.param {
            Some(p) => self.params.get(p.index) >= 0.5,
            None => self.flag.load(Ordering::Relaxed),
        }
    }
}

/// Bypass. Any thread, except [`set_delays_bypass`](Self::set_delays_bypass).
impl<P: Processor + ?Sized> ProcessorRuntime<P> {
    /// Turns bypass on or off, from the next block on.
    ///
    /// A processor with a [`bypass_param`](Processor::bypass_param) gets that parameter set and
    /// keeps running `process`, which acts on it. For any other processor the runtime calls
    /// `process_bypassed` instead, whose default passes the inputs through. The switch happens
    /// between two blocks, without a fade.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// runtime.set_bypassed(true);
    /// assert!(runtime.is_bypassed());
    /// ```
    pub fn set_bypassed(&self, bypassed: bool) {
        self.bypass.set_bypassed(bypassed);
    }

    /// Whether bypass is on; see [`BypassSwitch::is_bypassed`].
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert!(!syrp_processors::ProcessorRuntime::new(P).unwrap().is_bypassed());
    /// ```
    #[must_use]
    pub fn is_bypassed(&self) -> bool {
        self.bypass.is_bypassed()
    }

    /// A handle that switches bypass while the runtime itself is on the audio thread.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let switch = syrp_processors::ProcessorRuntime::new(P).unwrap().bypass_switch();
    /// assert!(!switch.is_bypassed());
    /// ```
    #[must_use]
    pub fn bypass_switch(&self) -> BypassSwitch {
        self.bypass.clone()
    }

    /// Whether the runtime delays the audio it hands to `process_bypassed` by the processor's
    /// latency, so that bypass never shifts the signal in time. On by default. Message thread;
    /// takes effect at the next [`prepare`](Self::prepare).
    ///
    /// Turn it off for a processor whose own `process_bypassed` already makes up for its
    /// latency, which would otherwise be applied twice.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// runtime.set_delays_bypass(false);
    /// ```
    pub fn set_delays_bypass(&mut self, delays: bool) {
        self.delays_bypass = delays;
    }
}

/// A ring per channel that always holds the latest input, so that bypass can start on any
/// block. With no delay to make up for it holds nothing and does nothing.
#[derive(Debug)]
pub(crate) struct DelayLine<T: AudioSample> {
    /// One ring of `len` samples per channel, one after the other.
    rings: Vec<T>,
    len: usize,
    write: usize,
}

impl<T: AudioSample> DelayLine<T> {
    /// Room for delays up to `max_delay`, fed blocks of up to `max_block` frames.
    pub(crate) fn new(
        channels: usize,
        max_delay: usize,
        max_block: usize,
    ) -> Result<Self, ProcessorError> {
        let mut line = Self {
            rings: Vec::new(),
            len: 0,
            write: 0,
        };
        if max_delay > 0 {
            let len = max_delay.checked_add(max_block);
            let total = len.and_then(|len| len.checked_mul(channels));
            let (Some(len), Some(total)) = (len, total) else {
                return Err(ProcessorError::OutOfMemory);
            };
            let reserved = line.rings.try_reserve_exact(total);
            reserved.map_err(|_| ProcessorError::OutOfMemory)?;
            line.rings.resize(total, T::default());
            line.len = len;
        }
        Ok(line)
    }

    /// Stores the first `inputs` channels of `block`, and silence for the line's other
    /// channels. With `replace`, also overwrites those inputs with the audio from `delay`
    /// frames ago. RT-safe.
    pub(crate) fn run(
        &mut self,
        block: &mut AudioBlockMut<'_, T>,
        inputs: usize,
        delay: usize,
        replace: bool,
    ) {
        let (len, frames) = (self.len, block.frames());
        if self.rings.is_empty() || frames == 0 {
            return;
        }
        // The ring is `max_block` longer than the longest delay, so the samples to read are
        // still there after the write.
        let delay = delay.min(len - frames);
        let read = (self.write + len - delay) % len;
        for (ch, ring) in self.rings.chunks_exact_mut(len).enumerate() {
            let head = frames.min(len - self.write);
            if ch >= inputs {
                ring[self.write..self.write + head].fill(T::default());
                ring[..frames - head].fill(T::default());
                continue;
            }
            let audio = block.channel_mut(ch);
            ring[self.write..self.write + head].copy_from_slice(&audio[..head]);
            ring[..frames - head].copy_from_slice(&audio[head..]);
            if replace {
                let head = frames.min(len - read);
                audio[..head].copy_from_slice(&ring[read..read + head]);
                audio[head..].copy_from_slice(&ring[..frames - head]);
            }
        }
        self.write = (self.write + frames) % len;
    }
}
