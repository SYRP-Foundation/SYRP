//! WP-1.2-08 B3 and B4: JUCE's XML form of a `ValueTree`, against what JUCE 9.0.4 wrote, and
//! round trips of random trees through both forms.

use proptest::prelude::*;
use syrp_loop_api::{ManualLoop, MessageThread};
use syrp_state::juce_compat::{from_xml, read_binary, to_xml, to_xml_string, write_binary};
use syrp_state::persist::ReadLimits;
use syrp_state::{NodeRef, StateErrorKind, Store};
use syrp_var::{Identifier, Var, VarView, XmlDocument};

mod common;
mod juce;
use common::{apply, id, op};
use juce::{build, field, is_recorded, steps, text, with_names, write_trees};

const EDGE_CASES: &str = include_str!("../../../../parity/scenarios/state/formats/edge_cases.json");
const LINE_WRAPPING: &str =
    include_str!("../../../../parity/scenarios/state/formats/line_wrapping.json");
/// What JUCE 9.0.4 wrote as XML for the trees of those two files, recorded like
/// `juce_trees.json`.
const FIXTURES: &str = include_str!("fixtures/juce_xml.json");

/// Every tree with a record of its XML, from all the scenario files.
fn xml_trees() -> Vec<(String, Var, Var)> {
    let mut more = steps(EDGE_CASES);
    more.extend(steps(LINE_WRAPPING));
    // What undoing does is pinned in the binary tests.
    more.retain(|s| text(&field(s, "op")) == "write_tree" && !field(s, "undo_last").as_bool());
    let mut all = write_trees();
    all.extend(with_names(more, FIXTURES));
    all
}

fn with_store(test: impl FnOnce(&Store, &MessageThread<'_>)) {
    ManualLoop::new().with_token(|mt| test(&Store::new(), mt));
}

fn read(store: &Store, mt: &MessageThread<'_>, text: &str) -> Result<NodeRef, StateErrorKind> {
    let xml = XmlDocument::parse(text).unwrap();
    from_xml(store, mt, &xml).map_err(|e| e.kind())
}

/// The trees whose XML Syrp refuses to write, because it would not be read back.
fn refused(name: &str) -> Option<StateErrorKind> {
    match name {
        "object" | "object_empty" | "object_between" => Some(StateErrorKind::UnsupportedXmlValue),
        "type_with_space" | "name_with_space" | "name_with_digit_first" => {
            Some(StateErrorKind::InvalidXmlName)
        }
        _ => None,
    }
}

#[test]
fn b3_written_text_is_what_juce_wrote() {
    for (name, step, written) in xml_trees() {
        with_store(|store, mt| {
            let Some(root) = build(store, mt, &step, false) else {
                assert_eq!(name, "invalid");
                return;
            };
            let ours = to_xml_string(store, &root).map_err(|e| e.kind());
            if let Some(kind) = refused(&name) {
                assert_eq!(ours, Err(kind), "{name}");
                return;
            }
            let ours = ours.unwrap_or_else(|e| panic!("{name}: {e:?}"));
            let recorded = text(&field(&written, "xml"));
            let plain = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
            assert!(
                is_recorded(ours.as_bytes(), &recorded, plain),
                "{name}:\n{ours}\n{recorded}"
            );
            // B4: read and written again, it is still JUCE's text.
            let again = read(store, mt, &ours).unwrap();
            assert_eq!(to_xml_string(store, &again).unwrap(), ours, "{name}");
        });
    }
}

/// The steps named `xml_...` in `read_trees.json` and `edge_cases.json`: JUCE 9.0.4 read these
/// trees from the same text, shown here as Syrp writes them again.
#[test]
fn b3_other_xml_reads_as_juce_reads_it() {
    let cases = [
        ("<T a='1' b=\"two\"/>", "<T a=\"1\" b=\"two\"/>"),
        ("<!DOCTYPE T><T z=\"1\" a=\"\"/>", "<T z=\"1\" a=\"\"/>"),
        ("<!-- c --><T><!-- d --><A/></T>", "<T>\r\n  <A/>\r\n</T>"),
        ("<T>hello<A/>world</T>", "<T>\r\n  <A/>\r\n</T>"),
        ("<T a=\"1\">hello</T>", "<T a=\"1\"/>"),
        ("<T><![CDATA[x]]><A/></T>", "<T>\r\n  <A/>\r\n</T>"),
        (
            "<T a=\"&lt;&amp;&gt;&quot;&apos;&#10;&#233;&#x20ac;\"/>",
            "<T a=\"&lt;&amp;&gt;&quot;'&#10;&#233;&#8364;\"/>",
        ),
        (
            "<a_b-c.d:e x_y-z.0:1=\"1\"/>",
            "<a_b-c.d:e x_y-z.0:1=\"1\"/>",
        ),
        ("<T base64:p=\"\"/>", "<T base64:p=\"\"/>"),
        ("<T base64:p=\"VrC\"/>", "<T base64:p=\"VrC\"/>"),
        ("<T BASE64:p=\"2.VrC\"/>", "<T BASE64:p=\"2.VrC\"/>"),
    ];
    with_store(|store, mt| {
        for (given, expected) in cases {
            let root = read(store, mt, given).unwrap();
            let written = to_xml_string(store, &root).unwrap();
            let (_, written) = written.split_once("\r\n\r\n").unwrap();
            assert_eq!(written.trim_end(), expected, "{given}");
        }
        let root = read(store, mt, "<T base64:p=\"2.VrC\"/>").unwrap();
        let block = store.property(&root, id("p")).unwrap();
        assert_eq!(block, Some(Var::from_bytes([0x16, 0x3b])));
    });
}

/// JUCE makes something of each of these, or runs out of memory (the `xml_base64_` steps of
/// `edge_cases.json`).
#[test]
fn b3_damaged_memory_blocks_are_coded_errors() {
    with_store(|store, mt| {
        for attributes in [
            "base64:p=\"2.\"",
            "base64:p=\"1.VrC\"",
            "base64:p=\"5.VrC\"",
            "base64:p=\"2.V!C\"",
            "base64:p=\" 2.VrC \"",
            "base64:p=\"-1.VrC\"",
            "base64:p=\"+2.VrC\"",
            "base64:p=\"02.VrC\"",
            "base64:p=\"999999999.VrC\"",
            "base64:p=\"18446744073709551615.VrCA\"",
            "base64:p=\"18446744073709551615.\"",
            "base64:p=\"9223372036854775808.VrCA\"",
            "base64:p=\"4294967295.VrCA\"",
            "base64:p=\"99999999999999999999999.VrC\"",
            "base64:p=\"1.q+\"",
            "base64:=\"2.VrC\"",
            "base64:p=\"2.VrC\" p=\"x\"",
        ] {
            let error = read(store, mt, &format!("<T {attributes}/>")).unwrap_err();
            assert_eq!(error, StateErrorKind::InvalidJuceXml, "{attributes}");
        }
        assert_eq!(store.live_nodes(), 0);
    });
}

/// The variants that survive the binary form unchanged and compare equal to themselves.
fn value() -> impl Strategy<Value = Var> {
    let leaf = prop_oneof![
        Just(Var::void()),
        any::<bool>().prop_map(Var::from),
        any::<i32>().prop_map(Var::from),
        any::<i64>().prop_map(Var::from),
        any::<f64>()
            .prop_filter("equal to itself", |x| !x.is_nan())
            .prop_map(Var::from),
        "[^\0]{0,8}".prop_map(Var::from),
        prop::collection::vec(any::<u8>(), 0..40).prop_map(Var::from_bytes),
    ];
    leaf.prop_recursive(2, 6, 3, |inner| {
        prop::collection::vec(inner, 0..3).prop_map(Var::from)
    })
}

/// Checks that `back`, read from XML, is `node` with every value but the memory blocks as text.
fn assert_text_of(store: &Store, node: &NodeRef, back: &NodeRef) {
    let mut pairs = vec![(node.clone(), back.clone())];
    while let Some((node, back)) = pairs.pop() {
        assert_eq!(store.node_type(&node), store.node_type(&back));
        let names: Vec<Identifier> = (0..4).map(|p| id(&format!("p{p}"))).collect();
        for name in names {
            let was = store.property(&node, name).unwrap();
            let is = store.property(&back, name).unwrap();
            assert_eq!(was.is_some(), is.is_some());
            let (Some(was), Some(is)) = (was, is) else {
                continue;
            };
            match was.as_view() {
                VarView::Binary(_) | VarView::Str(_) => assert!(was.eq_same_type(&is)),
                VarView::Double(x) => {
                    let text = is.as_str().unwrap();
                    // 16 digits are one short of what every double needs.
                    let error = (text.parse::<f64>().unwrap() - x).abs();
                    assert!(x.is_infinite() || error <= x.abs() * 1e-15, "{x:e} {text}");
                }
                VarView::Array(_) => assert_eq!(is.as_str(), Some("[Array]")),
                _ => assert_eq!(is.as_str(), Some(&*was.to_text())),
            }
        }
        let count = store.num_children(&node).unwrap();
        assert_eq!(store.num_children(&back).unwrap(), count);
        for i in 0..count {
            let child = |n: &NodeRef| store.child(n, i).unwrap().unwrap();
            pairs.push((child(&node), child(&back)));
        }
    }
}

proptest! {
    #[test]
    fn b4_random_trees_survive_both_forms(ops in prop::collection::vec(op(value()), 1..60)) {
        with_store(|store, mt| {
            let (mut held, mut subs) = (Vec::new(), Vec::new());
            for op in ops {
                apply(store, mt, &mut held, &mut subs, op);
            }
            for node in &held {
                let bytes = write_binary(store, node).unwrap();
                let back = read_binary(store, mt, &bytes, ReadLimits::new()).unwrap();
                assert!(store.is_equivalent(node, &back).unwrap());
                assert_eq!(write_binary(store, &back).unwrap(), bytes);

                let text = to_xml_string(store, node).unwrap();
                let back = read(store, mt, &text).unwrap();
                assert_text_of(store, node, &back);
                assert_eq!(to_xml_string(store, &back).unwrap(), text);
            }
        });
    }

    #[test]
    fn b3_any_block_length_is_read_or_refused(
        len in prop_oneof![0..8u64, any::<u64>(), (0..4u64).prop_map(|n| u64::MAX - n)],
        digits in "[.A-Za-z0-9+]{0,8}",
    ) {
        with_store(|store, mt| {
            let text = format!("<T base64:p=\"{len}.{digits}\"/>");
            match read(store, mt, &text) {
                Ok(root) => {
                    let block = store.property(&root, id("p")).unwrap().unwrap();
                    assert_eq!(block.as_bytes().unwrap().len() as u64, len);
                    let written = to_xml(store, &root).unwrap();
                    let written = written.string_attribute("base64:p").unwrap();
                    assert_eq!(written, format!("{len}.{digits}"));
                }
                Err(kind) => assert_eq!(kind, StateErrorKind::InvalidJuceXml),
            }
        });
    }

    #[test]
    fn b3_flipped_and_cut_text_never_panics(
        at in any::<prop::sample::Index>(),
        with in prop::sample::select(b"<>&;=\"'/. \0\xffaZ09".to_vec()),
        cut in any::<prop::sample::Index>(),
    ) {
        with_store(|store, mt| {
            let root = store.create(mt, id("T"));
            let child = store.create(mt, id("Child"));
            store.add_child(mt, &root, &child, None).unwrap();
            store.set_property(mt, &child, id("text"), "a<b\n\u{e9}").unwrap();
            store.set_property(mt, &child, id("block"), Var::from_bytes([7; 10])).unwrap();
            let whole = to_xml_string(store, &root).unwrap().into_bytes();
            let mut flipped = whole.clone();
            flipped[at.index(whole.len())] = with;
            for bytes in [&flipped[..], &whole[..cut.index(whole.len())]] {
                let Ok(xml) = XmlDocument::parse_bytes(bytes) else {
                    continue;
                };
                // What is read can be written again and read as the same tree.
                if let Ok(read) = from_xml(store, mt, &xml) {
                    let again = from_xml(store, mt, &to_xml(store, &read).unwrap()).unwrap();
                    assert!(store.is_equivalent(&read, &again).unwrap());
                }
            }
        });
    }
}

#[test]
fn b3_juce_xml_with_a_digit_first_name_is_read() {
    // The text JUCE 9.0.4 wrote for the scenario step `name_with_digit_first`.
    let written = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\r\n<T 1a=\"1\"/>\r\n";
    assert!(XmlDocument::parse(written).is_err());
    let xml = XmlDocument::new(written)
        .allow_juce_names(true)
        .document_element()
        .unwrap();
    with_store(|store, mt| {
        let root = from_xml(store, mt, &xml).unwrap();
        let value = store.property(&root, Identifier::new("1a")).unwrap();
        assert_eq!(value, Some(Var::from("1")));
    });
}
