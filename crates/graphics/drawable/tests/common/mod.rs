// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A readable log of what a drawable records.
#![allow(dead_code, reason = "each test file uses some of these")]

use syrp_drawable::Drawable;
use syrp_geom::{AffineTransform, Rect};
use syrp_gfx::{FillType, Graphics, PathExt};
use syrp_gfx_api::{
    BrushKind, BrushRef, Colour, DisplayList, ImageHandle, Op, Path, RenderTarget, Renderer,
};
use syrp_render_cpu::CpuRenderer;

pub const ID: AffineTransform = AffineTransform::IDENTITY;

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect<f32> {
    Rect::new(x, y, w, h)
}

pub fn rect_path(x: f32, y: f32, w: f32, h: f32) -> Path {
    let mut path = Path::new();
    path.add_rectangle(rect(x, y, w, h));
    path
}

pub fn solid(colour: Colour) -> FillType {
    FillType::from_colour(colour)
}

pub fn record(drawable: &Drawable, transform: &AffineTransform, opacity: f32) -> DisplayList {
    let mut list = DisplayList::new();
    let mut g = Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    drawable.draw(&mut g, transform, opacity).unwrap();
    drop(g);
    assert_eq!(list.open_scopes(), 0);
    list
}

fn brush(brush: BrushRef<'_>) -> String {
    match brush.kind() {
        BrushKind::Solid(c) => format!("{:08x}", c.argb()),
        _ => "gradient".into(),
    }
}

fn bounds(path: syrp_gfx_api::PathView<'_>) -> String {
    let b = path.bounds().unwrap_or_default();
    format!("{},{} {}x{}", b.x(), b.y(), b.width(), b.height())
}

/// One line for each op.
pub fn log(list: &DisplayList) -> Vec<String> {
    list.ops()
        .map(|op| match op {
            Op::PushTransform { transform: t, .. } => {
                let o = t.transform_point(syrp_geom::Point::new(0.0, 0.0));
                let u = t.transform_point(syrp_geom::Point::new(1.0, 1.0)) - o;
                format!("transform +{},{} x{},{}", o.x, o.y, u.x, u.y)
            }
            Op::PushClipPath { path, .. } => format!("clip {}", bounds(path)),
            Op::PushClipMask { image, .. } => format!("mask #{}", image.raw()),
            Op::PushLayer { opacity, .. } => format!("layer {opacity}"),
            Op::Pop => "pop".into(),
            Op::FillRect {
                rect: r, brush: b, ..
            } => {
                let (w, h) = (r.width(), r.height());
                format!("rect {},{} {w}x{h} {}", r.x(), r.y(), brush(b))
            }
            Op::FillPath { path, brush: b, .. } => format!("fill {} {}", bounds(path), brush(b)),
            Op::StrokePath {
                path,
                stroke,
                brush: b,
                ..
            } => format!("stroke {} w{} {}", bounds(path), stroke.width(), brush(b)),
            Op::DrawImage { image, dest: d, .. } => {
                format!("image #{} {}x{}", image.raw(), d.width(), d.height())
            }
            other => format!("{other:?}"),
        })
        .collect()
}

pub fn draw_log(drawable: &Drawable) -> Vec<String> {
    log(&record(drawable, &ID, 1.0))
}

/// The pixels of `drawable`, drawn over transparent black.
pub fn render(drawable: &Drawable, width: u32, height: u32) -> Vec<[u8; 4]> {
    let mut renderer = CpuRenderer::new();
    for image in drawable.images() {
        let handle = ImageHandle::from_raw(image.data_id().unwrap());
        let rgba: Vec<u8> = (0..image.height() as i32)
            .flat_map(|y| (0..image.width() as i32).map(move |x| (x, y)))
            .flat_map(|(x, y)| image.pixel_at(x, y).to_rgba())
            .collect();
        // Opaque and fully transparent pixels are the same when premultiplied.
        let (w, h) = (image.width(), image.height());
        renderer.images_mut().insert(handle, w, h, &rgba).unwrap();
    }
    let mut target = RenderTarget::with_pixels(width, height, 1.0).unwrap();
    let list = record(drawable, &ID, 1.0);
    renderer.render(&list, &mut target).unwrap();
    let pixels = target.pixels().unwrap().chunks_exact(4);
    pixels.map(|p| p.try_into().unwrap()).collect()
}
