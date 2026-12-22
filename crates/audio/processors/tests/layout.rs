// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: bus layout negotiation and bus queries.

use std::cell::Cell;

use proptest::prelude::*;
use syrp_audio_api::{BusLayout, ChannelSet, LayoutResponse, ProcessConfig};
use syrp_plugin_api::{Params, PluginError, PrepareCtx, ProcessIo, Processor, RtCtx};
use syrp_processors::{BusDirection, ProcessorError, ProcessorRuntime};

type Rule = fn(&BusLayout) -> LayoutResponse;

/// Answers `supports_layout` with a rule and counts the questions.
struct Picky {
    default: BusLayout,
    rule: Rule,
    asked: Cell<u32>,
}

impl Processor for Picky {
    fn prepare(&mut self, _: &ProcessConfig, _: &mut PrepareCtx<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn process(&mut self, _: &mut ProcessIo<'_>, _: &Params, _: &mut RtCtx<'_>) {}

    fn default_layout(&self) -> BusLayout {
        self.default.clone()
    }

    fn supports_layout(&self, layout: &BusLayout) -> LayoutResponse {
        self.asked.set(self.asked.get() + 1);
        (self.rule)(layout)
    }
}

/// An effect layout: a main input, a sidechain input and one output.
fn fx(main: ChannelSet, sidechain: ChannelSet, out: ChannelSet) -> BusLayout {
    BusLayout::new()
        .with_input("Main", main)
        .with_input("Sidechain", sidechain)
        .with_output("Out", out)
}

const OFF: ChannelSet = ChannelSet::disabled();
const MONO: ChannelSet = ChannelSet::mono();
const STEREO: ChannelSet = ChannelSet::stereo();

fn runtime(default: BusLayout, rule: Rule) -> ProcessorRuntime<Picky> {
    let asked = Cell::new(0);
    let picky = Picky {
        default,
        rule,
        asked,
    };
    ProcessorRuntime::new(picky).unwrap()
}

/// Accepts layouts whose main input matches the output and otherwise proposes such a layout.
fn matching(layout: &BusLayout) -> LayoutResponse {
    let out = layout.outputs()[0].channel_set();
    if layout.inputs()[0].channel_set() == out {
        return LayoutResponse::Accepted;
    }
    let mut fixed = layout.clone();
    fixed.set_input(0, out);
    LayoutResponse::Proposed(fixed)
}

#[test]
fn b2_accepted_layout_is_applied() {
    let mut rt = runtime(fx(STEREO, OFF, STEREO), matching);
    let mono = fx(MONO, MONO, MONO);
    assert_eq!(rt.set_layout(&mono).unwrap(), mono);
    assert_eq!(rt.layout(), &mono);
    assert_eq!(rt.processor().asked.get(), 1);
}

#[test]
fn b2_proposal_is_applied_when_the_processor_accepts_it() {
    let mut rt = runtime(fx(STEREO, OFF, STEREO), matching);
    let agreed = rt.set_layout(&fx(STEREO, MONO, MONO)).unwrap();
    assert_eq!(agreed, fx(MONO, MONO, MONO));
    assert_eq!(rt.layout(), &agreed);
}

#[test]
fn b2_refusals_and_endless_proposals_leave_the_layout_alone() {
    let refuse: Rule = |_| LayoutResponse::Rejected;
    let repeat: Rule = |layout| LayoutResponse::Proposed(layout.clone());
    for (rule, questions) in [(refuse, 1), (repeat, 2)] {
        let mut rt = runtime(fx(STEREO, OFF, STEREO), rule);
        let result = rt.set_layout(&fx(MONO, OFF, MONO));
        assert_eq!(result, Err(ProcessorError::LayoutRejected));
        assert_eq!(rt.processor().asked.get(), questions);
        assert_eq!(rt.layout(), &fx(STEREO, OFF, STEREO));
    }
}

#[test]
fn b2_try_layouts_applies_the_first_accepted_and_ignores_proposals() {
    let mut rt = runtime(fx(STEREO, OFF, STEREO), matching);
    let list = [
        fx(STEREO, OFF, MONO), // would be answered with a proposal
        fx(MONO, OFF, MONO),
        fx(STEREO, OFF, STEREO),
    ];
    assert_eq!(rt.try_layouts(&list).unwrap(), list[1]);
    assert_eq!(rt.layout(), &list[1]);
    for none in [&list[..1], &[]] {
        assert_eq!(rt.try_layouts(none), Err(ProcessorError::LayoutRejected));
        assert_eq!(rt.layout(), &list[1]);
    }
}

#[test]
fn b2_layout_changes_are_refused_while_prepared() {
    let mut rt = runtime(fx(STEREO, OFF, STEREO), matching);
    let mono = fx(MONO, OFF, MONO);
    rt.prepare(&ProcessConfig::new(48_000.0, 32).unwrap())
        .unwrap();
    let refused = Err(ProcessorError::LayoutWhilePrepared);
    assert_eq!(rt.set_layout(&mono), refused);
    assert_eq!(rt.try_layouts(std::slice::from_ref(&mono)), refused);
    assert_eq!(rt.enable_all_buses(), refused);
    assert_eq!(rt.processor().asked.get(), 0);
    assert_eq!(rt.layout(), &fx(STEREO, OFF, STEREO));
    rt.release();
    assert_eq!(rt.set_layout(&mono).unwrap(), mono);
}

#[test]
fn b2_enable_all_buses_restores_the_last_set_syrp_choice() {
    let accept: Rule = |_| LayoutResponse::Accepted;
    // A bus that was on comes back as it was.
    let mut rt = runtime(fx(STEREO, STEREO, STEREO), accept);
    rt.set_layout(&fx(STEREO, MONO, STEREO)).unwrap();
    rt.set_layout(&fx(OFF, OFF, MONO)).unwrap();
    assert_eq!(rt.enable_all_buses().unwrap(), fx(STEREO, MONO, MONO));
    assert_eq!(rt.layout(), &fx(STEREO, MONO, MONO));
    // One that never was takes the main bus's set, or stereo without one.
    let mut rt = runtime(fx(MONO, OFF, STEREO), accept);
    assert_eq!(rt.enable_all_buses().unwrap(), fx(MONO, MONO, STEREO));
    let mut rt = runtime(fx(OFF, OFF, OFF), accept);
    assert_eq!(rt.enable_all_buses().unwrap(), fx(STEREO, STEREO, STEREO));
}

#[test]
fn b2_enable_all_buses_refuses_a_proposal_with_a_bus_off() {
    let mut rt = runtime(fx(STEREO, OFF, STEREO), |layout| {
        if layout.inputs()[1].channel_set().is_disabled() {
            return LayoutResponse::Accepted;
        }
        LayoutResponse::Proposed(fx(STEREO, OFF, STEREO))
    });
    assert_eq!(rt.enable_all_buses(), Err(ProcessorError::LayoutRejected));
    assert_eq!(rt.layout(), &fx(STEREO, OFF, STEREO));
}

#[test]
fn b2_bus_queries_describe_the_current_layout() {
    let layout = BusLayout::new()
        .with_input("Main", STEREO)
        .with_input("Key", OFF)
        .with_input("Aux", MONO)
        .with_output("Out", ChannelSet::surround_5_1());
    let mut rt = runtime(layout, |_| LayoutResponse::Accepted);
    let input = BusDirection::Input;
    assert_eq!(
        (rt.bus_count(input), rt.bus_count(BusDirection::Output)),
        (3, 1)
    );
    let bus = |i| {
        let b = rt.bus(input, i).unwrap();
        (
            b.name(),
            b.channel_set(),
            b.channels(),
            b.is_enabled(),
            b.is_main(),
        )
    };
    assert_eq!(bus(0), ("Main", STEREO, 0..2, true, true));
    assert_eq!(bus(1), ("Key", OFF, 2..2, false, false));
    assert_eq!(bus(2), ("Aux", MONO, 2..3, true, false));
    assert!(rt.bus(input, 3).is_none());
    assert_eq!(rt.main_bus(BusDirection::Output).unwrap().name(), "Out");
    assert_eq!(
        (rt.total_input_channels(), rt.total_output_channels()),
        (3, 6)
    );

    rt.set_layout(&BusLayout::new().with_output("Out", MONO))
        .unwrap();
    assert!(rt.main_bus(input).is_none());
    assert_eq!(
        (rt.total_input_channels(), rt.total_output_channels()),
        (0, 1)
    );
}

/// Accepts, proposes (sometimes something it then refuses) or rejects, by channel count.
fn moody(layout: &BusLayout) -> LayoutResponse {
    match (layout.input_channels() + 2 * layout.output_channels()) % 5 {
        0 | 1 => LayoutResponse::Accepted,
        2 => LayoutResponse::Proposed(fx(STEREO, OFF, STEREO)),
        3 => LayoutResponse::Proposed(fx(MONO, MONO, STEREO)),
        _ => LayoutResponse::Rejected,
    }
}

fn any_set() -> impl Strategy<Value = ChannelSet> {
    (0..5u32).prop_map(|n| match n {
        0 => OFF,
        n => ChannelSet::canonical(n),
    })
}

proptest! {
    #[test]
    fn b2_layout_is_always_the_last_accepted_one(
        requests in prop::collection::vec((any_set(), any_set(), any_set()), 0..24),
    ) {
        let start = fx(STEREO, OFF, STEREO);
        let mut rt = runtime(start.clone(), moody);
        let mut last = start;
        for (main, sidechain, out) in requests {
            let wanted = fx(main, sidechain, out);
            let expected = match moody(&wanted) {
                LayoutResponse::Accepted => Some(wanted.clone()),
                LayoutResponse::Proposed(p) if moody(&p) == LayoutResponse::Accepted => Some(p),
                _ => None,
            };
            prop_assert_eq!(rt.set_layout(&wanted).ok(), expected.clone());
            last = expected.unwrap_or(last);
            prop_assert_eq!(rt.layout(), &last);
            prop_assert_eq!(rt.total_input_channels(), last.input_channels());
        }
    }
}
