// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: text cut short, squashed and broken to fit.
//!
//! See `glyphs` for the widths of the characters.

mod common;
#[path = "common/glyphs.rs"]
mod glyphs;

use common::TestFont;
use glyphs::{font, font_of, r, shown, xs};
use syrp_geom::{Justification, Rect};
use syrp_text::{Font, FontCollection, FontOptions, GlyphArrangement};

fn scale(glyphs: &GlyphArrangement) -> f32 {
    glyphs.glyph(0).unwrap().font().options().horizontal_scale()
}

fn curtailed(text: &str, width: f32, ellipsis: bool) -> GlyphArrangement {
    let mut glyphs = GlyphArrangement::new();
    glyphs.add_curtailed_line_of_text(&font(), text, 10.0, 100.0, width, ellipsis);
    glyphs
}

fn fitted(text: &str, area: Rect<f32>, lines: usize, min_scale: f32) -> GlyphArrangement {
    let mut glyphs = GlyphArrangement::new();
    let place = Justification::TOP_LEFT;
    glyphs.add_fitted_text(&font(), text, area, place, lines, min_scale);
    glyphs
}

#[test]
fn b4_curtailed_lines_end_with_an_ellipsis() {
    let text = "aa aa";
    // The text is 290 wide. "aa…" is 200, and "aa a…" 310.
    assert_eq!(shown(text, &curtailed(text, 290.0, true)), ["aa aa"]);
    let cut = curtailed(text, 289.0, true);
    assert_eq!(shown(text, &cut), ["aa~"]);
    assert_eq!(xs(&cut), [10.0, 70.0, 130.0]);
    assert_eq!(cut.glyph(2).unwrap().char_range(), 2..2);
    assert_eq!(shown(text, &curtailed(text, 199.0, true)), ["a~"]);
    assert_eq!(shown(text, &curtailed(text, 80.0, true)), ["~"]);
    assert!(curtailed(text, 79.0, true).is_empty());
    // Spaces at the end do not make a line too wide.
    assert_eq!(shown("aa  ", &curtailed("aa  ", 120.0, true)), ["aa  "]);
}

#[test]
fn b4_curtailed_lines_without_an_ellipsis_just_stop() {
    let text = "aa aa";
    assert_eq!(shown(text, &curtailed(text, 289.0, false)), ["aa a"]);
    assert_eq!(shown(text, &curtailed(text, 60.0, false)), ["a"]);
    assert!(curtailed(text, 59.0, false).is_empty());
    assert!(curtailed(text, f32::NAN, false).is_empty());
}

#[test]
fn b4_a_font_without_an_ellipsis_shows_three_dots() {
    let font = font_of(&TestFont::new("Test", "Regular", " a."), FontOptions::new());
    let mut glyphs = GlyphArrangement::new();
    // A dot is 70 wide.
    glyphs.add_curtailed_line_of_text(&font, "aaaaaa", 0.0, 0.0, 330.0, true);
    assert_eq!(shown("aaaaaa", &glyphs), ["aa~~~"]);
}

#[test]
fn b4_the_ellipsis_of_right_to_left_text_is_on_the_left() {
    // Hebrew letters are 90 and 100 wide.
    let text = "אאאא";
    let cut = curtailed(text, 300.0, true);
    assert_eq!(shown(text, &cut), ["~אא"]);
    assert_eq!(cut.glyph(0).unwrap().x(), 10.0);
}

#[test]
fn b4_fitted_text_that_fits_is_left_alone() {
    let text = "  a a ";
    let mut glyphs = GlyphArrangement::new();
    let area = r(10.0, 20.0, 200.0, 300.0);
    glyphs.add_fitted_text(&font(), text, area, Justification::CENTRED, 3, 0.5);
    // Without the white space around it, the text is 170 by 100.
    assert_eq!(xs(&glyphs), [25.0, 85.0, 135.0]);
    assert_eq!(glyphs.glyph(0).unwrap().char_range(), 2..3);
    assert_eq!(glyphs.glyph(0).unwrap().y(), 200.0);
    assert_eq!(scale(&glyphs), 1.0);
}

#[test]
fn b4_fitted_text_uses_more_lines_before_it_is_squashed() {
    let text = "aa aa";
    let area = r(0.0, 0.0, 200.0, 250.0);
    let two = fitted(text, area, 2, 0.5);
    assert_eq!(
        (shown(text, &two), scale(&two)),
        (vec!["aa ".into(), "aa".into()], 1.0)
    );
    // There is one line only, or room for one only.
    for glyphs in [
        fitted(text, area, 1, 0.5),
        fitted(text, r(0.0, 0.0, 200.0, 199.0), 2, 0.5),
    ] {
        assert_eq!(shown(text, &glyphs), ["aa aa"]);
        assert!((scale(&glyphs) - 200.0 / 290.0).abs() < 1e-6);
    }
    assert_eq!(shown(text, &fitted(text, area, 0, 0.5)), ["aa aa"]);
}

#[test]
fn b4_fitted_text_is_squashed_no_more_than_needed_syrp_choice() {
    let text = "aaa bbb aa";
    // 610 wide. Broken after "aaa" the lines are 180 and 380, after "bbb" 440 and 120. The first
    // needs the least squashing for 330. At half the width, all of it would be one line.
    let area = r(0.0, 0.0, 330.0, 200.0);
    let glyphs = fitted(text, area, 2, 0.5);
    let squash = 330.0 / 380.0;
    assert_eq!(shown(text, &glyphs), ["aaa ", "bbb aa"]);
    assert!((scale(&glyphs) - squash).abs() < 1e-6, "{}", scale(&glyphs));
    let b = glyphs.glyph(5).unwrap();
    assert!((b.x() - 70.0 * squash).abs() < 1e-3);
    assert!((b.width() - 70.0 * squash).abs() < 1e-4);
    assert!(glyphs.bounding_box(.., false).right() <= 330.001);
}

#[test]
fn b4_fitted_text_adds_ellipsis_below_min_scale() {
    let text = "aa aa";
    // One line of 290 at 0.7 is 203 wide.
    let area = r(0.0, 0.0, 200.0, 100.0);
    let glyphs = fitted(text, area, 1, 0.7);
    assert_eq!(shown(text, &glyphs), ["aa~"]);
    assert_eq!(scale(&glyphs), 0.7);
    // 0 means 0.7, and 1 means not at all. A little less than 0.7 is enough here.
    assert_eq!(xs(&fitted(text, area, 1, 0.0)), xs(&glyphs));
    assert_eq!(scale(&fitted(text, area, 1, 1.0)), 1.0);
    assert_eq!(shown(text, &fitted(text, area, 1, 1.0)), ["aa~"]);
    assert_eq!(shown(text, &fitted(text, area, 1, 0.6)), ["aa aa"]);
    // Only the last line is cut short.
    let text = "  aa aa aa aa";
    let two = fitted(text, r(0.0, 0.0, 150.0, 200.0), 2, 1.0);
    assert_eq!(shown(text, &two), ["aa ", "a~"]);
    assert_eq!(two.glyph(4).unwrap().char_range(), 6..6);
}

#[test]
fn b4_fitted_text_breaks_words_only_at_the_least_scale_syrp_choice() {
    // One word of 360, in lines of 200 or of 250 when squashed.
    let area = r(0.0, 0.0, 200.0, 200.0);
    let glyphs = fitted("aaaaaa", area, 2, 0.8);
    assert_eq!(shown("aaaaaa", &glyphs), ["aaaa", "aa"]);
    assert_eq!(scale(&glyphs), 0.8);
    let whole = fitted("aaaaaa", area, 2, 0.5);
    assert_eq!(shown("aaaaaa", &whole), ["aaaaaa"]);
}

#[test]
fn b4_fitted_text_keeps_its_line_breaks_if_there_is_room_syrp_choice() {
    let text = "a\nb";
    let area = r(0.0, 0.0, 300.0, 200.0);
    assert_eq!(shown(text, &fitted(text, area, 2, 1.0)), ["a\n", "b"]);
    // In one line, a space is in the place of the line break.
    let one = fitted(text, area, 1, 1.0);
    assert_eq!(xs(&one), [0.0, 60.0, 110.0]);
    assert!(one.glyph(1).unwrap().is_whitespace());
}

#[test]
fn b4_fitted_text_is_placed_in_the_area() {
    let mut glyphs = GlyphArrangement::new();
    let area = r(10.0, 20.0, 200.0, 300.0);
    let place = Justification::BOTTOM_RIGHT;
    glyphs.add_fitted_text(&font(), "a a a", area, place, 2, 1.0);
    // "a a" is 170 wide. The space that ends the line hangs over the edge.
    assert_eq!(xs(&glyphs), [40.0, 100.0, 150.0, 210.0, 150.0]);
    assert_eq!(glyphs.bounding_box(.., false), r(40.0, 120.0, 170.0, 200.0));
}

#[test]
fn b4_there_is_nothing_to_fit_in_no_space() {
    assert!(fitted("a", r(0.0, 0.0, 0.0, 50.0), 1, 0.5).is_empty());
    assert!(fitted(" \n ", r(0.0, 0.0, 90.0, 50.0), 1, 0.5).is_empty());
    // Not even the ellipsis fits.
    assert!(fitted("aaa", r(0.0, 0.0, 40.0, 100.0), 1, 1.0).is_empty());
    // An area lower than a line still gets one.
    assert_eq!(fitted("a", r(0.0, 0.0, 90.0, 10.0), 3, 1.0).len(), 1);
    let nothing = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    for height in [0.0, 14.0] {
        let nothing = Font::new_in(FontOptions::new().with_height(height), &nothing);
        let mut glyphs = GlyphArrangement::new();
        let place = Justification::CENTRED;
        glyphs.add_fitted_text(&nothing, "a b", r(0.0, 0.0, 9.0, 9.0), place, 2, 0.0);
        assert!(glyphs.is_empty());
    }
}
