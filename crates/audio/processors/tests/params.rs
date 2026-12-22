// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: typed parameters and groups.

use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use syrp_plugin_api::{
    GesturePhase, ParamGestures, ParamHandles, ParamIndex, ParamLayout, ParamRange, ParamSpec,
    Params, PluginError, Smoothing,
};
use syrp_processors::{
    BoolParam, ChoiceParam, FloatParam, IntParam, Param, ParamGroups, ParamHandle, ParamKind,
    ProcessorError,
};

fn registered<K: ParamKind>(param: Param<K>) -> (ParamHandle<K>, ParamHandles) {
    let mut layout = ParamLayout::new();
    let handle = param.register(&mut layout).unwrap();
    (handle, ParamHandles::new(&layout).unwrap())
}

#[test]
fn b5_builders_carry_every_attribute_into_the_spec() {
    let smoothing = Smoothing::Linear(std::time::Duration::from_millis(5));
    let range = ParamRange::new(-60.0, 6.0).with_step(0.5).with_skew(2.0);
    let spec = FloatParam::new("gain", "Gain", range)
        .with_default(-6.0)
        .with_unit("dB")
        .with_smoothing(smoothing)
        .with_automatable(false)
        .into_spec();
    assert_eq!(
        (spec.id(), spec.name(), spec.unit()),
        ("gain", "Gain", "dB")
    );
    assert_eq!((spec.range(), spec.default_value()), (&range, -6.0));
    assert_eq!(
        (spec.smoothing(), spec.is_automatable()),
        (smoothing, false)
    );
    assert_eq!(spec.value_to_text(-6.0), "-6.0 dB");
    assert_eq!(spec.text_to_value("-3 dB"), Some(-3.0));
}

#[test]
fn b5_an_f32_default_equal_to_a_bound_is_in_range() {
    // 0.7f32 lies slightly below 0.7f64.
    let range = ParamRange::new(0.7, 1.3);
    for (default, expected) in [(0.7f32, 0.7), (1.3, 1.3)] {
        let mut layout = ParamLayout::new();
        let param = FloatParam::new("x", "X", range).with_default(default);
        let index = param.register(&mut layout).unwrap().index();
        assert_eq!(layout.spec(index).unwrap().default_value(), expected);
    }
}

#[test]
fn b5_int_values_snap_to_whole_numbers() {
    let (n, handles) = registered(
        IntParam::new("n", "N", -3..=12)
            .with_default(2)
            .with_unit("st"),
    );
    let spec = handles.spec(n.index()).unwrap();
    assert_eq!(spec.value_to_text(-2.0), "-2 st");
    assert_eq!(spec.text_to_value("7 st"), Some(7.0));
    assert_eq!(spec.text_to_value("4.6"), Some(5.0));
    handles.set(n.index(), 3.4);
    assert_eq!(handles.get(n.index()), 3.0);
    n.set_normalised(&handles, 0.5);
    assert_eq!(handles.get(n.index()), 5.0);
}

#[test]
fn b5_ranges_that_cannot_be_exact_or_have_one_value_are_refused() {
    let mut layout = ParamLayout::new();
    let limit = 1 << 24;
    let refused = PluginError::InvalidParamSpec;
    for range in [0..=limit + 1, -limit - 1..=0, i32::MIN..=i32::MAX, 5..=5] {
        let result = IntParam::new("n", "N", range).register(&mut layout);
        assert_eq!(result.unwrap_err(), refused);
    }
    for labels in [&[][..], &["One"]] {
        let result = ChoiceParam::new("c", "C", labels.iter().copied()).register(&mut layout);
        assert_eq!(result.unwrap_err(), refused);
    }
    let result = ChoiceParam::new("c", "C", ["A", "B"])
        .with_default(2)
        .register(&mut layout);
    assert_eq!(result.unwrap_err(), refused);
    assert!(layout.is_empty());
    assert!(
        IntParam::new("n", "N", -limit..=limit)
            .register(&mut layout)
            .is_ok()
    );
}

#[test]
fn b5_bool_has_two_states_and_reads_common_words() {
    let (on, handles) = registered(BoolParam::new("b", "B").with_default(true));
    let spec = handles.spec(on.index()).unwrap();
    assert_eq!(
        (spec.value_to_text(0.0), spec.value_to_text(1.0)),
        ("Off".into(), "On".into())
    );
    for (text, value) in [
        ("On", 1.0),
        (" YES", 1.0),
        ("true", 1.0),
        ("0", 0.0),
        ("OFF ", 0.0),
    ] {
        assert_eq!(spec.text_to_value(text), Some(value), "{text}");
    }
    assert_eq!(spec.text_to_value("maybe"), None);
    on.set_normalised(&handles, 0.49);
    assert_eq!(handles.get(on.index()), 0.0);
}

#[test]
fn b5_choice_maps_indices_to_labels_and_back() {
    let (mode, handles) = registered(ChoiceParam::new("m", "M", ["lp", "LP", "High pass"]));
    let spec = handles.spec(mode.index()).unwrap();
    let texts: Vec<String> = (0..3).map(|i| spec.value_to_text(f64::from(i))).collect();
    assert_eq!(texts, ["lp", "LP", "High pass"]);
    assert_eq!(spec.text_to_value("LP"), Some(1.0), "an exact match wins");
    assert_eq!(
        spec.text_to_value("Lp"),
        Some(0.0),
        "then the first in another case"
    );
    assert_eq!(spec.text_to_value(" high PASS "), Some(2.0));
    assert_eq!(spec.text_to_value("bp"), None);
}

/// Records what the gesture path reports.
#[derive(Default)]
struct Log(Mutex<Vec<(ParamIndex, GesturePhase, f32)>>);

impl ParamGestures for Log {
    fn edited(&self, index: ParamIndex, phase: GesturePhase, value: f32) {
        self.0.lock().unwrap().push((index, phase, value));
    }
}

#[test]
fn b5_typed_edits_go_through_the_gesture_path() {
    let (n, handles) = registered(IntParam::new("n", "N", 0..=10));
    let log = Arc::new(Log::default());
    let handles = handles.with_gestures(log.clone());
    handles.begin_gesture(n.index());
    n.set(&handles, 4);
    n.set_normalised(&handles, 1.0);
    handles.end_gesture(n.index());
    use GesturePhase::{Begin, Change, End};
    let i = n.index();
    let expected = [
        (i, Begin, 0.0),
        (i, Change, 4.0),
        (i, Change, 10.0),
        (i, End, 10.0),
    ];
    assert_eq!(log.0.lock().unwrap()[..], expected);
}

#[test]
fn b5_groups_nest_in_registration_order_syrp_choice() {
    let mut layout = ParamLayout::new();
    let mut groups = ParamGroups::new(&mut layout);
    let mut osc = groups.group("osc", "Osc").unwrap();
    let a = osc.add(BoolParam::new("a", "A")).unwrap();
    let mut deep = osc.group("osc-mod", "Mod").unwrap();
    deep.add(BoolParam::new("b", "B")).unwrap();
    let mut deeper = deep.group("osc-mod-lfo", "LFO").unwrap();
    deeper.add(BoolParam::new("c", "C")).unwrap();
    osc.add(BoolParam::new("d", "D")).unwrap();
    // The same display name under another id is fine.
    groups
        .group("osc2", "Osc")
        .unwrap()
        .add(BoolParam::new("e", "E"))
        .unwrap();
    BoolParam::new("f", "F").register(&mut layout).unwrap();

    let list: Vec<(&str, Option<&str>)> = layout
        .specs()
        .iter()
        .map(|s: &ParamSpec| (s.id(), s.group()))
        .collect();
    let expected = [
        ("a", Some("Osc")),
        ("b", Some("Osc/Mod")),
        ("c", Some("Osc/Mod/LFO")),
        ("d", Some("Osc")),
        ("e", Some("Osc")),
        ("f", None),
    ];
    assert_eq!(list, expected);
    assert_eq!(a.index(), ParamIndex::new(0));
}

#[test]
fn b5_duplicate_or_empty_group_ids_are_errors() {
    let mut layout = ParamLayout::new();
    let mut groups = ParamGroups::new(&mut layout);
    let mut a = groups.group("a", "A").unwrap();
    assert_eq!(
        a.group("a", "Nested").unwrap_err(),
        ProcessorError::InvalidGroupId
    );
    a.group("b", "B").unwrap();
    assert_eq!(
        groups.group("b", "Top").unwrap_err(),
        ProcessorError::InvalidGroupId
    );
    let error = groups.group("", "None").unwrap_err();
    assert_eq!(PluginError::from(error), PluginError::InvalidParamSpec);
    let wrapped = ProcessorError::Plugin(PluginError::DuplicateParamId);
    assert_eq!(PluginError::from(wrapped), PluginError::DuplicateParamId);
}

/// Sets `value`, then sends its normalised form through a second set of values, as a host does.
fn through_the_host<K: ParamKind>(param: Param<K>, value: K::Value) -> K::Value {
    let mut layout = ParamLayout::new();
    let handle = param.register(&mut layout).unwrap();
    let (ours, theirs) = (
        Arc::new(Params::new(&layout).unwrap()),
        Params::new(&layout).unwrap(),
    );
    let layout = Arc::new(layout);
    handle.set(&ParamHandles::shared(layout.clone(), ours.clone()), value);
    assert_eq!(handle.get(&ours), value, "stored exactly");
    let range = layout.spec(handle.index()).unwrap().range();
    let normalised = range.normalise(f64::from(ours.get(handle.index())));
    let theirs = Arc::new(theirs);
    handle.set_normalised(
        &ParamHandles::shared(layout.clone(), theirs.clone()),
        normalised,
    );
    handle.get(&theirs)
}

const LIMIT: i32 = 1 << 24;

proptest! {
    #[test]
    fn b5_int_round_trips_exactly(a in -LIMIT..=LIMIT, b in -LIMIT..=LIMIT, pick in 0.0..=1.0f64) {
        prop_assume!(a != b);
        let (low, high) = (a.min(b), a.max(b));
        let value = low + (f64::from(high - low) * pick) as i32;
        prop_assert_eq!(through_the_host(IntParam::new("n", "N", low..=high), value), value);
    }

    #[test]
    fn b5_choice_and_bool_round_trip_exactly(count in 2..200usize, pick in any::<prop::sample::Index>()) {
        let value = pick.index(count);
        let param = ChoiceParam::new("c", "C", (0..count).map(|i| i.to_string()));
        prop_assert_eq!(param.clone().into_spec().text_to_value(&value.to_string()), Some(value as f64));
        prop_assert_eq!(through_the_host(param, value), value);
        let on = value % 2 == 0;
        prop_assert_eq!(through_the_host(BoolParam::new("b", "B"), on), on);
    }

    #[test]
    fn b5_float_round_trips_within_a_millionth_of_the_range(
        start in -1000.0..1000.0f32,
        span in 0.5..20_000.0f32,
        skew in 0.2..4.0f64,
        symmetric in any::<bool>(),
        pick in 0.0..=1.0f32,
    ) {
        let end = start + span;
        let value = (start + span * pick).clamp(start, end);
        let range = ParamRange::new(f64::from(start), f64::from(end));
        let range = range.with_skew(skew).with_symmetric_skew(symmetric);
        let back = through_the_host(FloatParam::new("x", "X", range), value);
        // `f32` itself is coarser than that far from zero in a narrow range.
        let tolerance = (span * 1e-6).max(value.abs() * f32::EPSILON);
        prop_assert!((back - value).abs() <= tolerance, "{} came back as {}", value, back);
    }
}
