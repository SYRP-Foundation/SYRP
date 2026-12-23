// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-3.1-01 B5: every drawing call of `Graphics` records the documented ops.

use syrp_geom::{AffineTransform, Line, Point, Rect, RectList, RectanglePlacement};
use syrp_gfx::{ColourExt, ColourGradient, Graphics, PathExt, PathQuery, colours};
use syrp_gfx_api::{
    BrushKind, DisplayList, FillRule, FontHandle, Glyph, ImageHandle, Op, Path, ResamplingQuality,
    Stroke,
};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const ID: AffineTransform = AffineTransform::IDENTITY;
const IMAGE: ImageHandle = ImageHandle::from_raw(7);
const STRETCH: RectanglePlacement = RectanglePlacement::STRETCH_TO_FIT;

fn r(x: f32, y: f32, w: f32, h: f32) -> Rect<f32> {
    Rect::new(x, y, w, h)
}

fn line(x0: f32, y0: f32, x1: f32, y1: f32) -> Line<f32> {
    Line::new(Point::new(x0, y0), Point::new(x1, y1))
}

/// Records into a new list with a 100 by 100 clip.
fn record(f: impl FnOnce(&mut Graphics<'_>)) -> DisplayList {
    let mut list = DisplayList::new();
    f(&mut Graphics::new(&mut list, Rect::new(0, 0, 100, 100)));
    list
}

fn names(list: &DisplayList) -> String {
    let name = |op| match op {
        Op::FillRect { .. } => "fill_rect",
        Op::FillPath { .. } => "fill_path",
        Op::StrokePath { .. } => "stroke_path",
        Op::DrawImage { .. } => "image",
        Op::DrawGlyphs { .. } => "glyphs",
        Op::PushClipRect { .. } => "clip_rect",
        Op::PushClipPath { .. } => "clip_path",
        Op::PushTransform { .. } => "transform",
        Op::PushLayer { .. } => "layer",
        Op::Pop => "pop",
        _ => "other",
    };
    list.ops().map(name).collect::<Vec<_>>().join(" ")
}

/// The path of a list that holds one `fill_path`.
fn filled(list: &DisplayList) -> Path {
    let Some(Op::FillPath { path, .. }) = list.get(0) else {
        panic!("{}", names(list))
    };
    assert_eq!(list.len(), 1);
    let mut owned = Path::new();
    owned.set_fill_rule(path.fill_rule());
    owned.add_path(path, &ID);
    owned
}

fn triangle() -> Path {
    let mut p = Path::new();
    p.add_triangle(
        Point::new(0.0, 0.0),
        Point::new(9.0, 0.0),
        Point::new(0.0, 9.0),
    );
    p
}

type Call = fn(&mut Graphics<'_>);

/// Every drawing call, with the ops it records.
const CALLS: &[(&str, &str, Call)] = &[
    ("fill_all", "fill_rect", |g| g.fill_all()),
    ("fill_rect", "fill_rect", |g| {
        g.fill_rect(Rect::new(1, 2, 3, 4))
    }),
    ("fill_rect_list", "fill_rect fill_rect", |g| {
        let mut rects = RectList::from_rect(Rect::new(0, 0, 2, 2));
        rects.add(Rect::new(5, 5, 2, 2));
        g.fill_rect_list(&rects);
    }),
    ("draw_rect", "fill_path", |g| {
        g.draw_rect(Rect::new(1, 2, 30, 40), 2)
    }),
    ("fill_rounded_rectangle", "fill_path", |g| {
        g.fill_rounded_rectangle(r(1.0, 2.0, 30.0, 40.0), 4.0);
    }),
    ("draw_rounded_rectangle", "stroke_path", |g| {
        g.draw_rounded_rectangle(r(1.0, 2.0, 30.0, 40.0), 4.0, 1.5);
    }),
    ("fill_ellipse", "fill_path", |g| {
        g.fill_ellipse(r(1.0, 2.0, 30.0, 40.0))
    }),
    ("draw_ellipse", "stroke_path", |g| {
        g.draw_ellipse(r(1.0, 2.0, 30.0, 40.0), 1.5)
    }),
    ("draw_line", "fill_path", |g| {
        g.draw_line(line(1.0, 2.0, 31.0, 42.0), 2.0)
    }),
    ("draw_dashed_line", "fill_path", |g| {
        g.draw_dashed_line(line(1.0, 2.0, 31.0, 42.0), &[4.0, 3.0], 2.0, 0);
    }),
    ("draw_arrow", "fill_path", |g| {
        g.draw_arrow(line(1.0, 2.0, 31.0, 42.0), 2.0, 8.0, 9.0)
    }),
    ("draw_horizontal_line", "fill_rect", |g| {
        g.draw_horizontal_line(3, 1.5, 9.0)
    }),
    ("draw_vertical_line", "fill_rect", |g| {
        g.draw_vertical_line(3, 1.5, 9.0)
    }),
    ("fill_path", "fill_path", |g| {
        g.fill_path(&triangle(), &AffineTransform::translation(3.0, 4.0));
    }),
    ("stroke_path", "stroke_path", |g| {
        g.stroke_path(
            &triangle(),
            &Stroke::new(2.0),
            &AffineTransform::scale(2.0, 3.0),
        );
    }),
    ("draw_image", "image", |g| {
        g.draw_image(
            IMAGE,
            r(1.0, 2.0, 30.0, 40.0),
            STRETCH,
            ResamplingQuality::High,
        );
    }),
    ("draw_image_faded", "layer image pop", |g| {
        g.set_opacity(0.5);
        g.draw_image(
            IMAGE,
            r(1.0, 2.0, 30.0, 40.0),
            STRETCH,
            ResamplingQuality::High,
        );
    }),
    ("fill_rect_gradient", "fill_rect", |g| {
        g.set_gradient_fill(&ColourGradient::horizontal(
            colours::RED,
            0.0,
            colours::BLUE,
            9.0,
        ));
        g.fill_rect(r(1.0, 2.0, 3.0, 4.0));
    }),
    ("draw_glyphs", "glyphs", |g| {
        g.draw_glyphs(FONT, 14.0, GLYPHS)
    }),
];

const FONT: FontHandle = FontHandle::from_raw(3);
const GLYPHS: &[Glyph] = &[
    Glyph::new(5, Point { x: 1.0, y: 20.0 }),
    Glyph::new(6, Point { x: 9.5, y: 20.0 }),
];

#[test]
fn b5_glyphs_take_the_current_fill() {
    let gradient = ColourGradient::horizontal(colours::RED, 0.0, colours::BLUE, 9.0);
    let list = record(|g| {
        g.set_colour(colours::RED);
        g.draw_glyphs(FONT, 14.0, GLYPHS);
        g.set_gradient_fill(&gradient);
        g.draw_glyphs(FONT, 14.0, GLYPHS);
        g.draw_glyphs(FONT, 14.0, &[]);
        g.reduce_clip_region(r(0.0, 0.0, 0.0, 0.0));
        g.draw_glyphs(FONT, 14.0, GLYPHS);
    });
    let runs: Vec<_> = (list.ops())
        .filter_map(|op| match op {
            Op::DrawGlyphs {
                font,
                size,
                glyphs,
                brush,
                ..
            } => Some((font, size, glyphs, brush.kind())),
            _ => None,
        })
        .collect();
    assert_eq!(runs.len(), 2);
    assert_eq!(
        runs[0],
        (FONT, 14.0, GLYPHS, BrushKind::Solid(colours::RED))
    );
    assert!(matches!(runs[1].3, BrushKind::Linear { .. }));
}

#[test]
fn b5_every_call_records_the_documented_ops() {
    for (name, ops, call) in CALLS {
        assert_eq!(names(&record(call)), *ops, "{name}");
    }
}

/// Set `SYRP_REGEN_GOLDEN=1` to write the file again after an intended change.
#[test]
fn b5_every_call_keeps_its_content_hash() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/draw_hashes.txt");
    let got: Vec<String> = CALLS
        .iter()
        .map(|(name, _, call)| format!("{name} {:016x}", record(call).content_hash()))
        .collect();
    if std::env::var_os("SYRP_REGEN_GOLDEN").is_some() {
        std::fs::write(file, got.join("\n") + "\n").unwrap();
    }
    let golden = std::fs::read_to_string(file).unwrap();
    assert_eq!(got, golden.lines().collect::<Vec<_>>());
}

#[test]
fn b5_recording_again_into_a_cleared_list_does_not_allocate() {
    let (path, stroke) = (triangle(), Stroke::new(2.0).with_dashes([3.0, 2.0], 0.0));
    let mut list = DisplayList::new();
    let frame = |list: &mut DisplayList| {
        list.clear();
        let mut g = Graphics::new(list, Rect::new(0, 0, 100, 100));
        g.set_colour(colours::RED);
        g.fill_all();
        g.save_state();
        g.set_origin(Point::new(3, 4));
        g.reduce_clip_region(r(0.0, 0.0, 80.0, 80.0));
        g.fill_rounded_rectangle(r(1.0, 2.0, 30.0, 40.0), 4.0);
        g.draw_ellipse(r(1.0, 2.0, 30.0, 40.0), 1.5);
        g.draw_rect(r(1.0, 2.0, 30.0, 40.0), 1.0);
        g.draw_dashed_line(line(1.0, 2.0, 31.0, 42.0), &[4.0, 3.0], 2.0, 0);
        g.fill_path(&path, &AffineTransform::translation(3.0, 4.0));
        g.draw_glyphs(FONT, 14.0, GLYPHS);
        g.stroke_path(&path, &stroke, &ID);
        g.set_opacity(0.5);
        g.draw_image(
            IMAGE,
            r(1.0, 2.0, 30.0, 40.0),
            STRETCH,
            ResamplingQuality::High,
        );
        g.restore_state().unwrap();
    };
    frame(&mut list);
    let first = list.content_hash();
    syrp_rt::no_alloc(|| frame(&mut list));
    assert_eq!(list.content_hash(), first);
}

#[test]
fn b5_rectangle_outlines_lie_inside_the_rectangle() {
    let frame = filled(&record(|g| g.draw_rect(Rect::new(10, 10, 20, 20), 2)));
    assert_eq!(frame.as_view().fill_rule(), FillRule::EvenOdd);
    assert_eq!(frame.tight_bounds(), Some(r(10.0, 10.0, 20.0, 20.0)));
    assert!(frame.contains(Point::new(11.0, 20.0), 0.1));
    assert!(!frame.contains(Point::new(13.0, 20.0), 0.1));
    assert!(!frame.contains(Point::new(9.0, 20.0), 0.1));
    let ops = |thickness: f32| names(&record(|g| g.draw_rect(r(0.0, 0.0, 8.0, 20.0), thickness)));
    assert_eq!(ops(4.0), "fill_rect");
    assert_eq!(ops(3.9), "fill_path");
    assert_eq!([ops(0.0), ops(-1.0), ops(f32::NAN)], [""; 3]);
}

#[test]
fn b5_transforms_move_the_points_but_not_the_line_width_or_brush() {
    let gradient = ColourGradient::horizontal(colours::RED, 0.0, colours::BLUE, 9.0);
    let list = record(|g| {
        g.set_gradient_fill(&gradient);
        g.fill_path(&triangle(), &AffineTransform::scale(2.0, 2.0));
        g.stroke_path(
            &triangle(),
            &Stroke::new(3.0),
            &AffineTransform::scale(2.0, 2.0),
        );
    });
    let Some(Op::FillPath { path, brush, .. }) = list.get(0) else {
        panic!()
    };
    assert_eq!(path.bounds(), Some(r(0.0, 0.0, 18.0, 18.0)));
    assert_eq!(brush.kind(), gradient.to_brush().as_view().kind());
    let Some(Op::StrokePath { path, stroke, .. }) = list.get(1) else {
        panic!()
    };
    assert_eq!(path.bounds(), Some(r(0.0, 0.0, 18.0, 18.0)));
    assert_eq!(stroke.width(), 3.0);
}

#[test]
fn b5_dashed_lines_alternate_from_the_first_index() {
    let dashes = |lengths: &'static [f32], first| {
        let path = filled(&record(|g| {
            g.draw_dashed_line(line(0.0, 5.0, 10.0, 5.0), lengths, 2.0, first);
        }));
        (0..10)
            .map(|x| path.contains(Point::new(x as f32 + 0.5, 5.0), 0.1))
            .map(|on| if on { '#' } else { '.' })
            .collect::<String>()
    };
    assert_eq!(dashes(&[3.0, 2.0], 0), "###..###..");
    assert_eq!(dashes(&[3.0, 2.0], 1), "..###..###");
    assert_eq!(dashes(&[3.0, 2.0], 2), "###..###..");
    assert_eq!(dashes(&[1.0, 2.0, 3.0], 0), "#..###.##.");
    assert_eq!(dashes(&[], 0), "##########");
    assert_eq!(dashes(&[0.0, -1.0], 0), "##########");
}

#[test]
fn b5_image_opacity_follows_the_colour_and_set_opacity_syrp_choice() {
    let ops = |setup: Call| {
        names(&record(|g| {
            setup(g);
            g.draw_image(
                IMAGE,
                r(0.0, 0.0, 9.0, 9.0),
                STRETCH,
                ResamplingQuality::Low,
            );
        }))
    };
    assert_eq!(ops(|_| ()), "image");
    assert_eq!(
        ops(|g| g.set_colour(colours::RED.with_alpha(0.5))),
        "layer image pop"
    );
    assert_eq!(ops(|g| g.set_opacity(0.0)), "");
    assert_eq!(ops(|g| g.set_opacity(f32::NAN)), "");
    let gradient: Call = |g| {
        g.set_opacity(0.5);
        g.set_gradient_fill(&ColourGradient::horizontal(
            colours::RED,
            0.0,
            colours::BLUE,
            9.0,
        ));
    };
    assert_eq!(ops(gradient), "image");
}

#[test]
fn b5_shapes_without_size_or_outside_the_clip_record_nothing() {
    let list = record(|g| {
        g.draw_line(line(0.0, 0.0, 9.0, 9.0), 0.0);
        g.draw_ellipse(r(0.0, 0.0, 9.0, 9.0), 0.0);
        g.draw_dashed_line(line(0.0, 0.0, 9.0, 9.0), &[1.0], -1.0, 0);
        g.draw_horizontal_line(0, 5.0, 5.0);
        g.draw_vertical_line(0, 9.0, 5.0);
        g.fill_path(&Path::new(), &ID);
    });
    assert_eq!(names(&list), "");
    for (name, _, call) in CALLS {
        let mut list = DisplayList::new();
        call(&mut Graphics::new(&mut list, Rect::new(0, 0, 0, 0)));
        assert!(list.is_empty(), "{name}: {}", names(&list));
    }
}
