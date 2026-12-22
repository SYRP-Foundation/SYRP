// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Saving and restoring a [`ParamTree`], alone or together with its runtime.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use syrp_loop_api::MessageThread;
use syrp_plugin_api::{PluginError, Processor, StateEnvelope};
use syrp_state::persist::{ReadLimits, from_bytes, to_bytes};
use syrp_state::{NodeRef, StateError};
use syrp_var::{Identifier, Var};

use super::{Names, ParamTree, ParamTreeError, Tree, mirror::legal, number};
use crate::{ProcessorError, ProcessorRuntime};

/// The version of the envelope that [`BoundState::save`] writes.
const VERSION: u32 = 1;

const MALFORMED: ParamTreeError =
    ParamTreeError::Runtime(ProcessorError::Plugin(PluginError::StateMalformed));

/// What a checked state tree will change. Nothing in it can fail any more.
#[derive(Default)]
struct Plan {
    /// Positions in `Tree::slots`, with legal values.
    values: Vec<(usize, f32)>,
    /// Properties for the root.
    properties: Vec<(Identifier, Var)>,
    /// Children for the root, which are neither parameters nor groups.
    children: Vec<NodeRef>,
}

impl ParamTree {
    /// The root, with every value that was written until now, for saving. It is the live tree,
    /// not a copy; [`Store::deep_copy`](syrp_state::Store::deep_copy) makes one.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, tree: &syrp_processors::ParamTree) -> Result<(), syrp_state::StateError> {
    /// let root = tree.state(mt);
    /// let xml = syrp_state::persist::to_xml(tree.store(), &root)?;
    /// # Ok(()) }
    /// ```
    #[doc(alias = "copyState")]
    #[must_use]
    pub fn state(&self, mt: &MessageThread<'_>) -> NodeRef {
        self.publish(mt);
        self.tree.root.clone()
    }

    /// Restores a tree that [`state`](Self::state) gave earlier. `state` is a node of this
    /// tree's store and is only read.
    ///
    /// - Each parameter in `state` gets the nearest legal value, in the processor and the store.
    ///   Parameters are found by id, in whatever group they are. Unknown ids are ignored, and
    ///   parameters that `state` does not have keep their value.
    /// - The properties of its root are set on this root. Others that you added stay.
    /// - If its root has children that are neither parameters nor groups, copies of them replace
    ///   those of this root. If it has none, yours stay.
    /// - What you added inside groups and parameters stays, and is not taken from `state`.
    ///
    /// All of it is checked first. Fails with [`ParamTreeError::MalformedState`] if the root's
    /// type is another one, a parameter has no text as its id, or a known one is there twice or
    /// has no number as its value; or with [`ParamTreeError::State`] for a node of another store.
    /// Nothing has changed then. None of the changes are recorded for undo, so clear the undo
    /// history if going back beyond a restored state makes no sense.
    /// ```
    /// # fn f(mt: &syrp_loop_api::MessageThread<'_>, tree: &syrp_processors::ParamTree, xml: &syrp_var::XmlElement) -> Result<(), Box<dyn std::error::Error>> {
    /// let saved = syrp_state::persist::from_xml(tree.store(), mt, xml)?;
    /// tree.replace_state(mt, &saved)?;
    /// # Ok(()) }
    /// ```
    #[doc(alias = "replaceState")]
    pub fn replace_state(
        &self,
        mt: &MessageThread<'_>,
        state: &NodeRef,
    ) -> Result<(), ParamTreeError> {
        let plan = self.tree.plan(state)?;
        // Its own values, properties and children are there already.
        if *state == self.tree.root {
            return Ok(());
        }
        Ok(self.tree.apply(mt, plan)?)
    }

    /// Joins the tree to its runtime, to save and load both as one.
    ///
    /// A [`ProcessorRuntime`] by itself saves the parameters and the processor's own state. It may
    /// be on another thread than the store and cannot save what you added to the tree, so a
    /// plugin with such additions calls this for its state instead.
    ///
    /// Fails with [`ParamTreeError::ForeignRuntime`] if the tree was made for another runtime.
    /// ```
    /// # use syrp_processors::*;
    /// # fn f<P: syrp_plugin_api::Processor>(mt: &syrp_loop_api::MessageThread<'_>, tree: &ParamTree, runtime: &mut ProcessorRuntime<P>) -> Result<(), ParamTreeError> {
    /// let blob = tree.bind_state(runtime)?.save(mt)?;
    /// // Later:
    /// tree.bind_state(runtime)?.load(mt, &blob)?;
    /// # Ok(()) }
    /// ```
    pub fn bind_state<'a, P: Processor + ?Sized>(
        &'a self,
        runtime: &'a mut ProcessorRuntime<P>,
    ) -> Result<BoundState<'a, P>, ParamTreeError> {
        if !Arc::ptr_eq(&self.tree.params, &runtime.params) {
            return Err(ParamTreeError::ForeignRuntime);
        }
        Ok(BoundState {
            tree: &self.tree,
            runtime,
        })
    }
}

/// A [`ParamTree`] and its runtime, from [`ParamTree::bind_state`].
pub struct BoundState<'a, P: Processor + ?Sized> {
    tree: &'a Tree,
    runtime: &'a mut ProcessorRuntime<P>,
}

impl<P: Processor + ?Sized> BoundState<'_, P> {
    /// Saves the parameters, the processor's own state and everything in the tree.
    ///
    /// The result is a [`StateEnvelope`] of version 1. Its payload is the length of the
    /// runtime's blob (`u64`, little-endian), that blob as
    /// [`ProcessorRuntime::save_state`] makes it, and the tree as
    /// [`to_bytes`](syrp_state::persist::to_bytes) does.
    ///
    /// Fails if the processor cannot save its state, or if you added a value to the tree that
    /// has no binary form.
    /// ```
    /// # use syrp_processors::*;
    /// # fn f<P: syrp_plugin_api::Processor>(mt: &syrp_loop_api::MessageThread<'_>, state: &BoundState<'_, P>) -> Result<Vec<u8>, ParamTreeError> {
    /// state.save(mt)
    /// # }
    /// ```
    #[doc(alias = "getStateInformation")]
    pub fn save(&self, mt: &MessageThread<'_>) -> Result<Vec<u8>, ParamTreeError> {
        let runtime = self.runtime.save_state()?;
        self.tree.publish(mt);
        let tree = to_bytes(&self.tree.store, &self.tree.root)?;
        let len = (runtime.len() as u64).to_le_bytes();
        let payload = [&len, &runtime[..], &tree].concat();
        let mut blob = Vec::new();
        StateEnvelope::write(VERSION, &payload, &mut blob);
        Ok(blob)
    }

    /// Loads what [`save`](Self::save) made, by the rules of [`ProcessorRuntime::load_state`]
    /// and [`ParamTree::replace_state`].
    ///
    /// Fails if any part of the blob is malformed or too new, or if the processor refuses its own
    /// state. Every parameter and the whole tree are then as they were.
    /// ```
    /// # use syrp_processors::*;
    /// # fn f<P: syrp_plugin_api::Processor>(mt: &syrp_loop_api::MessageThread<'_>, state: &mut BoundState<'_, P>, blob: &[u8]) -> Result<(), ParamTreeError> {
    /// state.load(mt, blob)
    /// # }
    /// ```
    #[doc(alias = "setStateInformation")]
    pub fn load(&mut self, mt: &MessageThread<'_>, blob: &[u8]) -> Result<(), ParamTreeError> {
        let envelope = StateEnvelope::parse(blob).map_err(ProcessorError::from)?;
        match envelope.version() {
            VERSION => {}
            0 => return Err(MALFORMED),
            _ => return Err(ProcessorError::from(PluginError::StateTooNew).into()),
        }
        let (len, rest) = envelope.payload().split_first_chunk().ok_or(MALFORMED)?;
        let len = usize::try_from(u64::from_le_bytes(*len)).map_err(|_| MALFORMED)?;
        let (runtime, tree) = rest.split_at_checked(len).ok_or(MALFORMED)?;
        let tree = from_bytes(&self.tree.store, mt, tree, ReadLimits::new())?;
        let plan = self.tree.plan(&tree)?;
        // The last step that can fail.
        self.runtime.load_state(runtime)?;
        self.tree.apply(mt, plan)?;
        self.tree.publish(mt);
        Ok(())
    }
}

impl<P: Processor + ?Sized> fmt::Debug for BoundState<'_, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundState")
            .field("runtime", &self.runtime)
            .finish_non_exhaustive()
    }
}

impl Tree {
    /// Checks a state tree and works out what it changes.
    fn plan(&self, state: &NodeRef) -> Result<Plan, ParamTreeError> {
        let (store, names) = (&self.store, Names::new());
        let ty = store.node_type(state)?;
        if ty != store.node_type(&self.root)? {
            return Err(ParamTreeError::MalformedState(ty.as_str().to_owned()));
        }
        let mut plan = Plan {
            properties: store.properties(state)?.collect(),
            ..Plan::default()
        };
        let mut known = BTreeSet::new();
        // A stack, because a loaded tree can be nested deeper than calls can.
        let mut parents = vec![state.clone()];
        while let Some(parent) = parents.pop() {
            for at in 0..store.num_children(&parent)? {
                let Some(node) = store.child(&parent, at)? else {
                    break;
                };
                let ty = store.node_type(&node)?;
                if ty == names.param {
                    let id = store.property(&node, names.id)?;
                    let id = id.as_ref().and_then(Var::as_str);
                    let id = id.ok_or_else(|| ParamTreeError::MalformedState(ty.to_string()))?;
                    let Some(at) = self.position(id) else {
                        continue;
                    };
                    let value = store.property(&node, names.value)?;
                    let value = value.as_ref().and_then(number);
                    let (Some(value), true) = (value, known.insert(at)) else {
                        return Err(ParamTreeError::MalformedState(id.to_owned()));
                    };
                    let value = legal(self.slots[at].spec.range(), value);
                    plan.values.push((at, value));
                } else if ty == names.group {
                    parents.push(node);
                } else if parent == *state {
                    plan.children.push(node);
                }
            }
        }
        Ok(plan)
    }

    /// Makes the changes. The errors of the store cannot happen: every node is in it.
    fn apply(&self, mt: &MessageThread<'_>, plan: Plan) -> Result<(), StateError> {
        let store = &self.store;
        // Copied first: the originals could be among the children that go.
        let copies = plan.children.iter().map(|node| store.deep_copy(mt, node));
        let copies = copies.collect::<Result<Vec<_>, _>>()?;
        for (at, value) in plan.values {
            let slot = &self.slots[at];
            slot.mirror.push(&self.live(slot), value);
            store.set_property(mt, &slot.node, self.value, f64::from(value))?;
        }
        for (id, value) in plan.properties {
            store.set_property(mt, &self.root, id, value)?;
        }
        if copies.is_empty() {
            return Ok(());
        }
        let names = Names::new();
        let count = store.num_children(&self.root)?;
        let children = (0..count).map(|at| store.child(&self.root, at));
        for child in children.collect::<Result<Vec<_>, _>>()?.iter().flatten() {
            let ty = store.node_type(child)?;
            // A listener may have moved it by now.
            let here = store.index_of(&self.root, child)?.is_some();
            if ty != names.param && ty != names.group && here {
                store.remove_child(mt, &self.root, child)?;
            }
        }
        for copy in &copies {
            store.add_child(mt, &self.root, copy, None)?;
        }
        Ok(())
    }
}
