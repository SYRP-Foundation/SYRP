// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Saving and restoring parameter values and the processor's own state.

use std::collections::BTreeSet;
use std::fmt;

use syrp_plugin_api::{ParamIndex, PluginError, PluginState, Processor, StateEnvelope};

use crate::{ProcessorError, ProcessorRuntime};

/// The version of the payload layout, which `save_state` documents.
const VERSION: u32 = 1;

const MALFORMED: ProcessorError = ProcessorError::Plugin(PluginError::StateMalformed);

/// Calls into the processor's `PluginState`, for a `P` not otherwise known to have one.
pub(crate) struct StateHooks<P: ?Sized> {
    save: fn(&P) -> Result<Vec<u8>, PluginError>,
    load: fn(&mut P, &[u8]) -> Result<(), PluginError>,
}

impl<P: ?Sized> fmt::Debug for StateHooks<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StateHooks")
    }
}

/// Reads fields off the front of a blob; every read past the end is `MALFORMED`.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Result<&'a [u8], ProcessorError> {
        let (head, rest) = self.0.split_at_checked(len).ok_or(MALFORMED)?;
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], ProcessorError> {
        let (head, rest) = self.0.split_first_chunk().ok_or(MALFORMED)?;
        self.0 = rest;
        Ok(*head)
    }

    fn u32(&mut self) -> Result<u32, ProcessorError> {
        self.array().map(u32::from_le_bytes)
    }
}

/// A payload checked from end to end.
struct Parsed<'a> {
    params: Vec<(&'a str, f32)>,
    own: Option<&'a [u8]>,
}

fn parse(blob: &[u8]) -> Result<Parsed<'_>, ProcessorError> {
    let envelope = StateEnvelope::parse(blob)?;
    match envelope.version() {
        VERSION => {}
        0 => return Err(MALFORMED),
        _ => return Err(PluginError::StateTooNew.into()),
    }
    let mut reader = Reader(envelope.payload());
    let (mut params, mut ids) = (Vec::new(), BTreeSet::new());
    // The count is not trusted for sizing: a wrong one runs into the end of the data.
    for _ in 0..reader.u32()? {
        let len = usize::try_from(reader.u32()?).map_err(|_| MALFORMED)?;
        let id = std::str::from_utf8(reader.bytes(len)?).map_err(|_| MALFORMED)?;
        let value = f32::from_le_bytes(reader.array()?);
        if id.is_empty() || !value.is_finite() || !ids.insert(id) {
            return Err(MALFORMED);
        }
        params.push((id, value));
    }
    let own = match reader.array()? {
        [0] => None,
        [1] => {
            let len = usize::try_from(u64::from_le_bytes(reader.array()?));
            Some(reader.bytes(len.map_err(|_| MALFORMED)?)?)
        }
        _ => return Err(MALFORMED),
    };
    if !reader.0.is_empty() {
        return Err(MALFORMED);
    }
    if let Some(own) = own {
        StateEnvelope::parse(own)?;
    }
    Ok(Parsed { params, own })
}

impl<P: Processor + PluginState> ProcessorRuntime<P> {
    /// [`new`](ProcessorRuntime::new) for a processor with state of its own, which then
    /// becomes part of [`save_state`](Self::save_state) and [`load_state`](Self::load_state).
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P(u8); impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// impl PluginState for P {
    ///     fn state_version(&self) -> u32 { 1 }
    ///     fn save_state(&self, out: &mut Vec<u8>) -> Result<(), PluginError> { out.push(self.0); Ok(()) }
    ///     fn load_state(&mut self, _: u32, data: &[u8]) -> Result<(), PluginError> {
    ///         self.0 = *data.first().ok_or(PluginError::StateMalformed)?;
    ///         Ok(())
    ///     }
    /// }
    /// let blob = syrp_processors::ProcessorRuntime::with_state(P(7)).unwrap().save_state().unwrap();
    /// let mut other = syrp_processors::ProcessorRuntime::with_state(P(0)).unwrap();
    /// other.load_state(&blob).unwrap();
    /// assert_eq!(other.processor().0, 7);
    /// ```
    pub fn with_state(processor: P) -> Result<Self, ProcessorError> {
        Self::from_box_with_state(Box::new(processor))
    }
}

/// State. Message thread.
impl<P: Processor + ?Sized> ProcessorRuntime<P> {
    /// [`with_state`](ProcessorRuntime::with_state) for a boxed processor, which may be a trait
    /// object of a trait that extends both [`Processor`] and [`PluginState`].
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// # impl PluginState for P { fn state_version(&self) -> u32 { 1 } fn save_state(&self, _: &mut Vec<u8>) -> Result<(), PluginError> { Ok(()) } fn load_state(&mut self, _: u32, _: &[u8]) -> Result<(), PluginError> { Ok(()) } }
    /// trait Plugin: Processor + PluginState {}
    /// impl Plugin for P {}
    /// let boxed: Box<dyn Plugin> = Box::new(P);
    /// assert!(syrp_processors::ProcessorRuntime::from_box_with_state(boxed).is_ok());
    /// ```
    pub fn from_box_with_state(processor: Box<P>) -> Result<Self, ProcessorError>
    where
        P: PluginState,
    {
        let mut runtime = Self::from_box(processor)?;
        runtime.state = Some(StateHooks {
            save: |processor| syrp_plugin_api::save_state(processor),
            load: |processor, blob| syrp_plugin_api::load_state(processor, blob),
        });
        Ok(runtime)
    }

    /// Saves every parameter's value, and the processor's own state if the runtime was made
    /// with [`with_state`](ProcessorRuntime::with_state).
    ///
    /// The result is a [`StateEnvelope`] at version 1. Its payload is little-endian without
    /// padding: the number of parameters (`u32`); for each one the length of its id (`u32`),
    /// the id in UTF-8 and the plain value (`f32`); a byte that is 1 if the processor's own
    /// state follows and 0 if not; and in the first case its length (`u64`) and an envelope of
    /// its own. This is Syrp's format, not JUCE's.
    ///
    /// Fails with whatever [`PluginState::save_state`] returns.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let blob = syrp_processors::ProcessorRuntime::new(P).unwrap().save_state().unwrap();
    /// assert_eq!(StateEnvelope::parse(&blob).unwrap().payload(), [0; 5]);
    /// ```
    #[doc(alias = "getStateInformation")]
    pub fn save_state(&self) -> Result<Vec<u8>, ProcessorError> {
        let own = match &self.state {
            Some(hooks) => Some((hooks.save)(&self.processor)?),
            None => None,
        };
        let too_big = |_| ProcessorError::Plugin(PluginError::AllocationFailed);
        let mut payload = Vec::new();
        let count = u32::try_from(self.param_layout.len()).map_err(too_big)?;
        payload.extend_from_slice(&count.to_le_bytes());
        for (i, spec) in (0..).zip(self.param_layout.specs()) {
            let id = spec.id().as_bytes();
            let len = u32::try_from(id.len()).map_err(too_big)?;
            payload.extend_from_slice(&len.to_le_bytes());
            payload.extend_from_slice(id);
            // Loading accepts only finite values, whatever was written into `Params`.
            let value = f64::from(self.params.get(ParamIndex::new(i)));
            let value = spec.range().snap(value) as f32;
            payload.extend_from_slice(&value.to_le_bytes());
        }
        payload.push(u8::from(own.is_some()));
        if let Some(own) = own {
            payload.extend_from_slice(&(own.len() as u64).to_le_bytes());
            payload.extend_from_slice(&own);
        }
        let mut blob = Vec::new();
        StateEnvelope::write(VERSION, &payload, &mut blob);
        Ok(blob)
    }

    /// Restores what [`save_state`](Self::save_state) saved, matching parameters by id.
    ///
    /// Values are limited to the parameter's range. Ids this processor does not have are
    /// ignored, and parameters the blob does not mention keep their value. State of the
    /// processor's own is ignored if this runtime has nowhere to put it; if the blob has none,
    /// the processor keeps what it has.
    ///
    /// Fails, with every parameter unchanged, with
    /// [`PluginError::StateMalformed`] for a truncated or corrupt blob,
    /// [`PluginError::StateTooNew`] for one from a later version, or whatever
    /// [`PluginState::load_state`] returns.
    /// ```
    /// # use syrp_plugin_api::*; use syrp_audio_api::ProcessConfig; struct P; impl Processor for P { fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {} }
    /// let mut runtime = syrp_processors::ProcessorRuntime::new(P).unwrap();
    /// assert!(runtime.load_state(b"not a state").is_err());
    /// ```
    #[doc(alias = "setStateInformation")]
    pub fn load_state(&mut self, blob: &[u8]) -> Result<(), ProcessorError> {
        let parsed = parse(blob)?;
        // First, because it is the last step that can fail.
        if let (Some(hooks), Some(own)) = (&self.state, parsed.own) {
            (hooks.load)(&mut self.processor, own)?;
        }
        for (id, value) in parsed.params {
            let index = self.param_layout.index_of(id);
            if let Some((index, spec)) = index.and_then(|i| Some((i, self.param_layout.spec(i)?))) {
                let value = spec.range().snap(f64::from(value)) as f32;
                self.changes.store(&self.params, index, value);
            }
        }
        self.publish_details();
        Ok(())
    }
}
