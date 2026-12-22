//! The random-operation generator shared by the invariant and persistence proptests.

use proptest::prelude::*;
use syrp_loop_api::MessageThread;
use syrp_state::{NodeKey, NodeRef, Store, Subscription};
use syrp_var::{Identifier, Var};

pub fn id(name: &str) -> Identifier {
    Identifier::new(name)
}

#[derive(Debug, Clone)]
pub enum Op {
    Create(u8),
    Set(usize, u8, Var),
    Remove(usize, u8),
    Add(usize, usize, Option<usize>),
    RemoveChild(usize, usize),
    Move(usize, usize, usize),
    TakeChild(usize, usize),
    DropHandle(usize),
    Subscribe(usize),
    Unsubscribe(usize),
}

/// Random store operations that set properties to values from `value`.
pub fn op(value: impl Strategy<Value = Var> + 'static) -> impl Strategy<Value = Op> {
    let i = || 0..8usize;
    prop_oneof![
        (0..3u8).prop_map(Op::Create),
        (i(), 0..4u8, value).prop_map(|(h, p, v)| Op::Set(h, p, v)),
        (i(), 0..4u8).prop_map(|(h, p)| Op::Remove(h, p)),
        (i(), i(), proptest::option::of(0..4usize)).prop_map(|(p, c, at)| Op::Add(p, c, at)),
        (i(), 0..4usize).prop_map(|(h, at)| Op::RemoveChild(h, at)),
        (i(), 0..4usize, 0..5usize).prop_map(|(h, f, t)| Op::Move(h, f, t)),
        (i(), 0..4usize).prop_map(|(h, at)| Op::TakeChild(h, at)),
        i().prop_map(Op::DropHandle),
        i().prop_map(Op::Subscribe),
        i().prop_map(Op::Unsubscribe),
    ]
}

/// Applies one op; indices past the end of `held` or `subs` wrap, and errors are allowed.
pub fn apply(
    store: &Store,
    mt: &MessageThread<'_>,
    held: &mut Vec<NodeRef>,
    subs: &mut Vec<(NodeKey, Subscription)>,
    op: Op,
) {
    let pick = |held: &[NodeRef], h: usize| held.get(h % held.len().max(1)).cloned();
    let prop = |p: u8| id(&format!("p{p}"));
    match op {
        Op::Create(t) => held.push(store.create(mt, id(&format!("T{t}")))),
        Op::Set(h, p, v) => drop(pick(held, h).map(|n| store.set_property(mt, &n, prop(p), v))),
        Op::Remove(h, p) => drop(pick(held, h).map(|n| store.remove_property(mt, &n, prop(p)))),
        Op::Add(p, c, at) => {
            if let (Some(p), Some(c)) = (pick(held, p), pick(held, c)) {
                let _ = store.add_child(mt, &p, &c, at);
            }
        }
        Op::RemoveChild(h, at) | Op::TakeChild(h, at) => {
            let Some(n) = pick(held, h) else { return };
            let Some(c) = store.child(&n, at).unwrap() else {
                return;
            };
            if matches!(op, Op::RemoveChild(..)) {
                store.remove_child(mt, &n, &c).unwrap();
            } else {
                held.push(c);
            }
        }
        Op::Move(h, from, to) => drop(pick(held, h).map(|n| store.move_child(mt, &n, from, to))),
        Op::DropHandle(h) if !held.is_empty() => drop(held.swap_remove(h % held.len())),
        Op::Subscribe(h) => {
            if let Some(n) = pick(held, h) {
                subs.push((n.key(), store.subscribe(mt, &n, |_, _, _| {}).unwrap()));
            }
        }
        Op::Unsubscribe(s) if !subs.is_empty() => drop(subs.swap_remove(s % subs.len())),
        Op::DropHandle(_) | Op::Unsubscribe(_) => {}
    }
}
