// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-03 B1 and B2: building a `ParamTree` and keeping it the same as the runtime.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use proptest::prelude::*;
use syrp_audio_api::{AudioBlockMut, ProcessConfig};
use syrp_error::Diagnostic;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{
    ParamChange, ParamChanges, ParamLayout, ParamRange, ParamSpec, Params, PluginError, PrepareCtx,
    ProcessIo, Processor, RtCtx,
};
use syrp_processors::{
    BoolParam, EventIo, FloatParam, ParamTree, ParamTreeError, ParamTreeGroup, ParamTreeLayout,
    ProcessorRuntime,
};
use syrp_state::{Change, NodeKey, Store, Subscription, UndoManager};
use syrp_var::{Identifier, Var};

// The runtime calls processors inside `no_alloc`, where this makes an allocation abort the test.
#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

struct Plugin(ParamTreeLayout);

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

fn gain() -> FloatParam {
    let range = ParamRange::new(0.0, 100.0);
    FloatParam::new("gain", "Gain", range).with_default(50.0)
}

/// gain, filter { cutoff, env { attack } }, mute
fn layout() -> ParamTreeLayout {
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
struct Rig {
    lp: ManualLoop,
    runtime: ProcessorRuntime<Plugin>,
    store: Rc<Store>,
    tree: ParamTree,
}

fn rig() -> Rig {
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

type Log = Rc<RefCell<Vec<(NodeKey, Var)>>>;

impl Rig {
    /// Writes past the tree, as the host and the audio thread do.
    fn automate(&self, id: &str, value: f32) {
        let index = self.tree.index_of(id).unwrap();
        self.runtime.params().set(index, value);
    }

    fn live(&self, id: &str) -> f32 {
        self.tree.param(id).unwrap().value()
    }

    fn stored(&self, id: &str) -> Option<Var> {
        let node = self.tree.param(id).unwrap().node().clone();
        self.store.property(&node, "value".into()).unwrap()
    }

    fn edit(&self, mt: &MessageThread<'_>, id: &str, value: impl Into<Var>) {
        let node = self.tree.param(id).unwrap().node().clone();
        let value = value.into();
        let set = self.store.set_property(mt, &node, "value".into(), value);
        set.unwrap();
    }

    /// Every value written to the store from now on.
    fn log(&self, mt: &MessageThread<'_>) -> (Log, Subscription) {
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

fn build(theirs: ParamTreeLayout, ours: ParamTreeLayout) -> Result<(), ParamTreeError> {
    let lp = ManualLoop::new();
    let runtime = ProcessorRuntime::new(Plugin(theirs)).unwrap();
    let store = Rc::new(Store::new());
    let built =
        lp.with_token(|mt| ParamTree::new(mt, &lp, &runtime, &store, "T".into(), ours).map(drop));
    assert_eq!(store.live_nodes(), 0, "nothing is left behind");
    assert_eq!(store.log_len(), 0);
    built
}

#[test]
fn b1_nodes_follow_the_layout() {
    let rig = rig();
    let json = syrp_state::persist::to_json_string(
        &rig.store,
        &rig.store.upgrade(rig.tree.root()).unwrap(),
        syrp_var::json::Format::Compact,
    );
    let node = |ty: &str, properties: &str, children: &str| {
        format!(r#"{{"type":"{ty}","properties":{{{properties}}},"children":[{children}]}}"#)
    };
    let expected = [
        node("Synth", "", "1,2,3"),
        node("Param", r#""id":"gain","value":50.0"#, ""),
        node("Group", r#""id":"filter""#, "4,5"),
        node("Param", r#""id":"mute","value":0.0"#, ""),
        node("Param", r#""id":"cutoff","value":20.0"#, ""),
        node("Group", r#""id":"env""#, "6"),
        node("Param", r#""id":"attack","value":0.0"#, ""),
    ];
    let compact: String = json.unwrap().split_whitespace().collect();
    assert_eq!(compact, format!("[{}]", expected.join(",")));
}

#[test]
fn b1_lookups_find_parameters_by_id() {
    let rig = rig();
    let ids: Vec<&str> = rig.tree.ids().collect();
    assert_eq!(ids, ["gain", "cutoff", "attack", "mute"]);
    let layout = rig.runtime.param_layout();
    for id in ids {
        assert_eq!(rig.tree.index_of(id), layout.index_of(id));
        let param = rig.tree.param(id).unwrap();
        assert_eq!((param.id(), Some(param.index())), (id, layout.index_of(id)));
    }
    assert!(rig.tree.param("nope").is_none() && rig.tree.index_of("nope").is_none());
    let cutoff = rig.tree.param("cutoff").unwrap();
    assert_eq!(
        (cutoff.name(), cutoff.text().as_str()),
        ("Cutoff", "20.00 Hz")
    );
    assert_eq!(cutoff.normalised(), 0.0);
    assert_eq!(cutoff.spec().range().end(), 20_000.0);
}

#[test]
fn b1_the_layout_may_have_another_order_than_the_processor() {
    let lp = ManualLoop::new();
    let params = |ids: [&str; 3]| {
        let add = |layout: ParamTreeLayout, id: &str| layout.with_param(BoolParam::new(id, id));
        ids.into_iter().fold(ParamTreeLayout::new(), add)
    };
    let runtime = ProcessorRuntime::new(Plugin(params(["a", "b", "c"]))).unwrap();
    let store = Rc::new(Store::new());
    lp.with_token(|mt| {
        let ours = params(["c", "a", "b"]);
        let tree = ParamTree::new(mt, &lp, &runtime, &store, "T".into(), ours).unwrap();
        assert!(tree.ids().eq(["c", "a", "b"]));
        for (id, index) in [("a", 0), ("b", 1), ("c", 2)] {
            assert_eq!(tree.param(id).unwrap().index().get(), index);
            tree.set(mt, id, 1.0, None).unwrap();
            assert_eq!(runtime.params().get(tree.index_of(id).unwrap()), 1.0);
        }
    });
}

#[test]
fn b1_present_values_are_taken_over() {
    let lp = ManualLoop::new();
    let runtime = ProcessorRuntime::new(Plugin(layout())).unwrap();
    let index = runtime.param_layout().index_of("gain").unwrap();
    runtime.params().set(index, 12.5);
    let store = Rc::new(Store::new());
    lp.with_token(|mt| {
        let tree = ParamTree::new(mt, &lp, &runtime, &store, "T".into(), layout()).unwrap();
        let node = tree.param("gain").unwrap().node().clone();
        let stored = store.property(&node, "value".into()).unwrap();
        assert_eq!(stored, Some(Var::from(12.5)));
        assert_eq!(runtime.params().get(index), 12.5);
    });
}

#[test]
fn b1_any_mismatch_is_an_error_and_creates_nothing() {
    let one = |param: FloatParam| ParamTreeLayout::new().with_param(param);
    let range = |end| ParamRange::new(0.0, end);
    let other = |id, name, end| FloatParam::new(id, name, range(end)).with_default(50.0);

    let extra = build(
        one(gain()),
        one(gain()).with_param(BoolParam::new("x", "X")),
    );
    assert_eq!(extra, Err(ParamTreeError::UnknownParam("x".into())));
    let missing = build(
        one(gain()).with_param(BoolParam::new("x", "X")),
        one(gain()),
    );
    assert_eq!(missing, Err(ParamTreeError::MissingParam("x".into())));

    let mismatch = Err(ParamTreeError::ParamMismatch("gain".into()));
    assert_eq!(
        build(one(gain()), one(other("gain", "Gain", 99.0))),
        mismatch
    );
    assert_eq!(
        build(one(gain()), one(other("gain", "Volume", 100.0))),
        mismatch
    );
    assert_eq!(build(one(gain()), one(gain().with_default(1.0))), mismatch);
    assert_eq!(build(one(gain()), one(gain().with_unit("%"))), mismatch);
    assert_eq!(build(one(gain()), one(gain())), Ok(()));
}

#[test]
fn b1_ids_must_be_unique_and_groups_named() {
    let group = |id: &str| ParamTreeGroup::new(id, "G");
    let invalid = |id: &str| Err(ParamTreeError::InvalidId(id.into()));
    let ours = ParamTreeLayout::new().with_param(gain());
    let theirs = || ParamTreeLayout::new().with_param(gain());
    let twice = ours.clone().with_group(group("g").with_param(gain()));
    assert_eq!(build(theirs(), twice), invalid("gain"));
    let nested = ours.clone().with_group(group("g").with_group(group("g")));
    assert_eq!(build(theirs(), nested), invalid("g"));
    assert_eq!(build(theirs(), ours.with_group(group(""))), invalid(""));
}

#[test]
fn b1_registering_a_layout_gives_group_paths_by_name() {
    let mut params = ParamLayout::new();
    layout().register(&mut params).unwrap();
    let groups: Vec<_> = params.specs().iter().map(ParamSpec::group).collect();
    let env = Some("Filter/Envelope");
    assert_eq!(groups, [None, Some("Filter"), env, None]);
    assert_eq!(
        layout().register(&mut params),
        Err(PluginError::DuplicateParamId)
    );
}

#[test]
fn b1_error_codes_are_in_the_catalogue() {
    let id = || "x".to_owned();
    let errors = [
        ParamTreeError::UnknownParam(id()),
        ParamTreeError::MissingParam(id()),
        ParamTreeError::ParamMismatch(id()),
        ParamTreeError::InvalidId(id()),
    ];
    let catalogue = include_str!("../../../../errors/processor.toml");
    let codes: BTreeSet<_> = errors
        .iter()
        .map(|e| e.code().as_str().to_owned())
        .collect();
    assert_eq!(codes.len(), errors.len());
    for code in codes {
        assert!(catalogue.contains(&format!("\"{code}\"")), "{code}");
    }
}

#[test]
fn b2_automation_reaches_the_store_once_per_tick_with_the_latest_value() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let (log, _sub) = rig.log(mt);
        for value in [1.0, 2.0, 3.0] {
            rig.automate("gain", value);
        }
        rig.automate("mute", 1.0);
        assert!(log.borrow().is_empty());
        assert_eq!(rig.stored("gain"), Some(Var::from(50.0)));

        rig.lp.advance(ParamTree::TICK);
        let node = |id| rig.tree.param(id).unwrap().node().key();
        let expected = [
            (node("gain"), Var::from(3.0)),
            (node("mute"), Var::from(1.0)),
        ];
        assert_eq!(*log.borrow(), expected);
        rig.lp.advance(ParamTree::TICK * 10);
        assert_eq!(log.borrow().len(), 2, "nothing changed since");
    });
}

#[test]
fn b2_automation_in_a_block_does_not_allocate_and_is_published() {
    let mut rig = rig();
    rig.runtime
        .prepare(&ProcessConfig::new(48_000.0, 64).unwrap())
        .unwrap();
    let index = rig.tree.index_of("cutoff").unwrap();
    let mut changes = ParamChanges::with_capacity(4).unwrap();
    changes.try_push(ParamChange::new(0, index, 440.0)).unwrap();
    changes
        .try_push(ParamChange::new(32, index, 880.0))
        .unwrap();
    let mut samples = [0.0f32; 128];
    let audio = AudioBlockMut::new(&mut samples, 2, 64, 64).unwrap();
    rig.runtime
        .process_f32(audio, 2, EventIo::none(), &changes, None)
        .unwrap();
    rig.lp.advance(ParamTree::TICK);
    assert_eq!(rig.stored("cutoff"), Some(Var::from(880.0)));
}

#[test]
fn b2_the_tick_is_20_ms_syrp_choice() {
    assert_eq!(ParamTree::TICK, Duration::from_millis(20));
    let rig = rig();
    rig.automate("gain", 1.0);
    rig.lp.advance(Duration::from_millis(19));
    assert_eq!(rig.stored("gain"), Some(Var::from(50.0)));
    rig.lp.advance(Duration::from_millis(1));
    assert_eq!(rig.stored("gain"), Some(Var::from(1.0)));
}

#[test]
fn b2_set_writes_the_processor_first_and_makes_one_record() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let (log, _sub) = rig.log(mt);
        let index = rig.tree.index_of("gain").unwrap();
        let handles = rig.runtime.handles();
        let live = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&live);
        let node = rig.tree.param("gain").unwrap().node().clone();
        let listener = move |_: &Store, _: &MessageThread<'_>, _: &Change| {
            seen.borrow_mut().push(handles.get(index));
        };
        let _live = rig.store.subscribe(mt, &node, listener).unwrap();

        rig.tree.set(mt, "gain", 7.0, None).unwrap();
        assert_eq!(*log.borrow(), [(node.key(), Var::from(7.0))]);
        assert_eq!(
            *live.borrow(),
            [7.0],
            "listeners find the processor's value set"
        );
        rig.tree.set(mt, "gain", 7.0, None).unwrap();
        rig.lp.advance(ParamTree::TICK);
        assert_eq!(log.borrow().len(), 1);
    });
}

#[test]
fn b2_set_takes_the_nearest_legal_value() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let cases = [
            ("gain", 1e9, 100.0),
            ("gain", f64::NAN, 0.0),
            ("attack", 2.6, 3.0),
        ];
        for (id, value, legal) in cases {
            rig.tree.set(mt, id, value, None).unwrap();
            assert_eq!(rig.live(id), legal);
            assert_eq!(rig.stored(id), Some(Var::from(f64::from(legal))));
        }
        let unknown = rig.tree.set(mt, "nope", 1.0, None);
        assert_eq!(unknown, Err(ParamTreeError::UnknownParam("nope".into())));
    });
}

#[test]
fn b2_edits_of_the_store_reach_the_processor() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        rig.edit(mt, "gain", 25.0);
        assert_eq!(rig.live("gain"), 25.0);
        rig.edit(mt, "gain", " 12.5 "); // XML keeps no types
        assert_eq!(rig.live("gain"), 12.5);
        rig.edit(mt, "mute", true);
        assert_eq!(rig.live("mute"), 1.0);
    });
}

#[test]
fn b2_unusable_edits_of_the_store_are_put_right_syrp_choice() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        rig.edit(mt, "gain", 1e6);
        assert_eq!(rig.live("gain"), 100.0);
        rig.lp.advance(ParamTree::TICK);
        assert_eq!(rig.stored("gain"), Some(Var::from(100.0)));

        for bad in [Var::from("loud"), Var::from(f64::INFINITY), Var::void()] {
            rig.edit(mt, "gain", bad);
            assert_eq!(rig.live("gain"), 100.0);
            rig.lp.advance(ParamTree::TICK);
            assert_eq!(rig.stored("gain"), Some(Var::from(100.0)));
        }
        let node = rig.tree.param("gain").unwrap().node().clone();
        rig.store
            .remove_property(mt, &node, "value".into())
            .unwrap();
        rig.lp.advance(ParamTree::TICK);
        assert_eq!(rig.stored("gain"), Some(Var::from(100.0)));
    });
}

#[test]
fn b2_values_the_processor_must_not_have_are_stored_as_legal_ones() {
    let rig = rig();
    for (raw, legal) in [(f32::NAN, 0.0), (1e9, 100.0), (-3.0, 0.0)] {
        rig.automate("gain", raw);
        rig.lp.advance(ParamTree::TICK);
        assert_eq!(rig.stored("gain"), Some(Var::from(legal)));
        assert_eq!(rig.live("gain").to_bits(), raw.to_bits());
    }
}

#[test]
fn b2_a_value_off_the_grid_before_the_tree_exists_is_stored_as_a_legal_one() {
    let lp = ManualLoop::new();
    let runtime = ProcessorRuntime::new(Plugin(layout())).unwrap();
    let attack = runtime.handles().index_of("attack").unwrap();
    runtime.params().set(attack, 3.4);
    let store = Rc::new(Store::new());
    let tree = lp.with_token(|mt| {
        ParamTree::new(mt, &lp, &runtime, &store, "Synth".into(), layout()).unwrap()
    });
    let stored = || {
        let node = tree.param("attack").unwrap().node().clone();
        store.property(&node, "value".into()).unwrap()
    };
    assert_eq!(stored(), Some(Var::from(3.0)));
    lp.advance(ParamTree::TICK);
    assert_eq!(stored(), Some(Var::from(3.0)));
    // What the audio thread wrote stays until someone sets the parameter.
    assert_eq!(runtime.params().get(attack), 3.4);
    let set = lp.with_token(|mt| tree.set(mt, "attack", 3.0, None));
    set.unwrap();
    assert_eq!(runtime.params().get(attack), 3.0);
}

#[test]
fn b2_listeners_may_set_parameters_themselves() {
    let rig = rig();
    let Rig {
        lp,
        store,
        tree,
        runtime,
    } = rig;
    let tree = Rc::new(tree);
    lp.with_token(|mt| {
        let weak = Rc::downgrade(&tree);
        let gain = tree.param("gain").unwrap().node().clone();
        // Keeps gain at or below 10, whoever sets it.
        let listener = move |_: &Store, mt: &MessageThread<'_>, _: &Change| {
            let tree = weak.upgrade().unwrap();
            if tree.param("gain").unwrap().value() > 10.0 {
                tree.set(mt, "gain", 10.0, None).unwrap();
            }
        };
        let _sub = store.subscribe(mt, &gain, listener).unwrap();
        let index = tree.index_of("gain").unwrap();
        let check = |what| {
            assert_eq!(runtime.params().get(index), 10.0, "{what}");
            let stored = store.property(&gain, "value".into()).unwrap();
            assert_eq!(stored, Some(Var::from(10.0)), "{what}");
        };
        tree.set(mt, "gain", 90.0, None).unwrap();
        check("set");
        runtime.params().set(index, 80.0);
        lp.advance(ParamTree::TICK);
        check("automation");
        store.set_property(mt, &gain, "value".into(), 70.0).unwrap();
        check("store");
    });
}

#[test]
fn b2_an_undo_manager_of_another_store_changes_nothing() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let other = Store::new();
        let node = other.create(mt, Identifier::new("N"));
        let mut undo = UndoManager::new();
        other
            .set_property_with_undo(mt, &mut undo, &node, "x".into(), 1)
            .unwrap();
        let (log, _sub) = rig.log(mt);
        let error = rig.tree.set(mt, "gain", 1.0, Some(&mut undo)).unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-STATE-0007");
        assert_eq!(rig.live("gain"), 50.0);
        assert!(log.borrow().is_empty());
    });
}

#[test]
fn b2_dropping_the_tree_stops_the_exchange() {
    let rig = rig();
    let node = rig.tree.param("gain").unwrap().node().clone();
    let index = rig.tree.index_of("gain").unwrap();
    drop(rig.tree);
    rig.runtime.params().set(index, 1.0);
    assert_eq!(rig.lp.advance(ParamTree::TICK), 0);
    rig.lp.with_token(|mt| {
        let stored = rig.store.property(&node, "value".into()).unwrap();
        assert_eq!(stored, Some(Var::from(50.0)));
        let set = rig.store.set_property(mt, &node, "value".into(), 2.0);
        set.unwrap();
    });
    assert_eq!(rig.runtime.params().get(index), 1.0);
    drop(node);
    assert_eq!(rig.store.live_nodes(), 0);
}

#[test]
fn b2_values_from_a_running_audio_thread_arrive_in_order() {
    const LAST: u16 = 20_000;
    let rig = rig();
    let handles = rig.runtime.handles();
    let index = rig.tree.index_of("cutoff").unwrap();
    rig.lp.with_token(|mt| {
        let (log, _sub) = rig.log(mt);
        let audio = std::thread::spawn(move || {
            for value in 21..=LAST {
                handles.set(index, f64::from(value));
            }
        });
        while !audio.is_finished() {
            rig.tree.publish(mt);
        }
        audio.join().unwrap();
        rig.tree.publish(mt);
        let values: Vec<f64> = log.borrow().iter().map(|(_, v)| v.as_f64()).collect();
        assert!(values.is_sorted());
        assert_eq!(values.last(), Some(&f64::from(LAST)));
    });
}

#[derive(Debug, Clone)]
enum Op {
    Automate(usize, f32),
    Set(usize, f64),
    Edit(usize, f64),
    Tick,
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let (id, value) = (0..4usize, -10.0..110.0f64);
    let op = prop_oneof![
        (id.clone(), 0.0..100.0f32).prop_map(|(i, v)| Op::Automate(i, v)),
        (id.clone(), value.clone()).prop_map(|(i, v)| Op::Set(i, v)),
        (id, value).prop_map(|(i, v)| Op::Edit(i, v)),
        Just(Op::Tick),
    ];
    prop::collection::vec(op, 0..60)
}

proptest! {
    /// The last write of a parameter wins, whoever made it, and after a tick both sides have it.
    #[test]
    fn b2_interleaved_writes_end_with_the_last_one(ops in ops()) {
        let rig = rig();
        let ids: Vec<String> = rig.tree.ids().map(str::to_owned).collect();
        let mut last: Vec<f32> = ids.iter().map(|id| rig.live(id)).collect();
        let legal = |id: &str, value: f64| {
            rig.tree.param(id).unwrap().spec().range().snap(value) as f32
        };
        rig.lp.with_token(|mt| {
            for op in ops {
                match op {
                    // Mostly legal, as the runtime sees to for automation.
                    Op::Automate(i, v) => {
                        last[i] = legal(&ids[i], f64::from(v));
                        rig.automate(&ids[i], last[i]);
                    }
                    Op::Set(i, v) => {
                        last[i] = legal(&ids[i], v);
                        rig.tree.set(mt, &ids[i], v, None).unwrap();
                    }
                    Op::Edit(i, v) => {
                        // Writing what is there already is no change, so it does not win.
                        if rig.stored(&ids[i]) != Some(Var::from(v)) {
                            last[i] = legal(&ids[i], v);
                        }
                        rig.edit(mt, &ids[i], v);
                    }
                    Op::Tick => {
                        rig.lp.advance(ParamTree::TICK);
                    }
                }
                for (id, value) in ids.iter().zip(&last) {
                    assert_eq!(rig.live(id), *value);
                }
            }
            rig.lp.advance(ParamTree::TICK);
            for (id, value) in ids.iter().zip(&last) {
                assert_eq!(rig.live(id), *value);
                assert_eq!(rig.stored(id), Some(Var::from(f64::from(*value))));
            }
        });
    }
}
