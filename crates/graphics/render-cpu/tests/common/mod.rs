// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Shared by the test files.
#![allow(dead_code)]

use syrp_gfx_api::{Colour, DisplayList, Path, RenderTarget, Renderer};
use syrp_render_cpu::CpuRenderer;

pub const RED: Colour = Colour::from_argb(0xffff_0000);
pub const GREEN: Colour = Colour::from_argb(0xff00_ff00);
pub const BLUE: Colour = Colour::from_argb(0xff00_00ff);

/// Records a list with `f` and renders it deterministically into a clear target.
pub fn draw(width: u32, height: u32, f: impl FnOnce(&mut DisplayList)) -> RenderTarget {
    let mut list = DisplayList::new();
    f(&mut list);
    let mut target = RenderTarget::with_pixels(width, height, 1.0).unwrap();
    CpuRenderer::new().render(&list, &mut target).unwrap();
    target
}

/// The premultiplied RGBA bytes of one pixel.
pub fn px(target: &RenderTarget, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * target.width() + x) * 4) as usize;
    target.pixels().unwrap()[at..at + 4].try_into().unwrap()
}

/// Asserts that every channel of a pixel is within `tolerance` of `want`.
#[track_caller]
pub fn near(target: &RenderTarget, x: u32, y: u32, want: [u8; 4], tolerance: u8) {
    let got = px(target, x, y);
    assert!(
        got.iter()
            .zip(want)
            .all(|(g, w)| g.abs_diff(w) <= tolerance),
        "pixel ({x}, {y}) is {got:?}, not {want:?}"
    );
}

/// The sum of the alpha channel, in pixels: the painted area.
pub fn area(target: &RenderTarget) -> f64 {
    let alpha = target.pixels().unwrap().iter().skip(3).step_by(4);
    alpha.map(|&a| f64::from(a)).sum::<f64>() / 255.0
}

/// A polygon, closed if `close`.
pub fn poly(points: &[(f32, f32)], close: bool) -> Path {
    let mut p = Path::new();
    p.move_to(points[0].0, points[0].1);
    points[1..].iter().for_each(|&(x, y)| p.line_to(x, y));
    if close {
        p.close();
    }
    p
}
