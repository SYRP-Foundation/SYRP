// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Typed parameters: builders that make a [`ParamSpec`], handles that read typed values, and
//! groups.

use std::collections::BTreeSet;
use std::fmt;
use std::marker::PhantomData;
use std::ops::RangeInclusive;

use syrp_plugin_api::{
    ParamHandles, ParamIndex, ParamLayout, ParamRange, ParamSpec, Params, PluginError, Smoothing,
};

use crate::ProcessorError;

/// The largest whole number up to which `f32`, the storage of [`Params`], holds every integer.
const MAX_EXACT: i32 = 1 << 24;

mod sealed {
    pub trait Sealed {}
}

/// The type of a parameter's value: [`Float`], [`Int`], [`Bool`] or [`Choice`]. Sealed.
/// ```
/// use syrp_processors::{Bool, ParamKind};
/// assert_eq!(Bool::to_plain(true), 1.0);
/// assert!(!Bool::from_plain(0.0));
/// ```
pub trait ParamKind: sealed::Sealed + 'static {
    /// What a handle of this kind reads and writes.
    type Value: Copy + PartialEq + fmt::Debug + Send + Sync + 'static;

    /// The typed value for a stored plain value. RT-safe.
    /// ```
    /// use syrp_processors::{Int, ParamKind};
    /// assert_eq!(Int::from_plain(-3.0), -3);
    /// ```
    fn from_plain(plain: f32) -> Self::Value;

    /// The plain value to store for a typed value. RT-safe.
    /// ```
    /// use syrp_processors::{Choice, ParamKind};
    /// assert_eq!(Choice::to_plain(2), 2.0);
    /// ```
    fn to_plain(value: Self::Value) -> f64;
}

/// A continuous value (`f32`).
/// ```
/// let handle = syrp_processors::ParamHandle::<syrp_processors::Float>::new(syrp_plugin_api::ParamIndex::new(0));
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Float;

/// A whole number (`i32`).
/// ```
/// let handle = syrp_processors::ParamHandle::<syrp_processors::Int>::new(syrp_plugin_api::ParamIndex::new(0));
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Int;

/// On or off (`bool`).
/// ```
/// let handle = syrp_processors::ParamHandle::<syrp_processors::Bool>::new(syrp_plugin_api::ParamIndex::new(0));
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Bool;

/// One of a list of labels, by index (`usize`).
/// ```
/// let handle = syrp_processors::ParamHandle::<syrp_processors::Choice>::new(syrp_plugin_api::ParamIndex::new(0));
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Choice;

impl sealed::Sealed for Float {}
impl sealed::Sealed for Int {}
impl sealed::Sealed for Bool {}
impl sealed::Sealed for Choice {}

impl ParamKind for Float {
    type Value = f32;

    fn from_plain(plain: f32) -> f32 {
        plain
    }

    fn to_plain(value: f32) -> f64 {
        f64::from(value)
    }
}

impl ParamKind for Int {
    type Value = i32;

    fn from_plain(plain: f32) -> i32 {
        plain.round() as i32
    }

    fn to_plain(value: i32) -> f64 {
        f64::from(value)
    }
}

impl ParamKind for Bool {
    type Value = bool;

    fn from_plain(plain: f32) -> bool {
        plain >= 0.5
    }

    fn to_plain(value: bool) -> f64 {
        f64::from(u8::from(value))
    }
}

impl ParamKind for Choice {
    type Value = usize;

    fn from_plain(plain: f32) -> usize {
        plain.round() as usize
    }

    fn to_plain(value: usize) -> f64 {
        value as f64
    }
}

/// Builds one typed parameter; use it through [`FloatParam`], [`IntParam`], [`BoolParam`] and
/// [`ChoiceParam`].
///
/// [`register`](Self::register) adds the parameter to a layout and returns the handle to read
/// it with. Invalid settings are reported there.
/// ```
/// use syrp_plugin_api::{ParamLayout, ParamRange, Params};
/// use syrp_processors::{BoolParam, FloatParam};
/// let mut layout = ParamLayout::new();
/// let mix = FloatParam::new("mix", "Mix", ParamRange::new(0.0, 1.0)).with_default(0.5).register(&mut layout)?;
/// let mute = BoolParam::new("mute", "Mute").register(&mut layout)?;
/// let params = Params::new(&layout)?;
/// assert_eq!((mix.get(&params), mute.get(&params)), (0.5, false));
/// # Ok::<(), syrp_plugin_api::PluginError>(())
/// ```
#[doc(alias = "RangedAudioParameter")]
#[doc(alias = "RangedAudioParameterAttributes")]
#[doc(alias = "AudioProcessorParameterWithID")]
#[doc(alias = "AudioProcessorParameterWithIDAttributes")]
#[derive(Debug, Clone)]
pub struct Param<K: ParamKind> {
    spec: ParamSpec,
    default: f64,
    kind: PhantomData<K>,
}

/// A continuous parameter over a [`ParamRange`], which may have a step and a skew.
/// ```
/// use syrp_plugin_api::ParamRange;
/// let cutoff = syrp_processors::FloatParam::new("cutoff", "Cutoff", ParamRange::new(20.0, 20_000.0).with_centre(1_000.0))
///     .with_default(440.0)
///     .with_unit("Hz");
/// assert_eq!(cutoff.into_spec().value_to_text(440.0), "440.00 Hz");
/// ```
#[doc(alias = "AudioParameterFloat")]
#[doc(alias = "AudioParameterFloatAttributes")]
pub type FloatParam = Param<Float>;

/// A whole-number parameter; every value that reaches it is rounded to the nearest one.
/// ```
/// let voices = syrp_processors::IntParam::new("voices", "Voices", 1..=16).with_default(8).into_spec();
/// assert_eq!((voices.range().snap(3.4), voices.value_to_text(3.0)), (3.0, "3".to_string()));
/// ```
#[doc(alias = "AudioParameterInt")]
#[doc(alias = "AudioParameterIntAttributes")]
pub type IntParam = Param<Int>;

/// An on/off parameter, shown as "On" and "Off".
/// ```
/// let mute = syrp_processors::BoolParam::new("mute", "Mute").into_spec();
/// assert_eq!((mute.value_to_text(1.0), mute.text_to_value("off")), ("On".to_string(), Some(0.0)));
/// ```
#[doc(alias = "AudioParameterBool")]
#[doc(alias = "AudioParameterBoolAttributes")]
pub type BoolParam = Param<Bool>;

/// A parameter that picks one of a list of labels; its value is the index.
/// ```
/// let wave = syrp_processors::ChoiceParam::new("wave", "Wave", ["Sine", "Saw"]).with_default(1).into_spec();
/// assert_eq!((wave.value_to_text(1.0), wave.text_to_value("Sine")), ("Saw".to_string(), Some(0.0)));
/// ```
#[doc(alias = "AudioParameterChoice")]
#[doc(alias = "AudioParameterChoiceAttributes")]
pub type ChoiceParam = Param<Choice>;

impl Param<Float> {
    /// A float parameter over `range`, starting at the low end unless
    /// [`with_default`](Param::with_default) says otherwise.
    /// ```
    /// let p = syrp_processors::FloatParam::new("mix", "Mix", syrp_plugin_api::ParamRange::new(0.0, 1.0));
    /// assert_eq!(p.into_spec().default_value(), 0.0);
    /// ```
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>, range: ParamRange) -> Self {
        Self::build(ParamSpec::new(id, name, range))
    }
}

impl Param<Int> {
    /// An integer parameter over `range`, starting at its low end.
    ///
    /// Values are stored as `f32`, so [`register`](Param::register) refuses bounds beyond
    /// 2^24 (16,777,216) either way, where not every integer has an `f32`. It also refuses a
    /// range with fewer than two values.
    /// ```
    /// let p = syrp_processors::IntParam::new("steps", "Steps", -4..=4);
    /// assert_eq!(p.into_spec().default_value(), -4.0);
    /// ```
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>, range: RangeInclusive<i32>) -> Self {
        let exact = -MAX_EXACT..=MAX_EXACT;
        let range = if exact.contains(range.start()) && exact.contains(range.end()) {
            ParamRange::new(f64::from(*range.start()), f64::from(*range.end())).with_step(1.0)
        } else {
            // Not a valid range, so that registering reports it.
            ParamRange::new(f64::NAN, f64::NAN)
        };
        Self::build(ParamSpec::new(id, name, range))
    }
}

impl Param<Bool> {
    /// An on/off parameter, off by default.
    ///
    /// Its text is "On" or "Off". Typed text may also be "true", "yes", "1" and their
    /// opposites, in any case.
    /// ```
    /// let p = syrp_processors::BoolParam::new("sync", "Tempo sync").with_default(true);
    /// assert_eq!(p.into_spec().default_value(), 1.0);
    /// ```
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self::build(ParamSpec::new(
            id,
            name,
            ParamRange::new(0.0, 1.0).with_step(1.0),
        ))
        .with_value_to_text(|on| if on { "On" } else { "Off" }.to_owned())
        .with_text_to_value(|text| {
            let is = |word: &&str| text.trim().eq_ignore_ascii_case(word);
            if ["on", "true", "yes", "1"].iter().any(is) {
                return Some(true);
            }
            let off = ["off", "false", "no", "0"].iter().any(is);
            off.then_some(false)
        })
    }
}

impl Param<Choice> {
    /// A choice between `labels`, the first by default.
    ///
    /// Typed text picks the label it equals, or else the first one that differs only in ASCII
    /// case. [`register`](Param::register) refuses fewer than two labels.
    /// ```
    /// let p = syrp_processors::ChoiceParam::new("mode", "Mode", ["LP", "BP", "HP"]);
    /// assert_eq!(p.into_spec().range().end(), 2.0);
    /// ```
    #[must_use]
    pub fn new<L: Into<String>>(
        id: impl Into<String>,
        name: impl Into<String>,
        labels: impl IntoIterator<Item = L>,
    ) -> Self {
        let labels: Vec<String> = labels.into_iter().map(Into::into).collect();
        let parse = labels.clone();
        // With fewer than two labels this range is empty, which registering reports.
        let last = labels.len().saturating_sub(1) as f64;
        Self::build(ParamSpec::new(
            id,
            name,
            ParamRange::new(0.0, last).with_step(1.0),
        ))
        .with_value_to_text(move |i| labels.get(i).cloned().unwrap_or_default())
        .with_text_to_value(move |text| {
            let text = text.trim();
            let exact = parse.iter().position(|l| l.trim() == text);
            exact.or_else(|| {
                parse
                    .iter()
                    .position(|l| l.trim().eq_ignore_ascii_case(text))
            })
        })
    }
}

impl<K: ParamKind> Param<K> {
    fn build(spec: ParamSpec) -> Self {
        Self {
            default: spec.default_value(),
            spec,
            kind: PhantomData,
        }
    }

    /// Sets the default value, which must lie in the range.
    /// ```
    /// let p = syrp_processors::IntParam::new("n", "N", 0..=9).with_default(4);
    /// assert_eq!(p.into_spec().default_value(), 4.0);
    /// ```
    #[must_use]
    pub fn with_default(mut self, value: K::Value) -> Self {
        self.default = K::to_plain(value);
        self
    }

    /// Sets the unit, such as `"dB"`.
    /// ```
    /// let p = syrp_processors::IntParam::new("t", "Transpose", -12..=12).with_unit("st");
    /// assert_eq!(p.into_spec().value_to_text(7.0), "7 st");
    /// ```
    #[doc(alias = "withLabel")]
    #[must_use]
    pub fn with_unit(mut self, unit: impl Into<String>) -> Self {
        self.spec = self.spec.with_unit(unit);
        self
    }

    /// Declares how the processor smooths changes; see [`ParamSmoothers`](crate::ParamSmoothers).
    /// ```
    /// use syrp_plugin_api::{ParamRange, Smoothing};
    /// let smoothing = Smoothing::Linear(std::time::Duration::from_millis(20));
    /// let p = syrp_processors::FloatParam::new("g", "Gain", ParamRange::new(0.0, 1.0)).with_smoothing(smoothing);
    /// assert_eq!(p.into_spec().smoothing(), smoothing);
    /// ```
    #[must_use]
    pub fn with_smoothing(mut self, smoothing: Smoothing) -> Self {
        self.spec = self.spec.with_smoothing(smoothing);
        self
    }

    /// Whether hosts may automate the parameter. On by default.
    /// ```
    /// let p = syrp_processors::BoolParam::new("hq", "High quality").with_automatable(false);
    /// assert!(!p.into_spec().is_automatable());
    /// ```
    #[must_use]
    pub fn with_automatable(mut self, automatable: bool) -> Self {
        self.spec = self.spec.with_automatable(automatable);
        self
    }

    /// Replaces the conversion from a value to its text.
    /// ```
    /// let p = syrp_processors::IntParam::new("n", "N", 0..=3).with_value_to_text(|n| "*".repeat(n as usize));
    /// assert_eq!(p.into_spec().value_to_text(3.0), "***");
    /// ```
    #[doc(alias = "withStringFromValueFunction")]
    #[must_use]
    pub fn with_value_to_text(
        mut self,
        f: impl Fn(K::Value) -> String + Send + Sync + 'static,
    ) -> Self {
        let to_text = move |plain| f(K::from_plain(plain as f32));
        self.spec = self.spec.with_value_to_text(to_text);
        self
    }

    /// Replaces the conversion from typed text to a value; `None` means the text is not one.
    /// ```
    /// let p = syrp_processors::IntParam::new("n", "N", 0..=9).with_text_to_value(|t| (t == "max").then_some(9));
    /// assert_eq!(p.into_spec().text_to_value("max"), Some(9.0));
    /// ```
    #[doc(alias = "withValueFromStringFunction")]
    #[must_use]
    pub fn with_text_to_value(
        mut self,
        f: impl Fn(&str) -> Option<K::Value> + Send + Sync + 'static,
    ) -> Self {
        let from_text = move |text: &str| f(text).map(K::to_plain);
        self.spec = self.spec.with_text_to_value(from_text);
        self
    }

    /// The plain specification, for code that registers it itself.
    /// ```
    /// assert_eq!(syrp_processors::BoolParam::new("a", "A").into_spec().id(), "a");
    /// ```
    #[must_use]
    pub fn into_spec(self) -> ParamSpec {
        // An `f32` default equal to a bound can lie just outside it as an `f64`.
        let range = *self.spec.range();
        let same = |bound: f64| self.default as f32 == bound as f32;
        let default = match self.default {
            _ if same(range.end()) => range.end(),
            _ if same(range.start()) => range.start(),
            other => other,
        };
        self.spec.with_default(default)
    }

    /// Adds the parameter to `layout` and returns its handle. Fails like
    /// [`ParamLayout::register`].
    /// ```
    /// use syrp_plugin_api::{ParamLayout, PluginError};
    /// let mut layout = ParamLayout::new();
    /// let one_label = syrp_processors::ChoiceParam::new("c", "C", ["Only"]);
    /// assert_eq!(one_label.register(&mut layout).unwrap_err(), PluginError::InvalidParamSpec);
    /// ```
    pub fn register(self, layout: &mut ParamLayout) -> Result<ParamHandle<K>, PluginError> {
        layout.register(self.into_spec()).map(ParamHandle::new)
    }
}

/// Reads and writes one registered parameter as its own type. It holds only the index.
/// ```
/// use syrp_plugin_api::{ParamHandles, ParamLayout};
/// let mut layout = ParamLayout::new();
/// let wave = syrp_processors::ChoiceParam::new("wave", "Wave", ["Sine", "Saw"]).register(&mut layout).unwrap();
/// let handles = ParamHandles::new(&layout).unwrap();
/// wave.set(&handles, 1);
/// assert_eq!(handles.text(wave.index()).as_deref(), Some("Saw"));
/// ```
pub struct ParamHandle<K: ParamKind> {
    index: ParamIndex,
    kind: PhantomData<fn() -> K>,
}

/// The handle of a [`FloatParam`]; reads `f32`.
/// ```
/// # fn f(gain: syrp_processors::FloatHandle, params: &syrp_plugin_api::Params) -> f32 {
/// gain.get(params)
/// # }
/// ```
pub type FloatHandle = ParamHandle<Float>;

/// The handle of an [`IntParam`]; reads `i32`.
/// ```
/// # fn f(voices: syrp_processors::IntHandle, params: &syrp_plugin_api::Params) -> i32 {
/// voices.get(params)
/// # }
/// ```
pub type IntHandle = ParamHandle<Int>;

/// The handle of a [`BoolParam`]; reads `bool`.
/// ```
/// # fn f(mute: syrp_processors::BoolHandle, params: &syrp_plugin_api::Params) -> bool {
/// mute.get(params)
/// # }
/// ```
pub type BoolHandle = ParamHandle<Bool>;

/// The handle of a [`ChoiceParam`]; reads the chosen index as `usize`.
/// ```
/// # fn f(wave: syrp_processors::ChoiceHandle, params: &syrp_plugin_api::Params) -> usize {
/// wave.get(params)
/// # }
/// ```
pub type ChoiceHandle = ParamHandle<Choice>;

impl<K: ParamKind> ParamHandle<K> {
    /// The handle for `index`, for a parameter registered elsewhere, or to fill a field until
    /// `register_params` runs. The kind is not checked: a handle of the wrong kind is harmless
    /// but reads and writes values that make no sense for the parameter.
    /// ```
    /// use syrp_plugin_api::ParamIndex;
    /// assert_eq!(syrp_processors::IntHandle::new(ParamIndex::new(3)).index(), ParamIndex::new(3));
    /// ```
    #[must_use]
    pub const fn new(index: ParamIndex) -> Self {
        Self {
            index,
            kind: PhantomData,
        }
    }

    /// The parameter's index.
    /// ```
    /// # fn f(gain: syrp_processors::FloatHandle, handles: &syrp_plugin_api::ParamHandles) {
    /// handles.begin_gesture(gain.index());
    /// # }
    /// ```
    #[must_use]
    pub const fn index(self) -> ParamIndex {
        self.index
    }

    /// The current value. RT-safe.
    ///
    /// # Panics
    /// If the index is not in `params`, which means the handle came from another layout.
    /// ```
    /// # use syrp_plugin_api::{ParamLayout, Params};
    /// # let mut layout = ParamLayout::new();
    /// let n = syrp_processors::IntParam::new("n", "N", 1..=8).register(&mut layout).unwrap();
    /// assert_eq!(n.get(&Params::new(&layout).unwrap()), 1);
    /// ```
    #[must_use]
    pub fn get(self, params: &Params) -> K::Value {
        K::from_plain(params.get(self.index))
    }

    /// Sets the value, limited to the range, and reports the edit through `handles`.
    /// Message thread. Wrap a drag in `begin_gesture` and `end_gesture` of [`ParamHandles`].
    /// ```
    /// # use syrp_plugin_api::{ParamHandles, ParamLayout};
    /// # let mut layout = ParamLayout::new();
    /// let n = syrp_processors::IntParam::new("n", "N", 1..=8).register(&mut layout).unwrap();
    /// let handles = ParamHandles::new(&layout).unwrap();
    /// n.set(&handles, 99);
    /// assert_eq!(handles.get(n.index()), 8.0);
    /// ```
    pub fn set(self, handles: &ParamHandles, value: K::Value) {
        handles.set(self.index, K::to_plain(value));
    }

    /// Sets the value from a proportion of the range, 0 to 1, like [`set`](Self::set).
    /// ```
    /// # use syrp_plugin_api::{ParamHandles, ParamLayout};
    /// # let mut layout = ParamLayout::new();
    /// let on = syrp_processors::BoolParam::new("on", "On").register(&mut layout).unwrap();
    /// let handles = ParamHandles::new(&layout).unwrap();
    /// on.set_normalised(&handles, 0.8);
    /// assert_eq!(handles.get(on.index()), 1.0);
    /// ```
    #[doc(alias = "setValueNotifyingHost")]
    pub fn set_normalised(self, handles: &ParamHandles, normalised: f64) {
        handles.set_normalised(self.index, normalised);
    }
}

// Written out because derives would ask for `K: Clone` and so on.
impl<K: ParamKind> Clone for ParamHandle<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K: ParamKind> Copy for ParamHandle<K> {}

impl<K: ParamKind> PartialEq for ParamHandle<K> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl<K: ParamKind> Eq for ParamHandle<K> {}

impl<K: ParamKind> fmt::Debug for ParamHandle<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ParamHandle").field(&self.index).finish()
    }
}

/// Registers parameters in nested groups, in the order they are added.
///
/// A parameter's [`ParamSpec::group`] becomes the names of its groups from the outside in,
/// joined with [`SEPARATOR`](Self::SEPARATOR). Hosts show that path. The ids only have to be
/// unique among all groups made through the same `ParamGroups`.
/// ```
/// use syrp_plugin_api::{ParamLayout, ParamRange};
/// use syrp_processors::{FloatParam, ParamGroups};
/// let mut layout = ParamLayout::new();
/// let mut groups = ParamGroups::new(&mut layout);
/// let mut filter = groups.group("filter", "Filter")?;
/// let cutoff = filter.add(FloatParam::new("cutoff", "Cutoff", ParamRange::new(20.0, 20_000.0)))?;
/// let mut envelope = filter.group("filter-env", "Envelope")?;
/// let attack = envelope.add(FloatParam::new("attack", "Attack", ParamRange::new(0.0, 5.0)))?;
/// assert_eq!(layout.spec(cutoff.index()).unwrap().group(), Some("Filter"));
/// assert_eq!(layout.spec(attack.index()).unwrap().group(), Some("Filter/Envelope"));
/// # Ok::<(), syrp_processors::ProcessorError>(())
/// ```
#[derive(Debug)]
pub struct ParamGroups<'a> {
    layout: &'a mut ParamLayout,
    ids: BTreeSet<String>,
}

impl<'a> ParamGroups<'a> {
    /// What separates group names in [`ParamSpec::group`].
    /// ```
    /// assert_eq!(syrp_processors::ParamGroups::SEPARATOR, "/");
    /// ```
    pub const SEPARATOR: &'static str = "/";

    /// Starts grouping parameters of `layout`.
    /// ```
    /// let mut layout = syrp_plugin_api::ParamLayout::new();
    /// let groups = syrp_processors::ParamGroups::new(&mut layout);
    /// ```
    #[must_use]
    pub fn new(layout: &'a mut ParamLayout) -> Self {
        let ids = BTreeSet::new();
        Self { layout, ids }
    }

    /// Opens a top-level group. Fails with
    /// [`InvalidGroupId`](ProcessorError::InvalidGroupId) if `id` is empty or taken.
    /// ```
    /// # let mut layout = syrp_plugin_api::ParamLayout::new();
    /// let mut groups = syrp_processors::ParamGroups::new(&mut layout);
    /// groups.group("osc", "Oscillator").unwrap();
    /// assert!(groups.group("osc", "Oscillator 2").is_err());
    /// ```
    #[doc(alias = "addParameterGroup")]
    pub fn group(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
    ) -> Result<ParamGroup<'_>, ProcessorError> {
        ParamGroup::open(self.layout, &mut self.ids, id.into(), name.into())
    }
}

/// One open group of [`ParamGroups`].
/// ```
/// # let mut layout = syrp_plugin_api::ParamLayout::new();
/// let mut groups = syrp_processors::ParamGroups::new(&mut layout);
/// let amp = groups.group("amp", "Amplifier").unwrap();
/// assert_eq!(amp.path(), "Amplifier");
/// ```
#[doc(alias = "AudioProcessorParameterGroup")]
#[derive(Debug)]
pub struct ParamGroup<'a> {
    layout: &'a mut ParamLayout,
    ids: &'a mut BTreeSet<String>,
    path: String,
}

impl<'a> ParamGroup<'a> {
    fn open(
        layout: &'a mut ParamLayout,
        ids: &'a mut BTreeSet<String>,
        id: String,
        path: String,
    ) -> Result<Self, ProcessorError> {
        if id.is_empty() || !ids.insert(id) {
            return Err(ProcessorError::InvalidGroupId);
        }
        Ok(Self { layout, ids, path })
    }

    /// The group's names from the outside in, as its parameters report them.
    /// ```
    /// # fn f(group: &syrp_processors::ParamGroup<'_>) {
    /// println!("{}", group.path());
    /// # }
    /// ```
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Registers `param` in this group. Fails like [`ParamLayout::register`].
    /// ```
    /// # fn f(group: &mut syrp_processors::ParamGroup<'_>) -> Result<(), syrp_plugin_api::PluginError> {
    /// let mute = group.add(syrp_processors::BoolParam::new("mute", "Mute"))?;
    /// # Ok(()) }
    /// ```
    #[doc(alias = "addChild")]
    pub fn add<K: ParamKind>(&mut self, param: Param<K>) -> Result<ParamHandle<K>, PluginError> {
        let spec = param.into_spec().with_group(self.path.clone());
        self.layout.register(spec).map(ParamHandle::new)
    }

    /// Opens a group inside this one. Fails like [`ParamGroups::group`].
    /// ```
    /// # fn f(filter: &mut syrp_processors::ParamGroup<'_>) -> Result<(), syrp_processors::ProcessorError> {
    /// let envelope = filter.group("filter-env", "Envelope")?;
    /// # Ok(()) }
    /// ```
    pub fn group(
        &mut self,
        id: impl Into<String>,
        name: impl AsRef<str>,
    ) -> Result<ParamGroup<'_>, ProcessorError> {
        let path = [&self.path, name.as_ref()].join(ParamGroups::SEPARATOR);
        ParamGroup::open(self.layout, self.ids, id.into(), path)
    }
}
