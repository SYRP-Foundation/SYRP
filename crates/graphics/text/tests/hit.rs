// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: hit testing and carets.
//!
//! See `glyphs` for the widths of the characters. Lines are 100 high.

mod common;
#[path = "common/glyphs.rs"]
mod glyphs;

use common::TestFont;
use common::layout::ligature;
use glyphs::{font, font_of};
use syrp_geom::{Justification, Point};
use syrp_gfx_api::Colour;
use syrp_text::{AttributedString, Font, FontOptions, GlyphArrangement, TextLayout};

/// 60, 70 and 50 wide, then 100, 90 and 50, then 60. The Hebrew letters are two bytes each.
const MIXED: &str = "ab אב a";

fn text_in(font: &Font, source: &str) -> AttributedString {
    let mut text = AttributedString::new();
    text.append(source, font, Colour::BLACK);
    text
}

fn layout(source: &str, width: f32) -> TextLayout {
    TextLayout::create(&text_in(&font(), source), width)
}

fn hit(layout: &TextLayout, x: f32, y: f32) -> Option<usize> {
    layout.glyph_index_at(Point::new(x, y))
}

fn caret_xs(layout: &TextLayout, indices: impl IntoIterator<Item = usize>) -> Vec<f32> {
    let xs = indices.into_iter().map(|at| layout.caret_position(at).0);
    xs.collect()
}

#[test]
fn b5_points_find_glyphs_in_the_order_they_are_drawn() {
    let layout = layout(MIXED, f32::INFINITY);
    let cluster = |x: f32| {
        let index = hit(&layout, x, 50.0)?;
        Some((index, layout.glyph(index).unwrap().cluster()))
    };
    assert_eq!(cluster(0.0), Some((0, 0)));
    assert_eq!(cluster(59.9), Some((0, 0)));
    assert_eq!(cluster(60.0), Some((1, 1)));
    // From the left: the second Hebrew letter, then the first.
    assert_eq!(cluster(181.0), Some((3, 5)));
    assert_eq!(cluster(281.0), Some((4, 3)));
    assert_eq!(cluster(371.0), Some((5, 7)));
    assert_eq!(cluster(479.0), Some((6, 8)));
    assert_eq!(cluster(480.0), None);
    assert_eq!(cluster(-0.1), None);
    assert_eq!(cluster(f32::NAN), None);
    assert_eq!(hit(&layout, 0.0, -0.1), None);
    assert_eq!(hit(&layout, 0.0, 100.0), None);
    assert!(layout.glyph(7).is_none());
}

#[test]
fn b5_points_find_the_line_they_are_on() {
    let mut text = text_in(&font(), "a a\nb");
    text.set_justification(Justification::RIGHT);
    text.set_line_spacing(10.0);
    let layout = TextLayout::create(&text, 100.0);
    // Lines of 60, 60 and 70, on the right. The space hangs over the end of the first.
    assert_eq!(hit(&layout, 9.0, 50.0), None);
    assert_eq!(hit(&layout, 10.0, 50.0), Some(0));
    assert_eq!(hit(&layout, 80.0, 50.0), Some(1));
    assert_eq!(hit(&layout, 10.0, 99.0), Some(0));
    assert_eq!(hit(&layout, 10.0, 105.0), None);
    assert_eq!(hit(&layout, 10.0, 110.0), Some(2));
    // The line break is a glyph without a width.
    assert_eq!(hit(&layout, 5.0, 270.0), Some(4));
}

#[test]
fn b5_carets_follow_the_visual_order_of_mixed_text() {
    let layout = layout(MIXED, f32::INFINITY);
    assert_eq!(layout.caret_position(0), (0.0, 0.0, 100.0));
    // Before the first Hebrew letter is at its right, and before the second in the middle.
    assert_eq!(
        caret_xs(&layout, [1, 2, 3, 5, 7, 8]),
        [60.0, 130.0, 370.0, 280.0, 370.0, 420.0]
    );
    // At the end, and past it.
    assert_eq!(caret_xs(&layout, [9, 10, usize::MAX]), [480.0; 3]);
    // Inside a character is before it.
    assert_eq!(caret_xs(&layout, [4, 6]), [370.0, 280.0]);
}

#[test]
fn b5_carets_in_right_to_left_text_go_left() {
    let layout = layout("אב a", f32::INFINITY);
    // From the left: a, the space, and the letters.
    assert_eq!(
        caret_xs(&layout, [0, 2, 4, 5, 6]),
        [300.0, 210.0, 110.0, 0.0, 60.0]
    );
    let hebrew = self::layout("אב", f32::INFINITY);
    assert_eq!(caret_xs(&hebrew, [0, 2, 4]), [190.0, 100.0, 0.0]);
}

#[test]
fn b5_carets_at_a_line_end_syrp_choice() {
    let mut text = text_in(&font(), "a a\n");
    text.set_justification(Justification::RIGHT);
    let layout = TextLayout::create(&text, 100.0);
    // After the space, where the line was broken, is the start of the next line.
    assert_eq!(layout.caret_position(1), (60.0, 0.0, 100.0));
    assert_eq!(layout.caret_position(2), (0.0, 100.0, 100.0));
    // Before the line break is at the end of its line, and after it on the empty one.
    assert_eq!(layout.caret_position(3), (60.0, 100.0, 100.0));
    assert_eq!(layout.caret_position(4), (60.0, 200.0, 100.0));
    // Lines that were left out are the end of the last one, with its space.
    let cut = TextLayout::create_with_max_height(&text, 100.0, 100.0);
    assert_eq!(cut.caret_position(2), (110.0, 0.0, 100.0));
    assert_eq!(cut.caret_position(3), (110.0, 0.0, 100.0));
    let nothing = TextLayout::create(&AttributedString::new(), 100.0);
    assert_eq!(nothing.caret_position(3), (0.0, 0.0, 0.0));
}

#[test]
fn b5_carets_divide_ligatures_and_not_clusters_syrp_choice() {
    // f is 60 wide, and one glyph of 90 stands for f and i.
    let test = TestFont::new("Test", "Regular", " fi\u{301}\u{E000}")
        .substitutions(vec![(b"liga", ligature(&[2, 3], 5))]);
    let font = font_of(&test, FontOptions::new());
    let layout = TextLayout::create(&text_in(&font, "fi f"), f32::INFINITY);
    assert_eq!(layout.glyph(0).unwrap().width(), 90.0);
    assert_eq!(caret_xs(&layout, 0..=4), [0.0, 45.0, 90.0, 140.0, 200.0]);
    // An accent is one character with the letter before it.
    let accent = TextLayout::create(&text_in(&font, "f\u{301}f"), f32::INFINITY);
    assert_eq!(caret_xs(&accent, 0..=4), [0.0, 0.0, 0.0, 60.0, 120.0]);
}

#[test]
fn b5_points_find_glyphs_of_an_arrangement() {
    let mut glyphs = GlyphArrangement::new();
    glyphs.add_line_of_text(&font(), MIXED, 10.0, 100.0);
    assert_eq!(glyphs.find_glyph_index_at(10.0, 20.0), Some(0));
    let hebrew = glyphs.find_glyph_index_at(200.0, 50.0).unwrap();
    assert_eq!(glyphs.glyph(hebrew).unwrap().char_range(), 5..7);
    assert_eq!(glyphs.find_glyph_index_at(150.0, 119.0), Some(2));
    for (x, y) in [(9.0, 50.0), (490.0, 50.0), (10.0, 19.0), (10.0, 120.0)] {
        assert_eq!(glyphs.find_glyph_index_at(x, y), None);
    }
    // The first of two that overlap.
    glyphs.move_range_of_glyphs(1..2, -30.0, 0.0);
    assert_eq!(glyphs.find_glyph_index_at(65.0, 50.0), Some(0));
    assert_eq!(glyphs.find_glyph_index_at(75.0, 50.0), Some(1));
}
