//! WP-1.2-08 B1 and B2: JUCE's binary `ValueTree` layout, against what JUCE 9.0.4 wrote.

use std::rc::Rc;

use proptest::prelude::*;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_state::juce_compat::{read_binary, read_binary_gzip, write_binary, write_binary_gzip};
use syrp_state::persist::{ReadLimits, from_bytes, to_bytes};
use syrp_state::{NodeRef, StateErrorKind, Store, UndoManager};
use syrp_var::{DynamicObject, Identifier, Var, VarView};

mod juce;
use juce::{build, field, is_recorded, text, unhex, write_trees};

const LIMITS: ReadLimits = ReadLimits::new();

fn with_store(test: impl FnOnce(&Store, &MessageThread<'_>)) {
    ManualLoop::new().with_token(|mt| test(&Store::new(), mt));
}

fn id(name: &str) -> Identifier {
    Identifier::new(name)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn read_error(bytes: &[u8], limits: ReadLimits) -> StateErrorKind {
    let mut kind = None;
    with_store(|store, mt| {
        kind = Some(read_binary(store, mt, bytes, limits).unwrap_err().kind());
        assert_eq!(store.live_nodes(), 0);
    });
    kind.unwrap()
}

#[test]
fn b1_every_kind_of_value_is_in_the_scenarios() {
    let all: String = write_trees()
        .iter()
        .map(|(_, step, _)| {
            syrp_var::json::to_string(step, syrp_var::json::Format::Compact).unwrap()
        })
        .collect();
    for kind in [
        "void",
        "undefined",
        "int",
        "int64",
        "bool",
        "double",
        "string",
        "binary",
        "array",
        "object",
    ] {
        assert!(all.contains(&format!("{{\"{kind}\":")), "{kind}");
    }
}

#[test]
fn b2_written_bytes_are_what_juce_wrote() {
    for (name, step, written) in write_trees() {
        with_store(|store, mt| {
            let Some(root) = build(store, mt, &step, false) else {
                assert_eq!(name, "invalid");
                return;
            };
            let bytes = write_binary(store, &root).unwrap();
            let recorded = text(&field(&written, "binary"));
            assert!(is_recorded(&bytes, &recorded, hex), "{name}");
        });
    }
}

#[test]
fn b2_every_fixture_reads_as_the_tree_it_was_written_from() {
    for (name, step, _) in write_trees() {
        with_store(|store, mt| {
            let Some(root) = build(store, mt, &step, false) else {
                return;
            };
            // The test above shows that these are JUCE's bytes.
            let bytes = write_binary(store, &root).unwrap();
            let read = read_binary(store, mt, &bytes, LIMITS).unwrap();
            let expected = build(store, mt, &step, true).unwrap();
            if name != "doubles_special" {
                // That one holds a NaN, which equals nothing.
                assert!(store.is_equivalent(&read, &expected).unwrap(), "{name}");
            }
            assert_eq!(write_binary(store, &read).unwrap(), bytes, "{name}");
        });
    }
}

#[test]
fn b2_compressed_fixtures_read_and_unpack_to_the_plain_form() {
    for (name, _, written) in write_trees() {
        let gzip = text(&field(&written, "gzip"));
        if gzip.starts_with("sha256:") {
            continue;
        }
        with_store(|store, mt| {
            let read = read_binary_gzip(store, mt, &unhex(&gzip), LIMITS);
            if name == "invalid" {
                assert_eq!(read.unwrap_err().kind(), StateErrorKind::NoJuceTree);
                return;
            }
            let read = read.unwrap();
            let recorded = text(&field(&written, "binary"));
            let plain = write_binary(store, &read).unwrap();
            assert!(is_recorded(&plain, &recorded, hex), "{name}");
            let packed = write_binary_gzip(store, &read).unwrap();
            assert_eq!(packed[0], 0x78, "a zlib container");
            let again = read_binary_gzip(store, mt, &packed, LIMITS).unwrap();
            assert_eq!(write_binary(store, &again).unwrap(), plain, "{name}");
        });
    }
}

#[test]
fn b2_gzip_reader_limits_what_it_unpacks_and_rejects_damage() {
    with_store(|store, mt| {
        let root = store.create(mt, id("T"));
        store
            .set_property(mt, &root, id("p"), "x".repeat(100_000))
            .unwrap();
        let packed = write_binary_gzip(store, &root).unwrap();
        assert!(packed.len() < 1_000);
        let kind = |bytes: &[u8], limits| {
            let read = read_binary_gzip(store, mt, bytes, limits);
            read.unwrap_err().kind()
        };
        let small = LIMITS.with_max_bytes(1_000);
        assert_eq!(kind(&packed, small), StateErrorKind::ReadLimitExceeded);
        let half = &packed[..packed.len() / 2];
        assert_eq!(kind(half, LIMITS), StateErrorKind::InvalidBinary);
        let plain = write_binary(store, &root).unwrap();
        assert_eq!(kind(&plain, LIMITS), StateErrorKind::InvalidBinary);
    });
}

/// Names in the order the JUCE layout has them.
fn order(store: &Store, node: &NodeRef) -> String {
    let bytes = write_binary(store, node).unwrap();
    let letters = bytes[1..].iter().filter(|b| b.is_ascii_lowercase());
    letters.map(|b| char::from(*b)).collect()
}

#[test]
fn b2_properties_keep_the_order_they_were_added_in() {
    with_store(|store, mt| {
        let root = store.create(mt, id("T"));
        for name in ["m", "z", "a", "q"] {
            store.set_property(mt, &root, id(name), 1).unwrap();
        }
        assert_eq!(order(store, &root), "mzaq");
        let copy = store.deep_copy(mt, &root).unwrap();
        store.set_property(mt, &root, id("m"), "2").unwrap();
        store.remove_property(mt, &root, id("z")).unwrap();
        store.set_property(mt, &root, id("z"), 1).unwrap();
        assert_eq!(order(store, &root), "maqz");
        assert_eq!(order(store, &copy), "mzaq");
        store.remove_all_properties(mt, &root).unwrap();
        store.set_property(mt, &root, id("q"), 1).unwrap();
        store.set_property(mt, &root, id("a"), 1).unwrap();
        assert_eq!(order(store, &root), "qa");
    });
}

#[test]
fn b2_the_order_of_adding_changes_nothing_else() {
    with_store(|store, mt| {
        let (one, two) = (store.create(mt, id("T")), store.create(mt, id("T")));
        for (node, names) in [(&one, ["m", "z", "a"]), (&two, ["a", "m", "z"])] {
            for name in names {
                store.set_property(mt, node, id(name), 1).unwrap();
            }
        }
        assert!(store.is_equivalent(&one, &two).unwrap());
        let native = to_bytes(store, &one).unwrap();
        assert_eq!(native, to_bytes(store, &two).unwrap());
        let read = from_bytes(store, mt, &native, LIMITS).unwrap();
        assert_eq!(
            order(store, &read),
            "amz",
            "native files are sorted by name"
        );
    });
}

/// JUCE 9.0.4 does the same in the `undo_removal` step of `edge_cases.json`.
#[test]
fn b2_an_undone_removal_comes_back_last() {
    with_store(|store, mt| {
        let mut undo = UndoManager::new();
        let root = store.create(mt, id("T"));
        for name in ["m", "z", "a"] {
            store.set_property(mt, &root, id(name), 1).unwrap();
        }
        store
            .remove_property_with_undo(mt, &mut undo, &root, id("m"))
            .unwrap();
        undo.undo(mt).unwrap();
        assert_eq!(order(store, &root), "zam");
    });
}

#[test]
fn b2_bytes_after_the_tree_are_ignored() {
    with_store(|store, mt| {
        let bytes = b"T\0\0\0\x00\xff\x01";
        let read = read_binary(store, mt, bytes, LIMITS).unwrap();
        assert_eq!(write_binary(store, &read).unwrap(), bytes[..4]);
    });
}

#[test]
fn b2_damaged_bytes_are_coded_errors() {
    use StateErrorKind::{InvalidBinary, NoJuceTree};
    assert_eq!(read_error(&[0; 3], LIMITS), NoJuceTree);
    let cases: [(&str, &[u8]); 20] = [
        ("empty", b""),
        ("no end of type", b"T"),
        ("empty type with a child", b"\0\0\x01\x01T\0\0\0"),
        ("child without a type", b"T\0\0\x01\x01\0\0\0\0"),
        ("type not UTF-8", b"\xff\0\0\0"),
        ("no children count", b"T\0\0"),
        ("padded count", b"T\0\0\x02\x01\0C\0\0\0"),
        ("count in five bytes", b"T\0\0\x05\x01\0\0\0\0C\0\0\0"),
        ("negative count", b"T\0\0\x04\0\0\0\x80C\0\0\0"),
        ("huge count", b"T\0\x04\xff\xff\xff\x7fp\0\0\0"),
        ("empty name", b"T\0\x01\x01\0\0\0\0"),
        ("name twice", b"T\0\x01\x02p\0\0p\0\0\0"),
        ("unknown kind", b"T\0\x01\x01p\0\x01\x01\x0a\0"),
        ("kind zero", b"T\0\x01\x01p\0\x01\x01\0\0"),
        ("long int", b"T\0\x01\x01p\0\x01\x06\x01\0\0\0\0\0\0"),
        ("short int", b"T\0\x01\x01p\0\x01\x03\x01\0\0\0\0\0"),
        ("string without an end", b"T\0\x01\x01p\0\x01\x02\x05a\0"),
        ("zero inside a string", b"T\0\x01\x01p\0\x01\x04\x05a\0\0\0"),
        ("long array", b"T\0\x01\x01p\0\x01\x04\x07\0\0\0\0"),
        (
            "huge array",
            b"T\0\x01\x01p\0\x01\x06\x07\x04\xff\xff\xff\x7f\0",
        ),
    ];
    for (name, bytes) in cases {
        assert_eq!(read_error(bytes, LIMITS), InvalidBinary, "{name}");
    }
}

#[test]
fn b2_limits_are_enforced() {
    use StateErrorKind::{ReadLimitExceeded, ValueTooDeep};
    let tree = b"T\0\x01\x01p\0\x01\x05\x07\x01\x02\0\0\x01\x01C\0\0\0";
    with_store(|store, mt| {
        let exact = LIMITS
            .with_max_nodes(2)
            .with_max_depth(2)
            .with_max_values(3)
            .with_max_bytes(tree.len());
        read_binary(store, mt, tree, exact).unwrap();
        for limits in [
            exact.with_max_nodes(1),
            exact.with_max_nodes(0),
            exact.with_max_depth(1),
            exact.with_max_values(2),
            exact.with_max_bytes(tree.len() - 1),
        ] {
            assert_eq!(read_error(tree, limits), ReadLimitExceeded);
        }
        let mut value = Var::from(Vec::new());
        for _ in 1..100 {
            value = Var::from(vec![value]);
        }
        let root = store.create(mt, id("T"));
        store
            .set_property(mt, &root, id("p"), value.clone())
            .unwrap();
        let deepest = write_binary(store, &root).unwrap();
        read_binary(store, mt, &deepest, LIMITS).unwrap();
        store.set_property(mt, &root, id("p"), vec![value]).unwrap();
        let error = write_binary(store, &root).unwrap_err();
        assert_eq!(error.kind(), ValueTooDeep);
    });
    // The same tree with one array more, written by hand.
    let mut value = vec![1, 2, 7, 0];
    for _ in 0..100 {
        let len = value.len() + 3;
        let count: &[u8] = match len {
            0..256 => &[1, len as u8],
            _ => &[2, len as u8, (len >> 8) as u8],
        };
        value = [count, &[7, 1, 1], &value].concat();
    }
    let bytes = [b"T\0\x01\x01p\0", &value[..], b"\0"].concat();
    assert_eq!(read_error(&bytes, LIMITS), ValueTooDeep);
}

#[test]
fn b2_names_and_text_the_layout_cannot_hold_are_errors() {
    with_store(|store, mt| {
        let fails = |ty: &str, name: &str, value: Var| {
            let node = store.create(mt, id(ty));
            store.set_property(mt, &node, id(name), value).unwrap();
            write_binary(store, &node).unwrap_err().kind()
        };
        let cases = [
            ("", "p", Var::from(1)),
            ("T\0", "p", Var::from(1)),
            ("T", "", Var::from(1)),
            ("T", "p\0", Var::from(1)),
            ("T", "p", Var::from("a\0")),
            ("T", "p", Var::from(vec![Var::from("\0")])),
        ];
        for (ty, name, value) in cases {
            assert_eq!(fails(ty, name, value), StateErrorKind::UnsupportedJuceValue);
        }
    });
}

/// Any value the layout holds, and objects, which it writes as void.
fn any_value() -> impl Strategy<Value = Var> {
    let leaf = prop_oneof![
        Just(Var::void()),
        Just(Var::undefined()),
        any::<bool>().prop_map(Var::from),
        any::<i32>().prop_map(Var::from),
        any::<i64>().prop_map(Var::from),
        any::<u64>().prop_map(|bits| Var::from(f64::from_bits(bits))),
        "[^\0]{0,8}".prop_map(Var::from),
        prop::collection::vec(any::<u8>(), 0..300).prop_map(Var::from_bytes),
        Just(Var::from(Rc::new(DynamicObject::new()))),
    ];
    leaf.prop_recursive(3, 12, 4, |inner| {
        prop::collection::vec(inner, 0..4).prop_map(Var::from)
    })
}

fn has_object(value: &Var) -> bool {
    match value.as_view() {
        VarView::Array(items) => items.iter().any(has_object),
        VarView::Object(_) => true,
        _ => false,
    }
}

/// The same variant and bits all the way down.
fn same(a: &Var, b: &Var) -> bool {
    match (a.as_view(), b.as_view()) {
        (VarView::Double(a), VarView::Double(b)) => a.to_bits() == b.to_bits(),
        (VarView::Array(a), VarView::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        _ => a.eq_same_type(b),
    }
}

proptest! {
    #[test]
    fn b2_random_values_round_trip(values in prop::collection::vec(any_value(), 0..5)) {
        with_store(|store, mt| {
            let root = store.create(mt, id("Root"));
            let child = store.create(mt, id("Child"));
            store.add_child(mt, &root, &child, None).unwrap();
            for (i, value) in values.iter().enumerate() {
                store.set_property(mt, &child, id(&format!("p{}", 9 - i)), value.clone()).unwrap();
            }
            let bytes = write_binary(store, &root).unwrap();
            let read = read_binary(store, mt, &bytes, LIMITS).unwrap();
            assert_eq!(write_binary(store, &read).unwrap(), bytes);
            let read = store.child(&read, 0).unwrap().unwrap();
            for (i, value) in values.iter().enumerate() {
                let back = store.property(&read, id(&format!("p{}", 9 - i))).unwrap().unwrap();
                assert!(has_object(value) || same(value, &back));
            }
        });
    }

    #[test]
    fn b2_flipped_and_cut_bytes_never_panic(
        at in any::<prop::sample::Index>(),
        flip in 1u8..,
        cut in any::<prop::sample::Index>(),
        pick in any::<prop::sample::Index>(),
    ) {
        let fixtures: Vec<_> = write_trees()
            .iter()
            .map(|(_, _, written)| text(&field(written, "binary")))
            .filter(|hex| !hex.starts_with("sha256:"))
            .collect();
        let whole = unhex(pick.get(&fixtures));
        let mut flipped = whole.clone();
        flipped[at.index(whole.len())] ^= flip;
        with_store(|store, mt| {
            // What is accepted is a tree in JUCE's layout, perhaps followed by leftover bytes.
            if let Ok(read) = read_binary(store, mt, &flipped, LIMITS) {
                assert!(flipped.starts_with(&write_binary(store, &read).unwrap()));
            }
            assert!(read_binary(store, mt, &whole[..cut.index(whole.len())], LIMITS).is_err());
        });
    }
}
