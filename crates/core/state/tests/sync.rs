//! WP-1.2-07 B1–B2: the synchroniser's messages, their order and their layout.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_state::persist::{MAX_VALUE_DEPTH, to_bytes};
use syrp_state::sync::Synchroniser;
use syrp_state::{Change, NodeRef, StateErrorKind, Store, UndoManager};
use syrp_var::{Identifier, Var};

const FULL: u8 = 1;
const SET: u8 = 2;
const REMOVED: u8 = 3;
const ADDED: u8 = 4;
const CHILD_REMOVED: u8 = 5;
const MOVED: u8 = 6;

type Sent = Rc<RefCell<Vec<Vec<u8>>>>;

fn id(name: &str) -> Identifier {
    Identifier::new(name)
}

/// A synchroniser that keeps its messages.
fn record(store: &Store, mt: &MessageThread<'_>, root: &NodeRef) -> (Synchroniser, Sent) {
    let sent = Sent::default();
    let out = Rc::clone(&sent);
    let sink = move |_: &MessageThread<'_>, m: &[u8]| out.borrow_mut().push(m.to_vec());
    let sync = Synchroniser::new(store, mt, root.clone(), sink).unwrap();
    (sync, sent)
}

/// A new node of type `name` at the end of `parent`'s children.
fn grow(store: &Store, mt: &MessageThread<'_>, parent: &NodeRef, name: &str) -> NodeRef {
    let child = store.create(mt, id(name));
    store.add_child(mt, parent, &child, None).unwrap();
    child
}

fn message(kind: u8, rest: &[&[u8]]) -> Vec<u8> {
    [b"SyrM\x01\x00", &[kind][..], &rest.concat()].concat()
}

/// The expected message for property `name` set to an `i32`.
fn set_int(path: &[u8], name: &str, value: i32) -> Vec<u8> {
    let name = [&[1, name.len() as u8], name.as_bytes(), &[0, 4]].concat();
    message(SET, &[path, &name, &value.to_le_bytes()])
}

fn take(sent: &Sent) -> Vec<Vec<u8>> {
    std::mem::take(&mut sent.borrow_mut())
}

fn too_deep() -> Var {
    (0..=MAX_VALUE_DEPTH).fold(Var::void(), |inner, _| Var::from(vec![inner]))
}

#[test]
fn b2_every_kind_has_the_documented_layout() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let _first = grow(&store, mt, &root, "A");
        let second = grow(&store, mt, &root, "B");
        let deep = grow(&store, mt, &second, "C");
        let (sync, sent) = record(&store, mt, &root);

        sync.send_full_sync(mt).unwrap();
        let tree = to_bytes(&store, &root).unwrap();
        assert_eq!(take(&sent), [message(FULL, &[&tree])]);

        store.set_property(mt, &root, id("x"), 258).unwrap();
        store.set_property(mt, &deep, id("x"), "hi").unwrap();
        store.remove_property(mt, &deep, id("x")).unwrap();
        assert_eq!(
            take(&sent),
            [
                message(SET, &[b"\x00", b"\x01\x01x", b"\x00\x04\x02\x01\x00\x00"]),
                message(SET, &[b"\x02\x01\x00", b"\x01\x01x", b"\x00\x07\x02hi"]),
                message(REMOVED, &[b"\x02\x01\x00", b"\x01x"]),
            ]
        );

        let new = store.create(mt, id("N"));
        grow(&store, mt, &new, "Leaf");
        let tree = to_bytes(&store, &new).unwrap();
        store.add_child(mt, &second, &new, Some(0)).unwrap();
        store.move_child(mt, &second, 0, 1).unwrap();
        store.remove_child(mt, &second, &new).unwrap();
        assert_eq!(
            take(&sent),
            [
                message(ADDED, &[b"\x01\x01", b"\x00", &tree]),
                message(MOVED, &[b"\x01\x01", b"\x00\x01"]),
                message(CHILD_REMOVED, &[b"\x01\x01", b"\x01"]),
            ]
        );
    });
}

#[test]
fn b2_long_paths_and_names_use_multi_byte_counts() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let children: Vec<_> = (0..201).map(|_| grow(&store, mt, &root, "A")).collect();
        let (_sync, sent) = record(&store, mt, &root);
        let name = "n".repeat(130);
        store
            .set_property(mt, &children[200], id(&name), true)
            .unwrap();
        store
            .remove_property(mt, &children[200], id(&name))
            .unwrap();
        let path = b"\x01\xC8\x01";
        assert_eq!(
            take(&sent),
            [
                message(SET, &[path, b"\x01\x82\x01", name.as_bytes(), b"\x00\x03"]),
                message(REMOVED, &[path, b"\x82\x01", name.as_bytes()]),
            ]
        );
    });
}

#[test]
fn b1_changes_outside_the_subtree_send_nothing() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let host = store.create(mt, id("Host"));
        let root = store.create(mt, id("R"));
        let kid = grow(&store, mt, &root, "Kid");
        let (_sync, sent) = record(&store, mt, &root);
        store.add_child(mt, &host, &root, None).unwrap();
        let sibling = grow(&store, mt, &host, "Sibling");
        store.set_property(mt, &host, id("x"), 1).unwrap();
        store.set_property(mt, &sibling, id("x"), 1).unwrap();
        store.move_child(mt, &host, 0, 1).unwrap();
        store.remove_child(mt, &host, &root).unwrap();
        // No-op calls log nothing, so they send nothing.
        store.remove_property(mt, &kid, id("x")).unwrap();
        store.move_child(mt, &root, 0, 0).unwrap();
        assert!(take(&sent).is_empty());

        // A node is followed only while it is under the root.
        store.remove_child(mt, &root, &kid).unwrap();
        store.set_property(mt, &kid, id("x"), 1).unwrap();
        assert_eq!(take(&sent), [message(CHILD_REMOVED, &[b"\x00\x00"])]);
        store.add_child(mt, &root, &kid, None).unwrap();
        store.set_property(mt, &kid, id("x"), 2).unwrap();
        assert_eq!(take(&sent)[1], set_int(b"\x01\x00", "x", 2));
    });
}

#[test]
fn b1_calls_that_log_many_changes_send_one_message_each() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        for name in ["A", "B", "C"] {
            grow(&store, mt, &root, name);
            store.set_property(mt, &root, id(name), 1).unwrap();
        }
        let (_sync, sent) = record(&store, mt, &root);
        store.remove_all_children(mt, &root).unwrap();
        let removed = |index| message(CHILD_REMOVED, &[&[0, index]]);
        assert_eq!(take(&sent), [removed(2), removed(1), removed(0)]);
        store.remove_all_properties(mt, &root).unwrap();
        assert_eq!(take(&sent).len(), 3);
    });
}

#[test]
fn b1_undo_and_redo_are_sent() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let mut undo = UndoManager::new();
        let (_sync, sent) = record(&store, mt, &root);
        store
            .set_property_with_undo(mt, &mut undo, &root, id("x"), 1)
            .unwrap();
        undo.undo(mt).unwrap();
        undo.redo(mt).unwrap();
        let set = set_int(b"\x00", "x", 1);
        let removed = message(REMOVED, &[b"\x00", b"\x01x"]);
        assert_eq!(take(&sent), [set.clone(), removed, set]);
    });
}

/// Listeners that change the tree again before a message is sent must not change what that
/// message says.
#[test]
fn b1_messages_describe_the_tree_at_their_own_change() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let first = grow(&store, mt, &root, "First");
        let (_sync, sent) = record(&store, mt, &root);
        let (r, f) = (root.clone(), first.clone());
        // On `go`: move the changed node, then take it out of the tree and change it there.
        let _listener = store
            .subscribe(mt, &root, move |store, mt, change| {
                if matches!(change, Change::PropertyChanged { id, .. } if id.as_str() == "go") {
                    let new = store.create(mt, id("New"));
                    store.add_child(mt, &r, &new, Some(0)).unwrap();
                    store.set_property(mt, &new, id("late"), 1).unwrap();
                    store.set_property(mt, &f, id("moved"), 1).unwrap();
                    store.remove_child(mt, &r, &f).unwrap();
                    store.set_property(mt, &f, id("gone"), 1).unwrap();
                }
            })
            .unwrap();
        store.set_property(mt, &first, id("go"), 1).unwrap();
        let empty = store.create(mt, id("New"));
        let tree = to_bytes(&store, &empty).unwrap();
        assert_eq!(
            take(&sent),
            [
                set_int(b"\x01\x00", "go", 1),
                message(ADDED, &[b"\x00\x00", &tree]), // without `late`
                set_int(b"\x01\x00", "late", 1),
                set_int(b"\x01\x01", "moved", 1), // sent although `first` has left the tree
                message(CHILD_REMOVED, &[b"\x00\x01"]),
            ]
        );
    });
}

#[test]
fn b1_the_sink_runs_during_delivery_after_the_listeners() {
    ManualLoop::new().with_token(|mt| {
        let store = Rc::new(Store::new());
        let root = store.create(mt, id("R"));
        let order: Rc<RefCell<Vec<String>>> = Rc::default();
        let (o, s, r) = (Rc::clone(&order), Rc::clone(&store), root.clone());
        let _sync = Synchroniser::new(&store, mt, root.clone(), move |mt, _| {
            o.borrow_mut().push("sink".into());
            // The sink's own change is delivered, and sent, after this message.
            s.set_property(mt, &r, id("b"), 1).unwrap();
        })
        .unwrap();
        let o = Rc::clone(&order);
        let _listener = store
            .subscribe(mt, &root, move |_, _, change| {
                if let Change::PropertyChanged { id, .. } = change {
                    o.borrow_mut().push(id.as_str().into());
                }
            })
            .unwrap();
        store.set_property(mt, &root, id("a"), 1).unwrap();
        assert_eq!(*order.borrow(), ["a", "sink", "b", "sink"]);
        assert_eq!(store.log_len(), 0);
    });
}

#[test]
fn b1_dropping_the_synchroniser_unsubscribes() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let (sync, sent) = record(&store, mt, &root);
        let (_other, still) = record(&store, mt, &root);
        drop(sync);
        store.set_property(mt, &root, id("x"), 1).unwrap();
        assert!(sent.borrow().is_empty());
        assert_eq!(Rc::strong_count(&sent), 1, "the sink is dropped");
        assert_eq!(still.borrow().len(), 1);
    });
}

#[test]
fn b1_a_synchroniser_keeps_its_root_and_frees_what_its_sink_owns() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let held = store.create(mt, id("Held"));
        let sink = move |_: &MessageThread<'_>, _: &[u8]| {
            let _ = &held;
        };
        let sync = Synchroniser::new(&store, mt, store.create(mt, id("R")), sink).unwrap();
        assert_eq!(store.live_nodes(), 2);
        assert_eq!(store.node_type(sync.root()).unwrap(), id("R"));
        drop(sync);
        assert_eq!(store.live_nodes(), 0);
    });
}

#[test]
fn b1_a_sink_may_drop_its_own_synchroniser() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        grow(&store, mt, &root, "A");
        grow(&store, mt, &root, "B");
        let slot: Rc<RefCell<Option<Synchroniser>>> = Rc::default();
        let calls = Rc::new(Cell::new(0));
        let (s, c) = (Rc::clone(&slot), Rc::clone(&calls));
        let sink = move |_: &MessageThread<'_>, _: &[u8]| {
            c.set(c.get() + 1);
            let own = s.borrow_mut().take();
            drop(own);
        };
        let sync = Synchroniser::new(&store, mt, root.clone(), sink).unwrap();
        *slot.borrow_mut() = Some(sync);
        store.remove_all_children(mt, &root).unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(Rc::strong_count(&calls), 1);
    });
}

#[test]
fn b1_a_root_of_another_store_is_an_error() {
    ManualLoop::new().with_token(|mt| {
        let root = Store::new().create(mt, id("R"));
        let error = Synchroniser::new(&Store::new(), mt, root, |_, _| {}).unwrap_err();
        assert_eq!(error.kind(), StateErrorKind::ForeignNode);
    });
}

/// A full sync made while changes are being delivered already holds them, so their own
/// messages must not follow it.
#[test]
fn b1_a_full_sync_from_a_listener_replaces_pending_messages() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        grow(&store, mt, &root, "A");
        grow(&store, mt, &root, "B");
        let (sync, sent) = record(&store, mt, &root);
        let done = Cell::new(false);
        let _listener = store
            .subscribe(mt, &root, move |_, mt, _| {
                if !done.replace(true) {
                    sync.send_full_sync(mt).unwrap();
                }
            })
            .unwrap();
        store.remove_all_children(mt, &root).unwrap();
        store.set_property(mt, &root, id("x"), 1).unwrap();
        let empty = store.create(mt, id("R"));
        let tree = to_bytes(&store, &empty).unwrap();
        let expected = [message(FULL, &[&tree]), set_int(b"\x00", "x", 1)];
        assert_eq!(take(&sent), expected);
    });
}

#[test]
fn b1_a_full_sync_from_the_sink_follows_the_current_message() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let slot: Rc<RefCell<Option<Synchroniser>>> = Rc::default();
        let kinds: Rc<RefCell<Vec<u8>>> = Rc::default();
        let (s, k) = (Rc::clone(&slot), Rc::clone(&kinds));
        let sync = Synchroniser::new(&store, mt, root.clone(), move |mt, m| {
            k.borrow_mut().push(m[6]);
            if m[6] == SET {
                s.borrow().as_ref().unwrap().send_full_sync(mt).unwrap();
                k.borrow_mut().push(0); // the sink's end
            }
        })
        .unwrap();
        *slot.borrow_mut() = Some(sync);
        store.set_property(mt, &root, id("x"), 1).unwrap();
        assert_eq!(*kinds.borrow(), [SET, 0, FULL]);
        slot.borrow_mut().take();
    });
}

#[test]
fn b1_a_panicking_listener_loses_no_message() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let (_sync, sent) = record(&store, mt, &root);
        let bomb = store
            .subscribe(mt, &root, |_, _, _| panic!("listener"))
            .unwrap();
        let set = |n| store.set_property(mt, &root, id("x"), n).unwrap();
        assert!(catch_unwind(AssertUnwindSafe(|| set(1))).is_err());
        drop(bomb);
        set(2);
        let expected = [set_int(b"\x00", "x", 1), set_int(b"\x00", "x", 2)];
        assert_eq!(take(&sent), expected);
    });
}

#[test]
fn b2_a_value_that_cannot_be_encoded_stops_messages_until_a_full_sync() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let bad = store.create(mt, id("Bad"));
        store
            .set_property(mt, &bad, id("deep"), too_deep())
            .unwrap();
        let (sync, sent) = record(&store, mt, &root);
        store.add_child(mt, &root, &bad, None).unwrap(); // the change itself succeeds
        store.set_property(mt, &bad, id("x"), 1).unwrap(); // names a node the copy lacks
        assert_eq!(sync.error().unwrap().kind(), StateErrorKind::ValueTooDeep);
        let error = sync.send_full_sync(mt).unwrap_err();
        assert_eq!(error.kind(), StateErrorKind::ValueTooDeep);
        assert!(take(&sent).is_empty());

        store.remove_property(mt, &bad, id("deep")).unwrap();
        sync.send_full_sync(mt).unwrap();
        assert!(sync.error().is_none());
        store.set_property(mt, &bad, id("x"), 2).unwrap();
        let kinds: Vec<u8> = take(&sent).iter().map(|m| m[6]).collect();
        assert_eq!(kinds, [FULL, SET]);
    });
}
