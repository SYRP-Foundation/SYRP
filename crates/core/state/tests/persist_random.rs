//! WP-1.2-13 B6: round trips of random trees (ADR 0003 D7).

use std::rc::Rc;

use proptest::prelude::*;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_state::persist::{
    ReadLimits, from_bytes, from_json, from_xml, to_bytes, to_json, to_json_string, to_xml,
};
use syrp_state::{NodeRef, Store};
use syrp_var::{DynamicObject, Var, VarView, XmlDocument, json, xml::TextFormat};

mod common;
use common::{Op, apply, id, op};

/// Scalars that JSON text keeps exactly: no undefined, no non-finite `f64`, and no `i64` that
/// fits an `i32` (it reads back as one).
fn json_scalar() -> BoxedStrategy<Var> {
    prop_oneof![
        Just(Var::void()),
        any::<bool>().prop_map(Var::from),
        any::<i32>().prop_map(Var::from),
        any::<i64>()
            .prop_filter("fits an i32", |n| i32::try_from(*n).is_err())
            .prop_map(Var::from),
        any::<f64>()
            .prop_filter("not finite", |x| x.is_finite())
            .prop_map(Var::from),
        "[ -~é]{0,6}".prop_map(Var::from),
    ]
    .boxed()
}

/// Every scalar, binary included.
fn any_scalar() -> BoxedStrategy<Var> {
    prop_oneof![
        json_scalar(),
        Just(Var::undefined()),
        any::<i64>().prop_map(Var::from),
        any::<u64>().prop_map(|bits| Var::from(f64::from_bits(bits))),
        any::<String>().prop_map(Var::from),
        proptest::collection::vec(any::<u8>(), 0..6).prop_map(Var::from_bytes),
    ]
    .boxed()
}

/// `leaf` values, and arrays and objects of them.
fn nested(leaf: BoxedStrategy<Var>) -> BoxedStrategy<Var> {
    leaf.prop_recursive(3, 12, 4, |inner| {
        let items = proptest::collection::vec(inner, 0..4);
        (items, any::<bool>()).prop_map(|(items, as_object)| {
            if !as_object {
                return Var::from(items);
            }
            let object = Rc::new(DynamicObject::new());
            for (i, item) in items.into_iter().enumerate() {
                object.set_property(id(&format!("k{}", 9 - i)), item);
            }
            Var::from(object)
        })
    })
    .boxed()
}

/// Strict equality: the same variant and bits, with objects compared by content and order
/// (`Var`'s own `==` compares objects by identity).
fn same_value(a: &Var, b: &Var) -> bool {
    match (a.as_view(), b.as_view()) {
        (VarView::Double(a), VarView::Double(b)) => a.to_bits() == b.to_bits(),
        (VarView::Array(a), VarView::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b))
        }
        (VarView::Object(a), VarView::Object(b)) => {
            let (a, b) = (a.properties(), b.properties());
            a.len() == b.len()
                && (a.iter().zip(b.iter())).all(|(a, b)| a.0 == b.0 && same_value(a.1, b.1))
        }
        _ => a.eq_same_type(b),
    }
}

/// `is_equivalent` with [`same_value`] per property.
fn same_tree(store: &Store, a: &NodeRef, b: &NodeRef) -> bool {
    let mut stack = vec![(a.clone(), b.clone())];
    while let Some((a, b)) = stack.pop() {
        let props = |n| store.properties(n).unwrap().collect::<Vec<_>>();
        let (pa, pb) = (props(&a), props(&b));
        let children = store.num_children(&a).unwrap();
        if store.node_type(&a).unwrap() != store.node_type(&b).unwrap()
            || pa.len() != pb.len()
            || !(pa.iter().zip(&pb)).all(|(a, b)| a.0 == b.0 && same_value(&a.1, &b.1))
            || children != store.num_children(&b).unwrap()
        {
            return false;
        }
        for i in 0..children {
            let child = |n| store.child(n, i).unwrap().unwrap();
            stack.push((child(&a), child(&b)));
        }
    }
    true
}

/// Builds random trees from `ops` and runs `check` on every node still held, so subtrees of
/// larger trees are covered as well as roots.
fn for_each_tree(ops: Vec<Op>, check: impl Fn(&Store, &MessageThread<'_>, &NodeRef)) {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let (mut held, mut subs) = (Vec::new(), Vec::new());
        for op in ops {
            apply(&store, mt, &mut held, &mut subs, op);
        }
        let nodes = store.live_nodes();
        for node in &held {
            check(&store, mt, node);
        }
        assert_eq!(store.live_nodes(), nodes, "copies are freed");
    });
}

fn ops(value: BoxedStrategy<Var>) -> impl Strategy<Value = Vec<Op>> {
    proptest::collection::vec(op(value), 1..60)
}

proptest! {
    #[test]
    fn b6_binary_round_trips_every_value(ops in ops(nested(any_scalar()))) {
        for_each_tree(ops, |store, mt, node| {
            let bytes = to_bytes(store, node).unwrap();
            let copy = from_bytes(store, mt, &bytes, ReadLimits::new()).unwrap();
            assert!(same_tree(store, node, &copy));
            assert_eq!(to_bytes(store, &copy).unwrap(), bytes);
        });
    }

    #[test]
    fn b6_json_round_trips(ops in ops(nested(json_scalar()))) {
        for_each_tree(ops, |store, mt, node| {
            let copy = from_json(store, mt, &to_json(store, node).unwrap()).unwrap();
            assert!(store.is_equivalent(node, &copy).unwrap());
            assert!(same_tree(store, node, &copy));
            for format in [json::Format::Compact, json::Format::Pretty] {
                let text = to_json_string(store, node, format).unwrap();
                let copy = from_json(store, mt, &json::parse(&text).unwrap()).unwrap();
                assert!(same_tree(store, node, &copy), "{text}");
            }
        });
    }

    #[test]
    fn b6_flat_values_are_equivalent(ops in ops(json_scalar())) {
        for_each_tree(ops, |store, mt, node| {
            let bytes = to_bytes(store, node).unwrap();
            let copy = from_bytes(store, mt, &bytes, ReadLimits::new()).unwrap();
            assert!(store.is_equivalent(node, &copy).unwrap());
            let text = to_json_string(store, node, json::Format::Compact).unwrap();
            let copy = from_json(store, mt, &json::parse(&text).unwrap()).unwrap();
            assert!(store.is_equivalent(node, &copy).unwrap());
        });
    }

    #[test]
    fn b6_xml_round_trips_as_text(ops in ops(json_scalar())) {
        for_each_tree(ops, |store, mt, node| {
            let expected = store.deep_copy(mt, node).unwrap();
            let mut stack = vec![expected.clone()];
            while let Some(n) = stack.pop() {
                for (name, value) in store.properties(&n).unwrap().collect::<Vec<_>>() {
                    store.set_property(mt, &n, name, value.to_text()).unwrap();
                }
                for i in 0..store.num_children(&n).unwrap() {
                    stack.push(store.child(&n, i).unwrap().unwrap());
                }
            }
            let xml = to_xml(store, node).unwrap();
            let copy = from_xml(store, mt, &xml).unwrap();
            assert!(store.is_equivalent(&expected, &copy).unwrap());
            let parsed = XmlDocument::parse(&xml.to_string(&TextFormat::new())).unwrap();
            let copy = from_xml(store, mt, &parsed).unwrap();
            assert!(store.is_equivalent(&expected, &copy).unwrap());
        });
    }
}
