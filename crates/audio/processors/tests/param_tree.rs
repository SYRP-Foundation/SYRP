// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-2.3-03 B1: building a `ParamTree`.

use std::collections::BTreeSet;
use std::rc::Rc;

use syrp_audio_api::ProcessConfig;
use syrp_error::Diagnostic;
use syrp_loop_api::ManualLoop;
use syrp_plugin_api::{
    ParamLayout, ParamRange, ParamSpec, Params, PluginError, PrepareCtx, ProcessIo, Processor,
    RtCtx,
};
use syrp_processors::{
    BoolParam, FloatParam, ParamTree, ParamTreeError, ParamTreeGroup, ParamTreeLayout,
    ProcessorRuntime,
};
use syrp_state::Store;
use syrp_var::Var;

struct Plugin(ParamTreeLayout);

impl Processor for Plugin {
    fn register_params(&mut self, params: &mut ParamLayout) -> Result<(), PluginError> {
        self.0.register(params)
    }

    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}
}

fn gain() -> FloatParam {
    let range = ParamRange::new(0.0, 100.0);
    FloatParam::new("gain", "Gain", range).with_default(50.0)
}

/// gain, filter { cutoff, env { attack } }, mute
fn layout() -> ParamTreeLayout {
    let cutoff = FloatParam::new("cutoff", "Cutoff", ParamRange::new(20.0, 20_000.0));
    let attack = ParamSpec::new("attack", "Attack", ParamRange::new(0.0, 8.0).with_step(1.0));
    let env = ParamTreeGroup::new("env", "Envelope").with_param(attack);
    let filter = ParamTreeGroup::new("filter", "Filter")
        .with_param(cutoff.with_unit("Hz"))
        .with_group(env);
    ParamTreeLayout::new()
        .with_param(gain())
        .with_group(filter)
        .with_param(BoolParam::new("mute", "Mute"))
}

/// A runtime and its tree in a store of their own.
struct Rig {
    runtime: ProcessorRuntime<Plugin>,
    store: Rc<Store>,
    tree: ParamTree,
}

fn rig() -> Rig {
    let runtime = ProcessorRuntime::new(Plugin(layout())).unwrap();
    let store = Rc::new(Store::new());
    let tree = ManualLoop::new()
        .with_token(|mt| ParamTree::new(mt, &runtime, &store, "Synth".into(), layout()).unwrap());
    Rig {
        runtime,
        store,
        tree,
    }
}

fn build(theirs: ParamTreeLayout, ours: ParamTreeLayout) -> Result<(), ParamTreeError> {
    let lp = ManualLoop::new();
    let runtime = ProcessorRuntime::new(Plugin(theirs)).unwrap();
    let store = Rc::new(Store::new());
    let built =
        lp.with_token(|mt| ParamTree::new(mt, &runtime, &store, "T".into(), ours).map(drop));
    assert_eq!(store.live_nodes(), 0, "nothing is left behind");
    assert_eq!(store.log_len(), 0);
    built
}

#[test]
fn b1_nodes_follow_the_layout() {
    let rig = rig();
    let json = syrp_state::persist::to_json_string(
        &rig.store,
        &rig.store.upgrade(rig.tree.root()).unwrap(),
        syrp_var::json::Format::Compact,
    );
    let node = |ty: &str, properties: &str, children: &str| {
        format!(r#"{{"type":"{ty}","properties":{{{properties}}},"children":[{children}]}}"#)
    };
    let expected = [
        node("Synth", "", "1,2,3"),
        node("Param", r#""id":"gain","value":50.0"#, ""),
        node("Group", r#""id":"filter""#, "4,5"),
        node("Param", r#""id":"mute","value":0.0"#, ""),
        node("Param", r#""id":"cutoff","value":20.0"#, ""),
        node("Group", r#""id":"env""#, "6"),
        node("Param", r#""id":"attack","value":0.0"#, ""),
    ];
    let compact: String = json.unwrap().split_whitespace().collect();
    assert_eq!(compact, format!("[{}]", expected.join(",")));
}

#[test]
fn b1_lookups_find_parameters_by_id() {
    let rig = rig();
    let ids: Vec<&str> = rig.tree.ids().collect();
    assert_eq!(ids, ["gain", "cutoff", "attack", "mute"]);
    let layout = rig.runtime.param_layout();
    for id in ids {
        assert_eq!(rig.tree.index_of(id), layout.index_of(id));
        let param = rig.tree.param(id).unwrap();
        assert_eq!((param.id(), Some(param.index())), (id, layout.index_of(id)));
    }
    assert!(rig.tree.param("nope").is_none() && rig.tree.index_of("nope").is_none());
    let cutoff = rig.tree.param("cutoff").unwrap();
    assert_eq!(
        (cutoff.name(), cutoff.text().as_str()),
        ("Cutoff", "20.00 Hz")
    );
    assert_eq!(cutoff.normalised(), 0.0);
    assert_eq!(cutoff.spec().range().end(), 20_000.0);
}

#[test]
fn b1_the_layout_may_have_another_order_than_the_processor() {
    let lp = ManualLoop::new();
    let params = |ids: [&str; 3]| {
        let add = |layout: ParamTreeLayout, id: &str| layout.with_param(BoolParam::new(id, id));
        ids.into_iter().fold(ParamTreeLayout::new(), add)
    };
    let runtime = ProcessorRuntime::new(Plugin(params(["a", "b", "c"]))).unwrap();
    let store = Rc::new(Store::new());
    lp.with_token(|mt| {
        let ours = params(["c", "a", "b"]);
        let tree = ParamTree::new(mt, &runtime, &store, "T".into(), ours).unwrap();
        assert!(tree.ids().eq(["c", "a", "b"]));
        for (id, index) in [("a", 0), ("b", 1), ("c", 2)] {
            assert_eq!(tree.param(id).unwrap().index().get(), index);
            runtime.params().set(tree.index_of(id).unwrap(), 1.0);
            assert_eq!(tree.param(id).unwrap().value(), 1.0);
        }
    });
}

#[test]
fn b1_present_values_are_taken_over() {
    let lp = ManualLoop::new();
    let runtime = ProcessorRuntime::new(Plugin(layout())).unwrap();
    let index = runtime.param_layout().index_of("gain").unwrap();
    runtime.params().set(index, 12.5);
    let store = Rc::new(Store::new());
    lp.with_token(|mt| {
        let tree = ParamTree::new(mt, &runtime, &store, "T".into(), layout()).unwrap();
        let node = tree.param("gain").unwrap().node().clone();
        let stored = store.property(&node, "value".into()).unwrap();
        assert_eq!(stored, Some(Var::from(12.5)));
        assert_eq!(runtime.params().get(index), 12.5);
    });
}

#[test]
fn b1_any_mismatch_is_an_error_and_creates_nothing() {
    let one = |param: FloatParam| ParamTreeLayout::new().with_param(param);
    let range = |end| ParamRange::new(0.0, end);
    let other = |id, name, end| FloatParam::new(id, name, range(end)).with_default(50.0);

    let extra = build(
        one(gain()),
        one(gain()).with_param(BoolParam::new("x", "X")),
    );
    assert_eq!(extra, Err(ParamTreeError::UnknownParam("x".into())));
    let missing = build(
        one(gain()).with_param(BoolParam::new("x", "X")),
        one(gain()),
    );
    assert_eq!(missing, Err(ParamTreeError::MissingParam("x".into())));

    let mismatch = Err(ParamTreeError::ParamMismatch("gain".into()));
    assert_eq!(
        build(one(gain()), one(other("gain", "Gain", 99.0))),
        mismatch
    );
    assert_eq!(
        build(one(gain()), one(other("gain", "Volume", 100.0))),
        mismatch
    );
    assert_eq!(build(one(gain()), one(gain().with_default(1.0))), mismatch);
    assert_eq!(build(one(gain()), one(gain().with_unit("%"))), mismatch);
    assert_eq!(build(one(gain()), one(gain())), Ok(()));
}

#[test]
fn b1_ids_must_be_unique_and_groups_named() {
    let group = |id: &str| ParamTreeGroup::new(id, "G");
    let invalid = |id: &str| Err(ParamTreeError::InvalidId(id.into()));
    let ours = ParamTreeLayout::new().with_param(gain());
    let theirs = || ParamTreeLayout::new().with_param(gain());
    let twice = ours.clone().with_group(group("g").with_param(gain()));
    assert_eq!(build(theirs(), twice), invalid("gain"));
    let nested = ours.clone().with_group(group("g").with_group(group("g")));
    assert_eq!(build(theirs(), nested), invalid("g"));
    assert_eq!(build(theirs(), ours.with_group(group(""))), invalid(""));
}

#[test]
fn b1_registering_a_layout_gives_group_paths_by_name() {
    let mut params = ParamLayout::new();
    layout().register(&mut params).unwrap();
    let groups: Vec<_> = params.specs().iter().map(ParamSpec::group).collect();
    let env = Some("Filter/Envelope");
    assert_eq!(groups, [None, Some("Filter"), env, None]);
    assert_eq!(
        layout().register(&mut params),
        Err(PluginError::DuplicateParamId)
    );
}

#[test]
fn b1_error_codes_are_in_the_catalogue() {
    let id = || "x".to_owned();
    let errors = [
        ParamTreeError::UnknownParam(id()),
        ParamTreeError::MissingParam(id()),
        ParamTreeError::ParamMismatch(id()),
        ParamTreeError::InvalidId(id()),
    ];
    let catalogue = include_str!("../../../../errors/processor.toml");
    let codes: BTreeSet<_> = errors
        .iter()
        .map(|e| e.code().as_str().to_owned())
        .collect();
    assert_eq!(codes.len(), errors.len());
    for code in codes {
        assert!(catalogue.contains(&format!("\"{code}\"")), "{code}");
    }
}
