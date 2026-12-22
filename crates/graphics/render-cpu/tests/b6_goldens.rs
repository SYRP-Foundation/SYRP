// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: repeatability, and every scene against its golden files.
//!
//! `SYRP_UPDATE_GOLDENS=1 cargo test -p syrp-render-cpu --test b6_goldens` writes the goldens.

mod scenes;

use std::path::Path;

use scenes::{SCALES, renderer, scenes, target};
use syrp_gfx_api::Renderer;
use syrp_render_cpu::RenderMode;
use syrp_render_cpu::golden::{Tolerance, check, compare};

/// Every scene at one scale, ten times: half of the runs start from nothing, half reuse a
/// renderer's state.
fn repeat(scale: f64) {
    let mut reused = renderer(RenderMode::Deterministic);
    for (name, list) in scenes() {
        let mut first = target(scale);
        reused.render(&list, &mut first).unwrap();
        for run in 1..10 {
            let mut again = target(scale);
            let mut fresh = (run % 2 == 1).then(|| renderer(RenderMode::Deterministic));
            let renderer = fresh.as_mut().unwrap_or(&mut reused);
            renderer.render(&list, &mut again).unwrap();
            assert!(
                again.pixels() == first.pixels(),
                "{name} at {scale}, run {run}"
            );
        }
    }
}

#[test]
fn b6_deterministic_renders_repeat_byte_for_byte() {
    std::thread::scope(|scope| {
        for scale in SCALES {
            scope.spawn(move || repeat(scale));
        }
    });
}

#[test]
fn b6_scenes_match_their_goldens() {
    let goldens = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens");
    let diffs = Path::new(env!("CARGO_TARGET_TMPDIR")).join("golden-diffs");
    let mut renderer = renderer(RenderMode::Deterministic);
    let mut failures = Vec::new();
    let scenes = scenes();
    assert!(scenes.len() >= 20);
    for (name, list) in &scenes {
        for scale in SCALES {
            let mut render = target(scale);
            renderer.render(list, &mut render).unwrap();
            let file = goldens.join(format!("{name}@{scale}x.png"));
            if let Err(error) = check(&render, file, Tolerance::GOLDEN, &diffs) {
                failures.push(error.to_string());
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let files = std::fs::read_dir(goldens).unwrap().count();
    assert_eq!(files, scenes.len() * SCALES.len(), "a golden has no scene");
}

#[test]
fn b6_fast_mode_stays_within_the_golden_tolerance() {
    let mut exact = renderer(RenderMode::Deterministic);
    let mut fast = renderer(RenderMode::fast(3));
    for (name, list) in scenes() {
        let (mut a, mut b) = (target(2.0), target(2.0));
        exact.render(&list, &mut a).unwrap();
        fast.render(&list, &mut b).unwrap();
        let report = compare(&b, &a, Tolerance::GOLDEN).unwrap();
        assert!(report.passed(), "{name}: {}", report.ratio());
    }
}
