// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: shaping. B2: shaping with font features and variations.
//!
//! Glyph `n` of a test font is `400 + 100 * n` units wide and an em is 1000 units, so with a
//! point height of 100 a glyph is `40 + 10 * n` pixels wide.

mod common;

use common::TestFont;
use common::layout::{attached, doubled, kerning, ligature, single};
use syrp_error::Diagnostic;
use syrp_text::{
    Direction, Font, FontCollection, FontFeature, FontOptions, FontRegistry, FontTag,
    FontVariation, Script, ShapedRun, shape, try_shape,
};

const LIGA: FontTag = FontTag::new(b"liga");
const WGHT: FontTag = FontTag::new(b"wght");

fn collection(fonts: &[TestFont]) -> FontCollection {
    FontCollection::from_fonts(fonts.iter().map(TestFont::build)).unwrap()
}

fn options() -> FontOptions {
    FontOptions::new()
        .with_name("Test")
        .with_point_height(100.0)
}

fn font(test: TestFont) -> Font {
    Font::new_in(options(), &collection(&[test]))
}

fn run(font: &Font, text: &str) -> ShapedRun {
    try_shape(font, text, Direction::Auto, None, None).unwrap()
}

/// The glyphs as (glyph, cluster, advance), checking that none is moved.
fn glyphs(run: &ShapedRun) -> Vec<(u32, usize, f32)> {
    let glyphs = run.glyphs().iter();
    glyphs
        .map(|g| {
            assert_eq!((g.offset().x, g.offset().y), (0.0, 0.0));
            (g.id().to_u32(), g.cluster(), rounded(g.advance()))
        })
        .collect()
}

fn rounded(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}

/// Glyphs: 1 f, 2 i, 3 x, 4 the fi ligature, 5 a small capital x, 6 the accent.
fn latin() -> TestFont {
    TestFont::new("Test", "Regular", "fix\u{E000}\u{E001}\u{301}")
        .substitutions(vec![
            (b"liga", ligature(&[1, 2], 4)),
            (b"smcp", single(3, 5)),
        ])
        .positions(vec![
            (b"kern", kerning(1, 3, -50)),
            (b"mark", attached(6, (100, 20), 3, (250, 700))),
        ])
}

#[test]
fn b1_a_ligature_is_one_glyph_for_all_its_characters() {
    let shaped = run(&font(latin()), "xfix");
    assert_eq!(glyphs(&shaped), [(3, 0, 70.0), (4, 1, 80.0), (3, 3, 70.0)]);
    assert_eq!(shaped.direction(), Direction::LeftToRight);
    assert_eq!(shaped.width(), 220.0);
}

#[test]
fn b1_a_kerning_pair_moves_the_second_glyph() {
    let shaped = run(&font(latin()), "fx");
    assert_eq!(glyphs(&shaped), [(1, 0, 45.0), (3, 1, 70.0)]);
}

#[test]
fn b1_a_mark_goes_to_its_anchor() {
    let shaped = run(&font(latin()), "x\u{301}");
    let [base, mark] = shaped.glyphs() else {
        panic!("{shaped:?}");
    };
    assert_eq!((base.id().to_u32(), rounded(base.advance())), (3, 70.0));
    // The mark shares its base's cluster and does not move the pen, which is 700 units on.
    assert_eq!(
        (mark.id().to_u32(), mark.cluster(), mark.advance()),
        (6, 0, 0.0)
    );
    let offset = (rounded(mark.offset().x), rounded(mark.offset().y));
    assert_eq!(offset, (15.0 - 70.0, -68.0));
}

#[test]
fn b1_positions_scale_with_the_size() {
    let small = run(&font(latin()), "xfix\u{301}");
    let large = run(&font(latin()).with_point_height(200.0), "xfix\u{301}");
    for (small, large) in small.glyphs().iter().zip(large.glyphs()) {
        assert_eq!((small.id(), small.cluster()), (large.id(), large.cluster()));
        assert_eq!(rounded(small.advance() * 2.0), rounded(large.advance()));
        assert_eq!(rounded(small.offset().y * 2.0), rounded(large.offset().y));
    }
    assert_eq!(
        run(&font(latin()).with_point_height(0.0), "xf").width(),
        0.0
    );
}

#[test]
fn b1_right_to_left_text_is_in_drawing_order() {
    // Glyphs: 1 alef, 2 bet, 3 a letter pair, 4 and 5 the brackets.
    let hebrew = TestFont::new("Test", "Regular", "אב\u{E000}()")
        .substitutions(vec![(b"liga", ligature(&[1, 2], 3))]);
    let font = font(hebrew);
    let shaped = run(&font, "באב");
    assert_eq!(shaped.direction(), Direction::RightToLeft);
    assert_eq!(glyphs(&shaped), [(3, 2, 70.0), (2, 0, 60.0)]);
    // A bracket is drawn as its mirror image.
    let shaped = run(&font, "(ב");
    assert_eq!(glyphs(&shaped), [(2, 1, 60.0), (5, 0, 90.0)]);
    // A direction that is asked for wins.
    let shaped = shape(&font, "בב", Direction::LeftToRight, None, None);
    assert_eq!(glyphs(&shaped), [(2, 0, 60.0), (2, 2, 60.0)]);
}

#[test]
fn b1_direction_comes_from_the_first_letter_with_one() {
    let font = font(TestFont::new("Test", "Regular", "a"));
    let direction = |text| run(&font, text).direction();
    assert_eq!(direction("12, שa"), Direction::RightToLeft);
    assert_eq!(direction("(a ש"), Direction::LeftToRight);
    assert_eq!(direction("\nس"), Direction::RightToLeft);
    assert_eq!(direction("…12"), Direction::LeftToRight);
}

#[test]
fn b1_fallback_faces_shape_their_own_runs() {
    let greek = TestFont::new("Greek", "Regular", "αβ\u{E000}\u{301}")
        .substitutions(vec![(b"liga", ligature(&[1, 2], 3))]);
    let fonts = collection(&[latin(), greek]);
    let font = Font::new_in(options().with_fallbacks(["Greek"]), &fonts);
    let text = "xαβα\u{301}f";
    let shaped = run(&font, text);
    let runs: Vec<_> = (shaped.runs())
        .map(|run| {
            let ids = run.glyphs().iter().map(|g| (g.id().to_u32(), g.cluster()));
            let text = &text[run.text_range()];
            (run.typeface().family(), text, ids.collect::<Vec<_>>())
        })
        .collect();
    // Latin has the accent too, but the cluster stays whole.
    assert_eq!(
        runs,
        [
            ("Test", "x", vec![(3, 0)]),
            ("Greek", "αβα\u{301}", vec![(3, 1), (1, 5), (4, 5)]),
            ("Test", "f", vec![(1, 9)]),
        ]
    );
    let registry = FontRegistry::new();
    let handles: Vec<_> = shaped.runs().map(|run| run.handle(&registry)).collect();
    assert_eq!(handles[0], font.handle(&registry));
    assert_eq!(handles[0], handles[2]);
    assert_ne!(handles[0], handles[1]);
}

#[test]
fn b1_right_to_left_runs_are_in_drawing_order_too() {
    let fonts = collection(&[
        TestFont::new("Test", "Regular", "א"),
        TestFont::new("More", "Regular", "ב"),
    ]);
    let font = Font::new_in(options().with_fallbacks(["More"]), &fonts);
    let shaped = run(&font, "אבא");
    let runs: Vec<_> = shaped.runs().map(|run| run.text_range()).collect();
    assert_eq!(runs, [4..6, 2..4, 0..2]);
    let clusters: Vec<_> = shaped.glyphs().iter().map(|g| g.cluster()).collect();
    assert_eq!(clusters, [4, 2, 0]);
}

#[test]
fn b1_arabic_letters_join_across_typefaces() {
    // Glyphs: 1 beh or seen, 2 its initial form, 3 its final form.
    let font = |family, letter| {
        let chars = format!("{letter}\u{E000}\u{E001}");
        TestFont::new(family, "Regular", &chars)
            .substitutions(vec![(b"fina", single(1, 3)), (b"init", single(1, 2))])
    };
    let fonts = collection(&[font("Test", 'ب'), font("More", 'س')]);
    let font = Font::new_in(options().with_fallbacks(["More"]), &fonts);
    assert_eq!(glyphs(&run(&font, "بس")), [(3, 2, 70.0), (2, 0, 60.0)]);
    assert_eq!(glyphs(&run(&font, "ب")), [(1, 0, 50.0)]);
}

#[test]
fn b1_each_script_is_shaped_as_itself() {
    // Both glyphs would join if they were shaped together.
    let test = TestFont::new("Test", "Regular", "xж\u{E000}.")
        .substitutions(vec![(b"liga", ligature(&[1, 2], 3))]);
    let font = font(test);
    let shaped = run(&font, "xж.x");
    assert_eq!(glyphs(&shaped).len(), 4);
    // One typeface draws it all, so it is still one run.
    assert_eq!(shaped.runs().len(), 1);
    let latin = Some(Script::new(b"Latn"));
    let shaped = shape(&font, "xж", Direction::Auto, latin, None);
    assert_eq!(glyphs(&shaped), [(3, 0, 70.0)]);
}

#[test]
fn b1_control_characters_take_no_space_syrp_choice() {
    let font = font(TestFont::new("Test", "Regular", "a "));
    let shaped = run(&font, "a\r\na\u{200B}\ta");
    let expected = [
        (1, 0, 50.0),
        (2, 1, 0.0),
        (2, 2, 0.0),
        (1, 3, 50.0),
        (2, 4, 0.0),
        // A tab is a space.
        (2, 7, 60.0),
        (1, 8, 50.0),
    ];
    assert_eq!(glyphs(&shaped), expected);
    // Without a space to stand for them, they have no glyph.
    let shaped = run(&self::font(TestFont::new("Test", "Regular", "a")), "a\na");
    assert_eq!(glyphs(&shaped), [(1, 0, 50.0), (1, 2, 50.0)]);
}

#[test]
fn b1_kerning_factor_and_horizontal_scale_apply_syrp_choice() {
    let fonts = collection(&[latin()]);
    // An em is a font height here, so 0.1 is 10 pixels. It comes after every cluster.
    let spaced = options().with_kerning(0.1);
    let shaped = run(&Font::new_in(spaced.clone(), &fonts), "fix\u{301}");
    let advances: Vec<_> = (shaped.glyphs().iter())
        .map(|g| (g.id().to_u32(), rounded(g.advance())))
        .collect();
    assert_eq!(advances, [(1, 60.0), (2, 70.0), (3, 70.0), (6, 10.0)]);
    // The ligature comes back when it is asked for.
    let ligatures = spaced.with_feature(FontFeature::on(LIGA));
    let shaped = run(&Font::new_in(ligatures, &fonts), "fi");
    assert_eq!(glyphs(&shaped), [(4, 0, 90.0)]);

    let narrow = options().with_kerning(0.1).with_horizontal_scale(0.5);
    let shaped = run(&Font::new_in(narrow, &fonts), "ix\u{301}\n");
    let [i, x, mark] = shaped.glyphs() else {
        panic!("{shaped:?}");
    };
    assert_eq!(rounded(i.advance()), 35.0);
    assert_eq!(rounded(x.advance()), 35.0);
    assert_eq!(rounded(mark.offset().x), -27.5);
    assert_eq!(rounded(mark.offset().y), -68.0);
}

#[test]
fn b1_spacing_goes_on_the_right_of_right_to_left_clusters() {
    let hebrew = TestFont::new("Test", "Regular", "ש\u{5C1}");
    let font = Font::new_in(options().with_kerning(0.1), &collection(&[hebrew]));
    let shaped = run(&font, "ש\u{5C1}ש");
    let advances: Vec<_> = (shaped.glyphs().iter())
        .map(|g| (g.cluster(), rounded(g.advance())))
        .collect();
    assert_eq!(advances, [(4, 60.0), (0, 0.0), (0, 60.0)]);
}

#[test]
fn b1_a_font_that_never_stops_growing_is_reported_and_drawn_plainly() {
    // Thirty rounds of doubling would make a thousand million glyphs.
    let bomb = TestFont::new("Test", "Regular", "ab");
    let bomb = bomb.substitutions(vec![(b"liga", doubled(1)); 30]);
    let font = font(bomb);
    let error = try_shape(&font, "bab", Direction::Auto, None, None).unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-TEXT-0050");
    assert_eq!(
        error.to_string(),
        "bytes 0 to 3 of the text could not be shaped"
    );
    let shaped = shape(&font, "bab", Direction::Auto, None, None);
    assert_eq!(glyphs(&shaped), [(2, 0, 60.0), (1, 1, 50.0), (2, 2, 60.0)]);
    let shaped = shape(&font, "ba", Direction::RightToLeft, None, None);
    assert_eq!(glyphs(&shaped), [(1, 1, 50.0), (2, 0, 60.0)]);
}

#[test]
fn b1_nothing_to_draw_gives_no_runs() {
    let shaped = run(&font(latin()), "");
    assert_eq!((shaped.runs().len(), shaped.width()), (0, 0.0));
    let nothing = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    assert_eq!(run(&Font::new_in(options(), &nothing), "ab").glyphs(), []);
}

#[test]
fn b2_features_are_on_by_default_only_when_opentype_says_so() {
    let fonts = collection(&[latin()]);
    let ids = |options: FontOptions, text| {
        let shaped = run(&Font::new_in(options, &fonts), text);
        shaped
            .glyphs()
            .iter()
            .map(|g| g.id().to_u32())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(options(), "fixx"), [4, 3, 3]);
    let small_caps = FontTag::new(b"smcp");
    let plain = options().with_feature(FontFeature::off(LIGA));
    assert_eq!(ids(plain.clone(), "fixx"), [1, 2, 3, 3]);
    let both = plain.with_feature(FontFeature::on(small_caps));
    assert_eq!(ids(both.clone(), "fixx"), [1, 2, 5, 5]);
    assert_eq!(ids(both.without_feature(LIGA), "fixx"), [4, 5, 5]);
    // A feature the font lacks changes nothing.
    let swash = options().with_feature(FontFeature::on(FontTag::new(b"swsh")));
    assert_eq!(ids(swash, "fixx"), [4, 3, 3]);
}

#[test]
fn b2_kerning_can_be_turned_off() {
    let options = options().with_feature(FontFeature::off(FontTag::new(b"kern")));
    let shaped = run(&Font::new_in(options, &collection(&[latin()])), "fx");
    assert_eq!(shaped.width(), 120.0);
}

#[test]
fn b2_variations_change_shaped_advances() {
    let fonts = collection(&[
        TestFont::new("Test", "Regular", "ab").wider_when_bold(20),
        TestFont::new("Greek", "Regular", "α").wider_when_bold(100),
    ]);
    let options = options().with_fallbacks(["Greek"]);
    let options = options.with_variation(FontVariation::new(WGHT, 650.0));
    let shaped = run(&Font::new_in(options, &fonts), "aα");
    assert_eq!(glyphs(&shaped), [(1, 0, 51.0), (1, 1, 55.0)]);
}
