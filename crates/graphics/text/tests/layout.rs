// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: attributed text in lines.
//!
//! Glyph `n` of a test font is `400 + 100 * n` units wide and an em is 1000 units, so with a
//! point height of 100 a glyph is `40 + 10 * n` pixels wide. Fonts reach 80 up and 20 down.

mod common;

use common::TestFont;
use common::layout::{kerning, ligature, single};
use syrp_gfx_api::Colour;
use syrp_text::{
    AttributedString, Direction, Font, FontCollection, FontOptions, FontRegistry, LayoutLine,
    ShapedParagraph, TextLayout, WordWrap, break_lines,
};

const RED: Colour = Colour::from_rgba(255, 0, 0, 255);
const BLUE: Colour = Colour::from_rgba(0, 0, 255, 255);

fn collection(fonts: &[TestFont]) -> FontCollection {
    FontCollection::from_fonts(fonts.iter().map(TestFont::build)).unwrap()
}

fn named(fonts: &FontCollection, name: &str, size: f32) -> Font {
    let options = FontOptions::new().with_name(name);
    Font::new_in(options.with_point_height(size), fonts)
}

/// A font with these characters, from glyph 1 on.
fn plain(chars: &str) -> Font {
    let fonts = collection(&[TestFont::new("Test", "Regular", chars)]);
    named(&fonts, "Test", 100.0)
}

fn attributed(parts: &[(&str, &Font, Colour)]) -> AttributedString {
    let mut text = AttributedString::new();
    for (part, font, colour) in parts {
        text.append(part, font, *colour);
    }
    text
}

/// The characters behind the glyphs of each run, in the order they are drawn.
fn drawn(text: &str, line: LayoutLine<'_>) -> Vec<String> {
    let run = |run: syrp_text::LayoutRun<'_>| {
        let clusters = run.glyphs().iter().map(|glyph| glyph.cluster());
        clusters
            .map(|at| text[at..].chars().next().unwrap())
            .collect()
    };
    line.runs().map(run).collect()
}

fn contents(text: &AttributedString, layout: &TextLayout) -> Vec<String> {
    let content = |line: LayoutLine<'_>| text.text()[line.text_range()].trim_end().to_owned();
    layout.lines().map(content).collect()
}

fn xs(line: LayoutLine<'_>) -> Vec<f32> {
    let glyphs = line.runs().flat_map(|run| run.glyphs());
    glyphs.map(|glyph| glyph.x()).collect()
}

#[test]
fn b2_runs_hold_font_colour_and_glyph_positions() {
    let small = plain(" ab");
    let large = small.with_point_height(200.0);
    let text = attributed(&[
        ("ab", &small, RED),
        ("ab ", &large, RED),
        ("a", &small, BLUE),
    ]);
    let layout = TextLayout::create(&text, 1000.0);
    assert_eq!(layout.lines().len(), 1);
    let line = layout.lines().next().unwrap();
    // Glyphs: 1 space (50 wide), 2 a (60), 3 b (70), twice that in the large font.
    assert_eq!(xs(line), [0.0, 60.0, 130.0, 250.0, 390.0, 490.0]);
    let looks: Vec<_> = (line.runs())
        .map(|run| {
            (
                run.font().height_in_points(),
                run.colour(),
                run.text_range(),
            )
        })
        .collect();
    assert_eq!(
        looks,
        [(100.0, RED, 0..2), (200.0, RED, 2..5), (100.0, BLUE, 5..6)]
    );
    assert_eq!((line.width(), layout.width()), (550.0, 550.0));
    let first = line.runs().next().unwrap();
    assert_eq!(first.glyphs()[1].width(), 70.0);
    assert_eq!(first.glyphs()[1].y(), 0.0);
    // Both sizes draw with one handle.
    let registry = FontRegistry::new();
    let handles: Vec<_> = line.runs().map(|run| run.handle(&registry)).collect();
    assert_eq!(handles, [small.handle(&registry); 3]);
}

#[test]
fn b2_one_font_gives_the_lines_of_break_lines() {
    let font = plain(" abאב,");
    let source = "ab a, אב ba\nba אב a ab";
    for width in [0.0, 130.0, 200.0, 333.0, f32::NAN, f32::INFINITY] {
        let layout = TextLayout::create(&attributed(&[(source, &font, RED)]), width);
        let shaped = ShapedParagraph::new(&font, source, Direction::Auto, None);
        let lines = break_lines(&shaped, width);
        assert_eq!(layout.lines().len(), lines.len());
        for (found, line) in layout.lines().zip(&lines) {
            assert_eq!(found.text_range(), line.text_range());
            assert_eq!(found.width(), line.width());
            let offsets = line.glyph_offsets(line.width(), syrp_geom::Justification::LEFT);
            assert_eq!(xs(found), offsets);
        }
    }
}

#[test]
fn b2_lines_break_across_fonts() {
    let small = plain(" ab");
    let large = small.with_point_height(200.0);
    let text = attributed(&[
        ("aa a", &small, RED),
        ("a aa", &large, RED),
        (" aa", &small, RED),
    ]);
    // The second word is half in each font: 60 + 120.
    let layout = TextLayout::create(&text, 410.0);
    assert_eq!(contents(&text, &layout), ["aa aa", "aa aa"]);
    let layout = TextLayout::create(&text, 340.0);
    assert_eq!(contents(&text, &layout), ["aa", "aa", "aa", "aa"]);
    let second = layout.lines().nth(1).unwrap();
    assert_eq!(second.runs().len(), 2);
    assert_eq!(second.width(), 180.0);
}

#[test]
fn b2_bidi_order_covers_the_whole_line() {
    let fonts = collection(&[
        TestFont::new("One", "Regular", " abאבג"),
        TestFont::new("Two", "Regular", " abאבג"),
    ]);
    let (one, two) = (named(&fonts, "One", 100.0), named(&fonts, "Two", 100.0));
    // Hebrew that changes font in the middle of a word is still turned round as a whole.
    let text = attributed(&[("a א", &one, RED), ("בג b", &two, RED)]);
    let layout = TextLayout::create(&text, f32::INFINITY);
    let line = layout.lines().next().unwrap();
    assert_eq!(drawn(text.text(), line), ["a ", "גב", "א", " b"]);
    // The direction comes from the first letter, whatever font it is in.
    let mut text = attributed(&[("אב ", &one, RED), ("ab", &two, RED)]);
    let layout = TextLayout::create(&text, f32::INFINITY);
    assert_eq!(
        drawn(text.text(), layout.lines().next().unwrap()),
        ["ab", " בא"]
    );
    text.set_reading_direction(Direction::LeftToRight);
    let layout = TextLayout::create(&text, f32::INFINITY);
    let line = layout.lines().next().unwrap();
    assert_eq!(drawn(text.text(), line), ["בא", " ", "ab"]);
}

#[test]
fn b2_colours_split_runs_in_both_directions() {
    let font = plain(" abאבג");
    let source = "ab אבג";
    let mut text = attributed(&[(source, &font, RED)]);
    // The second letter of each word: b, and bet.
    text.set_colour(1..2, BLUE).unwrap();
    text.set_colour(5..7, BLUE).unwrap();
    let layout = TextLayout::create(&text, f32::INFINITY);
    let line = layout.lines().next().unwrap();
    assert_eq!(drawn(source, line), ["a", "b", " ", "ג", "ב", "א"]);
    let parts: Vec<_> = (line.runs())
        .map(|run| (&source[run.text_range()], run.colour(), run.direction()))
        .collect();
    let (ltr, rtl) = (Direction::LeftToRight, Direction::RightToLeft);
    assert_eq!(
        parts,
        [
            ("a", RED, ltr),
            ("b", BLUE, ltr),
            (" ", RED, ltr),
            ("ג", RED, rtl),
            ("ב", BLUE, rtl),
            ("א", RED, rtl)
        ]
    );
}

#[test]
fn b2_a_change_of_colour_moves_no_glyph_syrp_choice() {
    let test = TestFont::new("Test", "Regular", " abfi\u{E000}")
        .substitutions(vec![(b"liga", ligature(&[4, 5], 6))])
        .positions(vec![(b"kern", kerning(2, 3, -30))]);
    let font = named(&collection(&[test]), "Test", 100.0);
    let one = attributed(&[("abfib", &font, RED)]);
    let mut two = one.clone();
    two.set_colour(1..3, BLUE).unwrap();
    let (one, two) = [one, two]
        .map(|text| TextLayout::create(&text, 1000.0))
        .into();
    let (one, two) = (one.lines().next().unwrap(), two.lines().next().unwrap());
    assert_eq!(xs(one), [0.0, 57.0, 127.0, 227.0]);
    assert_eq!(xs(two), xs(one));
    // The ligature has the colour of its first letter, and stands for both.
    let parts: Vec<_> = (two.runs())
        .map(|run| (run.text_range(), run.colour()))
        .collect();
    assert_eq!(parts, [(0..1, RED), (1..4, BLUE), (4..5, RED)]);
}

#[test]
fn b2_letters_join_across_fonts() {
    // Sad and lam have other glyphs at the start and at the end of a word.
    let joining = |name| {
        TestFont::new(name, "Regular", " سل\u{E000}\u{E001}")
            .substitutions(vec![(b"fina", single(3, 5)), (b"init", single(2, 4))])
    };
    let fonts = collection(&[joining("One"), joining("Two")]);
    let (one, two) = (named(&fonts, "One", 100.0), named(&fonts, "Two", 100.0));
    let layout = TextLayout::create(&attributed(&[("س", &one, RED), ("ل", &two, RED)]), 1000.0);
    let runs = layout.lines().next().unwrap().runs();
    let ids: Vec<_> = runs.map(|run| run.glyphs()[0].id().to_u32()).collect();
    assert_eq!(ids, [5, 4]);
}

#[test]
fn b2_each_run_falls_back_on_its_own() {
    let fonts = collection(&[
        TestFont::new("One", "Regular", " ab"),
        TestFont::new("Two", "Regular", " abc"),
        TestFont::new("Three", "Regular", "dc"),
    ]);
    let font = |name, fallback| {
        let options = FontOptions::new().with_name(name).with_point_height(100.0);
        Font::new_in(options.with_fallbacks([fallback]), &fonts)
    };
    let (one, two) = (font("One", "Three"), font("Two", "One"));
    let layout = TextLayout::create(&attributed(&[("ac", &one, RED), ("c", &two, RED)]), 1000.0);
    let runs = layout.lines().next().unwrap().runs();
    let faces: Vec<_> = (runs)
        .map(|run| (run.font().options().name(), run.typeface().family()))
        .collect();
    assert_eq!(faces, [("One", "One"), ("One", "Three"), ("Two", "Two")]);
}

#[test]
fn b2_lines_are_as_high_as_their_largest_font() {
    let mut test = TestFont::new("Test", "Regular", " a");
    test.hhea = (800, -200, 100);
    let small = named(&collection(&[test]), "Test", 100.0);
    let large = small.with_point_height(200.0);
    let mut text = attributed(&[
        ("a", &small, RED),
        ("a\n", &large, RED),
        ("a\na", &small, RED),
    ]);
    let measures = |text: &AttributedString| {
        let layout = TextLayout::create(text, f32::INFINITY);
        let lines = layout.lines();
        let lines: Vec<_> = lines
            .map(|line| {
                [
                    line.origin().y,
                    line.ascent(),
                    line.descent(),
                    line.leading(),
                ]
            })
            .collect();
        (lines, layout.height())
    };
    // The first line reaches from 0 to 200 and leaves a gap of 20, the next to 320 and 10.
    let (lines, height) = measures(&text);
    assert_eq!(
        lines,
        [
            [160.0, 160.0, 40.0, 20.0],
            [300.0, 80.0, 20.0, 10.0],
            [410.0, 80.0, 20.0, 10.0]
        ]
    );
    // The gap below the last line does not count.
    assert_eq!(height, 430.0);
    text.set_line_spacing(5.0);
    let (lines, height) = measures(&text);
    assert_eq!([lines[1][0], lines[2][0], height], [305.0, 420.0, 440.0]);
    let layout = TextLayout::create(&text, f32::INFINITY);
    let bounds = layout.lines().nth(1).unwrap().bounds();
    assert_eq!(bounds, syrp_geom::Rect::new(0.0, 225.0, 60.0, 100.0));
}

#[test]
fn b2_newlines_start_paragraphs_with_their_own_direction() {
    let small = plain(" abאב");
    let large = small.with_point_height(200.0);
    let text = attributed(&[("ab אב\nאב a\n", &small, RED), ("\n", &large, RED)]);
    let layout = TextLayout::create(&text, f32::INFINITY);
    let content: Vec<_> = (layout.lines())
        .map(|line| drawn(text.text(), line).concat().replace('\n', ""))
        .collect();
    assert_eq!(content, ["ab בא", "a בא", "", ""]);
    // Lines without text have the height of the font of their line break, or of the one before.
    let ascents: Vec<_> = layout.lines().map(|line| line.ascent()).collect();
    assert_eq!(ascents, [80.0, 80.0, 160.0, 160.0]);
    // A line break in another font does not make its line higher.
    let text = attributed(&[
        ("a", &small, RED),
        ("\r\n", &large, RED),
        ("a", &small, RED),
    ]);
    let layout = TextLayout::create(&text, f32::INFINITY);
    assert_eq!(layout.height(), 200.0);
}

#[test]
fn b2_word_wrap_chooses_where_lines_end() {
    let font = plain(" ab,");
    let mut text = attributed(&[("aa bbb,a\na", &font, RED)]);
    let lines = |text: &AttributedString, width| contents(text, &TextLayout::create(text, width));
    assert_eq!(lines(&text, 300.0), ["aa", "bbb,", "a", "a"]);
    text.set_word_wrap(WordWrap::ByCharacter);
    assert_eq!(lines(&text, 300.0), ["aa b", "bb,a", "a"]);
    assert_eq!(lines(&text, 0.0).concat(), "aabbb,aa");
    text.set_word_wrap(WordWrap::None);
    assert_eq!(lines(&text, 300.0), ["aa bbb,a", "a"]);
}

#[test]
fn b2_a_maximum_height_drops_the_lines_below_it() {
    let font = plain(" a");
    let text = attributed(&[("a a a a", &font, RED)]);
    let lines = |height| {
        let layout = TextLayout::create_with_max_height(&text, 60.0, height);
        (layout.lines().len(), layout.height())
    };
    assert_eq!(lines(f32::INFINITY), (4, 400.0));
    assert_eq!(lines(300.0), (3, 300.0));
    assert_eq!(lines(299.0), (2, 200.0));
}

#[test]
fn b2_the_first_line_is_always_there_syrp_choice() {
    let text = attributed(&[("a a", &plain(" a"), RED)]);
    for height in [99.0, 0.0, -1.0, f32::NAN] {
        let layout = TextLayout::create_with_max_height(&text, 60.0, height);
        assert_eq!((layout.lines().len(), layout.height()), (1, 100.0));
    }
}

#[test]
fn b2_texts_without_glyphs_still_have_lines() {
    let empty = TextLayout::create(&AttributedString::new(), 100.0);
    assert_eq!((empty.width(), empty.height()), (0.0, 0.0));
    assert_eq!(empty.lines().len(), 0);
    let nothing = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    let nothing = Font::new_in(FontOptions::new().with_height(10.0), &nothing);
    let layout = TextLayout::create(&attributed(&[("a\nb", &nothing, RED)]), 100.0);
    assert_eq!((layout.lines().len(), layout.height()), (2, 20.0));
    assert!(layout.lines().all(|line| line.runs().len() == 0));
}
