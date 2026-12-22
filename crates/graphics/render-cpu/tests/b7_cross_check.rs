// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B7: an unrelated rasteriser draws the same scenes the same way.

mod oracle;
mod scenes;

use scenes::{SCALES, renderer, scenes, target};
use syrp_gfx_api::{DisplayList, Renderer};
use syrp_render_cpu::golden::{Report, Tolerance, compare};
use syrp_render_cpu::{CpuRenderer, GradientSpace, RenderMode};

/// The scenes on which the two disagree by design; the crate's `AGENTS.md` says why.
const DIFFERENT_BY_DESIGN: [&str; 1] = ["gradient_linear"];

fn against_the_oracle(renderer: &mut CpuRenderer, list: &DisplayList, scale: f64) -> Report {
    let (mut ours, mut theirs) = (target(scale), target(scale));
    renderer.render(list, &mut ours).unwrap();
    oracle::render(list, &mut theirs);
    compare(&ours, &theirs, Tolerance::CROSS_RENDERER).unwrap()
}

#[test]
fn b7_scenes_agree_with_the_oracle() {
    let mut renderer = renderer(RenderMode::Deterministic);
    let mut wrong = Vec::new();
    for (name, list) in scenes() {
        for scale in SCALES {
            let report = against_the_oracle(&mut renderer, &list, scale);
            let by_design = DIFFERENT_BY_DESIGN.contains(&name);
            if report.passed() == by_design {
                let percent = report.ratio() * 100.0;
                wrong.push(format!("{name} at {scale}: {percent:.2}% differ"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn b7_the_difference_by_design_is_the_gradient_space() {
    let mut renderer = renderer(RenderMode::Deterministic);
    renderer.set_gradient_space(GradientSpace::Straight);
    for (name, list) in scenes() {
        if DIFFERENT_BY_DESIGN.contains(&name) {
            let report = against_the_oracle(&mut renderer, &list, 1.0);
            assert!(report.passed(), "{name}: {}", report.ratio());
        }
    }
}
