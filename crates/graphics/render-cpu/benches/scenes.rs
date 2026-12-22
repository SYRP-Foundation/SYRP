// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B7: how long each scene takes at 1x and 2x, in the mode that goldens use and in the fast one.
//! Nothing gates on these times.

#[path = "../tests/scenes/mod.rs"]
mod scenes;

use criterion::{BenchmarkId, Criterion};
use scenes::{renderer, scenes, target};
use syrp_gfx_api::Renderer;
use syrp_render_cpu::RenderMode;

fn main() {
    let mut criterion = Criterion::default().configure_from_args();
    let modes = [
        ("deterministic", RenderMode::Deterministic),
        ("fast", RenderMode::fast(0)),
    ];
    for (mode_name, mode) in modes {
        let mut renderer = renderer(mode);
        let mut group = criterion.benchmark_group(mode_name);
        for (name, list) in scenes() {
            for scale in [1.0, 2.0] {
                let mut target = target(scale);
                let id = BenchmarkId::new(name, format!("{scale}x"));
                group.bench_function(id, |b| {
                    b.iter(|| renderer.render(&list, &mut target).unwrap());
                });
            }
        }
    }
    criterion.final_summary();
}
