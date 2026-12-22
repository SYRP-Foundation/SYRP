//! WP-1.2-07 B5: a copy that gets every message stays equal to its source.

use std::cell::RefCell;
use std::rc::Rc;

use proptest::prelude::*;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_state::persist::{ReadLimits, from_bytes, to_bytes};
use syrp_state::sync::{Synchroniser, apply_change};
use syrp_state::{NodeRef, Store, UndoManager};
use syrp_var::Var;

mod common;
use common::{Op, apply, id, op};

#[derive(Debug, Clone)]
enum Step {
    Plain(Op),
    Recorded(Op),
    Undo,
    Redo,
}

fn value() -> impl Strategy<Value = Var> + 'static {
    let scalar = prop_oneof![
        Just(Var::void()),
        Just(Var::undefined()),
        any::<bool>().prop_map(Var::from),
        (-2..3i32).prop_map(Var::from),
        (-2..3i64).prop_map(Var::from),
        (-2..3i32).prop_map(|n| Var::from(f64::from(n))),
        "[a-c]{0,2}".prop_map(Var::from),
        proptest::collection::vec(any::<u8>(), 0..3).prop_map(Var::from_bytes),
    ];
    let scalar = scalar.boxed();
    prop_oneof![
        3 => scalar.clone(),
        1 => proptest::collection::vec(scalar, 0..3).prop_map(Var::from),
    ]
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        3 => op(value()).prop_map(Step::Plain),
        3 => op(value()).prop_map(Step::Recorded),
        1 => Just(Step::Undo),
        1 => Just(Step::Redo),
    ];
    proptest::collection::vec(step, 1..60)
}

/// `common::apply` through the `*_with_undo` methods, for the operations that have one.
fn apply_recorded(
    store: &Store,
    mt: &MessageThread<'_>,
    held: &[NodeRef],
    undo: &mut UndoManager,
    op: Op,
) {
    let pick = |h: usize| held.get(h % held.len().max(1));
    let prop = |p: u8| id(&format!("p{p}"));
    let _ = match op {
        Op::Set(h, p, v) => pick(h).map(|n| store.set_property_with_undo(mt, undo, n, prop(p), v)),
        Op::Remove(h, p) => pick(h).map(|n| {
            store
                .remove_property_with_undo(mt, undo, n, prop(p))
                .map(drop)
        }),
        Op::Add(p, c, at) => {
            (pick(p).zip(pick(c))).map(|(p, c)| store.add_child_with_undo(mt, undo, p, c, at))
        }
        Op::RemoveChild(h, at) => pick(h).and_then(|n| {
            let child = store.child(n, at).unwrap()?;
            Some(store.remove_child_with_undo(mt, undo, n, &child))
        }),
        Op::Move(h, from, to) => pick(h).map(|n| store.move_child_with_undo(mt, undo, n, from, to)),
        _ => None,
    };
}

/// The strict equality of B5. Equal encodings mean equal types, children and properties, with
/// each value of the same variant and bits.
fn assert_in_step(source: &Store, root: &NodeRef, copy: &Store, target: &NodeRef) {
    assert_eq!(
        to_bytes(source, root).unwrap(),
        to_bytes(copy, target).unwrap()
    );
}

proptest! {
    #[test]
    fn b5_a_copy_follows_every_operation(steps in steps(), reactions in proptest::collection::vec(op(value()), 0..12)) {
        ManualLoop::new().with_token(|mt| {
            let source = Store::new();
            let root = source.create(mt, id("Root"));
            let mut held = vec![root.clone()];
            // Start with a few nodes in the tree, so most operations reach it.
            for i in 0..4 {
                let node = source.create(mt, id(&format!("T{}", i % 3)));
                source.add_child(mt, &held[i / 2], &node, None).unwrap();
                held.push(node);
            }

            let copy = Rc::new(Store::new());
            let target = copy.create(mt, id("Root"));
            let history = Rc::new(RefCell::new(UndoManager::new()));
            history.borrow_mut().set_max_number_of_stored_units(usize::MAX, usize::MAX);
            let (c, t, h) = (Rc::clone(&copy), target.clone(), Rc::clone(&history));
            let sync = Synchroniser::new(&source, mt, root.clone(), move |mt, message| {
                h.borrow_mut().begin_new_transaction("message");
                apply_change(&c, mt, &t, message, Some(&mut h.borrow_mut())).unwrap();
            })
            .unwrap();
            let blank = to_bytes(&copy, &target).unwrap();
            sync.send_full_sync(mt).unwrap();
            assert_in_step(&source, &root, &copy, &target);

            // A listener that changes the tree while earlier changes are still being delivered.
            let mut reactions = reactions.into_iter();
            let (mut own, mut own_subs) = (held.clone(), Vec::new());
            let listener = source.subscribe(mt, &root, move |store, mt, _| {
                if let Some(op) = reactions.next() {
                    apply(store, mt, &mut own, &mut own_subs, op);
                }
            })
            .unwrap();

            let (mut subs, mut undo) = (Vec::new(), UndoManager::new());
            for step in steps {
                match step {
                    Step::Plain(op) => apply(&source, mt, &mut held, &mut subs, op),
                    Step::Recorded(op) => {
                        undo.begin_new_transaction("step");
                        apply_recorded(&source, mt, &held, &mut undo, op);
                    }
                    // Plain operations in between can make a record no longer apply; what was
                    // replayed before the error still counts as changes.
                    Step::Undo => drop(undo.undo(mt)),
                    Step::Redo => drop(undo.redo(mt)),
                }
                assert!(sync.error().is_none());
                assert_in_step(&source, &root, &copy, &target);
                let encoded = to_bytes(&source, &root).unwrap();
                let same = from_bytes(&copy, mt, &encoded, ReadLimits::new()).unwrap();
                assert!(copy.is_equivalent(&same, &target).unwrap());
            }
            drop(listener);

            // The whole history of messages can be undone and redone on the copy.
            let end = to_bytes(&copy, &target).unwrap();
            let mut history = history.borrow_mut();
            while history.can_undo() {
                assert!(history.undo(mt).unwrap());
            }
            assert_eq!(to_bytes(&copy, &target).unwrap(), blank);
            while history.can_redo() {
                assert!(history.redo(mt).unwrap());
            }
            assert_eq!(to_bytes(&copy, &target).unwrap(), end);
        });
    }
}
