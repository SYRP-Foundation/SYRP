// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: measurement and justification.
//!
//! Glyph `n` of a test font is `400 + 100 * n` units wide and an em is 1000 units, so with a
//! point height of 100 a glyph is `40 + 10 * n` pixels wide.

mod common;

use common::TestFont;
use common::layout::{attached, kerning, ligature};
use syrp_geom::Justification as J;
use syrp_text::{
    Direction, Font, FontCollection, FontOptions, Line, ShapedParagraph, break_lines, shape,
};

/// Glyphs: 1 space (50 wide), 2 a (60), 3 b (70), 4 alef (80), 5 the accent, 6 the ab ligature.
fn font() -> Font {
    let test = TestFont::new("Test", "Regular", " abא\u{301}\u{E000}")
        .substitutions(vec![(b"liga", ligature(&[2, 3], 6))])
        .positions(vec![
            (b"kern", kerning(3, 2, -100)),
            (b"mark", attached(5, (100, 0), 2, (200, 300))),
        ]);
    let fonts = FontCollection::from_fonts([test.build()]).unwrap();
    let options = FontOptions::new().with_name("Test");
    Font::new_in(options.with_point_height(100.0), &fonts)
}

fn only_line(text: &str) -> Line {
    let paragraph = ShapedParagraph::new(&font(), text, Direction::Auto, None);
    let mut lines = break_lines(&paragraph, f32::INFINITY);
    assert_eq!(lines.len(), 1);
    lines.remove(0)
}

/// The rounded offsets of a line in an area 400 pixels wide.
fn offsets(text: &str, justification: J) -> Vec<f32> {
    let offsets = only_line(text).glyph_offsets(400.0, justification);
    offsets.into_iter().map(f32::round).collect()
}

#[test]
fn b5_a_strings_width_is_the_sum_of_its_shaped_advances() {
    let font = font();
    // The ligature is 100 wide, and b before a 60.
    assert_eq!(font.string_width("ab"), 100.0);
    assert_eq!(font.string_width("ba"), 120.0);
    assert_eq!(font.string_width(" a "), 160.0);
    assert_eq!(font.string_width("a\nb"), 130.0);
    for text in ["ab ba", "a\u{301}bb", "", "  a "] {
        let shaped = shape(&font, text, Direction::Auto, None, None);
        assert_eq!(font.string_width(text), shaped.width(), "{text:?}");
    }
    assert_eq!(font.with_point_height(50.0).string_width("ab"), 50.0);
}

#[test]
fn b5_the_width_of_mixed_directions_is_that_of_its_line() {
    let text = "ab אא ba א";
    assert_eq!(font().string_width(text), only_line(text).width());
    assert_eq!(
        font().string_width(text),
        100.0 + 160.0 + 120.0 + 80.0 + 150.0
    );
}

#[test]
fn b5_glyph_positions_start_at_zero_and_end_at_the_width() {
    let font = font();
    let positions = font.glyph_positions("ba\u{301}ab");
    let found: Vec<_> = (positions.iter())
        .map(|(glyph, x)| (glyph.id().to_u32(), glyph.cluster(), x.round()))
        .collect();
    // The accent is drawn 10 pixels into the a, which starts at 60.
    assert_eq!(
        found,
        [(3, 0, 0.0), (2, 1, 60.0), (5, 1, 70.0), (6, 4, 120.0)]
    );
    let (last, x) = positions[3];
    assert_eq!(x + last.advance(), font.string_width("ba\u{301}ab"));
    assert_eq!(font.glyph_positions(""), []);
}

#[test]
fn b5_lines_go_left_right_or_to_the_middle() {
    // "a a" is 170 wide.
    assert_eq!(offsets("a a", J::LEFT), [0.0, 60.0, 110.0]);
    assert_eq!(offsets("a a", J::TOP), [0.0, 60.0, 110.0]);
    assert_eq!(offsets("a a", J::RIGHT), [230.0, 290.0, 340.0]);
    assert_eq!(offsets("a a", J::CENTRED), [115.0, 175.0, 225.0]);
    // White space at the end does not move the words.
    assert_eq!(offsets("a a  ", J::RIGHT)[..3], [230.0, 290.0, 340.0]);
    // A line that is too wide reaches out on the other side, or on both.
    let line = only_line("aa");
    assert_eq!(line.glyph_offsets(100.0, J::RIGHT), [-20.0, 40.0]);
    assert_eq!(
        line.glyph_offsets(100.0, J::HORIZONTALLY_CENTRED),
        [-10.0, 50.0]
    );
}

#[test]
fn b5_justified_lines_share_the_width_between_the_spaces() {
    let justified = J::HORIZONTALLY_JUSTIFIED;
    // "a a a" is 280 wide, so each space gets 60 more.
    assert_eq!(
        offsets("a a a", justified),
        [0.0, 60.0, 170.0, 230.0, 340.0]
    );
    // The last word still ends at the edge with white space after it.
    assert_eq!(offsets("a a a ", justified)[4..], [340.0, 400.0]);
    // Two spaces are two gaps, and those before the first word are none.
    assert_eq!(
        offsets(" a  a", justified),
        [0.0, 50.0, 110.0, 225.0, 340.0]
    );
    // The accent stays on its letter.
    assert_eq!(offsets("a a\u{301}", justified), [0.0, 60.0, 340.0, 350.0]);
}

#[test]
fn b5_justified_lines_that_cannot_stretch_start_at_their_edge_syrp_choice() {
    let justified = J::HORIZONTALLY_JUSTIFIED;
    assert_eq!(offsets("aa", justified), [0.0, 60.0]);
    assert_eq!(offsets("אא", justified), [240.0, 320.0]);
    let line = only_line("a a");
    assert_eq!(line.glyph_offsets(100.0, justified), [0.0, 60.0, 110.0]);
}

#[test]
fn b5_right_to_left_lines_hang_their_spaces_on_the_left() {
    assert_eq!(offsets("אא ", J::LEFT), [-50.0, 0.0, 80.0]);
    assert_eq!(offsets("אא ", J::RIGHT), [190.0, 240.0, 320.0]);
    // Two letters and a space are 210 wide.
    let justified = offsets("א א ", J::HORIZONTALLY_JUSTIFIED);
    assert_eq!(justified, [-50.0, 0.0, 80.0, 320.0]);
}
