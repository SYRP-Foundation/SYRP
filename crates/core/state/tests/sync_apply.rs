//! WP-1.2-07 B3–B4: applying messages to a copy, bad messages, undo and two-way links.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use proptest::prelude::*;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_state::persist::to_bytes;
use syrp_state::sync::{Synchroniser, apply_change};
use syrp_state::{Change, Diagnostic, NodeRef, StateErrorKind, Store, UndoManager};
use syrp_var::{Identifier, Var};

type Sent = Rc<RefCell<Vec<Vec<u8>>>>;

fn id(name: &str) -> Identifier {
    Identifier::new(name)
}

fn grow(store: &Store, mt: &MessageThread<'_>, parent: &NodeRef, name: &str) -> NodeRef {
    let child = store.create(mt, id(name));
    store.add_child(mt, parent, &child, None).unwrap();
    child
}

/// `R(x: 1)` with children `A(name: "a")`, which has a child `Leaf`, and `B`.
fn sample(store: &Store, mt: &MessageThread<'_>) -> NodeRef {
    let root = store.create(mt, id("R"));
    let a = grow(store, mt, &root, "A");
    grow(store, mt, &root, "B");
    grow(store, mt, &a, "Leaf");
    store.set_property(mt, &root, id("x"), 1).unwrap();
    store.set_property(mt, &a, id("name"), "a").unwrap();
    root
}

type Edit<'a> = Box<dyn Fn(&Store, &NodeRef) + 'a>;

/// One change of each kind to a `sample`, in the order of the message kinds from 2 up.
fn edits<'a>(mt: &'a MessageThread<'_>) -> [Edit<'a>; 5] {
    let a = |s: &Store, root: &NodeRef| s.child(root, 0).unwrap().unwrap();
    [
        Box::new(move |s, r| s.set_property(mt, &a(s, r), id("name"), "z").unwrap()),
        Box::new(move |s, r| drop(s.remove_property(mt, &a(s, r), id("name")).unwrap())),
        Box::new(move |s, r| {
            let new = s.create(mt, id("New"));
            s.set_property(mt, &new, id("y"), 2.5).unwrap();
            grow(s, mt, &new, "Under");
            s.add_child(mt, &a(s, r), &new, Some(0)).unwrap();
        }),
        Box::new(move |s, r| s.remove_child(mt, r, &a(s, r)).unwrap()),
        Box::new(move |s, r| s.move_child(mt, r, 0, 1).unwrap()),
    ]
}

/// One message of every kind, each of which applies to a `sample`: a full sync, then `edits`.
fn messages(mt: &MessageThread<'_>) -> Vec<Vec<u8>> {
    let sent = Sent::default();
    // Each change is made to a fresh sample, so that no message depends on another.
    for edit in std::iter::once(None).chain(edits(mt).iter().map(Some)) {
        let store = Store::new();
        let root = sample(&store, mt);
        let out = Rc::clone(&sent);
        let sink = move |_: &MessageThread<'_>, m: &[u8]| out.borrow_mut().push(m.to_vec());
        let sync = Synchroniser::new(&store, mt, root.clone(), sink).unwrap();
        match edit {
            Some(edit) => edit(&store, &root),
            None => sync.send_full_sync(mt).unwrap(),
        }
    }
    let kinds: Vec<u8> = sent.borrow().iter().map(|m| m[6]).collect();
    assert_eq!(kinds, [1, 2, 3, 4, 5, 6]);
    sent.take()
}

/// Applies `message` to a sample, which must stay as it was, and returns the error's kind.
fn rejected(mt: &MessageThread<'_>, message: &[u8]) -> StateErrorKind {
    let store = Store::new();
    let root = sample(&store, mt);
    let (before, nodes) = (to_bytes(&store, &root).unwrap(), store.live_nodes());
    let (mut cursor, mut undo) = (store.cursor(), UndoManager::new());
    let error = apply_change(&store, mt, &root, message, Some(&mut undo)).unwrap_err();
    assert_eq!(to_bytes(&store, &root).unwrap(), before);
    assert_eq!(store.live_nodes(), nodes);
    assert!(cursor.next().is_none() && !undo.can_undo());
    error.kind()
}

#[test]
fn b3_every_kind_applies_and_undoes() {
    ManualLoop::new().with_token(|mt| {
        for (message, edit) in messages(mt)[1..].iter().zip(edits(mt)) {
            let store = Store::new();
            let [root, want] = [(); 2].map(|()| sample(&store, mt));
            let before = to_bytes(&store, &root).unwrap();
            edit(&store, &want);
            let mut undo = UndoManager::new();
            apply_change(&store, mt, &root, message, Some(&mut undo)).unwrap();
            assert!(store.is_equivalent(&root, &want).unwrap());
            assert_eq!(undo.transaction_count(), 1);
            assert!(undo.undo(mt).unwrap());
            assert_eq!(to_bytes(&store, &root).unwrap(), before);
            assert!(undo.redo(mt).unwrap());
            assert!(store.is_equivalent(&root, &want).unwrap());

            // Without an undo manager the result is the same.
            let plain = sample(&store, mt);
            apply_change(&store, mt, &plain, message, None).unwrap();
            assert!(store.is_equivalent(&plain, &want).unwrap());
        }
    });
}

#[test]
fn b3_full_sync_replaces_the_contents_in_place() {
    ManualLoop::new().with_token(|mt| {
        let full = &messages(mt)[0];
        let store = Store::new();
        let want = sample(&store, mt);
        let host = store.create(mt, id("Host"));
        let root = grow(&store, mt, &host, "R");
        store.set_property(mt, &root, id("old"), 1).unwrap();
        store.set_property(mt, &root, id("x"), "other").unwrap();
        let old = grow(&store, mt, &root, "Old");
        let before = to_bytes(&store, &root).unwrap();
        let nodes = store.live_nodes();

        // A listener sees only the finished result, however many changes it hears of.
        let heard = Rc::new(Cell::new(0));
        let (h, r, w) = (Rc::clone(&heard), root.clone(), want.clone());
        let listener = store
            .subscribe(mt, &root, move |store, _, _| {
                assert!(store.is_equivalent(&r, &w).unwrap());
                h.set(h.get() + 1);
            })
            .unwrap();
        let mut undo = UndoManager::new();
        apply_change(&store, mt, &root, full, Some(&mut undo)).unwrap();
        // `old` removed, `x` set, one child removed and two added.
        assert_eq!(heard.get(), 5);
        assert!(store.is_equivalent(&root, &want).unwrap());
        assert_eq!(store.parent(&root).unwrap(), Some(host.clone()));
        assert_eq!(store.parent(&old).unwrap(), None);
        assert_eq!(store.live_nodes(), nodes + 3);
        drop(listener);

        undo.undo(mt).unwrap();
        assert_eq!(to_bytes(&store, &root).unwrap(), before);
        assert_eq!(store.child(&root, 0).unwrap(), Some(old));
        undo.redo(mt).unwrap();
        assert!(store.is_equivalent(&root, &want).unwrap());
        // Once the history is gone, so are the nodes it held.
        store.remove_all_children(mt, &root).unwrap();
        drop(undo);
        assert_eq!(store.live_nodes(), nodes - 1);
    });
}

#[test]
fn b3_unknown_versions_and_kinds_are_errors() {
    ManualLoop::new().with_token(|mt| {
        let unsupported = StateErrorKind::UnsupportedMessage;
        let messages = messages(mt);
        for kind in [0, 7, 255] {
            let mut message = messages[4].clone();
            message[6] = kind;
            assert_eq!(rejected(mt, &message), unsupported);
        }
        for mut message in messages.clone() {
            message[4] = 2;
            assert_eq!(rejected(mt, &message), unsupported);
        }
        // The version of the tree inside a full sync counts too.
        let mut message = messages[0].clone();
        message[7 + 8] = 2;
        assert_eq!(rejected(mt, &message), unsupported);
        assert_eq!(unsupported.code().as_str(), "SYRP-STATE-0020");
    });
}

#[test]
fn b3_corrupt_messages_are_errors() {
    ManualLoop::new().with_token(|mt| {
        let invalid = StateErrorKind::InvalidMessage;
        for message in messages(mt) {
            for end in 0..message.len() {
                assert_eq!(rejected(mt, &message[..end]), invalid, "cut at {end}");
            }
            let longer = [&message[..], &[0]].concat();
            assert_eq!(rejected(mt, &longer), invalid);
            let mut magic = message.clone();
            magic[0] = b's';
            assert_eq!(rejected(mt, &magic), invalid);
        }
        let head = b"SyrM\x01\x00";
        for body in [
            &b"\x06\x00\x01\x01"[..],            // a move to the same place
            b"\x05\x00\x80\x00",                 // an overlong number
            b"\x05\xFF\xFF\xFF\xFF\x0F\x00\x00", // more path steps than bytes
            b"\x03\x00\x01\xFF",                 // a name that is not UTF-8
            b"\x02\x00\x02\x01x\x01y\x00\x00",   // an unused name
            b"\x02\x00\x01\x01x\x00\x0B",        // an unknown value tag
        ] {
            assert_eq!(rejected(mt, &[head, body].concat()), invalid, "{body:?}");
        }
    });
}

#[test]
fn b3_paths_and_indices_that_do_not_exist_are_errors() {
    ManualLoop::new().with_token(|mt| {
        let tree = &messages(mt)[3];
        let at = tree.windows(8).position(|w| w == b"SyrpTree").unwrap();
        let tree = &tree[at..];
        for body in [
            &b"\x02\x01\x02\x01\x01x\x00\x00"[..], // set on child 2 of 2
            b"\x03\x03\x00\x00\x00\x01x",          // remove below a leaf
            &[b"\x04\x00\x03", tree].concat(),     // add past the end
            b"\x05\x00\x02",                       // remove child 2 of 2
            b"\x06\x00\x02\x00",                   // move from
            b"\x06\x00\x00\x02",                   // move to
            b"\x05\x00\xFF\xFF\xFF\xFF\x0F",
        ] {
            let message = [b"SyrM\x01\x00", body].concat();
            assert_eq!(rejected(mt, &message), StateErrorKind::MessagePathNotFound);
        }
        let last = [b"SyrM\x01\x00\x04\x00\x02", tree].concat();
        let store = Store::new();
        let root = sample(&store, mt);
        apply_change(&store, mt, &root, &last, None).unwrap(); // just at the end is fine
        assert_eq!(store.num_children(&root).unwrap(), 3);
    });
}

#[test]
fn b3_wrong_roots_and_managers_are_errors() {
    ManualLoop::new().with_token(|mt| {
        let messages = messages(mt);
        let store = Store::new();
        let kind = |target: &NodeRef, message: &[u8], undo: Option<&mut UndoManager>| {
            let error = apply_change(&store, mt, target, message, undo).unwrap_err();
            (error.kind(), error.code().as_str())
        };
        let other = store.create(mt, id("Other"));
        let expected = (StateErrorKind::RootTypeMismatch, "SYRP-STATE-0022");
        assert_eq!(kind(&other, &messages[0], None), expected);

        let elsewhere = Store::new();
        let foreign = sample(&elsewhere, mt);
        assert_eq!(
            kind(&foreign, &messages[0], None).0,
            StateErrorKind::ForeignNode
        );

        let mut undo = UndoManager::new();
        elsewhere
            .set_property_with_undo(mt, &mut undo, &foreign, id("x"), 9)
            .unwrap();
        let root = sample(&store, mt);
        let before = to_bytes(&store, &root).unwrap();
        for message in &messages {
            let kind = kind(&root, message, Some(&mut undo)).0;
            assert_eq!(kind, StateErrorKind::ForeignUndoManager);
        }
        assert_eq!(to_bytes(&store, &root).unwrap(), before);
    });
}

proptest! {
    /// Damaged messages either apply or fail cleanly.
    #[test]
    fn b3_damaged_messages_never_leave_a_partial_change(
        which in 0..6usize,
        edits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..4),
    ) {
        ManualLoop::new().with_token(|mt| {
            let mut message = messages(mt).swap_remove(which);
            for (at, byte) in edits {
                let at = at.index(message.len());
                message[at] = byte;
            }
            let store = Store::new();
            let root = sample(&store, mt);
            if apply_change(&store, mt, &root, &message, None).is_err() {
                rejected(mt, &message);
            }
            to_bytes(&store, &root).unwrap();
        });
    }
}

/// A store with an empty root, its synchroniser and the number of messages it sent.
struct Side {
    store: Rc<Store>,
    root: NodeRef,
    sent: Rc<Cell<usize>>,
    sync: Synchroniser,
}

/// Two stores, each sending its changes straight to the other.
fn linked(mt: &MessageThread<'_>) -> [Side; 2] {
    let stores = [(); 2].map(|()| Rc::new(Store::new()));
    let roots = [0, 1].map(|i: usize| stores[i].create(mt, id("R")));
    [0, 1].map(|i: usize| {
        let sent = Rc::new(Cell::new(0));
        let count = Rc::clone(&sent);
        let (to, target) = (Rc::clone(&stores[1 - i]), roots[1 - i].clone());
        let sink = move |mt: &MessageThread<'_>, message: &[u8]| {
            count.set(count.get() + 1);
            apply_change(&to, mt, &target, message, None).unwrap();
        };
        let (store, root) = (Rc::clone(&stores[i]), roots[i].clone());
        let sync = Synchroniser::new(&store, mt, root.clone(), sink).unwrap();
        Side {
            store,
            root,
            sent,
            sync,
        }
    })
}

fn in_step(a: &Side, b: &Side) -> bool {
    to_bytes(&a.store, &a.root).unwrap() == to_bytes(&b.store, &b.root).unwrap()
}

#[test]
fn b4_two_linked_stores_do_not_echo() {
    ManualLoop::new().with_token(|mt| {
        let [a, b] = linked(mt);
        let kid = grow(&a.store, mt, &a.root, "Kid");
        a.store.set_property(mt, &kid, id("x"), 1).unwrap();
        assert_eq!((a.sent.get(), b.sent.get()), (2, 0));
        assert!(in_step(&a, &b));

        let kid = b.store.child(&b.root, 0).unwrap().unwrap();
        b.store.set_property(mt, &kid, id("x"), 2).unwrap();
        grow(&b.store, mt, &b.root, "Second");
        b.store.move_child(mt, &b.root, 0, 1).unwrap();
        b.store.remove_all_children(mt, &b.root).unwrap();
        assert_eq!((a.sent.get(), b.sent.get()), (2, 5));
        assert!(in_step(&a, &b));

        // A full sync is several changes on the other side, none of which come back.
        grow(&b.store, mt, &b.root, "Third");
        b.sync.send_full_sync(mt).unwrap();
        assert_eq!((a.sent.get(), b.sent.get()), (2, 7));
        assert!(in_step(&a, &b));
    });
}

#[test]
fn b4_a_message_that_changes_nothing_does_not_silence_the_next_change() {
    ManualLoop::new().with_token(|mt| {
        let [a, b] = linked(mt);
        a.store.set_property(mt, &a.root, id("x"), 1).unwrap();
        let repeat = [
            &b"SyrM\x01\x00\x02\x00\x01\x01x\x00\x04"[..],
            &1i32.to_le_bytes(),
        ]
        .concat();
        apply_change(&b.store, mt, &b.root, &repeat, None).unwrap();
        b.store.set_property(mt, &b.root, id("x"), 2).unwrap();
        assert_eq!((a.sent.get(), b.sent.get()), (1, 1));
        assert!(in_step(&a, &b));
    });
}

/// What a listener does in response to an applied change is a local change, so it is sent.
#[test]
fn b4_listener_changes_on_the_copy_are_sent_back() {
    ManualLoop::new().with_token(|mt| {
        let [a, b] = linked(mt);
        let r = b.root.clone();
        let _listener = b
            .store
            .subscribe(mt, &b.root, move |store, mt, change| {
                if matches!(change, Change::PropertyChanged { id, .. } if id.as_str() == "x") {
                    store.set_property(mt, &r, id("seen"), true).unwrap();
                }
            })
            .unwrap();
        a.store.set_property(mt, &a.root, id("x"), 1).unwrap();
        assert_eq!((a.sent.get(), b.sent.get()), (1, 1));
        let seen = a.store.property(&a.root, id("seen")).unwrap();
        assert_eq!(seen, Some(Var::from(true)));
        assert!(in_step(&a, &b));
    });
}

/// Undoing an applied change is a local change too.
#[test]
fn b4_undo_on_the_copy_is_sent_back() {
    ManualLoop::new().with_token(|mt| {
        let [a, b] = linked(mt);
        let mut undo = UndoManager::new();
        let message = [
            &b"SyrM\x01\x00\x02\x00\x01\x01x\x00\x04"[..],
            &1i32.to_le_bytes(),
        ]
        .concat();
        a.store.set_property(mt, &a.root, id("y"), 1).unwrap();
        apply_change(&b.store, mt, &b.root, &message, Some(&mut undo)).unwrap();
        assert_eq!(b.sent.get(), 0);
        a.store.set_property(mt, &a.root, id("x"), 1).unwrap(); // what the message stood for
        undo.undo(mt).unwrap();
        assert_eq!(b.sent.get(), 1);
        assert!(!a.store.has_property(&a.root, id("x")).unwrap());
        assert!(in_step(&a, &b));
    });
}

/// `Synchroniser::apply_change` silences only the link a change came through.
#[test]
fn b4_a_hub_passes_changes_on_to_its_other_peers() {
    ManualLoop::new().with_token(|mt| {
        let hub = Rc::new(Store::new());
        let centre = hub.create(mt, id("R"));
        let links: [Rc<RefCell<Option<Synchroniser>>>; 2] = Default::default();
        let echoes = Rc::new(Cell::new(0));
        let peers = [0, 1].map(|i: usize| {
            let store = Rc::new(Store::new());
            let root = store.create(mt, id("R"));
            let (to, target, count) = (Rc::clone(&store), root.clone(), Rc::clone(&echoes));
            let down = move |mt: &MessageThread<'_>, message: &[u8]| {
                count.set(count.get() + 1);
                apply_change(&to, mt, &target, message, None).unwrap();
            };
            *links[i].borrow_mut() =
                Some(Synchroniser::new(&hub, mt, centre.clone(), down).unwrap());
            let link = Rc::clone(&links[i]);
            let up = move |mt: &MessageThread<'_>, message: &[u8]| {
                let link = link.borrow();
                link.as_ref()
                    .unwrap()
                    .apply_change(mt, message, None)
                    .unwrap();
            };
            let sync = Synchroniser::new(&store, mt, root.clone(), up).unwrap();
            (store, root, sync)
        });
        for (i, (store, root, _)) in peers.iter().enumerate() {
            store.set_property(mt, root, id("from"), i as i32).unwrap();
            grow(store, mt, root, "Kid");
            assert_eq!(echoes.get(), (i + 1) * 2, "sent to the other peer only");
        }
        let want = to_bytes(&hub, &centre).unwrap();
        for (store, root, _) in &peers {
            assert_eq!(to_bytes(store, root).unwrap(), want);
        }
        assert_eq!(hub.num_children(&centre).unwrap(), 2);
        for link in &links {
            drop(link.take());
        }
    });
}
