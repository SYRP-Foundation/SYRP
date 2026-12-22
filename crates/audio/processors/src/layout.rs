// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Bus layout negotiation and per-bus queries.

use std::ops::Range;

use syrp_audio_api::{Bus, BusLayout, ChannelSet, LayoutResponse};
use syrp_plugin_api::Processor;

use crate::notify::Details;
use crate::{ProcessorError, ProcessorRuntime};

/// Which side of a processor a bus is on.
/// ```
/// use syrp_processors::BusDirection;
/// assert_ne!(BusDirection::Input, BusDirection::Output);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BusDirection {
    /// Audio the processor receives.
    Input,
    /// Audio the processor produces.
    Output,
}

impl BusDirection {
    fn buses(self, layout: &BusLayout) -> &[Bus] {
        match self {
            BusDirection::Input => layout.inputs(),
            BusDirection::Output => layout.outputs(),
        }
    }
}

/// One bus of a runtime's current layout, from [`ProcessorRuntime::bus`].
/// ```
/// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
/// use syrp_processors::{BusDirection, ProcessorRuntime};
/// let runtime = ProcessorRuntime::new(P).unwrap();
/// let bus = runtime.bus(BusDirection::Input, 0).unwrap();
/// assert_eq!((bus.name(), bus.channels(), bus.is_enabled()), ("Input", 0..2, true));
/// ```
#[derive(Debug, Clone, Copy)]
#[doc(alias = "AudioProcessor::Bus")]
pub struct BusRef<'a> {
    bus: &'a Bus,
    index: usize,
    first_channel: usize,
}

impl<'a> BusRef<'a> {
    /// The bus's display name.
    /// ```
    /// # fn f(bus: syrp_processors::BusRef<'_>) {
    /// println!("{}", bus.name());
    /// # }
    /// ```
    #[must_use]
    pub fn name(self) -> &'a str {
        self.bus.name()
    }

    /// The bus's channel set, [`ChannelSet::disabled`] when the bus is off.
    /// ```
    /// # fn f(bus: syrp_processors::BusRef<'_>) -> bool {
    /// bus.channel_set() == syrp_audio_api::ChannelSet::stereo()
    /// # }
    /// ```
    #[doc(alias = "getCurrentLayout")]
    #[must_use]
    pub fn channel_set(self) -> ChannelSet {
        self.bus.channel_set()
    }

    /// The bus's channels within the buffer passed to `process`, where the buses of one
    /// direction follow each other in order. Empty when the bus is off.
    /// ```
    /// # fn f(bus: syrp_processors::BusRef<'_>, audio: syrp_audio_api::AudioBlock<'_, f32>) {
    /// let bus_audio = audio.slice_channels(bus.channels());
    /// # }
    /// ```
    #[doc(alias = "getBusBuffer")]
    #[doc(alias = "getChannelIndexInProcessBlockBuffer")]
    #[must_use]
    pub fn channels(self) -> Range<usize> {
        self.first_channel..self.first_channel + self.bus.channel_count()
    }

    /// Whether the bus carries any channels.
    /// ```
    /// # fn f(bus: syrp_processors::BusRef<'_>) {
    /// assert_eq!(bus.is_enabled(), !bus.channels().is_empty());
    /// # }
    /// ```
    #[must_use]
    pub fn is_enabled(self) -> bool {
        !self.bus.channel_set().is_disabled()
    }

    /// Whether this is the main bus: the first of its direction. The others are sidechains
    /// and auxiliary buses.
    /// ```
    /// # fn f(bus: syrp_processors::BusRef<'_>) -> &'static str {
    /// if bus.is_main() { "main" } else { "aux" }
    /// # }
    /// ```
    #[must_use]
    pub fn is_main(self) -> bool {
        self.index == 0
    }
}

/// The current layout, and what each bus looked like when it was last on.
#[derive(Debug)]
pub(crate) struct LayoutState {
    current: BusLayout,
    enabled_inputs: Vec<Option<ChannelSet>>,
    enabled_outputs: Vec<Option<ChannelSet>>,
}

impl LayoutState {
    pub(crate) fn new(initial: BusLayout) -> Self {
        let mut state = Self {
            current: BusLayout::new(),
            enabled_inputs: Vec::new(),
            enabled_outputs: Vec::new(),
        };
        state.apply(initial);
        state
    }

    fn apply(&mut self, layout: BusLayout) {
        remember(&mut self.enabled_inputs, layout.inputs());
        remember(&mut self.enabled_outputs, layout.outputs());
        self.current = layout;
    }

    /// The current layout with every disabled bus switched back on.
    fn all_enabled(&self) -> BusLayout {
        let mut layout = self.current.clone();
        for i in 0..self.enabled_inputs.len() {
            layout.set_input(i, last_enabled(&self.enabled_inputs, i));
        }
        for i in 0..self.enabled_outputs.len() {
            layout.set_output(i, last_enabled(&self.enabled_outputs, i));
        }
        layout
    }
}

/// Records the set of every bus that is on; the others keep what they had.
fn remember(sets: &mut Vec<Option<ChannelSet>>, buses: &[Bus]) {
    sets.resize(buses.len(), None);
    for (last, bus) in sets.iter_mut().zip(buses) {
        if !bus.channel_set().is_disabled() {
            *last = Some(bus.channel_set());
        }
    }
}

/// The set bus `i` had when it was last on, falling back to the main bus's and then stereo.
fn last_enabled(sets: &[Option<ChannelSet>], i: usize) -> ChannelSet {
    sets[i].or(sets[0]).unwrap_or(ChannelSet::stereo())
}

fn is_all_enabled(layout: &BusLayout) -> bool {
    let mut buses = layout.inputs().iter().chain(layout.outputs());
    buses.all(|bus| !bus.channel_set().is_disabled())
}

/// Bus layouts. Message thread.
impl<P: Processor + ?Sized> ProcessorRuntime<P> {
    /// The current bus layout: the last one accepted, or the processor's default layout.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// assert_eq!(runtime.layout(), &P.default_layout());
    /// ```
    #[doc(alias = "getBusesLayout")]
    #[must_use]
    pub fn layout(&self) -> &BusLayout {
        &self.buses.current
    }

    /// Asks the processor for `layout` and applies what it agrees to, which is returned.
    ///
    /// If the processor proposes another layout, that one is applied when the processor accepts
    /// it. A second proposal counts as a refusal, so negotiation always ends.
    ///
    /// Fails, leaving the layout unchanged, with [`ProcessorError::LayoutWhilePrepared`] between
    /// `prepare` and `release`, or with [`ProcessorError::LayoutRejected`].
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// use syrp_audio_api::{BusLayout, ChannelSet};
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// let mono = BusLayout::new().with_output("Out", ChannelSet::mono());
    /// // This processor only runs in stereo, and says so.
    /// assert_eq!(runtime.set_layout(&mono).unwrap(), P.default_layout());
    /// ```
    #[doc(alias = "setBusesLayout")]
    pub fn set_layout(&mut self, layout: &BusLayout) -> Result<BusLayout, ProcessorError> {
        self.check_layout_can_change()?;
        let agreed = self.negotiate(layout)?;
        self.apply_layout(agreed.clone());
        Ok(agreed)
    }

    /// Applies the first of `candidates` that the processor accepts as it stands, and returns
    /// it. Alternatives the processor proposes are not followed.
    ///
    /// Fails like [`set_layout`](Self::set_layout); an empty list is a rejection.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// use syrp_audio_api::{BusLayout, ChannelSet};
    /// let both = |set| BusLayout::new().with_input("In", set).with_output("Out", set);
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// let chosen = runtime.try_layouts(&[both(ChannelSet::mono()), both(ChannelSet::stereo())]);
    /// assert_eq!(chosen.unwrap(), both(ChannelSet::stereo()));
    /// ```
    #[doc(alias = "checkBusesLayoutSupported")]
    pub fn try_layouts(&mut self, candidates: &[BusLayout]) -> Result<BusLayout, ProcessorError> {
        self.check_layout_can_change()?;
        let accepted = candidates
            .iter()
            .find(|layout| self.accepts(layout))
            .ok_or(ProcessorError::LayoutRejected)?;
        self.apply_layout(accepted.clone());
        Ok(accepted.clone())
    }

    /// Switches every disabled bus back on and returns the new layout.
    ///
    /// JUCE's documentation does not say which channels a bus comes back with. Here it is the
    /// set the bus last had; a bus that has never been on takes the set of the main bus of its
    /// direction, or stereo if that has never been on either.
    ///
    /// Fails like [`set_layout`](Self::set_layout). An alternative from the processor is
    /// followed only if it has every bus on.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// assert_eq!(runtime.enable_all_buses().unwrap(), P.default_layout());
    /// ```
    #[doc(alias = "enableAllBuses")]
    pub fn enable_all_buses(&mut self) -> Result<BusLayout, ProcessorError> {
        self.check_layout_can_change()?;
        let agreed = self.negotiate(&self.buses.all_enabled())?;
        if !is_all_enabled(&agreed) {
            return Err(ProcessorError::LayoutRejected);
        }
        self.apply_layout(agreed.clone());
        Ok(agreed)
    }

    /// Makes `layout` current and tells listeners if it is a different one.
    fn apply_layout(&mut self, layout: BusLayout) {
        if layout != self.buses.current {
            self.changes.flag_details(Details::LAYOUT);
        }
        self.buses.apply(layout);
    }

    /// How many buses the layout has in `direction`, disabled ones included.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// use syrp_processors::{BusDirection, ProcessorRuntime};
    /// assert_eq!(ProcessorRuntime::new(P).unwrap().bus_count(BusDirection::Output), 1);
    /// ```
    #[doc(alias = "getBusCount")]
    #[must_use]
    pub fn bus_count(&self, direction: BusDirection) -> usize {
        direction.buses(self.layout()).len()
    }

    /// The bus at `index` in `direction`, or `None` past the last one.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// use syrp_processors::{BusDirection, ProcessorRuntime};
    /// assert!(ProcessorRuntime::new(P).unwrap().bus(BusDirection::Input, 1).is_none());
    /// ```
    #[doc(alias = "getBus")]
    #[must_use]
    pub fn bus(&self, direction: BusDirection, index: usize) -> Option<BusRef<'_>> {
        let buses = direction.buses(self.layout());
        Some(BusRef {
            bus: buses.get(index)?,
            index,
            first_channel: buses[..index].iter().map(Bus::channel_count).sum(),
        })
    }

    /// The main bus of `direction`: its first bus, or `None` if it has no buses.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// use syrp_processors::{BusDirection, ProcessorRuntime};
    /// let runtime = ProcessorRuntime::new(P).unwrap();
    /// assert!(runtime.main_bus(BusDirection::Output).unwrap().is_main());
    /// ```
    #[must_use]
    pub fn main_bus(&self, direction: BusDirection) -> Option<BusRef<'_>> {
        self.bus(direction, 0)
    }

    /// Input channels over all enabled buses.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert_eq!(syrp_processors::ProcessorRuntime::new(P).unwrap().total_input_channels(), 2);
    /// ```
    #[doc(alias = "getTotalNumInputChannels")]
    #[must_use]
    pub fn total_input_channels(&self) -> usize {
        self.layout().input_channels()
    }

    /// Output channels over all enabled buses.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// assert_eq!(syrp_processors::ProcessorRuntime::new(P).unwrap().total_output_channels(), 2);
    /// ```
    #[doc(alias = "getTotalNumOutputChannels")]
    #[must_use]
    pub fn total_output_channels(&self) -> usize {
        self.layout().output_channels()
    }

    fn check_layout_can_change(&self) -> Result<(), ProcessorError> {
        if self.is_prepared() {
            return Err(ProcessorError::LayoutWhilePrepared);
        }
        Ok(())
    }

    fn accepts(&self, layout: &BusLayout) -> bool {
        self.processor().supports_layout(layout) == LayoutResponse::Accepted
    }

    /// The layout the processor agrees to when offered `wanted`: that one, or its first
    /// proposal if it accepts it.
    fn negotiate(&self, wanted: &BusLayout) -> Result<BusLayout, ProcessorError> {
        match self.processor().supports_layout(wanted) {
            LayoutResponse::Accepted => Ok(wanted.clone()),
            LayoutResponse::Proposed(other) if self.accepts(&other) => Ok(other),
            _ => Err(ProcessorError::LayoutRejected),
        }
    }
}
