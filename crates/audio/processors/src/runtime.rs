// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ProcessorRuntime`]: ownership, lifecycle and parameter access.

use std::fmt;
use std::sync::Arc;

use syrp_audio_api::{Precision, ProcessConfig};
use syrp_plugin_api::{
    ParamHandles, ParamLayout, Params, Prepared, Processor, Tail, prepare_processor,
};

use crate::layout::LayoutState;
use crate::notify::{ChangeFlags, Details};
use crate::process::Engine;
use crate::state::StateHooks;
use crate::{BypassSwitch, ProcessorError};

/// What a successful `prepare` leaves behind until `release`.
#[derive(Debug)]
pub(crate) struct Active {
    pub(crate) config: ProcessConfig,
    prepared: Prepared,
    pub(crate) engine: Engine,
}

/// Owns a processor and drives it for a host.
///
/// Creating the runtime registers the processor's parameters and adopts its default bus layout.
/// The runtime starts *released*. [`prepare`](Self::prepare) makes it ready to process, and
/// [`release`](Self::release) takes it back. The bus layout can change only while released.
///
/// The runtime is `Send`, and every call that touches the processor takes `&mut self`, so a host
/// can move it between threads but never prepare and process at the same time.
/// [`handles`](Self::handles) gives editors and hosts shared access to the parameter values.
/// ```
/// use syrp_audio_api::ProcessConfig;
/// use syrp_plugin_api::*;
/// use syrp_processors::ProcessorRuntime;
///
/// struct Gain;
/// impl Processor for Gain {
///     fn register_params(&mut self, layout: &mut ParamLayout) -> Result<(), PluginError> {
///         layout.register(ParamSpec::new("gain", "Gain", ParamRange::new(0.0, 1.0)).with_default(0.5))?;
///         Ok(())
///     }
///     fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) }
///     fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
/// }
///
/// let runtime = ProcessorRuntime::new(Gain).unwrap();
/// let gain = runtime.param_layout().index_of("gain").unwrap();
/// assert_eq!(runtime.params().get(gain), 0.5);
///
/// // A host that loads processors at run time uses the trait object form.
/// let boxed: Box<dyn Processor> = Box::new(Gain);
/// let runtime: ProcessorRuntime<dyn Processor> = ProcessorRuntime::from_box(boxed).unwrap();
/// assert!(!runtime.is_prepared());
/// ```
#[doc(alias = "AudioProcessor")]
pub struct ProcessorRuntime<P: Processor + ?Sized> {
    pub(crate) param_layout: Arc<ParamLayout>,
    pub(crate) params: Arc<Params>,
    pub(crate) buses: LayoutState,
    pub(crate) changes: Arc<ChangeFlags>,
    pub(crate) state: Option<StateHooks<P>>,
    name: String,
    pub(crate) bypass: BypassSwitch,
    pub(crate) delays_bypass: bool,
    pub(crate) active: Option<Active>,
    pub(crate) processor: Box<P>,
}

impl<P: Processor> ProcessorRuntime<P> {
    /// Takes ownership of `processor`, registers its parameters and adopts its default layout.
    ///
    /// Fails with whatever [`Processor::register_params`] returns, or if the parameter values
    /// cannot be allocated.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert!(syrp_processors::ProcessorRuntime::new(P).unwrap().params().is_empty());
    /// ```
    pub fn new(processor: P) -> Result<Self, ProcessorError> {
        Self::from_box(Box::new(processor))
    }
}

impl<P: Processor + ?Sized> ProcessorRuntime<P> {
    /// [`new`](ProcessorRuntime::new) for a boxed processor, which may be a trait object.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let boxed: Box<dyn Processor> = Box::new(P);
    /// assert!(syrp_processors::ProcessorRuntime::from_box(boxed).is_ok());
    /// ```
    pub fn from_box(mut processor: Box<P>) -> Result<Self, ProcessorError> {
        let mut layout = ParamLayout::new();
        processor.register_params(&mut layout)?;
        let params = Arc::new(Params::new(&layout)?);
        let bypass = BypassSwitch::new(processor.bypass_param(), &layout, &params);
        let changes = ChangeFlags::new(params.len(), &*processor)?;
        Ok(Self {
            changes: Arc::new(changes),
            state: None,
            name: String::new(),
            param_layout: Arc::new(layout),
            params,
            buses: LayoutState::new(processor.default_layout()),
            bypass,
            delays_bypass: true,
            active: None,
            processor,
        })
    }

    /// Prepares the processor to run at `config`. Message thread.
    ///
    /// Calling it again while prepared prepares again at the new configuration, without a
    /// [`release`](Self::release) in between.
    ///
    /// A processor without double precision can still be prepared for it: it is then prepared for
    /// single precision, and [`process_f64`](Self::process_f64) converts.
    ///
    /// Fails with whatever [`Processor::prepare`] returns, or with
    /// [`ProcessorError::OutOfMemory`]. After a failure the runtime is released, even if it was
    /// prepared before, because the processor may have changed part of its state.
    /// That includes running out of memory after the processor itself was prepared: it is then
    /// not reset, and hears of it only through the next `prepare`.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// runtime.prepare(&ProcessConfig::new(44_100.0, 256).unwrap()).unwrap();
    /// runtime.prepare(&ProcessConfig::new(96_000.0, 64).unwrap()).unwrap();
    /// assert_eq!(runtime.config().unwrap().sample_rate(), 96_000.0);
    /// ```
    #[doc(alias = "prepareToPlay")]
    pub fn prepare(&mut self, config: &ProcessConfig) -> Result<(), ProcessorError> {
        self.active = None;
        let double = config.precision() == Precision::Double;
        let converts = double && !self.processor.supports_double_precision();
        let native = if converts {
            config.with_precision(Precision::Single)
        } else {
            *config
        };
        let prepared = prepare_processor(&mut *self.processor, &native, &self.param_layout)?;
        let latency = if self.delays_bypass && !self.bypass.has_param() {
            self.processor.latency_samples()
        } else {
            0
        };
        let changes = prepared.param_change_capacity();
        self.active = Some(Active {
            config: *config,
            prepared,
            engine: Engine::new(&native, converts, self.layout(), latency, changes)?,
        });
        self.publish_details();
        Ok(())
    }

    /// Stops processing: resets the processor and returns to the released state. Message thread.
    /// Does nothing when already released.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// runtime.prepare(&ProcessConfig::new(48_000.0, 64).unwrap()).unwrap();
    /// runtime.release();
    /// assert!(!runtime.is_prepared());
    /// ```
    #[doc(alias = "releaseResources")]
    pub fn release(&mut self) {
        if self.active.take().is_some() {
            self.processor.reset();
        }
    }

    /// Whether the last [`prepare`](Self::prepare) succeeded and nothing has released it since.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert!(!syrp_processors::ProcessorRuntime::new(P).unwrap().is_prepared());
    /// ```
    #[must_use]
    pub fn is_prepared(&self) -> bool {
        self.active.is_some()
    }

    /// The configuration the runtime is prepared for, or `None` while released.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert_eq!(syrp_processors::ProcessorRuntime::new(P).unwrap().config(), None);
    /// ```
    #[doc(alias = "getSampleRate")]
    #[doc(alias = "getBlockSize")]
    #[must_use]
    pub fn config(&self) -> Option<ProcessConfig> {
        Some(self.active.as_ref()?.config)
    }

    /// The capacity to give the block's [`ParamChanges`](syrp_plugin_api::ParamChanges) stream,
    /// as the processor asked for in `prepare`; 0 while released.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, cx: &mut PrepareCtx<'_>) -> Result<(), PluginError> { cx.reserve_param_changes(32); Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// runtime.prepare(&ProcessConfig::new(48_000.0, 64).unwrap()).unwrap();
    /// let changes = ParamChanges::with_capacity(runtime.param_change_capacity()).unwrap();
    /// # assert_eq!(changes.capacity(), 32);
    /// ```
    #[must_use]
    pub fn param_change_capacity(&self) -> usize {
        self.active
            .as_ref()
            .map_or(0, |active| active.prepared.param_change_capacity())
    }

    /// The registered parameters, in index order.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert_eq!(syrp_processors::ProcessorRuntime::new(P).unwrap().param_layout().len(), 0);
    /// ```
    #[doc(alias = "getParameters")]
    #[must_use]
    pub fn param_layout(&self) -> &ParamLayout {
        &self.param_layout
    }

    /// The parameter values, readable and writable from any thread.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert!(syrp_processors::ProcessorRuntime::new(P).unwrap().params().is_empty());
    /// ```
    #[must_use]
    pub fn params(&self) -> &Params {
        &self.params
    }

    /// Shared access to the parameters for editors and hosts. It stays valid, and stays
    /// connected to the same values, wherever the runtime moves. Its edits and gestures reach
    /// the listeners of a [`ProcessorNotifier`](crate::ProcessorNotifier); replacing its gesture
    /// sink ends that for the gestures.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let handles = syrp_processors::ProcessorRuntime::new(P).unwrap().handles();
    /// assert!(handles.is_empty());
    /// ```
    #[must_use]
    pub fn handles(&self) -> ParamHandles {
        ParamHandles::shared(Arc::clone(&self.param_layout), Arc::clone(&self.params))
            .with_gestures(Arc::clone(&self.changes) as _)
    }

    /// The name hosts show for this processor. Empty until [`set_name`](Self::set_name).
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert_eq!(syrp_processors::ProcessorRuntime::new(P).unwrap().name(), "");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Names the processor, and tells listeners if the name is new. Message thread.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// runtime.set_name("Lead synth");
    /// assert_eq!(runtime.name(), "Lead synth");
    /// ```
    pub fn set_name(&mut self, name: impl Into<String>) {
        let name = name.into();
        if name != self.name {
            self.name = name;
            self.changes.flag_details(Details::NAME);
        }
    }

    /// Notes the processor's present latency and tail for the listeners. `prepare` and every
    /// processed block do this already; call it after changing them through
    /// [`processor_mut`](Self::processor_mut). RT-safe if the processor's getters are.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// syrp_processors::ProcessorRuntime::new(P).unwrap().publish_details();
    /// ```
    #[doc(alias = "updateHostDisplay")]
    pub fn publish_details(&self) {
        self.changes.publish(&*self.processor);
    }

    /// The latency the processor reports, in samples at the prepared rate.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert_eq!(syrp_processors::ProcessorRuntime::new(P).unwrap().latency_samples(), 0);
    /// ```
    #[doc(alias = "getLatencySamples")]
    #[must_use]
    pub fn latency_samples(&self) -> u32 {
        self.processor.latency_samples()
    }

    /// How long the processor says its output lasts after its input stops.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert_eq!(syrp_processors::ProcessorRuntime::new(P).unwrap().tail(), Tail::None);
    /// ```
    #[doc(alias = "getTailLengthSeconds")]
    #[must_use]
    pub fn tail(&self) -> Tail {
        self.processor.tail()
    }

    /// The processor.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert_eq!(syrp_processors::ProcessorRuntime::new(P).unwrap().processor().bypass_param(), None);
    /// ```
    #[must_use]
    pub fn processor(&self) -> &P {
        &self.processor
    }

    /// The processor, for settings of its own. Leave registering, preparing and processing to
    /// the runtime, which would not notice those calls.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P { taps: u32 } impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P { taps: 1 }).unwrap();
    /// runtime.processor_mut().taps = 4;
    /// assert_eq!(runtime.processor().taps, 4);
    /// ```
    pub fn processor_mut(&mut self) -> &mut P {
        &mut self.processor
    }
}

impl<P: Processor + ?Sized> fmt::Debug for ProcessorRuntime<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessorRuntime")
            .field("params", &self.params.len())
            .field("layout", self.layout())
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}
