// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B7: an unrelated rasteriser draws the same scenes the same way.

mod oracle;
mod scenes;

use scenes::{SCALES, renderer, scenes, target};
use syrp_gfx_api::{DisplayList, Renderer};
use syrp_render_cpu::golden::{Report, Tolerance, compare};
use syrp_render_cpu::{ClipEdges, CpuRenderer, RenderMode};

fn against_the_oracle(renderer: &mut CpuRenderer, list: &DisplayList, scale: f64) -> Report {
    let (mut ours, mut theirs) = (target(scale), target(scale));
    renderer.render(list, &mut ours).unwrap();
    oracle::render(list, &mut theirs);
    compare(&ours, &theirs, Tolerance::CROSS_RENDERER).unwrap()
}

#[test]
fn b7_scenes_agree_with_the_oracle() {
    let mut renderer = renderer(RenderMode::Deterministic);
    // The oracle's clips have smooth edges. What JUCE does instead is tested with B5.
    renderer.set_clip_edges(ClipEdges::Smooth);
    let mut wrong = Vec::new();
    for (name, list) in scenes() {
        for scale in SCALES {
            let report = against_the_oracle(&mut renderer, &list, scale);
            if !report.passed() {
                let percent = report.ratio() * 100.0;
                wrong.push(format!("{name} at {scale}: {percent:.2}% differ"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
