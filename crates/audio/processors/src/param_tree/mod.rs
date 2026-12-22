// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ParamTree`]: a processor's parameters mirrored into a state store.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use syrp_loop_api::{MessageLoop, MessageThread, TimerGuard};
use syrp_plugin_api::{ParamHandles, ParamIndex, ParamSpec, Params, Processor};
use syrp_state::{Change, NodeKey, NodeRef, StateError, Store, Subscription, UndoManager};
use syrp_var::{Identifier, Var, VarView};

use crate::ProcessorRuntime;

mod error;
mod layout;
mod mirror;
mod state;

pub use error::ParamTreeError;
use layout::Item;
pub use layout::{ParamTreeGroup, ParamTreeLayout};
use mirror::{Live, Mirror, legal};
pub use state::BoundState;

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

/// One parameter: its place in the store and the state of the exchange.
struct Slot {
    index: ParamIndex,
    /// As the tree's layout gave it.
    spec: ParamSpec,
    node: NodeRef,
    mirror: Mirror,
}

/// What the timer and the store's listeners share with the [`ParamTree`]. They hold it weakly.
pub(crate) struct Tree {
    store: Rc<Store>,
    root: NodeRef,
    handles: ParamHandles,
    /// In layout order.
    slots: Vec<Slot>,
    /// For each `ParamIndex`, the position in `slots`.
    by_index: Vec<usize>,
    value: Identifier,
    /// The runtime's values, to tell runtimes apart.
    params: Arc<Params>,
    /// The parameters in a gesture.
    gestures: RefCell<BTreeSet<ParamIndex>>,
}

/// A processor's parameters as a tree in a [`Store`], for saving, undo, listeners and editors.
///
/// Audio code keeps reading the runtime's own values, which are plain atomics. The tree holds a
/// copy of each in the store, and keeps the two the same from the message thread:
///
/// - A value that the host or the audio thread writes is found by a timer, which runs every
///   [`TICK`](Self::TICK), and put into the store. Of several values since the last look only
///   the latest is. The store gets the nearest value the parameter can have. The processor's own
///   is left alone, because writing it back could undo a newer one from the audio thread.
/// - [`set`](Self::set) writes the processor's value and then the store, at once.
/// - A `value` property that is changed in the store by other means, such as undo or a ported
///   `ValueTree`, is given to the processor at once. If it is no number the parameter can have,
///   the next look puts the store right.
///
/// In the store, the root has one child per parameter or group, in the order of the layout. A
/// parameter is a node of type `Param` with the properties `id` (text) and `value` (`f64`, the
/// plain value). A group is a node of type `Group` with an `id`, and its own children.
/// The names of the two types are Syrp's own choice. The root is yours too: give it further
/// properties and children, and attach it anywhere in the store.
///
/// The tree can outlive the runtime, or sit on the message thread while the runtime is on the
/// audio thread. Dropping it stops the exchange and leaves the nodes to whoever holds them.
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
/// let lp = ManualLoop::new();
/// lp.with_token(|mt| {
///     let runtime = ProcessorRuntime::new(Amp).unwrap();
///     let store = Rc::new(Store::new());
///     let tree = ParamTree::new(mt, &lp, &runtime, &store, "Amp".into(), layout()).unwrap();
///     let gain = tree.param("gain").unwrap();
///
///     tree.set(mt, "gain", 0.5, None).unwrap();
///     assert_eq!(runtime.params().get(gain.index()), 0.5);
///
///     runtime.params().set(gain.index(), 1.5); // as automation does
///     lp.advance(ParamTree::TICK);
///     assert_eq!(store.property(gain.node(), "value".into()).unwrap(), Some(1.5.into()));
/// });
/// ```
#[doc(alias = "AudioProcessorValueTreeState")]
pub struct ParamTree {
    tree: Rc<Tree>,
    _subscriptions: Vec<Subscription>,
    _timer: TimerGuard,
}

impl ParamTree {
    /// How often the store is brought up to date with values written elsewhere: 50 times a
    /// second.
    /// ```
    /// assert_eq!(syrp_processors::ParamTree::TICK.as_millis(), 20);
    /// ```
    pub const TICK: Duration = Duration::from_millis(20);

    /// Builds the tree for `runtime`'s parameters under a new, parentless root of type
    /// `root_type` in `store`, and starts its timer on `lp`. The parameters keep the values they
    /// have.
    ///
    /// `layout` must have exactly the runtime's parameters, each with the same name, range,
    /// default and unit, in any order and grouping. Conversions to and from text cannot be
    /// compared; the tree uses those of `layout`. On any difference this fails with a
    /// [`ParamTreeError`] and creates nothing.
    /// ```
    /// # use syrp_loop_api::{MessageLoop, MessageThread}; use syrp_processors::*;
    /// # fn f<P: syrp_plugin_api::Processor>(mt: &MessageThread<'_>, lp: &dyn MessageLoop, runtime: &ProcessorRuntime<P>, layout: ParamTreeLayout) -> Result<(), ParamTreeError> {
    /// let store = std::rc::Rc::new(syrp_state::Store::new());
    /// let tree = ParamTree::new(mt, lp, runtime, &store, "Params".into(), layout)?;
    /// # Ok(()) }
    /// ```
    pub fn new<P: Processor + ?Sized>(
        mt: &MessageThread<'_>,
        lp: &dyn MessageLoop,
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
            value: names.value,
            params: Arc::clone(&runtime.params),
            gestures: RefCell::default(),
        });
        let subscriptions = subscribe(mt, &tree)?;
        let weak = Rc::downgrade(&tree);
        let timer = lp.timer(
            Self::TICK,
            Box::new(move |mt| {
                if let Some(tree) = weak.upgrade() {
                    tree.publish(mt);
                }
            }),
        );
        Ok(Self {
            tree,
            _subscriptions: subscriptions,
            _timer: timer,
        })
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
        Some(ParamRef {
            handles: &self.tree.handles,
            slot: &self.tree.slots[self.tree.position(id)?],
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

    /// Sets a parameter to the nearest value its range allows: first the processor's value, then
    /// the store's. Listeners of the store hear of one change, and of none if the store has that
    /// value already.
    ///
    /// With an undo manager the change can be undone. A value that the host wrote just before
    /// and that the store does not have yet is then put there first, as a change of its own that
    /// is not recorded, so that undoing leads back to it.
    ///
    /// Fails with [`ParamTreeError::UnknownParam`], or with [`ParamTreeError::State`] if the
    /// undo manager belongs to another store. Nothing has changed then.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, tree: &syrp_processors::ParamTree, undo: &mut syrp_state::UndoManager) -> Result<(), syrp_processors::ParamTreeError> {
    /// tree.set(mt, "gain", 0.5, Some(undo))?;
    /// # Ok(()) }
    /// ```
    pub fn set(
        &self,
        mt: &MessageThread<'_>,
        id: &str,
        value: f64,
        undo: Option<&mut UndoManager>,
    ) -> Result<(), ParamTreeError> {
        let at = self.tree.find(id)?;
        Ok(self.tree.set(mt, at, value, undo)?)
    }

    /// Starts a gesture: the user takes hold of a control. The runtime's
    /// [`ProcessorNotifier`](crate::ProcessorNotifier) reports it to the host.
    ///
    /// With an undo manager, every change recorded from here to the
    /// [`end_gesture`](Self::end_gesture) is undone as one, under the parameter's name. A gesture
    /// that starts while another is going on joins the transaction of that one. Starting one that
    /// has started already does nothing.
    ///
    /// Outside gestures, [`set`](Self::set) starts no transaction by itself, so that you can
    /// change several parameters as one.
    ///
    /// Fails with [`ParamTreeError::UnknownParam`].
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, tree: &syrp_processors::ParamTree, undo: &mut syrp_state::UndoManager) -> Result<(), syrp_processors::ParamTreeError> {
    /// tree.begin_gesture(mt, "gain", Some(undo))?;
    /// for value in [0.1, 0.2, 0.3] { tree.set(mt, "gain", value, Some(undo))?; }
    /// tree.end_gesture(mt, "gain", Some(undo))?;
    /// assert_eq!(undo.undo_description(), Some("Gain"));
    /// # Ok(()) }
    /// ```
    #[doc(alias = "beginChangeGesture")]
    pub fn begin_gesture(
        &self,
        _: &MessageThread<'_>,
        id: &str,
        undo: Option<&mut UndoManager>,
    ) -> Result<(), ParamTreeError> {
        self.tree.begin_gesture(self.tree.find(id)?, undo);
        Ok(())
    }

    /// Ends a gesture. What is recorded after the last one has ended goes into a new
    /// transaction. Ending one that has not started does nothing.
    ///
    /// Fails with [`ParamTreeError::UnknownParam`].
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, tree: &syrp_processors::ParamTree) -> Result<(), syrp_processors::ParamTreeError> {
    /// tree.begin_gesture(mt, "gain", None)?;
    /// tree.set(mt, "gain", 0.3, None)?;
    /// tree.end_gesture(mt, "gain", None)?;
    /// # Ok(()) }
    /// ```
    #[doc(alias = "endChangeGesture")]
    pub fn end_gesture(
        &self,
        _: &MessageThread<'_>,
        id: &str,
        undo: Option<&mut UndoManager>,
    ) -> Result<(), ParamTreeError> {
        self.tree.end_gesture(self.tree.find(id)?, undo);
        Ok(())
    }

    pub(crate) fn shared(&self) -> &Rc<Tree> {
        &self.tree
    }

    /// Brings the store up to date now instead of at the next tick, for example before saving.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, tree: &syrp_processors::ParamTree) {
    /// tree.publish(mt);
    /// # }
    /// ```
    pub fn publish(&self, mt: &MessageThread<'_>) {
        self.tree.publish(mt);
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

    /// The processor's present value. The store may be up to one tick behind it.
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
    /// Where in `slots` the parameter with this id is.
    pub(crate) fn position(&self, id: &str) -> Option<usize> {
        let index = self.handles.index_of(id)?;
        Some(self.by_index[index.as_usize()])
    }

    fn find(&self, id: &str) -> Result<usize, ParamTreeError> {
        let at = self.position(id);
        at.ok_or_else(|| ParamTreeError::UnknownParam(id.to_owned()))
    }

    fn live(&self, slot: &Slot) -> Live<'_> {
        Live {
            handles: &self.handles,
            index: slot.index,
        }
    }

    /// Puts one parameter's latest value into the store if it is a new one.
    pub(crate) fn pull(&self, mt: &MessageThread<'_>, at: usize) {
        let slot = &self.slots[at];
        if let Some(value) = slot.mirror.pull(&self.live(slot), slot.spec.range()) {
            let value = f64::from(value);
            // No reason to fail is known. If there is one, this runs in a timer, with nobody to
            // tell, and the next tick tries again.
            if self
                .store
                .set_property(mt, &slot.node, self.value, value)
                .is_err()
            {
                slot.mirror.unwritten();
            }
        }
    }

    fn publish(&self, mt: &MessageThread<'_>) {
        for at in 0..self.slots.len() {
            self.pull(mt, at);
        }
    }

    pub(crate) fn set(
        &self,
        mt: &MessageThread<'_>,
        at: usize,
        value: f64,
        undo: Option<&mut UndoManager>,
    ) -> Result<(), StateError> {
        let slot = &self.slots[at];
        let value = legal(slot.spec.range(), value);
        let live = self.live(slot);
        let new = f64::from(value);
        let Some(undo) = undo else {
            slot.mirror.push(&live, value);
            return self.store.set_property(mt, &slot.node, self.value, new);
        };
        // Setting what is there already changes and records nothing, but it fails if the undo
        // manager belongs to another store. That has to come out before anything is written.
        let (store, node) = (&self.store, &slot.node);
        match store.property(node, self.value)? {
            Some(now) => store.set_property_with_undo(mt, undo, node, self.value, now)?,
            None => drop(store.remove_property_with_undo(mt, undo, node, self.value)?),
        }
        self.pull(mt, at);
        slot.mirror.push(&live, value);
        store.set_property_with_undo(mt, undo, node, self.value, new)
    }

    /// Returns whether it started one.
    pub(crate) fn begin_gesture(&self, at: usize, undo: Option<&mut UndoManager>) -> bool {
        let slot = &self.slots[at];
        let mut gestures = self.gestures.borrow_mut();
        let first = gestures.is_empty();
        if !gestures.insert(slot.index) {
            return false;
        }
        if let (true, Some(undo)) = (first, undo) {
            undo.begin_new_transaction(slot.spec.name());
        }
        self.handles.begin_gesture(slot.index);
        true
    }

    pub(crate) fn end_gesture(&self, at: usize, undo: Option<&mut UndoManager>) {
        let slot = &self.slots[at];
        let mut gestures = self.gestures.borrow_mut();
        if !gestures.remove(&slot.index) {
            return;
        }
        if let (true, Some(undo)) = (gestures.is_empty(), undo) {
            undo.begin_new_transaction("");
        }
        self.handles.end_gesture(slot.index);
    }

    /// The value as the message thread knows it, which is the one that goes into the store.
    pub(crate) fn known(&self, at: usize) -> f32 {
        let slot = &self.slots[at];
        slot.mirror.known(slot.spec.range())
    }

    /// Adds a listener to a parameter's node.
    pub(crate) fn subscribe(
        &self,
        mt: &MessageThread<'_>,
        at: usize,
        listener: impl FnMut(&Store, &MessageThread<'_>, &Change) + 'static,
    ) -> Result<Subscription, StateError> {
        self.store.subscribe(mt, &self.slots[at].node, listener)
    }

    /// Takes over the store's value of a parameter, if it did not come from here.
    fn adopt(&self, at: usize) {
        let slot = &self.slots[at];
        // The present value, not the one in the change: listeners may have made more changes
        // before this one was delivered.
        let now = self.store.property(&slot.node, self.value);
        let number = now.ok().flatten().as_ref().and_then(number);
        slot.mirror
            .adopt(&self.live(slot), slot.spec.range(), number);
    }
}

/// The finite number in a property. Text counts, because XML keeps no types.
fn number(value: &Var) -> Option<f64> {
    let number = match value.as_view() {
        VarView::Bool(_) | VarView::Int(_) | VarView::Int64(_) | VarView::Double(_) => {
            value.as_f64()
        }
        VarView::Str(text) => text.trim().parse().ok()?,
        _ => return None,
    };
    number.is_finite().then_some(number)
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
                let (mirror, value) = Mirror::new(&Live { handles, index }, spec.range());
                store.set_property(mt, &node, names.id, id)?;
                store.set_property(mt, &node, names.value, f64::from(value))?;
                slots.push(Slot {
                    index,
                    spec: ParamSpec::clone(spec),
                    node: node.clone(),
                    mirror,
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

/// Listens to each parameter's own node, before anyone else can, so that later listeners find
/// the processor's value already changed.
fn subscribe(mt: &MessageThread<'_>, tree: &Rc<Tree>) -> Result<Vec<Subscription>, ParamTreeError> {
    let mut subscriptions = Vec::with_capacity(tree.slots.len());
    for at in 0..tree.slots.len() {
        let weak: Weak<Tree> = Rc::downgrade(tree);
        let listener = move |_: &Store, _: &MessageThread<'_>, _: &Change| {
            if let Some(tree) = weak.upgrade() {
                tree.adopt(at);
            }
        };
        subscriptions.push(tree.subscribe(mt, at, listener)?);
    }
    Ok(subscriptions)
}
