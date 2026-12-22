// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-03 B3 and B4: undo, gestures, saving and restoring a `ParamTree`.

use std::cell::RefCell;
use std::rc::Rc;

use common::{Rig, layout, rig};
use proptest::prelude::*;
use syrp_audio_api::ProcessConfig;
use syrp_error::Diagnostic;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_plugin_api::{
    ParamIndex, ParamLayout, Params, PluginError, PluginState, PrepareCtx, ProcessIo, Processor,
    RtCtx, StateEnvelope,
};
use syrp_processors::{ParamTree, ParamTreeError, ProcessorListener, ProcessorRuntime};
use syrp_state::persist::{ReadLimits, from_bytes, from_xml, to_bytes, to_xml};
use syrp_state::{NodeRef, Store, UndoManager};
use syrp_var::Var;

#[path = "common/param_tree.rs"]
mod common;

/// Both sides have `value`.
#[track_caller]
fn both(rig: &Rig, id: &str, value: f32) {
    assert_eq!(rig.live(id), value);
    assert_eq!(rig.stored(id), Some(Var::from(f64::from(value))));
}

#[test]
fn b3_undo_and_redo_reach_the_processor() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let mut undo = UndoManager::new();
        rig.tree.set(mt, "gain", 10.0, Some(&mut undo)).unwrap();
        undo.begin_new_transaction("second");
        rig.tree.set(mt, "gain", 20.0, Some(&mut undo)).unwrap();
        rig.tree.set(mt, "mute", 1.0, Some(&mut undo)).unwrap();
        assert_eq!(undo.transaction_count(), 2);
        undo.undo(mt).unwrap();
        both(&rig, "gain", 10.0);
        both(&rig, "mute", 0.0);
        undo.undo(mt).unwrap();
        both(&rig, "gain", 50.0);
        undo.redo(mt).unwrap();
        undo.redo(mt).unwrap();
        both(&rig, "gain", 20.0);
        both(&rig, "mute", 1.0);
        rig.lp.advance(ParamTree::TICK);
        assert!(!undo.can_redo() && undo.can_undo());
    });
}

#[test]
fn b3_values_from_the_host_are_never_recorded() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let mut undo = UndoManager::new();
        rig.automate("gain", 30.0);
        rig.lp.advance(ParamTree::TICK);
        rig.tree.set(mt, "mute", 1.0, None).unwrap();
        assert!(!undo.can_undo());

        // Not in the store yet when the user takes over, and still what undo leads back to.
        rig.automate("gain", 40.0);
        rig.tree.set(mt, "gain", 5.0, Some(&mut undo)).unwrap();
        assert_eq!(undo.transaction_count(), 1);
        rig.automate("cutoff", 100.0);
        rig.lp.advance(ParamTree::TICK);
        undo.undo(mt).unwrap();
        both(&rig, "gain", 40.0);
        both(&rig, "cutoff", 100.0);
        assert!(!undo.can_undo());
    });
}

#[test]
fn b3_a_gesture_is_one_transaction_named_after_the_parameter() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let mut undo = UndoManager::new();
        rig.tree.set(mt, "mute", 1.0, Some(&mut undo)).unwrap();
        rig.tree.begin_gesture(mt, "gain", Some(&mut undo)).unwrap();
        for value in [1.0, 2.0, 3.0] {
            rig.tree.set(mt, "gain", value, Some(&mut undo)).unwrap();
            rig.automate("gain", 90.0);
            rig.lp.advance(ParamTree::TICK);
        }
        rig.tree.end_gesture(mt, "gain", Some(&mut undo)).unwrap();
        rig.tree.set(mt, "gain", 4.0, Some(&mut undo)).unwrap();
        assert_eq!(undo.undo_descriptions(), ["", "Gain", ""]);
        undo.undo(mt).unwrap();
        both(&rig, "gain", 90.0);
        undo.undo(mt).unwrap();
        both(&rig, "gain", 50.0);
        both(&rig, "mute", 1.0);
    });
}

#[test]
fn b3_overlapping_gestures_are_one_transaction_syrp_choice() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let mut undo = UndoManager::new();
        let (tree, u) = (&rig.tree, &mut undo);
        tree.begin_gesture(mt, "gain", Some(u)).unwrap();
        tree.set(mt, "gain", 1.0, Some(u)).unwrap();
        tree.begin_gesture(mt, "cutoff", Some(u)).unwrap();
        tree.set(mt, "cutoff", 99.0, Some(u)).unwrap();
        tree.set(mt, "gain", 2.0, Some(u)).unwrap();
        tree.end_gesture(mt, "gain", Some(u)).unwrap();
        tree.set(mt, "cutoff", 98.0, Some(u)).unwrap();
        tree.end_gesture(mt, "cutoff", Some(u)).unwrap();
        assert_eq!(undo.undo_descriptions(), ["Gain"]);
        undo.undo(mt).unwrap();
        both(&rig, "gain", 50.0);
        both(&rig, "cutoff", 20.0);
    });
}

#[test]
fn b3_gestures_are_reported_once_and_in_pairs() {
    #[derive(Clone, Default)]
    struct Log(Rc<RefCell<String>>);
    impl ProcessorListener for Log {
        fn param_changed(&mut self, _: &MessageThread<'_>, _: ParamIndex, value: f32) {
            *self.0.borrow_mut() += &format!("{value} ");
        }
        fn gesture_began(&mut self, _: &MessageThread<'_>, _: ParamIndex) {
            self.0.borrow_mut().push_str("begin ");
        }
        fn gesture_ended(&mut self, _: &MessageThread<'_>, _: ParamIndex) {
            self.0.borrow_mut().push_str("end ");
        }
    }
    let rig = rig();
    rig.lp.with_token(|mt| {
        let notifier = rig.runtime.notifier(mt).unwrap();
        let log = Log::default();
        notifier.add_listener(mt, log.clone());
        rig.tree.end_gesture(mt, "gain", None).unwrap();
        rig.tree.begin_gesture(mt, "gain", None).unwrap();
        rig.tree.begin_gesture(mt, "gain", None).unwrap();
        rig.tree.set(mt, "gain", 3.0, None).unwrap();
        rig.tree.end_gesture(mt, "gain", None).unwrap();
        rig.tree.end_gesture(mt, "gain", None).unwrap();
        notifier.dispatch_changes(mt);
        assert_eq!(*log.0.borrow(), "begin 3 end ");
        for result in [
            rig.tree.begin_gesture(mt, "x", None),
            rig.tree.end_gesture(mt, "x", None),
        ] {
            assert_eq!(result, Err(ParamTreeError::UnknownParam("x".into())));
        }
    });
}

/// A root of type `ty` with `children` as (type, id, value).
fn state(
    mt: &MessageThread<'_>,
    store: &Store,
    ty: &str,
    children: &[(&str, Option<&str>, Var)],
) -> NodeRef {
    let root = store.create(mt, ty.into());
    for (ty, id, value) in children {
        let node = store.create(mt, (*ty).into());
        if let Some(id) = id {
            store.set_property(mt, &node, "id".into(), *id).unwrap();
        }
        let set = store.set_property(mt, &node, "value".into(), value.clone());
        set.unwrap();
        store.add_child(mt, &root, &node, None).unwrap();
    }
    root
}

/// The state as bytes, to compare.
fn bytes(rig: &Rig, mt: &MessageThread<'_>) -> Vec<u8> {
    to_bytes(&rig.store, &rig.tree.state(mt)).unwrap()
}

#[test]
fn b4_state_has_the_values_written_until_now() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        rig.automate("gain", 3.0);
        assert_eq!(rig.tree.state(mt).key(), rig.tree.root());
        both(&rig, "gain", 3.0);
    });
}

#[test]
fn b4_a_state_goes_through_xml_and_back() {
    let (from, to) = (rig(), rig());
    from.lp.with_token(|mt| {
        for (id, value) in [
            ("gain", 12.5),
            ("cutoff", 440.0),
            ("attack", 3.0),
            ("mute", 1.0),
        ] {
            from.tree.set(mt, id, value, None).unwrap();
        }
        let xml = to_xml(&from.store, &from.tree.state(mt)).unwrap();
        let saved = from_xml(&to.store, mt, &xml).unwrap();
        to.tree.replace_state(mt, &saved).unwrap();
        for id in from.tree.ids() {
            both(&to, id, from.live(id));
        }
    });
}

#[test]
fn b4_unknown_ids_are_ignored_and_missing_ones_keep_their_value() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        rig.tree.set(mt, "mute", 1.0, None).unwrap();
        let children = [
            ("Param", Some("old"), Var::from("whatever")),
            ("Param", Some("gain"), Var::from(1e9)),
            // In no group any more.
            ("Param", Some("attack"), Var::from(2)),
        ];
        let saved = state(mt, &rig.store, "Synth", &children);
        let nodes = rig.store.num_children(&rig.tree.state(mt)).unwrap();
        rig.tree.replace_state(mt, &saved).unwrap();
        both(&rig, "gain", 100.0);
        both(&rig, "attack", 2.0);
        both(&rig, "mute", 1.0);
        both(&rig, "cutoff", 20.0);
        assert_eq!(rig.store.num_children(&rig.tree.state(mt)).unwrap(), nodes);
    });
}

#[test]
fn b4_what_the_caller_added_stays_unless_the_state_has_its_own_syrp_choice() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let (store, root) = (&rig.store, rig.tree.state(mt));
        let plain = store.deep_copy(mt, &root).unwrap();
        let add = |root: &NodeRef, skin: &str, name: &str| {
            store.set_property(mt, root, "skin".into(), skin).unwrap();
            let child = store.create(mt, name.into());
            store.add_child(mt, root, &child, None).unwrap();
        };
        add(&root, "dark", "Mine");
        store.set_property(mt, &root, "zoom".into(), 2).unwrap();
        let has = |name: &str| store.child_with_type(&root, name.into()).unwrap().is_some();

        rig.tree.replace_state(mt, &plain).unwrap();
        assert!(has("Mine"));
        let skin = || store.property(&root, "skin".into()).unwrap();
        assert_eq!(skin(), Some(Var::from("dark")));

        add(&plain, "light", "Theirs");
        for _ in 0..2 {
            rig.tree.replace_state(mt, &plain).unwrap();
            assert!(has("Theirs") && !has("Mine"));
            assert_eq!(store.num_children(&root).unwrap(), 4, "no duplicates");
            assert_eq!(skin(), Some(Var::from("light")));
            assert_eq!(
                store.property(&root, "zoom".into()).unwrap(),
                Some(Var::from(2))
            );
        }
        assert_eq!(store.num_children(&plain).unwrap(), 4, "copied, not moved");
    });
}

#[test]
fn b4_a_snapshot_kept_inside_the_tree_can_be_restored() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let root = rig.tree.state(mt);
        let snapshot = rig.store.deep_copy(mt, &root).unwrap();
        let note = rig.store.create(mt, "Note".into());
        rig.store.add_child(mt, &snapshot, &note, None).unwrap();
        rig.store.add_child(mt, &root, &snapshot, None).unwrap();
        rig.tree.set(mt, "gain", 1.0, None).unwrap();
        rig.tree.replace_state(mt, &snapshot).unwrap();
        both(&rig, "gain", 50.0);
        let before = bytes(&rig, mt);
        rig.tree.replace_state(mt, &root).unwrap();
        assert_eq!(bytes(&rig, mt), before, "its own state changes nothing");
    });
}

#[test]
fn b4_malformed_states_change_nothing() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let good = ("Param", Some("mute"), Var::from(1.0));
        let gain = |value: Var| ("Param", Some("gain"), value);
        let malformed = |at: &str| ParamTreeError::MalformedState(at.into());
        let cases = [
            ("Other", vec![good.clone()], "Other"),
            (
                "Synth",
                vec![good.clone(), ("Param", None, Var::from(1.0))],
                "Param",
            ),
            ("Synth", vec![good.clone(), gain(Var::from("loud"))], "gain"),
            (
                "Synth",
                vec![good.clone(), gain(Var::from(f64::NAN))],
                "gain",
            ),
            ("Synth", vec![good.clone(), gain(Var::void())], "gain"),
            ("Synth", vec![good.clone(), good], "mute"),
        ];
        let before = bytes(&rig, mt);
        let (log, _sub) = rig.log(mt);
        for (ty, children, at) in cases {
            let bad = state(mt, &rig.store, ty, &children);
            let set = rig.store.set_property(mt, &bad, "skin".into(), "dark");
            set.unwrap();
            assert_eq!(rig.tree.replace_state(mt, &bad), Err(malformed(at)));
        }
        let foreign = Store::new().create(mt, "Synth".into());
        let error = rig.tree.replace_state(mt, &foreign).unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-STATE-0003");
        assert!(log.borrow().is_empty());
        assert_eq!((bytes(&rig, mt), rig.live("mute")), (before, 0.0));
    });
}

/// Has a number of its own to save, and refuses 13.
struct Own(u8);

impl Processor for Own {
    fn register_params(&mut self, params: &mut ParamLayout) -> Result<(), PluginError> {
        layout().register(params)
    }
    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }
    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
}

impl PluginState for Own {
    fn state_version(&self) -> u32 {
        1
    }
    fn save_state(&self, out: &mut Vec<u8>) -> Result<(), PluginError> {
        out.push(self.0);
        Ok(())
    }
    fn load_state(&mut self, _: u32, data: &[u8]) -> Result<(), PluginError> {
        match data {
            [13] | [] => Err(PluginError::StateMalformed),
            [own, ..] => {
                self.0 = *own;
                Ok(())
            }
        }
    }
}

fn own(lp: &ManualLoop, mt: &MessageThread<'_>, own: u8) -> (ProcessorRuntime<Own>, ParamTree) {
    let runtime = ProcessorRuntime::with_state(Own(own)).unwrap();
    let store = Rc::new(Store::new());
    let tree = ParamTree::new(mt, lp, &runtime, &store, "Synth".into(), layout()).unwrap();
    (runtime, tree)
}

fn set_skin(mt: &MessageThread<'_>, tree: &ParamTree, skin: &str) {
    let set = tree
        .store()
        .set_property(mt, &tree.state(mt), "skin".into(), skin);
    set.unwrap();
}

fn skin(mt: &MessageThread<'_>, tree: &ParamTree) -> Option<Var> {
    tree.store()
        .property(&tree.state(mt), "skin".into())
        .unwrap()
}

#[test]
fn b4_a_bound_state_holds_the_runtime_and_the_tree() {
    let lp = ManualLoop::new();
    lp.with_token(|mt| {
        let (mut from, tree) = own(&lp, mt, 7);
        from.params().set(tree.index_of("gain").unwrap(), 9.0);
        set_skin(mt, &tree, "dark");
        let blob = tree.bind_state(&mut from).unwrap().save(mt).unwrap();

        // The documented layout.
        let envelope = StateEnvelope::parse(&blob).unwrap();
        let runtime = from.save_state().unwrap();
        let len = (runtime.len() as u64).to_le_bytes();
        let bytes = to_bytes(tree.store(), &tree.state(mt)).unwrap();
        assert_eq!(envelope.version(), 1);
        assert_eq!(envelope.payload(), [&len[..], &runtime, &bytes].concat());

        let (mut to, copy) = own(&lp, mt, 0);
        copy.bind_state(&mut to).unwrap().load(mt, &blob).unwrap();
        assert_eq!(to.processor().0, 7);
        assert_eq!(copy.param("gain").unwrap().value(), 9.0);
        assert_eq!(skin(mt, &copy), Some(Var::from("dark")));
    });
}

#[test]
fn b4_a_bound_state_is_loaded_whole_or_not_at_all() {
    let lp = ManualLoop::new();
    lp.with_token(|mt| {
        let (mut from, tree) = own(&lp, mt, 13);
        tree.set(mt, "gain", 9.0, None).unwrap();
        set_skin(mt, &tree, "dark");
        let refused = tree.bind_state(&mut from).unwrap().save(mt).unwrap();
        from.processor_mut().0 = 7;
        let good = tree.bind_state(&mut from).unwrap().save(mt).unwrap();

        let (mut to, copy) = own(&lp, mt, 1);
        let mut load = |blob: &[u8]| {
            let loaded = copy.bind_state(&mut to).unwrap().load(mt, blob);
            let code = loaded.unwrap_err().code();
            assert_eq!(to.processor().0, 1);
            assert_eq!(copy.param("gain").unwrap().value(), 50.0);
            assert_eq!(skin(mt, &copy), None);
            code.as_str().to_owned()
        };
        let payload = StateEnvelope::parse(&good).unwrap().payload().to_vec();
        let mut wrap = |version, payload: &[u8]| {
            let mut blob = Vec::new();
            StateEnvelope::write(version, payload, &mut blob);
            load(&blob)
        };
        assert_eq!(wrap(2, &payload), "SYRP-PLUGIN-0011");
        assert_eq!(wrap(0, &payload), "SYRP-PLUGIN-0010");
        for cut in 0..payload.len() {
            wrap(1, &payload[..cut]);
        }
        wrap(1, &[&payload[..], &[0]].concat());
        load(&refused);
        load(&good[1..]);
    });
}

#[test]
fn b4_a_tree_binds_only_to_its_own_runtime() {
    let lp = ManualLoop::new();
    lp.with_token(|mt| {
        let (_runtime, tree) = own(&lp, mt, 0);
        let (mut other, _tree) = own(&lp, mt, 0);
        let error = tree.bind_state(&mut other).unwrap_err();
        assert_eq!(error, ParamTreeError::ForeignRuntime);
    });
}

proptest! {
    /// Any values survive saving and restoring, exactly.
    #[test]
    fn b4_saved_values_come_back(values in prop::collection::vec(0.0..1.0f64, 4)) {
        let (from, to) = (rig(), rig());
        from.lp.with_token(|mt| {
            for (id, value) in from.tree.ids().zip(values) {
                let value = from.tree.param(id).unwrap().spec().range().denormalise(value);
                from.tree.set(mt, id, value, None).unwrap();
            }
            let saved = from_bytes(&to.store, mt, &bytes(&from, mt), ReadLimits::new()).unwrap();
            to.tree.replace_state(mt, &saved).unwrap();
            for id in from.tree.ids() {
                both(&to, id, from.live(id));
            }
            assert_eq!(bytes(&from, mt), bytes(&to, mt));
        });
    }
}
