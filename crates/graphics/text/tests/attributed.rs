// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: text with fonts, colours and paragraph settings.

use icu_segmenter::GraphemeClusterSegmenter;
use syrp_error::Diagnostic;
use syrp_geom::Justification;
use syrp_gfx_api::Colour;
use syrp_text::{
    AttributedString, Direction, Font, FontCollection, FontOptions, TextError, WordWrap,
};

const RED: Colour = Colour::from_rgba(255, 0, 0, 255);
const BLUE: Colour = Colour::from_rgba(0, 0, 255, 255);
const BLACK: Colour = Colour::BLACK;

/// A font told apart by its height. It never has to find a typeface.
fn font(height: f32) -> Font {
    let none = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    Font::new_in(FontOptions::new().with_height(height), &none)
}

struct Fonts {
    small: Font,
    large: Font,
}

fn fonts() -> Fonts {
    let small = font(10.0);
    let large = small.with_height(20.0);
    Fonts { small, large }
}

/// The text, height and colour of each run.
fn runs(text: &AttributedString) -> Vec<(&str, f32, Colour)> {
    let look = |run: &syrp_text::AttributeRun| {
        (&text.text()[run.range()], run.font().height(), run.colour())
    };
    text.runs().iter().map(look).collect()
}

#[test]
fn b1_append_adds_runs_and_joins_equal_ones() {
    let Fonts { small, large } = fonts();
    let mut text = AttributedString::new();
    assert!(text.runs().is_empty());
    text.append("ab", &small, RED);
    text.append("", &large, BLUE);
    text.append("cd", &small, RED);
    text.append("ef", &large, RED);
    text.append("gh", &large, BLUE);
    assert_eq!(text.text(), "abcdefgh");
    assert_eq!(
        runs(&text),
        [("abcd", 10.0, RED), ("ef", 20.0, RED), ("gh", 20.0, BLUE)]
    );
}

#[test]
fn b1_setting_a_range_splits_and_merges_runs() {
    let Fonts { small, large } = fonts();
    let mut text = AttributedString::new();
    text.append("abcdef", &small, BLACK);
    text.set_colour(2..4, RED).unwrap();
    assert_eq!(
        runs(&text),
        [("ab", 10.0, BLACK), ("cd", 10.0, RED), ("ef", 10.0, BLACK)]
    );
    // Across the ends of other runs. The colours stay.
    text.set_font(3..5, &large).unwrap();
    assert_eq!(
        runs(&text),
        [
            ("ab", 10.0, BLACK),
            ("c", 10.0, RED),
            ("d", 20.0, RED),
            ("e", 20.0, BLACK),
            ("f", 10.0, BLACK)
        ]
    );
    // Back to one run, in two steps.
    text.set_font(.., &small).unwrap();
    text.set_colour(2..=3, BLACK).unwrap();
    assert_eq!(runs(&text), [("abcdef", 10.0, BLACK)]);
}

#[test]
fn b1_an_empty_range_changes_nothing() {
    let mut text = AttributedString::new();
    text.set_colour(.., RED).unwrap();
    assert!(text.runs().is_empty());
    text.append("e\u{301}", &font(10.0), BLACK);
    let before = text.clone();
    for at in 0..=3 {
        text.set_colour(at..at, RED).unwrap();
    }
    assert_eq!(text, before);
}

#[test]
fn b1_ranges_grow_to_whole_grapheme_clusters_syrp_choice() {
    // "e" with an accent is 3 bytes, the family of three is 18, and "\r\n" is 2.
    let whole = "ae\u{301}b👨\u{200D}👩\u{200D}👧\r\nc";
    for (range, expected) in [
        (1..2, "e\u{301}"),
        (2..3, "e\u{301}"),
        (3..5, "e\u{301}b"),
        (6..7, "👨\u{200D}👩\u{200D}👧"),
        (22..24, "👨\u{200D}👩\u{200D}👧\r\n"),
        (24..25, "\r\n"),
        (25..26, "c"),
    ] {
        let mut text = AttributedString::new();
        text.append(whole, &font(10.0), BLACK);
        text.set_colour(range.clone(), RED).unwrap();
        let red: Vec<_> = (runs(&text).iter())
            .filter(|run| run.2 == RED)
            .map(|run| run.0.to_owned())
            .collect();
        assert_eq!(red, [expected], "{range:?}");
    }
}

#[test]
fn b1_a_character_joined_by_appending_keeps_its_first_look_syrp_choice() {
    let font = font(10.0);
    let mut text = AttributedString::new();
    text.append("ae", &font, RED);
    text.append("\u{301}b", &font, BLUE);
    assert_eq!(runs(&text), [("ae\u{301}", 10.0, RED), ("b", 10.0, BLUE)]);
    // An accent alone leaves no run of its own.
    text.append("\u{301}", &font, BLACK);
    assert_eq!(runs(&text)[1], ("b\u{301}", 10.0, BLUE));

    // Letters of flags pair up from the start of a row of them, so all later pairs move.
    let (mut flags, mut more) = (AttributedString::new(), AttributedString::new());
    flags.append("🇦", &font, RED);
    more.append("🇧🇨", &font, BLUE);
    more.append("🇩🇪", &font, BLACK);
    flags.append_string(&more);
    assert_eq!(
        runs(&flags),
        [("🇦🇧", 10.0, RED), ("🇨🇩", 10.0, BLUE), ("🇪", 10.0, BLACK)]
    );
}

#[test]
fn b1_replacing_the_text_keeps_the_attributes() {
    let Fonts { small, large } = fonts();
    let mut text = AttributedString::new();
    text.append("abc", &small, RED);
    text.append("def", &large, BLUE);
    text.set_text("vwxyz123");
    assert_eq!(runs(&text), [("vwx", 10.0, RED), ("yz123", 20.0, BLUE)]);
    text.set_text("xy");
    assert_eq!(runs(&text), [("xy", 10.0, RED)]);
    // The first run ended inside what is now one character.
    let mut text = AttributedString::new();
    text.append("a", &small, RED);
    text.append("bcd", &large, BLUE);
    text.set_text("a\u{301}b");
    assert_eq!(runs(&text), [("a\u{301}", 10.0, RED), ("b", 20.0, BLUE)]);
    text.set_text("");
    assert!(text.runs().is_empty());
    text.set_text("new");
    assert_eq!(text.runs()[0].font().options(), &FontOptions::new());
    assert_eq!(text.runs()[0].colour(), BLACK);
}

#[test]
fn b1_ranges_outside_the_text_are_errors() {
    let font = font(10.0);
    let mut text = AttributedString::new();
    text.append("abc", &font, BLACK);
    let before = text.clone();
    #[allow(clippy::reversed_empty_ranges, reason = "it is what is tested")]
    for (range, start, end) in [(2..4, 2, 4), (4..4, 4, 4), (2..1, 2, 1)] {
        for error in [
            text.set_colour(range.clone(), RED).unwrap_err(),
            text.set_font(range.clone(), &font).unwrap_err(),
        ] {
            assert_eq!(error.code().as_str(), "SYRP-TEXT-0100");
            let message = format!("there are no bytes {start} to {end} in a text of 3 bytes");
            assert_eq!(error.to_string(), message);
        }
    }
    let error = text.set_colour(0..=usize::MAX, RED).unwrap_err();
    assert!(matches!(error, TextError::RangeOutOfBounds { len: 3, .. }));
    assert_eq!(text, before);
}

#[test]
fn b1_paragraph_settings_are_kept_apart_from_the_text() {
    let mut text = AttributedString::new();
    assert_eq!(text.justification(), Justification::LEFT);
    assert_eq!(text.word_wrap(), WordWrap::ByWord);
    assert_eq!(text.reading_direction(), Direction::Auto);
    assert_eq!(text.line_spacing(), 0.0);

    let plain = {
        let mut plain = AttributedString::new();
        plain.set_text("b");
        plain
    };
    text.set_text("a");
    text.set_justification(Justification::CENTRED);
    text.set_word_wrap(WordWrap::ByCharacter);
    text.set_reading_direction(Direction::RightToLeft);
    text.set_line_spacing(3.0);
    // Neither appending nor clearing touches them.
    text.append_string(&plain);
    assert_eq!(text.text(), "ab");
    text.clear();
    assert_eq!(text.text(), "");
    assert_eq!(text.justification(), Justification::CENTRED);
    assert_eq!(text.word_wrap(), WordWrap::ByCharacter);
    assert_eq!(text.reading_direction(), Direction::RightToLeft);
    assert_eq!(text.line_spacing(), 3.0);
    text.set_line_spacing(f32::NAN);
    assert_eq!(text.line_spacing(), 0.0);
}

#[test]
fn b1_runs_always_cover_the_text_between_clusters() {
    let pieces = [
        "", "a", "bc", "\u{301}", "e\u{301}", "\r", "\n", "\r\n", "🇦", "🇧", "👨", "\u{200D}", "👩",
        "漢字", "ש", "각", "\u{11A8}",
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 33) as usize % below
    };
    let Fonts { small, large } = fonts();
    let (fonts, colours) = ([small, large], [RED, BLUE, BLACK]);
    let mut text = AttributedString::new();
    for step in 0..4000 {
        let (font, colour) = (&fonts[next(2)], colours[next(3)]);
        let len = text.text().len();
        let (a, b) = (next(len + 1), next(len + 1));
        let range = a.min(b)..a.max(b);
        match next(8) {
            0..=2 => text.append(pieces[next(pieces.len())], font, colour),
            3 | 4 => text.set_colour(range, colour).unwrap(),
            5 => text.set_font(range, font).unwrap(),
            6 => {
                let mut other = AttributedString::new();
                for _ in 0..3 {
                    other.append(pieces[next(pieces.len())], font, colours[next(3)]);
                }
                text.append_string(&other);
            }
            _ if len > 60 => text.set_text(&pieces[next(pieces.len())].repeat(next(9))),
            _ => {}
        }
        let clusters: Vec<_> = GraphemeClusterSegmenter::new()
            .segment_str(text.text())
            .collect();
        let mut end = 0;
        for run in text.runs() {
            assert_eq!(run.range().start, end, "step {step}: {text:?}");
            end = run.range().end;
            assert!(!run.range().is_empty());
            assert!(clusters.contains(&end), "step {step}: {text:?}");
        }
        assert_eq!(end, text.text().len());
        for pair in text.runs().windows(2) {
            let same = pair[0].font() == pair[1].font() && pair[0].colour() == pair[1].colour();
            assert!(!same, "step {step}: {text:?}");
        }
    }
}
