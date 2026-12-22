//! WP-1.2-13 B3–B5: the binary format, its limits, its stream forms and determinism.

use std::io::{self, Read, Write};
use std::rc::Rc;

use proptest::prelude::*;
use syrp_io::{InputStream, IoError, IoErrorKind, MemoryInputStream, MemoryOutputStream};
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_state::persist::{
    MAX_VALUE_DEPTH, ReadLimits, from_bytes, read_from, to_bytes, to_json_string, to_xml, write_to,
};
use syrp_state::{Diagnostic, NodeRef, StateErrorKind, Store, StreamError, UndoManager};
use syrp_var::{DynamicObject, Identifier, Var, json};

const LIMITS: ReadLimits = ReadLimits::new();

fn id(name: &str) -> Identifier {
    Identifier::new(name)
}

/// A valid header followed by `payload`.
fn framed(payload: &[u8]) -> Vec<u8> {
    let mut out = b"SyrpTree\x01\x00".to_vec();
    out.extend((payload.len() as u64).to_le_bytes());
    out.extend(payload);
    out
}

/// A one-node encoding (`N` with property `p`) around an encoded value.
fn with_value(value: &[u8]) -> Vec<u8> {
    framed(&[b"\x02\x01N\x01p\x00\x01\x01", value, b"\x00"].concat())
}

fn read_kind(bytes: &[u8], limits: ReadLimits) -> StateErrorKind {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let error = from_bytes(&store, mt, bytes, limits).unwrap_err();
        assert_eq!(store.live_nodes(), 0);
        error.kind()
    })
}

fn chain(store: &Store, mt: &MessageThread<'_>, depth: usize) -> NodeRef {
    let name = id("N");
    let mut root = store.create(mt, name);
    for _ in 1..depth {
        let parent = store.create(mt, name);
        store.add_child(mt, &parent, &root, None).unwrap();
        root = parent;
    }
    root
}

fn nested_arrays(depth: usize) -> Var {
    (0..depth).fold(Var::from(1), |inner, _| Var::from(vec![inner]))
}

/// A tree that uses every value variant, containers inside containers and shared names.
fn sample(store: &Store, mt: &MessageThread<'_>) -> NodeRef {
    let object = Rc::new(DynamicObject::new());
    object.set_property(id("zeta"), Var::from(vec![Var::undefined(), Var::from(1)]));
    object.set_property(id("alpha"), Var::from_bytes([7]));
    object.set_property(id("empty"), Var::new_object());
    let [root, a, b, leaf] = ["Root", "Kid", "Kid", "zeta"].map(|t| store.create(mt, id(t)));
    for (parent, child) in [(&root, &a), (&root, &b), (&a, &leaf)] {
        store.add_child(mt, parent, child, None).unwrap();
    }
    for (name, value) in [
        ("void", Var::void()),
        ("undefined", Var::undefined()),
        ("yes", Var::from(true)),
        ("no", Var::from(false)),
        ("int", Var::from(i32::MIN)),
        ("int64", Var::from(5i64)),
        ("double", Var::from(2.0)),
        ("text", Var::from("größe\0")),
        ("bytes", Var::from_bytes([0, 255])),
        (
            "array",
            Var::from(vec![Var::from(Vec::new()), Var::from(3)]),
        ),
        ("object", Var::from(object)),
    ] {
        store.set_property(mt, &root, id(name), value).unwrap();
    }
    store.set_property(mt, &leaf, id("int"), -1).unwrap();
    root
}

#[test]
fn b3_layout_is_pinned() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let [root, kid] = ["R", "K"].map(|t| store.create(mt, id(t)));
        store.add_child(mt, &root, &kid, None).unwrap();
        store.set_property(mt, &root, id("b"), 258).unwrap();
        store.set_property(mt, &root, id("a"), "hi").unwrap();
        store.set_property(mt, &kid, id("a"), true).unwrap();
        let payload = [
            &b"\x04\x01R\x01a\x01b\x01K"[..], // names in order of first use
            b"\x00\x02\x01\x07\x02hi\x02\x04\x02\x01\x00\x00\x01", // R, a, b, one child
            b"\x03\x01\x01\x03\x00",          // K, a, no children
        ]
        .concat();
        assert_eq!(to_bytes(&store, &root).unwrap(), framed(&payload));
    });
}

#[test]
fn b3_every_variant_survives_exactly() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = sample(&store, mt);
        let nan = f64::from_bits(0x7FF8_0000_0000_1234);
        store.set_property(mt, &root, id("nan"), nan).unwrap();
        store.set_property(mt, &root, id("zero"), -0.0).unwrap();
        let bytes = to_bytes(&store, &root).unwrap();
        let mut cursor = store.cursor();
        let copy = from_bytes(&store, mt, &bytes, LIMITS).unwrap();
        assert!(cursor.next().is_none(), "reading logs nothing");
        assert_eq!(store.parent(&copy).unwrap(), None);
        let get = |name| store.property(&copy, id(name)).unwrap().unwrap();
        assert!(get("void").is_void() && get("undefined").is_undefined());
        for name in [
            "yes", "no", "int", "int64", "double", "text", "bytes", "array",
        ] {
            let original = store.property(&root, id(name)).unwrap().unwrap();
            assert!(get(name).eq_same_type(&original), "{name}");
        }
        assert_eq!(get("nan").as_f64().to_bits(), nan.to_bits());
        assert_eq!(get("zero").as_f64().to_bits(), (-0.0f64).to_bits());
        let object = get("object");
        let props = object.as_object().unwrap().properties();
        let names: Vec<_> = props.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            ["zeta", "alpha", "empty"],
            "objects keep their order"
        );
        assert!(props.get(id("zeta")).unwrap().as_array().unwrap()[0].is_undefined());
        assert_eq!(props.get(id("alpha")).unwrap().as_bytes(), Some(&[7][..]));
        assert_eq!(to_bytes(&store, &copy).unwrap(), bytes);
    });
}

#[test]
fn b3_shared_objects_become_separate() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        let object = Var::new_object();
        store
            .set_property(mt, &root, id("p"), Var::from(vec![object.clone(), object]))
            .unwrap();
        let bytes = to_bytes(&store, &root).unwrap();
        let copy = from_bytes(&store, mt, &bytes, LIMITS).unwrap();
        let value = store.property(&copy, id("p")).unwrap().unwrap();
        let [a, b] = value.as_array().unwrap() else {
            panic!("two items")
        };
        assert!(!Rc::ptr_eq(a.as_object().unwrap(), b.as_object().unwrap()));
    });
}

#[test]
fn b3_value_nesting_is_limited_both_ways() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("R"));
        store
            .set_property(mt, &root, id("p"), nested_arrays(MAX_VALUE_DEPTH))
            .unwrap();
        let bytes = to_bytes(&store, &root).unwrap();
        let copy = from_bytes(&store, mt, &bytes, LIMITS).unwrap();
        assert!(store.is_equivalent(&root, &copy).unwrap());

        store
            .set_property(mt, &root, id("p"), nested_arrays(MAX_VALUE_DEPTH + 1))
            .unwrap();
        let looped = Var::new_object();
        let object = looped.as_object().unwrap();
        object.set_property(id("me"), looped.clone());
        for value in [None, Some(looped.clone())] {
            if let Some(value) = value {
                store.set_property(mt, &root, id("p"), value).unwrap();
            }
            let error = to_bytes(&store, &root).unwrap_err();
            assert_eq!(error.kind(), StateErrorKind::ValueTooDeep);
        }
        object.remove_property(id("me"));
        let foreign = to_bytes(&Store::new(), &root).unwrap_err();
        assert_eq!(foreign.kind(), StateErrorKind::ForeignNode);
    });
    let too_deep = [&[8, 1].repeat(MAX_VALUE_DEPTH + 1)[..], &[0]].concat();
    assert_eq!(
        read_kind(&with_value(&too_deep), LIMITS),
        StateErrorKind::InvalidBinary
    );
}

#[test]
fn b3_corrupt_input_is_a_coded_error() {
    let leaf = b"\x01\x01N\x00\x00\x00";
    ManualLoop::new().with_token(|mt| {
        for good in [
            framed(leaf),
            with_value(b"\x03"),
            with_value(b"\x09\x01\x00\x00"),
        ] {
            from_bytes(&Store::new(), mt, &good, LIMITS).unwrap();
        }
    });
    let mut version = framed(leaf);
    version[8] = 2;
    assert_eq!(
        read_kind(&version, LIMITS),
        StateErrorKind::UnsupportedBinaryVersion
    );
    let mut magic = framed(leaf);
    magic[0] = b's';
    let mut long = framed(leaf);
    long.push(0);
    let huge = b"\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\x01";
    let overflow = b"\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\x02";
    for bad in [
        Vec::new(),
        magic,
        long,
        framed(b""),
        framed(b"\x00\x00\x00\x00"),           // a type with no names
        framed(b"\x01\x01N\x00\x00\x00\x00"),  // bytes after the tree
        framed(b"\x81\x00\x01N\x00\x00\x00"),  // overlong count
        framed(b"\x01\x01\xFF\x00\x00\x00"),   // name is not UTF-8
        framed(b"\x02\x01N\x01N\x00\x00\x00"), // repeated name
        framed(b"\x02\x01N\x01M\x00\x00\x00"), // unused name
        framed(b"\x02\x01N\x01M\x01\x00\x00"), // names out of first-use order
        framed(b"\x01\x01N\x00\x00\x01"),      // missing child
        framed(b"\x03\x01N\x01b\x01a\x00\x02\x01\x00\x02\x00\x00"), // unsorted properties
        framed(b"\x02\x01N\x01a\x00\x02\x01\x00\x01\x00\x00"), // repeated property
        with_value(b"\x0B"),                   // unknown tag
        with_value(b"\x04\x00\x00"),           // short integer
        with_value(b"\x07\x01\xFF"),           // string is not UTF-8
        with_value(b"\x09\x02\x00\x00\x00\x00"), // repeated object property
        with_value(&[b"\x08", &huge[..]].concat()),
        with_value(&[b"\x09", &huge[..]].concat()),
        with_value(&[b"\x0A", &huge[..]].concat()),
        with_value(&[b"\x0A", &overflow[..]].concat()),
    ] {
        assert_eq!(
            read_kind(&bad, LIMITS),
            StateErrorKind::InvalidBinary,
            "{bad:?}"
        );
    }
}

#[test]
fn b3_read_limits_are_exact() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = sample(&store, mt);
        let bytes = to_bytes(&store, &root).unwrap();
        // 4 nodes on 3 levels; 12 node properties, 2 + 3 container items and 2 nested ones.
        let exact = ReadLimits::new()
            .with_max_nodes(4)
            .with_max_depth(3)
            .with_max_values(19)
            .with_max_bytes(bytes.len());
        from_bytes(&store, mt, &bytes, exact).unwrap();
        for tight in [
            exact.with_max_nodes(3),
            exact.with_max_nodes(0),
            exact.with_max_depth(2),
            exact.with_max_depth(0),
            exact.with_max_values(18),
            exact.with_max_bytes(bytes.len() - 1),
        ] {
            assert_eq!(
                read_kind(&bytes, tight),
                StateErrorKind::ReadLimitExceeded,
                "{tight:?}"
            );
        }
        let mut forged = bytes;
        forged[10..18].fill(0xFF);
        assert_eq!(
            read_kind(&forged, LIMITS),
            StateErrorKind::ReadLimitExceeded
        );
    });
}

proptest! {
    #[test]
    fn b3_damaged_encodings_never_panic(
        flips in proptest::collection::vec((any::<prop::sample::Index>(), 1u8..), 0..4),
        cut in proptest::option::of(any::<prop::sample::Index>()),
        fix_length in any::<bool>(),
    ) {
        ManualLoop::new().with_token(|mt| {
            let store = Store::new();
            let root = sample(&store, mt);
            let original = to_bytes(&store, &root).unwrap();
            let mut bytes = original.clone();
            for (at, mask) in &flips {
                bytes[at.index(original.len())] ^= mask;
            }
            if let Some(cut) = &cut {
                bytes.truncate(cut.index(original.len()));
            }
            if fix_length && bytes.len() >= 18 {
                // Get past the frame check so the damage reaches the tree reader.
                let payload = bytes.len() as u64 - 18;
                bytes[10..18].copy_from_slice(&payload.to_le_bytes());
            }
            let before = store.live_nodes();
            match from_bytes(&store, mt, &bytes, LIMITS) {
                // Whatever is accepted is exactly what the writer would have written.
                Ok(copy) => assert_eq!(to_bytes(&store, &copy).unwrap(), bytes),
                Err(error) => {
                    assert!(error.code().as_str().starts_with("SYRP-STATE-"));
                    assert_ne!(bytes, original);
                }
            }
            assert_eq!(store.live_nodes(), before);
        });
    }
}

/// A stream that yields `data` in small pieces and then fails.
struct Failing(MemoryInputStream<'static>);

impl Read for Failing {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(3);
        match self.0.read(&mut buf[..n])? {
            0 => Err(io::Error::other("unplugged")),
            n => Ok(n),
        }
    }
}

impl InputStream for Failing {
    fn total_length(&mut self) -> Option<u64> {
        None
    }
    fn position(&self) -> u64 {
        self.0.position()
    }
    fn set_position(&mut self, position: u64) -> Result<(), IoError> {
        self.0.set_position(position)
    }
}

#[test]
fn b4_streams_hold_several_trees() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let (first, second) = (sample(&store, mt), store.create(mt, id("Second")));
        let mut out = MemoryOutputStream::new();
        out.write_all(b"lead").unwrap();
        write_to(&store, &first, &mut out).unwrap();
        write_to(&store, &second, &mut out).unwrap();
        out.write_all(b"tail").unwrap();
        let mut input = MemoryInputStream::new(out.data());
        input.set_position(4).unwrap();
        let mut cursor = store.cursor();
        for original in [&first, &second] {
            let copy = read_from(&store, mt, &mut input, LIMITS).unwrap();
            let bytes = to_bytes(&store, &copy).unwrap();
            assert_eq!(bytes, to_bytes(&store, original).unwrap());
            assert_eq!(store.parent(&copy).unwrap(), None);
        }
        assert!(cursor.next().is_none(), "reading logs nothing");
        assert_eq!(input.read_entire_stream_as_string().unwrap(), "tail");
    });
}

#[test]
fn b4_attaching_the_result_can_be_undone() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = store.create(mt, id("Root"));
        let mut undo = UndoManager::new();
        let bytes = to_bytes(&store, &sample(&store, mt)).unwrap();
        let mut input = MemoryInputStream::new(&bytes);
        let copy = read_from(&store, mt, &mut input, LIMITS).unwrap();
        assert!(!undo.can_undo());
        store
            .add_child_with_undo(mt, &mut undo, &root, &copy, None)
            .unwrap();
        assert!(undo.undo(mt).unwrap());
        assert_eq!(store.num_children(&root).unwrap(), 0);
        assert_eq!(to_bytes(&store, &copy).unwrap(), bytes);
    });
}

#[test]
fn b4_stream_and_state_errors_stay_apart() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = sample(&store, mt);
        let bytes = to_bytes(&store, &root).unwrap();
        let nodes = store.live_nodes();
        for cut in [0, 5, 18, bytes.len() - 1] {
            let mut short = MemoryInputStream::new(&bytes[..cut]);
            let error = read_from(&store, mt, &mut short, LIMITS).unwrap_err();
            assert_eq!(error.code().as_str(), "SYRP-STATE-0013", "cut at {cut}");
            let mut failing = Failing(MemoryInputStream::from_vec(bytes[..cut].to_vec()));
            let error = read_from(&store, mt, &mut failing, LIMITS).unwrap_err();
            assert_eq!(error.code().as_str(), "SYRP-IO-0003", "cut at {cut}");
            assert!(error.to_string().contains("unplugged"), "{error}");
        }
        let mut whole = Failing(MemoryInputStream::from_vec(bytes.clone()));
        drop(read_from(&store, mt, &mut whole, LIMITS).unwrap());
        let mut input = MemoryInputStream::new(&bytes);
        let tight = LIMITS.with_max_bytes(bytes.len() - 1);
        let error = read_from(&store, mt, &mut input, tight).unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-STATE-0015");
        assert_eq!(input.position(), 18, "the payload was never read");
        assert_eq!(store.live_nodes(), nodes);

        let mut small = [0; 4];
        let mut full = MemoryOutputStream::over_slice(&mut small);
        match write_to(&store, &root, &mut full).unwrap_err() {
            StreamError::Io(error) => assert_eq!(error.kind(), IoErrorKind::BufferFull),
            other => panic!("{other}"),
        }
        let mut out = MemoryOutputStream::new();
        let error = write_to(&Store::new(), &root, &mut out).unwrap_err();
        assert_eq!(error.code().as_str(), "SYRP-STATE-0003");
        assert!(out.is_empty());
    });
}

#[test]
fn b5_deep_binary_round_trip() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        let root = chain(&store, mt, 100_000);
        let bytes = to_bytes(&store, &root).unwrap();
        let copy = from_bytes(&store, mt, &bytes, LIMITS).unwrap();
        assert!(store.is_equivalent(&root, &copy).unwrap());
        drop((copy, root));
        assert_eq!(store.live_nodes(), 0);
    });
}

#[test]
fn b5_output_does_not_depend_on_interning_order() {
    ManualLoop::new().with_token(|mt| {
        let store = Store::new();
        // Names can be interned only once per process, so build the same tree under two
        // same-length prefixes, one interned backwards, and compare with the prefix undone.
        let write = |prefix: &str, order: [&str; 4]| {
            let name = |n: &str| id(&format!("{prefix}{n}"));
            for n in order {
                let _ = name(n);
            }
            let node = store.create(mt, name("d"));
            for n in ["b", "c", "a"] {
                store.set_property(mt, &node, name(n), n).unwrap();
            }
            let first = store.properties(&node).unwrap().next().unwrap().0;
            let first = first.as_str()[prefix.len()..].to_owned();
            let bytes = to_bytes(&store, &node).unwrap();
            let binary: String = bytes.iter().map(|b| char::from(*b)).collect();
            let xml = to_xml(&store, &node).unwrap();
            let xml = xml.to_string(&syrp_var::xml::TextFormat::new());
            let json = to_json_string(&store, &node, json::Format::Compact).unwrap();
            (
                first,
                [binary, xml, json].map(|text| text.replace(prefix, "same_")),
            )
        };
        let (first, up) = write("b5up_", ["a", "b", "c", "d"]);
        let (last, down) = write("b5dn_", ["d", "c", "b", "a"]);
        assert_eq!(
            (&*first, &*last),
            ("a", "c"),
            "the store's own order does differ"
        );
        assert_eq!(up, down);
    });
}
