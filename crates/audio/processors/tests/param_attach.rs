// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-03 B5 and B6: attachments, and the tree seen as a JUCE-shaped `ValueTree`.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use common::rig;
use syrp_compat_state::ValueTree;
use syrp_loop_api::MessageThread;
use syrp_plugin_api::ParamIndex;
use syrp_processors::{ParamAttachment, ParamTree, ParamTreeError, ProcessorListener};
use syrp_state::{Store, UndoManager};
use syrp_var::Var;

#[path = "common/param_tree.rs"]
mod common;

type Values = Rc<RefCell<Vec<f32>>>;

fn attach(tree: &ParamTree, mt: &MessageThread<'_>, id: &str) -> (ParamAttachment, Values) {
    let values = Values::default();
    let seen = Rc::clone(&values);
    let on_change = move |value| seen.borrow_mut().push(value);
    let attachment = ParamAttachment::new(mt, tree, id, on_change).unwrap();
    (attachment, values)
}

/// Reports to a string.
#[derive(Clone, Default)]
struct Host(Rc<RefCell<String>>);

impl ProcessorListener for Host {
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

#[test]
fn b5_changes_from_every_source_are_heard_once() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let (gain, values) = attach(&rig.tree, mt, "gain");
        assert!(
            values.borrow().is_empty(),
            "nothing before the first change"
        );
        rig.automate("gain", 1.0);
        rig.automate("gain", 2.0);
        rig.lp.advance(ParamTree::TICK);
        let mut undo = UndoManager::new();
        rig.tree.set(mt, "gain", 3.0, Some(&mut undo)).unwrap();
        undo.undo(mt).unwrap();
        rig.edit(mt, "gain", 4.0);
        gain.set_value_as_complete_gesture(mt, 5.0, None).unwrap();
        // Neither other parameters nor other properties count.
        rig.tree.set(mt, "mute", 1.0, None).unwrap();
        let node = rig.tree.param("gain").unwrap().node().clone();
        rig.store
            .set_property(mt, &node, "note".into(), "x")
            .unwrap();
        // Put right by the next tick, which is no further change.
        rig.edit(mt, "gain", 1e6);
        rig.lp.advance(ParamTree::TICK);
        assert_eq!(*values.borrow(), [2.0, 3.0, 2.0, 4.0, 5.0, 100.0]);
    });
}

#[test]
fn b5_the_initial_update_is_sent_on_request() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let (gain, values) = attach(&rig.tree, mt, "gain");
        gain.send_initial_update(mt);
        gain.send_initial_update(mt);
        rig.automate("gain", 1.0); // heard now, not at the next tick
        gain.send_initial_update(mt);
        rig.lp.advance(ParamTree::TICK);
        assert_eq!(*values.borrow(), [50.0, 50.0, 1.0]);
        let unknown = ParamAttachment::new(mt, &rig.tree, "nope", |_| {}).unwrap_err();
        assert_eq!(unknown, ParamTreeError::UnknownParam("nope".into()));
    });
}

#[test]
fn b5_gestures_reach_the_host_and_the_undo_manager() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let notifier = rig.runtime.notifier(mt).unwrap();
        let host = Host::default();
        notifier.add_listener(mt, host.clone());
        let heard = || {
            notifier.dispatch_changes(mt);
            std::mem::take(&mut *host.0.borrow_mut())
        };
        let (gain, _) = attach(&rig.tree, mt, "gain");
        let mut undo = UndoManager::new();

        gain.set_value_as_complete_gesture(mt, 1.0, Some(&mut undo))
            .unwrap();
        assert_eq!(heard(), "begin 1 end ");
        gain.set_value_as_complete_gesture(mt, 2.0, Some(&mut undo))
            .unwrap();
        assert_eq!(heard(), "begin 2 end ");

        gain.begin_gesture(mt, Some(&mut undo));
        assert_eq!(heard(), "begin ");
        gain.set_value_as_part_of_gesture(mt, 3.0, Some(&mut undo))
            .unwrap();
        assert_eq!(heard(), "3 ");
        // A part of the gesture that is going on, not the end of it.
        gain.set_value_as_complete_gesture(mt, 4.0, Some(&mut undo))
            .unwrap();
        assert_eq!(heard(), "4 ");
        gain.end_gesture(mt, Some(&mut undo));
        gain.end_gesture(mt, Some(&mut undo));
        assert_eq!(heard(), "end ");

        assert_eq!(undo.undo_descriptions(), ["Gain", "Gain", "Gain"]);
        for value in [2.0, 1.0, 50.0] {
            undo.undo(mt).unwrap();
            assert_eq!(rig.live("gain"), value);
        }
    });
}

#[test]
fn b5_a_refused_change_still_ends_its_gesture() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let notifier = rig.runtime.notifier(mt).unwrap();
        let host = Host::default();
        notifier.add_listener(mt, host.clone());
        let other = Store::new();
        let node = other.create(mt, "N".into());
        let mut undo = UndoManager::new();
        let bound = other.set_property_with_undo(mt, &mut undo, &node, "x".into(), 1);
        bound.unwrap();
        let (gain, values) = attach(&rig.tree, mt, "gain");
        let set = gain.set_value_as_complete_gesture(mt, 1.0, Some(&mut undo));
        assert!(matches!(set, Err(ParamTreeError::State(_))));
        notifier.dispatch_changes(mt);
        assert_eq!(*host.0.borrow(), "begin end ");
        assert!(values.borrow().is_empty());
    });
}

#[test]
fn b5_dropping_an_attachment_unsubscribes_and_ends_its_gesture() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let notifier = rig.runtime.notifier(mt).unwrap();
        let host = Host::default();
        notifier.add_listener(mt, host.clone());
        let (gain, values) = attach(&rig.tree, mt, "gain");
        let (other, others) = attach(&rig.tree, mt, "gain");
        gain.begin_gesture(mt, None);
        other.begin_gesture(mt, None);
        drop(other); // did not start the gesture
        gain.set_value_as_part_of_gesture(mt, 1.0, None).unwrap();
        drop(gain);
        rig.tree.set(mt, "gain", 2.0, None).unwrap();
        notifier.dispatch_changes(mt);
        assert_eq!(*host.0.borrow(), "begin 2 end ");
        assert_eq!((&*values.borrow(), others.borrow().len()), (&vec![1.0], 0));
        assert_eq!(Rc::strong_count(&values), 1, "the function is gone");
    });
}

#[test]
fn b5_the_function_may_change_the_parameter() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let values = Values::default();
        let gain = Rc::new_cyclic(|gain: &Weak<ParamAttachment>| {
            let (gain, seen) = (gain.clone(), Rc::clone(&values));
            // A control that only has multiples of ten.
            let on_change = move |value: f32| {
                seen.borrow_mut().push(value);
                let round = f64::from((value / 10.0).round() * 10.0);
                // The function is not given a token; a control keeps the loop's.
                syrp_loop_api::ManualLoop::new().with_token(|mt| {
                    let gain = gain.upgrade().unwrap();
                    gain.set_value_as_part_of_gesture(mt, round, None).unwrap();
                });
            };
            ParamAttachment::new(mt, &rig.tree, "gain", on_change).unwrap()
        });
        rig.tree.set(mt, "gain", 32.0, None).unwrap();
        assert_eq!(*values.borrow(), [32.0, 30.0]);
        rig.automate("gain", 48.0);
        gain.send_initial_update(mt);
        rig.lp.advance(ParamTree::TICK);
        assert_eq!(*values.borrow(), [32.0, 30.0, 48.0, 50.0]);
        assert_eq!(rig.live("gain"), 50.0);
        assert_eq!(rig.stored("gain"), Some(Var::from(50.0)));
    });
}

#[test]
fn b5_an_attachment_without_its_tree_does_nothing() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let (gain, values) = attach(&rig.tree, mt, "gain");
        let node = rig.tree.param("gain").unwrap().node().clone();
        drop(rig.tree);
        gain.begin_gesture(mt, None);
        gain.set_value_as_part_of_gesture(mt, 1.0, None).unwrap();
        gain.set_value_as_complete_gesture(mt, 1.0, None).unwrap();
        gain.end_gesture(mt, None);
        gain.send_initial_update(mt);
        rig.store
            .set_property(mt, &node, "value".into(), 2.0)
            .unwrap();
        assert!(values.borrow().is_empty());
        assert_eq!(rig.runtime.params().get(ParamIndex::new(0)), 50.0);
    });
}

#[test]
fn b6_a_value_tree_wraps_the_root_and_is_the_same_data() {
    let rig = rig();
    rig.lp.with_token(|mt| {
        let state = ValueTree::from_handle(rig.tree.store(), rig.tree.root());
        assert!(state.has_type("Synth"));
        let gain = state.child_with_property("id", &"gain".into());
        assert_eq!(gain.property("value"), Var::from(50.0));
        gain.set_property(mt, "value", 25.0, None).unwrap();
        assert_eq!(rig.live("gain"), 25.0);
        rig.tree.set(mt, "gain", 30.0, None).unwrap();
        assert_eq!(gain.property("value"), Var::from(30.0));

        // As ported code adds its own state.
        state.set_property(mt, "skin", "dark", None).unwrap();
        let editor = ValueTree::new_in(mt, rig.tree.store(), "Editor");
        state.append_child(mt, &editor, None).unwrap();
        let root = rig.tree.state(mt);
        let child = rig.store.child_with_type(&root, "Editor".into()).unwrap();
        assert_eq!(child.map(|c| c.key()), editor.handle());
    });
}
