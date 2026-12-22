// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ParamTreeLayout`]: the parameters and nested groups a tree is built from.

use std::collections::BTreeSet;

use syrp_plugin_api::{ParamLayout, ParamSpec, PluginError};

use super::ParamTreeError;
use crate::{Param, ParamGroups, ParamKind};

/// One entry of a layout or a group.
#[derive(Debug, Clone)]
pub(super) enum Item {
    Param(Box<ParamSpec>),
    Group(ParamTreeGroup),
}

/// The parameters of a [`ParamTree`](crate::ParamTree), in order, with nested groups.
///
/// The processor needs the same parameters. [`register`](Self::register) gives them to it, so
/// one function that makes the layout serves both.
/// ```
/// use syrp_plugin_api::{ParamLayout, ParamRange};
/// use syrp_processors::{BoolParam, FloatParam, ParamTreeGroup, ParamTreeLayout};
///
/// fn layout() -> ParamTreeLayout {
///     let cutoff = FloatParam::new("cutoff", "Cutoff", ParamRange::new(20.0, 20_000.0));
///     ParamTreeLayout::new()
///         .with_param(BoolParam::new("mute", "Mute"))
///         .with_group(ParamTreeGroup::new("filter", "Filter").with_param(cutoff.with_unit("Hz")))
/// }
///
/// // In `Processor::register_params`:
/// let mut params = ParamLayout::new();
/// layout().register(&mut params).unwrap();
/// assert_eq!(params.len(), 2);
/// assert_eq!(params.specs()[1].group(), Some("Filter"));
/// ```
#[doc(alias = "ParameterLayout")]
#[derive(Debug, Clone, Default)]
pub struct ParamTreeLayout {
    items: Vec<Item>,
}

/// A named group of parameters and further groups in a [`ParamTreeLayout`].
/// ```
/// use syrp_processors::{BoolParam, ParamTreeGroup};
/// let sync = ParamTreeGroup::new("lfo-sync", "Sync").with_param(BoolParam::new("sync", "On"));
/// let lfo = ParamTreeGroup::new("lfo", "LFO").with_group(sync);
/// assert_eq!((lfo.id(), lfo.name()), ("lfo", "LFO"));
/// ```
#[doc(alias = "AudioProcessorParameterGroup")]
#[derive(Debug, Clone)]
pub struct ParamTreeGroup {
    id: String,
    name: String,
    items: Vec<Item>,
}

impl ParamTreeLayout {
    /// A layout without parameters.
    /// ```
    /// let mut params = syrp_plugin_api::ParamLayout::new();
    /// syrp_processors::ParamTreeLayout::new().register(&mut params).unwrap();
    /// assert!(params.is_empty());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a parameter: a typed one such as [`FloatParam`](crate::FloatParam), or a
    /// [`ParamSpec`]. Its group is the one it is added to, whatever the `ParamSpec` says.
    /// ```
    /// use syrp_plugin_api::{ParamRange, ParamSpec};
    /// let mix = ParamSpec::new("mix", "Mix", ParamRange::new(0.0, 1.0));
    /// let layout = syrp_processors::ParamTreeLayout::new().with_param(mix);
    /// ```
    #[must_use]
    pub fn with_param(mut self, param: impl Into<ParamSpec>) -> Self {
        self.items.push(Item::Param(Box::new(param.into())));
        self
    }

    /// Adds a group.
    /// ```
    /// use syrp_processors::{ParamTreeGroup, ParamTreeLayout};
    /// let layout = ParamTreeLayout::new().with_group(ParamTreeGroup::new("eq", "Equaliser"));
    /// ```
    #[must_use]
    pub fn with_group(mut self, group: ParamTreeGroup) -> Self {
        self.items.push(Item::Group(group));
        self
    }

    /// Registers every parameter with a processor's layout, in order, each with the path of its
    /// group names as [`ParamGroups`] makes it. Call it from
    /// [`Processor::register_params`](syrp_plugin_api::Processor::register_params).
    ///
    /// Fails with the first error of [`ParamLayout::register`]; the parameters before that one
    /// stay registered.
    /// ```
    /// # use syrp_plugin_api::ParamLayout; use syrp_processors::{BoolParam, ParamTreeLayout};
    /// let mut params = ParamLayout::new();
    /// ParamTreeLayout::new().with_param(BoolParam::new("on", "On")).register(&mut params).unwrap();
    /// assert_eq!(params.specs()[0].id(), "on");
    /// ```
    pub fn register(&self, params: &mut ParamLayout) -> Result<(), PluginError> {
        register(&self.items, None, params)
    }

    pub(super) fn items(&self) -> &[Item] {
        &self.items
    }

    /// Checks the layout by itself and against the processor's parameters.
    pub(super) fn check(&self, params: &ParamLayout) -> Result<(), ParamTreeError> {
        let (mut ids, mut groups) = (BTreeSet::new(), BTreeSet::new());
        check(&self.items, params, &mut ids, &mut groups)?;
        let missing = params.specs().iter().find(|spec| !ids.contains(spec.id()));
        match missing {
            Some(spec) => Err(ParamTreeError::MissingParam(spec.id().to_owned())),
            None => Ok(()),
        }
    }
}

impl ParamTreeGroup {
    /// An empty group. The id must not be empty, nor that of another group in the same layout.
    /// Hosts see the path of names only, so to them two groups with the same name in the same
    /// place are one.
    /// ```
    /// let group = syrp_processors::ParamTreeGroup::new("env", "Envelope");
    /// ```
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            items: Vec::new(),
        }
    }

    /// Adds a parameter, like [`ParamTreeLayout::with_param`].
    /// ```
    /// use syrp_processors::{BoolParam, ParamTreeGroup};
    /// let group = ParamTreeGroup::new("lfo", "LFO").with_param(BoolParam::new("sync", "Sync"));
    /// ```
    #[must_use]
    pub fn with_param(mut self, param: impl Into<ParamSpec>) -> Self {
        self.items.push(Item::Param(Box::new(param.into())));
        self
    }

    /// Adds a group inside this one.
    /// ```
    /// use syrp_processors::ParamTreeGroup;
    /// let eq = ParamTreeGroup::new("eq", "Equaliser").with_group(ParamTreeGroup::new("low", "Low"));
    /// ```
    #[must_use]
    pub fn with_group(mut self, group: ParamTreeGroup) -> Self {
        self.items.push(Item::Group(group));
        self
    }

    /// The id.
    /// ```
    /// assert_eq!(syrp_processors::ParamTreeGroup::new("env", "Envelope").id(), "env");
    /// ```
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name hosts show.
    /// ```
    /// assert_eq!(syrp_processors::ParamTreeGroup::new("env", "Envelope").name(), "Envelope");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn items(&self) -> &[Item] {
        &self.items
    }
}

impl<K: ParamKind> From<Param<K>> for ParamSpec {
    fn from(param: Param<K>) -> Self {
        param.into_spec()
    }
}

fn register(
    items: &[Item],
    path: Option<&str>,
    params: &mut ParamLayout,
) -> Result<(), PluginError> {
    for item in items {
        match item {
            Item::Param(spec) => {
                let mut spec = ParamSpec::clone(spec);
                if let Some(path) = path {
                    spec = spec.with_group(path);
                }
                params.register(spec)?;
            }
            Item::Group(group) => {
                let path = match path {
                    Some(path) => [path, &group.name].join(ParamGroups::SEPARATOR),
                    None => group.name.clone(),
                };
                register(&group.items, Some(&path), params)?;
            }
        }
    }
    Ok(())
}

fn check<'a>(
    items: &'a [Item],
    params: &ParamLayout,
    ids: &mut BTreeSet<&'a str>,
    groups: &mut BTreeSet<&'a str>,
) -> Result<(), ParamTreeError> {
    for item in items {
        match item {
            Item::Param(spec) => {
                let id = spec.id();
                if !ids.insert(id) {
                    return Err(ParamTreeError::InvalidId(id.to_owned()));
                }
                let theirs = params.index_of(id).and_then(|i| params.spec(i));
                let theirs = theirs.ok_or_else(|| ParamTreeError::UnknownParam(id.to_owned()))?;
                let same = spec.range() == theirs.range()
                    && spec.default_value() == theirs.default_value()
                    && spec.name() == theirs.name()
                    && spec.unit() == theirs.unit();
                if !same {
                    return Err(ParamTreeError::ParamMismatch(id.to_owned()));
                }
            }
            Item::Group(group) => {
                if group.id.is_empty() || !groups.insert(&group.id) {
                    return Err(ParamTreeError::InvalidId(group.id.clone()));
                }
                check(&group.items, params, ids, groups)?;
            }
        }
    }
    Ok(())
}
