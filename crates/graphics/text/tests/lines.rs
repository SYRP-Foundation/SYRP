// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: text in both directions. B4: line breaking.
//!
//! Glyph `n` of a test font is `400 + 100 * n` units wide and an em is 1000 units, so with a
//! point height of 100 a glyph is `40 + 10 * n` pixels wide.

mod common;

use common::TestFont;
use common::layout::{kerning, ligature, single};
use icu_properties::CodePointMapData;
use icu_properties::props::BidiClass;
use syrp_text::{
    Direction, Font, FontCollection, FontOptions, GlyphId, Line, ShapedParagraph, ShapedRun,
    break_lines,
};
use unicode_bidi::BidiInfo;

const LTR: Direction = Direction::LeftToRight;
const RTL: Direction = Direction::RightToLeft;

fn font(test: TestFont) -> Font {
    let fonts = FontCollection::from_fonts([test.build()]).unwrap();
    let options = FontOptions::new().with_name("Test");
    Font::new_in(options.with_point_height(100.0), &fonts)
}

/// A font where every character has a glyph and nothing joins.
fn plain() -> Font {
    font(TestFont::new(
        "Test",
        "Regular",
        " abcאבגسل12()[]٣,-\u{202B}",
    ))
}

fn lines(font: &Font, text: &str, direction: Direction, max_width: f32) -> Vec<Line> {
    break_lines(
        &ShapedParagraph::new(font, text, direction, None),
        max_width,
    )
}

/// The characters behind the glyphs, in the order they are drawn.
fn drawn(text: &str, run: &ShapedRun) -> String {
    let clusters = run.glyphs().iter().map(|glyph| glyph.cluster());
    clusters
        .filter_map(|at| text[at..].chars().next())
        .collect()
}

/// The text as one line, in the order it is drawn.
fn one_line(text: &str, direction: Direction) -> String {
    let lines = lines(&plain(), text, direction, f32::INFINITY);
    assert_eq!(lines.len(), 1);
    drawn(text, lines[0].shaped())
}

/// The text of each line, without the white space at its end.
fn contents(font: &Font, text: &str, max_width: f32) -> Vec<String> {
    let lines = lines(font, text, Direction::Auto, max_width);
    let text = lines
        .iter()
        .map(|line| text[line.content_range()].to_owned());
    text.collect()
}

/// Without the characters that only steer the bidi algorithm.
fn visible(drawn: &str) -> String {
    let steers = |c| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    drawn.replace(steers, "")
}

/// A small generator, so that a failure can be repeated.
fn random_texts(alphabet: &str, count: u32) -> impl Iterator<Item = String> {
    let alphabet: Vec<char> = alphabet.chars().collect();
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as usize % below
    };
    (0..count).map(move |_| {
        let length = next(24);
        (0..length)
            .map(|_| alphabet[next(alphabet.len())])
            .collect()
    })
}

#[test]
fn b3_hebrew_and_arabic_in_a_latin_paragraph_are_turned_round() {
    assert_eq!(one_line("ab אבג c", Direction::Auto), "ab גבא c");
    assert_eq!(one_line("ab سل c", Direction::Auto), "ab لس c");
    // Neighbouring words turn round together.
    assert_eq!(one_line("a אב גא c", Direction::Auto), "a אג בא c");
}

#[test]
fn b3_numbers_inside_right_to_left_text_stay_left_to_right() {
    assert_eq!(one_line("אב 12 ג", Direction::Auto), "ג 12 בא");
    assert_eq!(one_line("a אב 12 c", Direction::Auto), "a 12 בא c");
    assert_eq!(one_line("سل ٣٣", Direction::Auto), "٣٣ لس");
}

#[test]
fn b3_nested_embeddings_follow_their_own_direction() {
    // Latin, in it Hebrew that is forced to hold more Latin and a number.
    let text = "a \u{202B}אב bc 12 ג\u{202C} c";
    assert_eq!(visible(&one_line(text, Direction::Auto)), "a ג bc 12 בא c");
    // An isolate does not change the text around it.
    assert_eq!(
        visible(&one_line("אב \u{2066}a, b\u{2069} ג", Direction::Auto)),
        "ג a, b בא"
    );
}

#[test]
fn b3_brackets_are_mirrored_in_right_to_left_text() {
    let font = plain();
    let glyphs = |text| {
        let lines = lines(&font, text, Direction::Auto, f32::INFINITY);
        let glyphs = lines[0].shaped().glyphs().iter().map(|glyph| glyph.id());
        glyphs.collect::<Vec<_>>()
    };
    let glyph = |c| font.typeface().unwrap().glyph_for_char(c).unwrap();
    // Drawn from the left: an opening bracket, the letter, a closing bracket, the letter.
    assert_eq!(glyphs("א(ב)"), ['(', 'ב', ')', 'א'].map(glyph));
    assert_eq!(glyphs("a[ב]"), ['a', '[', 'ב', ']'].map(glyph));
}

#[test]
fn b3_each_paragraph_takes_its_direction_from_its_first_strong_letter() {
    let text = "a ב\nא b\n12\n";
    let directions = |direction| {
        let lines = lines(&plain(), text, direction, f32::INFINITY);
        lines
            .iter()
            .map(|l| l.shaped().direction())
            .collect::<Vec<_>>()
    };
    assert_eq!(directions(Direction::Auto), [LTR, RTL, LTR, LTR]);
    assert_eq!(directions(RTL), [RTL; 4]);
    assert_eq!(one_line("a, b", RTL), "a, b");
    assert_eq!(one_line("a, ב", LTR), "a, ב");
    assert_eq!(one_line("a, ב", RTL), "ב ,a");
}

#[test]
fn b3_runs_say_which_way_they_read() {
    let text = "ab אב";
    let lines = lines(&plain(), text, Direction::Auto, f32::INFINITY);
    let runs: Vec<_> = (lines[0].shaped().runs())
        .map(|run| (&text[run.text_range()], run.direction()))
        .collect();
    assert_eq!(runs, [("ab ", LTR), ("אב", RTL)]);
}

#[test]
fn b3_drawing_order_is_that_of_the_bidi_algorithm() {
    let classes = CodePointMapData::<BidiClass>::new();
    let font = plain();
    for text in random_texts(
        "abאבس12٣ (),-\t\u{202B}\u{202A}\u{202C}\u{2067}\u{2069}",
        1000,
    ) {
        for direction in [Direction::Auto, LTR, RTL] {
            let base = match direction {
                Direction::Auto => None,
                LTR => Some(unicode_bidi::Level::ltr()),
                _ => Some(unicode_bidi::Level::rtl()),
            };
            let info = BidiInfo::new_with_data_source(&classes, &text, base);
            let Some(paragraph) = info.paragraphs.first() else {
                continue;
            };
            // Not `reorder_line`, which leaves out the rule for tabs in text of one level.
            let (levels, runs) = info.visual_runs(paragraph, 0..text.len());
            let runs = runs
                .into_iter()
                .map(|run| match levels[run.start].is_rtl() {
                    true => text[run].chars().rev().collect(),
                    false => text[run].to_owned(),
                });
            let expected: String = runs.collect();
            let lines = lines(&font, &text, direction, f32::INFINITY);
            assert_eq!(
                visible(&drawn(&text, lines[0].shaped())),
                visible(&expected),
                "{text:?} {direction:?}"
            );
        }
    }
}

#[test]
fn b4_lines_break_at_the_last_opportunity_that_fits() {
    // Glyphs: 1 space (50 wide), 2 a (60), 3 b (70), 4 the hyphen (80).
    let font = font(TestFont::new("Test", "Regular", " ab-"));
    // "aa aa" is 290 wide.
    assert_eq!(contents(&font, "aa aa aa", 290.0), ["aa aa", "aa"]);
    assert_eq!(contents(&font, "aa aa aa", 289.0), ["aa", "aa", "aa"]);
    assert_eq!(contents(&font, "aa aa aa", 1000.0), ["aa aa aa"]);
    assert_eq!(contents(&font, "aa-bb", 260.0), ["aa-", "bb"]);
}

#[test]
fn b4_text_without_spaces_breaks_by_unicodes_rules() {
    // Every glyph is 60 to 90 wide.
    let han = font(TestFont::new("Test", "Regular", " 漢字、"));
    // A line cannot start with a comma.
    assert_eq!(contents(&han, "漢字、漢", 150.0), ["漢", "字、", "漢"]);
    let nbsp = font(TestFont::new("Test", "Regular", " a\u{A0}"));
    assert_eq!(contents(&nbsp, "a a\u{A0}a", 200.0), ["a", "a\u{A0}a"]);
    // Two Thai words, "language" and "Thai".
    let thai = font(TestFont::new("Test", "Regular", "ภาษไทย"));
    assert_eq!(contents(&thai, "ภาษาไทย", 400.0), ["ภาษา", "ไทย"]);
}

#[test]
fn b4_a_word_wider_than_the_line_breaks_between_characters() {
    let font = font(TestFont::new("Test", "Regular", " ab\u{301}"));
    assert_eq!(
        contents(&font, "a bbbbb a", 150.0),
        ["a", "bb", "bb", "b", "a"]
    );
    // Never between a letter and its accent, and at least one character a line.
    let accented = "b\u{301}b\u{301}";
    let expected = ["b\u{301}", "b\u{301}"];
    for width in [0.0, -5.0, f32::NAN, 100.0] {
        assert_eq!(contents(&font, accented, width), expected);
    }
}

#[test]
fn b4_a_break_never_splits_a_ligature() {
    let test = TestFont::new("Test", "Regular", " fi\u{E000}");
    let font = font(test.substitutions(vec![(b"liga", ligature(&[2, 3], 4))]));
    assert_eq!(contents(&font, "ffifi", 100.0), ["f", "fi", "fi"]);
}

#[test]
fn b4_spaces_at_the_end_of_a_line_hang_syrp_choice() {
    let font = font(TestFont::new("Test", "Regular", " a"));
    let text = "aa   aa ";
    let broken = lines(&font, text, Direction::Auto, 120.0);
    let widths: Vec<_> = broken
        .iter()
        .map(|l| (l.width(), l.trailing_width()))
        .collect();
    assert_eq!(widths, [(120.0, 150.0), (120.0, 50.0)]);
    assert_eq!(
        (broken[0].text_range(), broken[0].content_range()),
        (0..5, 0..2)
    );
    assert_eq!(
        (broken[1].text_range(), broken[1].content_range()),
        (5..8, 5..7)
    );
    assert_eq!(broken[0].shaped().width(), 270.0);
    // Spaces at the start of the text count.
    assert_eq!(
        lines(&font, "  a", Direction::Auto, 200.0)[0].width(),
        160.0
    );
}

#[test]
fn b4_spaces_at_the_end_go_to_the_paragraphs_far_side() {
    let text = "אב a  ";
    let broken = lines(&plain(), text, Direction::Auto, f32::INFINITY);
    assert_eq!(drawn(text, broken[0].shaped()), "  a בא");
    // Right-to-left words at the end of a line in a Latin paragraph.
    let text = "a אב בא";
    let broken = lines(&plain(), text, Direction::Auto, 400.0);
    assert_eq!(broken.len(), 2);
    assert_eq!(drawn(text, broken[0].shaped()), "a בא ");
    assert_eq!(drawn(text, broken[1].shaped()), "אב");
}

#[test]
fn b4_line_breaks_in_the_text_always_end_a_line() {
    let font = font(TestFont::new("Test", "Regular", " a"));
    let all = contents(
        &font,
        "a\na\r\na\ra\u{85}a\u{2028}a\u{2029}a\u{B}a\u{C}a",
        f32::INFINITY,
    );
    assert_eq!(all, ["a"; 9]);
    assert_eq!(contents(&font, "a\n\n a", 1000.0), ["a", "", " a"]);
    let broken = lines(&font, "a\r\na", Direction::Auto, 1000.0);
    assert_eq!(
        (broken[0].text_range(), broken[1].text_range()),
        (0..3, 3..4)
    );
    // The same without glyphs for them, and without any font.
    let bare = self::font(TestFont::new("Test", "Regular", "a"));
    assert_eq!(
        contents(&bare, "\n\na\n\na", 1000.0),
        ["", "", "a", "", "a"]
    );
    let nothing = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    let nothing = Font::new_in(FontOptions::new(), &nothing);
    assert_eq!(contents(&nothing, "a\n\nb", 1000.0), ["a", "", "b"]);
}

#[test]
fn b4_a_line_break_at_the_end_leaves_an_empty_line_syrp_choice() {
    let font = font(TestFont::new("Test", "Regular", " a"));
    assert_eq!(contents(&font, "", 100.0), [""]);
    assert_eq!(contents(&font, "a\n", 100.0), ["a", ""]);
    let broken = lines(&font, "a\n", Direction::Auto, 100.0);
    assert_eq!(broken[1].text_range(), 2..2);
    assert_eq!(
        (broken[1].width(), broken[1].shaped().glyphs().len()),
        (0.0, 0)
    );
}

#[test]
fn b4_a_cut_between_kerned_letters_shapes_them_again() {
    // Glyphs: 1 space, 2 a, 3 b. An a before a b is 40 pixels narrower.
    let test = TestFont::new("Test", "Regular", " ab");
    let font = font(test.positions(vec![(b"kern", kerning(2, 3, -400))]));
    let broken = lines(&font, "aab", Direction::Auto, 150.0);
    // All of "aab" is 150 wide with its kerning.
    assert_eq!(broken.len(), 1);
    // "aa" alone is 120 wide, though it is only 80 before the b.
    let broken = lines(&font, "aab", Direction::Auto, 100.0);
    let widths: Vec<_> = broken.iter().map(|l| (l.text_range(), l.width())).collect();
    assert_eq!(widths, [(0..1, 60.0), (1..3, 90.0)]);
}

#[test]
fn b4_arabic_letters_stay_joined_across_a_cut() {
    // Glyphs: 1 beh, then its initial, medial and final forms.
    let test = TestFont::new("Test", "Regular", "ب\u{E000}\u{E001}\u{E002}").substitutions(vec![
        (b"fina", single(1, 4)),
        (b"init", single(1, 2)),
        (b"medi", single(1, 3)),
    ]);
    let broken = lines(&font(test), "ببب", Direction::Auto, 140.0);
    let glyphs: Vec<Vec<_>> = (broken.iter())
        .map(|line| line.shaped().glyphs().iter().map(|g| g.id()).collect())
        .collect();
    let id = GlyphId::new;
    assert_eq!(glyphs, [vec![id(3), id(2)], vec![id(4)]]);
}

#[test]
fn b4_every_line_keeps_the_rules_for_any_text() {
    let test = TestFont::new("Test", "Regular", " fixאבسل12-\u{301}\u{E000}")
        .substitutions(vec![(b"liga", ligature(&[2, 3], 13))])
        .positions(vec![(b"kern", kerning(2, 4, -300))]);
    let font = font(test);
    for text in random_texts("ffiixx   אבسل12-\u{301}\n", 500) {
        let paragraph = ShapedParagraph::new(&font, &text, Direction::Auto, None);
        for max_width in [0.0, 150.0, 333.0, 700.0] {
            let broken = break_lines(&paragraph, max_width);
            let mut end = 0;
            for line in &broken {
                let range = line.text_range();
                assert_eq!(range.start, end, "{text:?}");
                end = range.end;
                let glyphs = line.shaped().glyphs();
                assert!(
                    glyphs.iter().all(|g| range.contains(&g.cluster())),
                    "{text:?}"
                );
                let all = line.width() + line.trailing_width();
                assert!((all - line.shaped().width()).abs() < 0.01, "{text:?}");
                let content = &text[line.content_range()];
                let characters = content.chars().filter(|c| *c != '\u{301}').count();
                assert!(
                    line.width() <= max_width * 1.0001
                        || characters <= 1
                        || content.starts_with("fi"),
                    "{text:?} at {max_width}: {line:?}"
                );
            }
            assert_eq!(end, text.len());
        }
    }
}
