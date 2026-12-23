// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! WP-3.1-01 B5: tiled image fills and checkerboards.

use syrp_error::Diagnostic;
use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx::{FillType, Graphics, GraphicsError, PathExt, PathQuery, colours};
use syrp_gfx_api::{BrushKind, DisplayList, FontHandle, Glyph, ImageHandle, Op, Path, Stroke};

#[global_allocator]
static ALLOC: syrp_rt::GuardedAllocator = syrp_rt::GuardedAllocator;

const ID: AffineTransform = AffineTransform::IDENTITY;
const IMAGE: ImageHandle = ImageHandle::from_raw(7);

fn r(x: f32, y: f32, w: f32, h: f32) -> Rect<f32> {
    Rect::new(x, y, w, h)
}

/// Records into a new list with a 100 by 100 clip.
fn record(f: impl FnOnce(&mut Graphics<'_>)) -> DisplayList {
    let mut list = DisplayList::new();
    f(&mut Graphics::new(&mut list, Rect::new(0, 0, 100, 100)));
    list
}

fn names(list: &DisplayList) -> String {
    let name = |op| match op {
        Op::FillPath { .. } => "fill_path",
        Op::DrawImage { .. } => "image",
        Op::PushClipRect { .. } => "clip_rect",
        Op::PushClipPath { .. } => "clip_path",
        Op::PushTransform { .. } => "transform",
        Op::PushLayer { .. } => "layer",
        Op::Pop => "pop",
        _ => "other",
    };
    list.ops().map(name).collect::<Vec<_>>().join(" ")
}

fn tiles(width: f32, height: f32, transform: AffineTransform) -> FillType {
    FillType::from_tiled_image(IMAGE, transform).with_tile_size(width, height)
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

/// Every call that repeats a cell, with the ops it records.
const CALLS: &[(&str, &str, Call)] = &[
    ("fill_checker_board", "fill_path fill_path", |g| {
        g.fill_checker_board(
            r(1.0, 2.0, 30.0, 40.0),
            8.0,
            9.0,
            colours::WHITE,
            colours::GREY,
        );
    }),
    (
        "fill_rect_tiled",
        "clip_rect layer transform image image image image pop pop pop",
        |g| {
            let fill = tiles(8.0, 8.0, AffineTransform::translation(4.0, 4.0));
            g.set_fill_type(&fill.with_opacity(0.5)).unwrap();
            g.fill_rect(r(6.0, 6.0, 9.0, 9.0));
        },
    ),
    (
        "fill_path_tiled",
        "clip_path image image image image pop",
        |g| {
            g.set_fill_type(&tiles(8.0, 8.0, ID)).unwrap();
            g.fill_path(&triangle(), &ID);
        },
    ),
    (
        "stroke_path_tiled",
        "clip_path image image image image pop",
        |g| {
            g.set_fill_type(&tiles(8.0, 8.0, ID)).unwrap();
            g.stroke_path(
                &triangle(),
                &Stroke::new(1.0),
                &AffineTransform::translation(1.0, 1.0),
            );
        },
    ),
];

#[test]
fn b5_tiled_calls_record_the_documented_ops() {
    for (name, ops, call) in CALLS {
        assert_eq!(names(&record(call)), *ops, "{name}");
        let mut list = DisplayList::new();
        call(&mut Graphics::new(&mut list, Rect::new(0, 0, 0, 0)));
        assert!(list.is_empty(), "{name}: {}", names(&list));
    }
}

/// Set `SYRP_REGEN_GOLDEN=1` to write the file again after an intended change.
#[test]
fn b5_tiled_calls_keep_their_content_hash() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/tile_hashes.txt");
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
fn b5_recording_tiles_again_does_not_allocate() {
    let fill = tiles(8.0, 8.0, AffineTransform::scale(2.0, 2.0)).with_opacity(0.5);
    let mut list = DisplayList::new();
    let frame = |list: &mut DisplayList| {
        list.clear();
        let mut g = Graphics::new(list, Rect::new(0, 0, 100, 100));
        g.fill_checker_board(
            r(1.0, 2.0, 30.0, 40.0),
            8.0,
            9.0,
            colours::WHITE,
            colours::GREY,
        );
        g.set_fill_type(&fill).unwrap();
        g.fill_ellipse(r(1.0, 2.0, 30.0, 40.0));
    };
    frame(&mut list);
    let first = list.content_hash();
    syrp_rt::no_alloc(|| frame(&mut list));
    assert_eq!(list.content_hash(), first);
}

#[test]
fn b5_checkerboards_without_square_size_record_nothing() {
    let list = record(|g| {
        g.fill_checker_board(r(0.0, 0.0, 9.0, 9.0), 0.0, 4.0, colours::RED, colours::BLUE);
    });
    assert!(list.is_empty());
}

#[test]
fn b5_checkerboards_alternate_and_stay_inside_the_area() {
    let list = record(|g| {
        g.fill_checker_board(
            r(1.0, 1.0, 5.0, 3.0),
            2.0,
            2.0,
            colours::WHITE,
            colours::GREY,
        );
        g.fill_all();
    });
    let at = |i: usize, x: f32, y: f32| {
        let Some(Op::FillPath { path, .. }) = list.get(i) else {
            panic!()
        };
        path.contains(Point::new(x, y), 0.1)
    };
    let rows: Vec<String> = (0..5)
        .map(|y| {
            (0..7)
                .map(|x| (x as f32 + 0.5, y as f32 + 0.5))
                .map(|(x, y)| match (at(0, x, y), at(1, x, y)) {
                    (true, false) => 'a',
                    (false, true) => 'b',
                    (false, false) => '.',
                    _ => '!',
                })
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        [".......", ".aabba.", ".aabba.", ".bbaab.", "......."]
    );
    // The fill set before is still there.
    let Some(Op::FillRect { brush, .. }) = list.get(2) else {
        panic!()
    };
    assert_eq!(brush.kind(), BrushKind::Solid(colours::BLACK));
}

#[test]
fn b5_checkerboards_record_only_the_visible_squares() {
    let list = record(|g| {
        let everywhere = r(-1e6, -1e6, 2e6, 2e6);
        g.fill_checker_board(everywhere, 10.0, 10.0, colours::WHITE, colours::GREY);
        assert_eq!(g.error(), None);
    });
    let Some(Op::FillPath { path, .. }) = list.get(0) else {
        panic!()
    };
    assert_eq!(path.bounds(), Some(r(0.0, 0.0, 100.0, 100.0)));
}

#[test]
fn b5_tiles_cover_the_shape_and_nothing_else() {
    let list = record(|g| {
        let fill = tiles(8.0, 4.0, AffineTransform::translation(2.0, 0.0));
        g.set_fill_type(&fill).unwrap();
        g.fill_rect(r(3.0, 5.0, 10.0, 2.0));
    });
    let dests: Vec<Rect<f32>> = list
        .ops()
        .filter_map(|op| match op {
            Op::DrawImage { dest, .. } => Some(dest),
            _ => None,
        })
        .collect();
    assert_eq!(dests, [r(0.0, 4.0, 8.0, 4.0), r(8.0, 4.0, 8.0, 4.0)]);
}

#[test]
fn b5_unusable_tiles_are_refused_and_the_fill_stays() {
    let list = record(|g| {
        g.set_colour(colours::RED);
        let unsized_tile = FillType::from_tiled_image(IMAGE, ID);
        let flat = tiles(8.0, 8.0, AffineTransform::scale(0.0, 1.0));
        for fill in [unsized_tile, flat] {
            let error = g.set_fill_type(&fill).unwrap_err();
            assert_eq!(error, GraphicsError::UnusableTile);
            assert_eq!(error.code().as_str(), "SYRP-GFX-0152");
        }
        g.fill_all();
    });
    let Some(Op::FillRect { brush, .. }) = list.get(0) else {
        panic!()
    };
    assert_eq!(brush.kind(), BrushKind::Solid(colours::RED));
}

#[test]
fn b5_too_many_tiles_draw_nothing_and_report_it() {
    let list = record(|g| {
        g.set_fill_type(&tiles(0.1, 0.1, ID)).unwrap();
        g.fill_all();
        let error = g.error().unwrap();
        assert_eq!(error, GraphicsError::TooManyTiles);
        assert_eq!(error.code().as_str(), "SYRP-GFX-0153");
    });
    assert!(list.is_empty());
}

#[test]
fn b5_glyphs_with_a_tiled_fill_draw_nothing_and_report_it() {
    let list = record(|g| {
        g.set_fill_type(&tiles(8.0, 8.0, ID)).unwrap();
        g.draw_glyphs(FontHandle::from_raw(1), 14.0, &[]);
        assert_eq!(g.error(), None);
        let glyph = Glyph::new(5, Point::new(1.0, 20.0));
        g.draw_glyphs(FontHandle::from_raw(1), 14.0, &[glyph]);
        let error = g.error().unwrap();
        assert_eq!(error, GraphicsError::TiledGlyphs);
        assert_eq!(error.code().as_str(), "SYRP-GFX-0154");
    });
    assert!(list.is_empty());
}
