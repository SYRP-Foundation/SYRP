//! Builds the trees of `parity/scenarios/state/formats/` and compares with what JUCE wrote.
//!
//! `tests/fixtures/juce_trees.json` holds the output of JUCE 9.0.4 for each step of
//! `write_trees.json`, recorded by the juce-oracle harness (Linux x64, SYRP commit aecf4701).
//! Outputs over 700 bytes are kept as their SHA-256. Never edit it to make a test pass.

use std::rc::Rc;

use syrp_loop_api::MessageThread;
use syrp_state::{NodeRef, Store};
use syrp_var::{DynamicObject, Identifier, Var, json};

const WRITE_TREES: &str =
    include_str!("../../../../../parity/scenarios/state/formats/write_trees.json");
const FIXTURES: &str = include_str!("../fixtures/juce_trees.json");

pub fn field(value: &Var, name: &str) -> Var {
    value
        .as_object()
        .unwrap()
        .get_property(Identifier::new(name))
}

pub fn items(value: &Var) -> Vec<Var> {
    value.as_array().map(<[Var]>::to_vec).unwrap_or_default()
}

pub fn text(value: &Var) -> String {
    value.as_str().unwrap().to_owned()
}

pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// A value in the notation of `scenario.schema.json`. With `lossy`, objects become void, which
/// is all JUCE's binary layout keeps of them.
pub fn value(notation: &Var, lossy: bool) -> Var {
    let (kind, data) = {
        let props = notation.as_object().unwrap().properties();
        let (name, data) = props.iter().next().unwrap();
        (name.as_str(), data.clone())
    };
    let fill = || (items(&data)[0].as_i64() as usize, text(&items(&data)[1]));
    match kind {
        "void" => Var::void(),
        "undefined" => Var::undefined(),
        "int" => Var::from(data.as_i32()),
        "int64" => Var::from(text(&data).parse::<i64>().unwrap()),
        "bool" => data,
        "double" => Var::from(f64::from_bits(
            u64::from_str_radix(&text(&data), 16).unwrap(),
        )),
        "string" => data,
        "binary" => Var::from_bytes(unhex(&text(&data))),
        "array" => Var::from(
            items(&data)
                .iter()
                .map(|v| value(v, lossy))
                .collect::<Vec<_>>(),
        ),
        "object" if lossy => Var::void(),
        "object" => {
            let object = Rc::new(DynamicObject::new());
            for pair in items(&data) {
                let pair = items(&pair);
                object.set_property(Identifier::new(&text(&pair[0])), value(&pair[1], lossy));
            }
            Var::from(object)
        }
        "string_fill" => {
            let (len, unit) = fill();
            Var::from(unit.chars().cycle().take(len).collect::<String>())
        }
        "binary_fill" => {
            let (len, unit) = fill();
            Var::from_bytes(
                unhex(&unit)
                    .into_iter()
                    .cycle()
                    .take(len)
                    .collect::<Vec<_>>(),
            )
        }
        _ => panic!("unknown notation {kind}"),
    }
}

/// Builds the tree of a `write_tree` step, or `None` for JUCE's invalid tree.
pub fn build(store: &Store, mt: &MessageThread<'_>, step: &Var, lossy: bool) -> Option<NodeRef> {
    let mut nodes: Vec<NodeRef> = Vec::new();
    for row in items(&field(step, "nodes")) {
        let node = store.create(mt, Identifier::new(&text(&field(&row, "type"))));
        for set in items(&field(&row, "sets")) {
            let set = items(&set);
            let name = Identifier::new(&text(&set[0]));
            match set.get(1) {
                Some(v) => store
                    .set_property(mt, &node, name, value(v, lossy))
                    .unwrap(),
                None => drop(store.remove_property(mt, &node, name).unwrap()),
            }
        }
        if let Some(parent) = Some(field(&row, "parent")).filter(Var::is_i32) {
            let parent = &nodes[parent.as_i32() as usize];
            store.add_child(mt, parent, &node, None).unwrap();
        }
        nodes.push(node);
    }
    nodes.into_iter().next()
}

pub fn steps(scenario: &str) -> Vec<Var> {
    items(&field(&json::parse(scenario).unwrap(), "steps"))
}

/// Pairs steps with their records in a fixture.
pub fn with_names(steps: Vec<Var>, written: &str) -> Vec<(String, Var, Var)> {
    let written = items(&json::parse(written).unwrap());
    assert_eq!(steps.len(), written.len());
    let steps = steps.into_iter().zip(written);
    steps
        .map(|(step, written)| {
            let name = text(&field(&step, "name"));
            assert_eq!(name, text(&field(&written, "name")));
            (name, step, written)
        })
        .collect()
}

/// Every step of `write_trees.json` with the record of what JUCE wrote for it.
pub fn write_trees() -> Vec<(String, Var, Var)> {
    with_names(steps(WRITE_TREES), FIXTURES)
}

/// Whether `ours` is what JUCE wrote; `encode` gives the form a short output is recorded in.
pub fn is_recorded(ours: &[u8], recorded: &str, encode: impl Fn(&[u8]) -> String) -> bool {
    match recorded.strip_prefix("sha256:") {
        Some(hash) => syrp_crypto::Sha256::from_bytes(ours).to_hex_string() == hash,
        None => encode(ours) == recorded,
    }
}
