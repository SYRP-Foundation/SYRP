// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A processor and its `ParamTree`, for the tests of WP-2.3-03.
#![allow(dead_code)] // no test file uses all of it

use std::cell::RefCell;
use std::rc::Rc;

use syrp_audio_api::ProcessConfig;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{
    ParamLayout, ParamRange, ParamSpec, Params, PluginError, PrepareCtx, ProcessIo, Processor,
    RtCtx,
};
use syrp_processors::{
    BoolParam, FloatParam, ParamTree, ParamTreeGroup, ParamTreeLayout, ProcessorRuntime,
};
use syrp_state::{Change, NodeKey, Store, Subscription};
use syrp_var::Var;

pub struct Plugin(pub ParamTreeLayout);

impl Processor for Plugin {
    fn register_params(&mut self, params: &mut ParamLayout) -> Result<(), PluginError> {
        self.0.register(params)
    }

    fn prepare(&mut self, _: &ProcessConfig, cx: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        cx.reserve_param_changes(16);
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
}

pub fn gain() -> FloatParam {
    let range = ParamRange::new(0.0, 100.0);
    FloatParam::new("gain", "Gain", range).with_default(50.0)
}

/// gain, filter { cutoff, env { attack } }, mute
pub fn layout() -> ParamTreeLayout {
    let cutoff = FloatParam::new("cutoff", "Cutoff", ParamRange::new(20.0, 20_000.0));
    let attack = ParamSpec::new("attack", "Attack", ParamRange::new(0.0, 8.0).with_step(1.0));
    let env = ParamTreeGroup::new("env", "Envelope").with_param(attack);
    let filter = ParamTreeGroup::new("filter", "Filter")
        .with_param(cutoff.with_unit("Hz"))
        .with_group(env);
    ParamTreeLayout::new()
        .with_param(gain())
        .with_group(filter)
        .with_param(BoolParam::new("mute", "Mute"))
}

/// A runtime and its tree in a store of their own.
pub struct Rig {
    pub lp: ManualLoop,
    pub runtime: ProcessorRuntime<Plugin>,
    pub store: Rc<Store>,
    pub tree: ParamTree,
}

pub fn rig() -> Rig {
    let lp = ManualLoop::new();
    let runtime = ProcessorRuntime::new(Plugin(layout())).unwrap();
    let store = Rc::new(Store::new());
    let tree = lp.with_token(|mt| {
        ParamTree::new(mt, &lp, &runtime, &store, "Synth".into(), layout()).unwrap()
    });
    Rig {
        lp,
        runtime,
        store,
        tree,
    }
}

pub type Log = Rc<RefCell<Vec<(NodeKey, Var)>>>;

impl Rig {
    /// Writes past the tree, as the host and the audio thread do.
    pub fn automate(&self, id: &str, value: f32) {
        let index = self.tree.index_of(id).unwrap();
        self.runtime.params().set(index, value);
    }

    pub fn live(&self, id: &str) -> f32 {
        self.tree.param(id).unwrap().value()
    }

    pub fn stored(&self, id: &str) -> Option<Var> {
        let node = self.tree.param(id).unwrap().node().clone();
        self.store.property(&node, "value".into()).unwrap()
    }

    pub fn edit(&self, mt: &MessageThread<'_>, id: &str, value: impl Into<Var>) {
        let node = self.tree.param(id).unwrap().node().clone();
        let value = value.into();
        let set = self.store.set_property(mt, &node, "value".into(), value);
        set.unwrap();
    }

    /// Every value written to the store from now on.
    pub fn log(&self, mt: &MessageThread<'_>) -> (Log, Subscription) {
        let log = Log::default();
        let (seen, root) = (Rc::clone(&log), self.tree.root());
        let listener = move |_: &Store, _: &MessageThread<'_>, change: &Change| {
            if let Change::PropertyChanged { node, new, .. } = change {
                seen.borrow_mut().push((*node, new.clone()));
            }
        };
        let root = self.store.upgrade(root).unwrap();
        (log, self.store.subscribe(mt, &root, listener).unwrap())
    }
}
