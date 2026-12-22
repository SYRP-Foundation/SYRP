// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ParamTree`]: a processor's parameters mirrored into a state store.

use std::fmt;
use std::rc::Rc;

use syrp_loop_api::MessageThread;
use syrp_plugin_api::{ParamHandles, ParamIndex, ParamSpec, Processor};
use syrp_state::{NodeKey, NodeRef, Store};
use syrp_var::Identifier;

use crate::ProcessorRuntime;

mod error;
mod layout;

pub use error::ParamTreeError;
use layout::Item;
pub use layout::{ParamTreeGroup, ParamTreeLayout};

/// The names used in the store.
struct Names {
    param: Identifier,
    group: Identifier,
    id: Identifier,
    value: Identifier,
}

impl Names {
    fn new() -> Self {
        Self {
            param: Identifier::new("Param"),
            group: Identifier::new("Group"),
            id: Identifier::new("id"),
            value: Identifier::new("value"),
        }
    }
}

/// One parameter and its place in the store.
struct Slot {
    index: ParamIndex,
    /// As the tree's layout gave it.
    spec: ParamSpec,
    node: NodeRef,
}

struct Tree {
    store: Rc<Store>,
    root: NodeRef,
    handles: ParamHandles,
    /// In layout order.
    slots: Vec<Slot>,
    /// For each `ParamIndex`, the position in `slots`.
    by_index: Vec<usize>,
}

/// A processor's parameters as a tree in a [`Store`], for saving, undo, listeners and editors.
///
/// In the store, the root has one child per parameter or group, in the order of the layout. A
/// parameter is a node of type `Param` with the properties `id` (text) and `value` (`f64`, the
/// plain value). A group is a node of type `Group` with an `id`, and its own children.
/// The names of the two types are Syrp's own choice. The root is yours too: give it further
/// properties and children, and attach it anywhere in the store.
///
/// The nodes have the values that the parameters had when the tree was made. Keeping the two the
/// same comes with the next increment of WP-2.3-03.
/// ```
/// use std::rc::Rc;
/// # use syrp_audio_api::ProcessConfig;
/// use syrp_loop_api::ManualLoop;
/// use syrp_plugin_api::*;
/// use syrp_processors::{FloatParam, ParamTree, ParamTreeLayout, ProcessorRuntime};
/// use syrp_state::Store;
///
/// fn layout() -> ParamTreeLayout {
///     let gain = FloatParam::new("gain", "Gain", ParamRange::new(0.0, 2.0)).with_default(1.0);
///     ParamTreeLayout::new().with_param(gain)
/// }
/// # struct Amp;
/// impl Processor for Amp {
///     fn register_params(&mut self, params: &mut ParamLayout) -> Result<(), PluginError> {
///         layout().register(params)
///     }
/// #   fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> { Ok(()) } fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
///     // ...
/// }
///
/// ManualLoop::new().with_token(|mt| {
///     let runtime = ProcessorRuntime::new(Amp).unwrap();
///     let store = Rc::new(Store::new());
///     let tree = ParamTree::new(mt, &runtime, &store, "Amp".into(), layout()).unwrap();
///     let gain = tree.param("gain").unwrap();
///     assert_eq!(gain.value(), 1.0);
///     assert_eq!(store.property(gain.node(), "value".into()).unwrap(), Some(1.0.into()));
/// });
/// ```
#[doc(alias = "AudioProcessorValueTreeState")]
pub struct ParamTree {
    tree: Rc<Tree>,
}

impl ParamTree {
    /// Builds the tree for `runtime`'s parameters under a new, parentless root of type
    /// `root_type` in `store`. The parameters keep the values they have.
    ///
    /// `layout` must have exactly the runtime's parameters, each with the same name, range,
    /// default and unit, in any order and grouping. Conversions to and from text cannot be
    /// compared; the tree uses those of `layout`. On any difference this fails with a
    /// [`ParamTreeError`] and creates nothing.
    /// ```
    /// # use syrp_loop_api::MessageThread; use syrp_processors::*;
    /// # fn f<P: syrp_plugin_api::Processor>(mt: &MessageThread<'_>, runtime: &ProcessorRuntime<P>, layout: ParamTreeLayout) -> Result<(), ParamTreeError> {
    /// let store = std::rc::Rc::new(syrp_state::Store::new());
    /// let tree = ParamTree::new(mt, runtime, &store, "Params".into(), layout)?;
    /// # Ok(()) }
    /// ```
    pub fn new<P: Processor + ?Sized>(
        mt: &MessageThread<'_>,
        runtime: &ProcessorRuntime<P>,
        store: &Rc<Store>,
        root_type: Identifier,
        layout: ParamTreeLayout,
    ) -> Result<Self, ParamTreeError> {
        layout.check(runtime.param_layout())?;
        let names = Names::new();
        let root = store.create(mt, root_type);
        let handles = runtime.handles();
        let mut slots = Vec::with_capacity(handles.len());
        build(
            mt,
            store,
            &names,
            &handles,
            &root,
            layout.items(),
            &mut slots,
        )?;
        let mut by_index = vec![0; slots.len()];
        for (at, slot) in slots.iter().enumerate() {
            by_index[slot.index.as_usize()] = at;
        }
        let tree = Rc::new(Tree {
            store: Rc::clone(store),
            root,
            handles,
            slots,
            by_index,
        });
        Ok(Self { tree })
    }

    /// The parameter with this id.
    /// ```
    /// # fn f(tree: &syrp_processors::ParamTree) {
    /// if let Some(gain) = tree.param("gain") { println!("{} is {}", gain.name(), gain.text()); }
    /// # }
    /// ```
    #[doc(alias = "getParameter")]
    #[doc(alias = "getRawParameterValue")]
    #[must_use]
    pub fn param(&self, id: &str) -> Option<ParamRef<'_>> {
        let slot = self.tree.slot(id)?;
        Some(ParamRef {
            handles: &self.tree.handles,
            slot,
        })
    }

    /// The runtime's index of the parameter with this id.
    /// ```
    /// # fn f(tree: &syrp_processors::ParamTree, params: &syrp_plugin_api::Params) -> Option<f32> {
    /// Some(params.get(tree.index_of("gain")?))
    /// # }
    /// ```
    #[must_use]
    pub fn index_of(&self, id: &str) -> Option<ParamIndex> {
        self.tree.handles.index_of(id)
    }

    /// The ids of the parameters, in the order of the layout.
    /// ```
    /// # fn f(tree: &syrp_processors::ParamTree) {
    /// for id in tree.ids() { println!("{id}"); }
    /// # }
    /// ```
    pub fn ids(&self) -> impl ExactSizeIterator<Item = &str> {
        self.tree.slots.iter().map(|slot| slot.spec.id())
    }

    /// The root node.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, store: &syrp_state::Store, tree: &syrp_processors::ParamTree) -> Result<(), syrp_state::StateError> {
    /// let root = store.upgrade(tree.root())?;
    /// store.set_property(mt, &root, "skin".into(), "dark")?;
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn root(&self) -> NodeKey {
        self.tree.root.key()
    }

    /// The store the tree is in.
    /// ```
    /// # fn f(tree: &syrp_processors::ParamTree) {
    /// let root = tree.store().upgrade(tree.root()).unwrap();
    /// # }
    /// ```
    #[must_use]
    pub fn store(&self) -> &Rc<Store> {
        &self.tree.store
    }
}

impl fmt::Debug for ParamTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParamTree")
            .field("root", &self.root())
            .field("params", &self.tree.slots.len())
            .finish_non_exhaustive()
    }
}

/// One parameter of a [`ParamTree`], from [`ParamTree::param`].
/// ```
/// # fn f(tree: &syrp_processors::ParamTree) {
/// let gain = tree.param("gain").unwrap();
/// println!("{}: {} ({:.0} %)", gain.name(), gain.text(), 100.0 * gain.normalised());
/// # }
/// ```
#[derive(Clone, Copy)]
pub struct ParamRef<'a> {
    handles: &'a ParamHandles,
    slot: &'a Slot,
}

impl<'a> ParamRef<'a> {
    /// The id.
    /// ```
    /// # fn f(gain: syrp_processors::ParamRef<'_>) { assert_eq!(gain.id(), "gain"); }
    /// ```
    #[must_use]
    pub fn id(self) -> &'a str {
        self.slot.spec.id()
    }

    /// The display name.
    /// ```
    /// # fn f(gain: syrp_processors::ParamRef<'_>) { assert_eq!(gain.name(), "Gain"); }
    /// ```
    #[must_use]
    pub fn name(self) -> &'a str {
        self.slot.spec.name()
    }

    /// The runtime's index of the parameter.
    /// ```
    /// # fn f(gain: syrp_processors::ParamRef<'_>, params: &syrp_plugin_api::Params) -> f32 {
    /// params.get(gain.index())
    /// # }
    /// ```
    #[must_use]
    pub fn index(self) -> ParamIndex {
        self.slot.index
    }

    /// The declaration, as the tree's layout has it: range, default, unit and so on.
    /// ```
    /// # fn f(gain: syrp_processors::ParamRef<'_>) -> f64 { gain.spec().default_value() }
    /// ```
    #[doc(alias = "getParameterRange")]
    #[must_use]
    pub fn spec(self) -> &'a ParamSpec {
        &self.slot.spec
    }

    /// The processor's present value.
    /// ```
    /// # fn f(gain: syrp_processors::ParamRef<'_>) { println!("{}", gain.value()); }
    /// ```
    #[must_use]
    pub fn value(self) -> f32 {
        self.handles.get(self.slot.index)
    }

    /// The present value as a position in the range, from 0 to 1.
    /// ```
    /// # fn f(gain: syrp_processors::ParamRef<'_>) { assert!(gain.normalised() <= 1.0); }
    /// ```
    #[must_use]
    pub fn normalised(self) -> f64 {
        let range = self.slot.spec.range();
        range.normalise(f64::from(self.value()))
    }

    /// The present value as text, with the unit.
    /// ```
    /// # fn f(gain: syrp_processors::ParamRef<'_>) { println!("{}", gain.text()); }
    /// ```
    #[must_use]
    pub fn text(self) -> String {
        self.slot.spec.value_to_text(f64::from(self.value()))
    }

    /// The parameter's node in the store.
    /// ```
    /// # fn f(store: &syrp_state::Store, gain: syrp_processors::ParamRef<'_>) {
    /// let stored = store.property(gain.node(), "value".into()).unwrap();
    /// # }
    /// ```
    #[must_use]
    pub fn node(self) -> &'a NodeRef {
        &self.slot.node
    }
}

impl fmt::Debug for ParamRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParamRef")
            .field("id", &self.id())
            .field("value", &self.value())
            .finish_non_exhaustive()
    }
}

impl Tree {
    fn slot(&self, id: &str) -> Option<&Slot> {
        let index = self.handles.index_of(id)?;
        self.slots.get(self.by_index[index.as_usize()])
    }
}

/// Makes the nodes for `items` under `parent`.
fn build(
    mt: &MessageThread<'_>,
    store: &Store,
    names: &Names,
    handles: &ParamHandles,
    parent: &NodeRef,
    items: &[Item],
    slots: &mut Vec<Slot>,
) -> Result<(), ParamTreeError> {
    for item in items {
        let node = match item {
            Item::Param(spec) => {
                let id = spec.id();
                let index = handles.index_of(id);
                let index = index.ok_or_else(|| ParamTreeError::UnknownParam(id.to_owned()))?;
                let node = store.create(mt, names.param);
                // Whatever was written into `Params`, the store gets a value from the range.
                let value = spec.range().snap(f64::from(handles.get(index))) as f32;
                store.set_property(mt, &node, names.id, id)?;
                store.set_property(mt, &node, names.value, f64::from(value))?;
                slots.push(Slot {
                    index,
                    spec: ParamSpec::clone(spec),
                    node: node.clone(),
                });
                node
            }
            Item::Group(group) => {
                let node = store.create(mt, names.group);
                store.set_property(mt, &node, names.id, group.id())?;
                build(mt, store, names, handles, &node, group.items(), slots)?;
                node
            }
        };
        store.add_child(mt, parent, &node, None)?;
    }
    Ok(())
}
