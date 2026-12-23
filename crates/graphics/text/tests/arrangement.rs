// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: glyph arrangements.
//!
//! See `glyphs` for the widths of the characters.

mod common;
#[path = "common/glyphs.rs"]
mod glyphs;

use common::TestFont;
use common::layout::{attached, ligature};
use glyphs::{font, font_of, r, shown, xs};
use syrp_geom::{Justification, Point, Rect};
use syrp_gfx::{ColourGradient, Graphics, PathQuery, colours};
use syrp_gfx_api::{BrushKind, DisplayList, Op};
use syrp_text::{Font, FontOptions, FontRegistry, GlyphArrangement};

const JUSTIFIED: Justification = Justification::HORIZONTALLY_JUSTIFIED;

fn line(text: &str) -> GlyphArrangement {
    let mut glyphs = GlyphArrangement::new();
    glyphs.add_line_of_text(&font(), text, 10.0, 100.0);
    glyphs
}

#[test]
fn b4_a_line_of_text_starts_at_its_point() {
    let glyphs = line("a b\na");
    assert_eq!(glyphs.len(), 5);
    // The line break takes no space.
    assert_eq!(xs(&glyphs), [10.0, 70.0, 120.0, 190.0, 190.0]);
    let b = glyphs.glyph(2).unwrap();
    assert_eq!((b.y(), b.width(), b.char_range()), (100.0, 70.0, 2..3));
    assert_eq!(b.bounds(), r(120.0, 20.0, 70.0, 100.0));
    assert_eq!(b.font(), &font_of_same(&b));
    let spaces: Vec<_> = glyphs.glyphs().map(|glyph| glyph.is_whitespace()).collect();
    assert_eq!(spaces, [false, true, false, true, false]);
    assert!(glyphs.glyph(5).is_none());
    // Text that reads right to left starts at the same place, with the last letter.
    let hebrew = line("אב ");
    assert_eq!(xs(&hebrew), [10.0, 60.0, 160.0]);
    assert_eq!(hebrew.glyph(0).unwrap().char_range(), 4..5);
}

/// The font of a glyph, looked up again.
fn font_of_same(glyph: &syrp_text::PositionedGlyph<'_>) -> Font {
    Font::new_in(glyph.font().options().clone(), glyph.font().collection())
}

#[test]
fn b4_a_glyph_knows_all_the_characters_it_stands_for() {
    let test = TestFont::new("Test", "Regular", "afi\u{301}\u{E000}")
        .substitutions(vec![(b"liga", ligature(&[2, 3], 5))])
        .positions(vec![(b"mark", attached(4, (100, 0), 1, (300, 700)))]);
    let mut glyphs = GlyphArrangement::new();
    let text = "fia\u{301}a";
    glyphs.add_line_of_text(&font_of(&test, FontOptions::new()), text, 0.0, 0.0);
    let ranges: Vec<_> = glyphs.glyphs().map(|glyph| glyph.char_range()).collect();
    assert_eq!(ranges, [0..2, 2..5, 2..5, 5..6]);
}

#[test]
fn b4_justified_text_is_broken_and_placed_in_the_width() {
    let text = "a a a a\nb";
    let add = |justification| {
        let mut glyphs = GlyphArrangement::new();
        glyphs.add_justified_text(&font(), text, 10.0, 100.0, 200.0, justification);
        glyphs
    };
    let left = add(Justification::LEFT);
    assert_eq!(shown(text, &left), ["a a ", "a a\n", "b"]);
    let ys: Vec<_> = [0, 4, 8].map(|index| left.glyph(index).unwrap().y()).into();
    assert_eq!(ys, [100.0, 200.0, 300.0]);
    let starts =
        |glyphs: &GlyphArrangement| [0, 4, 8].map(|index| glyphs.glyph(index).unwrap().x());
    assert_eq!(starts(&left), [10.0, 10.0, 10.0]);
    assert_eq!(starts(&add(Justification::RIGHT)), [40.0, 40.0, 140.0]);
    assert_eq!(
        starts(&add(Justification::HORIZONTALLY_CENTRED)),
        [25.0, 25.0, 75.0]
    );
    // Only the first line is not the last of a paragraph.
    let justified = add(JUSTIFIED);
    assert_eq!(xs(&justified)[..3], [10.0, 70.0, 150.0]);
    assert_eq!(xs(&justified)[4..7], [10.0, 70.0, 120.0]);

    let mut endless = GlyphArrangement::new();
    endless.add_justified_text(&font(), "a", 10.0, 0.0, f32::INFINITY, Justification::RIGHT);
    assert_eq!(xs(&endless), [10.0]);
}

#[test]
fn b4_ranges_of_glyphs_can_be_moved_and_removed() {
    let mut glyphs = line("aab");
    glyphs.move_range_of_glyphs(1..2, 5.0, -3.0);
    glyphs.move_range_of_glyphs(2..99, 1.0, 0.0);
    #[allow(clippy::reversed_empty_ranges, reason = "it is what is tested")]
    glyphs.move_range_of_glyphs(2..1, 1.0, 1.0);
    glyphs.move_range_of_glyphs(50.., 1.0, 1.0);
    assert_eq!(xs(&glyphs), [10.0, 75.0, 131.0]);
    assert_eq!(glyphs.glyph(1).unwrap().y(), 97.0);
    glyphs.remove_range_of_glyphs(..=1);
    assert_eq!(xs(&glyphs), [131.0]);
    let mut twice = glyphs.clone();
    twice.add_glyph_arrangement(&glyphs);
    assert_eq!(xs(&twice), [131.0, 131.0]);
    twice.clear();
    assert!(twice.is_empty());
}

#[test]
fn b4_stretching_scales_places_and_glyphs() {
    let mut glyphs = line("aaab");
    glyphs.stretch_range_of_glyphs(1..3, 0.5);
    assert_eq!(xs(&glyphs), [10.0, 70.0, 100.0, 190.0]);
    let look = |index: usize| {
        let glyph = glyphs.glyph(index).unwrap();
        (glyph.width(), glyph.font().options().horizontal_scale())
    };
    assert_eq!(
        [look(0), look(1), look(3)],
        [(60.0, 1.0), (30.0, 0.5), (70.0, 1.0)]
    );
    let before = glyphs.clone();
    for factor in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        glyphs.stretch_range_of_glyphs(.., factor);
    }
    assert_eq!(glyphs, before);
}

#[test]
fn b4_a_block_of_glyphs_is_moved_into_a_rectangle() {
    let mut glyphs = line("a a ");
    let mut second = line("b");
    second.move_range_of_glyphs(.., 0.0, 100.0);
    glyphs.add_glyph_arrangement(&second);
    // The block is 170 by 200, and the lines keep their places in it.
    glyphs.justify_glyphs(.., r(0.0, 0.0, 200.0, 220.0), Justification::BOTTOM_RIGHT);
    assert_eq!(xs(&glyphs), [30.0, 90.0, 140.0, 200.0, 30.0]);
    assert_eq!(glyphs.glyph(4).unwrap().y(), 200.0);
    // Each line fills the width, if it has spaces.
    glyphs.justify_glyphs(.., r(5.0, 0.0, 200.0, 220.0), JUSTIFIED);
    assert_eq!(xs(&glyphs), [5.0, 65.0, 145.0, 205.0, 5.0]);
    assert_eq!(glyphs.glyph(1).unwrap().width(), 80.0);
    assert_eq!(glyphs.bounding_box(.., false), r(5.0, 0.0, 200.0, 200.0));
}

#[test]
fn b4_bounding_boxes_can_leave_out_white_space() {
    let glyphs = line(" a ");
    assert_eq!(glyphs.bounding_box(.., true), r(10.0, 20.0, 160.0, 100.0));
    assert_eq!(glyphs.bounding_box(.., false), r(60.0, 20.0, 60.0, 100.0));
    assert_eq!(glyphs.bounding_box(1.., true), r(60.0, 20.0, 110.0, 100.0));
    assert_eq!(glyphs.bounding_box(..1, false), Rect::default());
    assert_eq!(
        GlyphArrangement::new().bounding_box(.., true),
        Rect::default()
    );
}

#[test]
fn b4_paths_have_the_outlines_of_the_typeface() {
    let font = font();
    let mut glyphs = GlyphArrangement::new();
    glyphs.add_line_of_text(&font, "a b", 200.0, 100.0);
    let path = glyphs.to_path();
    let bounds = |path: &syrp_gfx_api::Path| path.tight_bounds().unwrap();
    // From the left of a's box to the right of b's.
    assert_eq!(bounds(&path), r(210.0, 30.0, 140.0, 70.0));
    let a = glyphs.glyph(0).unwrap();
    let outline = a.typeface().glyph_outline(a.id(), 100.0, a.variations());
    let points = |path: &syrp_gfx_api::Path| path.as_view().points().to_vec();
    let moved = points(&outline).into_iter();
    let moved: Vec<_> = moved
        .map(|p| Point::new(p.x + 200.0, p.y + 100.0))
        .collect();
    assert_eq!(points(&path)[..moved.len()], moved);
    // Squashed glyphs have squashed outlines.
    glyphs.stretch_range_of_glyphs(.., 0.5);
    assert_eq!(bounds(&glyphs.to_path()), r(205.0, 30.0, 70.0, 70.0));
}

#[test]
fn b4_an_arrangement_is_drawn_with_the_current_fill() {
    let mut glyphs = line("ab");
    let test = TestFont::new("Test", "Regular", " ab");
    let underlined = font_of(&test, FontOptions::new().with_underline(true));
    glyphs.add_line_of_text(&underlined, "a", 10.0, 300.0);
    let mut list = DisplayList::new();
    let mut g = Graphics::new(&mut list, Rect::new(0, 0, 500, 500));
    g.set_gradient_fill(&ColourGradient::horizontal(
        colours::RED,
        0.0,
        colours::BLUE,
        9.0,
    ));
    let fonts = FontRegistry::new();
    glyphs.draw(&mut g, &fonts);
    drop(g);
    let mut drawn = Vec::new();
    for op in list.ops() {
        match op {
            Op::DrawGlyphs {
                font,
                glyphs,
                brush,
                ..
            } => {
                assert!(matches!(brush.kind(), BrushKind::Linear { .. }));
                let xs: Vec<_> = glyphs.iter().map(|glyph| glyph.origin().x).collect();
                drawn.push((font.raw(), xs));
            }
            Op::FillRect { rect, .. } => assert_eq!(rect, r(10.0, 310.0, 60.0, 5.0)),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(list.len(), 3);
    assert_eq!(drawn, [(1, vec![10.0, 70.0]), (2, vec![10.0])]);
}
