// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: feature settings, and variable-font settings in advances, metrics and fallback.
//!
//! Glyph `n` of a test font is `400 + 100 * n` units wide and an em is 1000 units, so with a
//! point height of 100 a glyph is `40 + 10 * n` pixels wide.

mod common;

use common::TestFont;
use syrp_text::{
    DefaultFamily, FallbackResolver, Font, FontCollection, FontFeature, FontOptions, FontTag,
    FontVariation, GlyphId, TypefaceMetricsKind,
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

fn rounded(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}

#[test]
fn b2_feature_settings_are_part_of_the_options() {
    let on = FontFeature::on(LIGA);
    let calt = FontFeature::on(FontTag::new(b"calt"));
    let options = FontOptions::new().with_feature(FontFeature::off(LIGA));
    assert_ne!(options, FontOptions::new());
    let options = options.with_feature(on).with_feature(calt);
    assert_eq!(options.features(), [calt, on]);
    assert_eq!(
        options,
        FontOptions::new().with_feature(calt).with_feature(on)
    );
}

#[test]
fn b2_variations_change_advances() {
    let fonts = collection(&[TestFont::new("Test", "Regular", "ab").wider_when_bold(100)]);
    let found = fonts.find("Test", "Regular").unwrap();
    let (face, a) = (found.typeface(), GlyphId::new(1));
    let at = |weight| rounded(face.glyph_advance_at(a, 100.0, &[FontVariation::new(WGHT, weight)]));
    assert_eq!((at(400.0), at(650.0), at(900.0)), (50.0, 55.0, 60.0));
    // Out of range is the end of the range, and a NaN is no setting.
    assert_eq!((at(2000.0), at(f32::NAN)), (60.0, 50.0));
    assert_eq!(rounded(face.glyph_advance(a, 100.0)), 50.0);
    assert_eq!(face.glyph_advance_at(GlyphId::new(9), 100.0, &[]), 0.0);
}

#[test]
fn b2_variations_change_metrics() {
    let mut test = TestFont::new("Test", "Regular", "a").metrics_when_bold(&[
        (b"hasc", 100),
        (b"hcla", 300),
        (b"hcld", 40),
        (b"hdsc", -100),
        (b"hlgp", 50),
    ]);
    test.os2 = Some(common::Os2Values {
        typo: (700, -300, 10),
        win: (900, 260),
        use_typo: false,
    });
    let fonts = collection(&[test]);
    let bold = FontVariation::new(WGHT, 900.0);
    let font = Font::new_in(options().with_variation(bold), &fonts);
    let metrics = font.metrics();
    assert_eq!((metrics.em_ascent(), metrics.em_descent()), (0.9, 0.3));
    assert_eq!(metrics.em_line_gap(), 0.05);
    assert_eq!(rounded(font.height()), 120.0);
    assert_eq!(rounded(font.with_point_height(50.0).height()), 60.0);

    let face = font.typeface().unwrap();
    let plain = face.metrics(TypefaceMetricsKind::Portable);
    assert_eq!((plain.em_ascent(), plain.em_descent()), (0.8, 0.2));
    let legacy = face.metrics_at(TypefaceMetricsKind::Legacy, &[bold]);
    let expected = if cfg!(windows) {
        (1.2, 0.3)
    } else {
        (0.9, 0.3)
    };
    assert_eq!((legacy.em_ascent(), legacy.em_descent()), expected);
}

#[test]
fn b2_fallback_faces_keep_the_variations() {
    let mut greek = TestFont::new("Greek", "Regular", "α").wider_when_bold(100);
    greek.instances = vec![(257, "Heavy", 900.0)];
    let fonts = collection(&[TestFont::new("Test", "Regular", "a"), greek]);
    let resolve = |options: FontOptions| {
        let font = Font::new_in(options.with_fallbacks(["Greek"]), &fonts);
        let found = FallbackResolver::resolve(&font, "aα", None).nth(1);
        found.unwrap().1.variations().to_vec()
    };
    let weight = |value| FontVariation::new(WGHT, value);
    assert_eq!(resolve(options()), []);
    // The font's own typeface has no weight axis, which does not matter to the other.
    let wide = FontVariation::new(FontTag::new(b"wdth"), 200.0);
    let asked = options().with_variation(weight(650.0)).with_variation(wide);
    assert_eq!(resolve(asked), [wide, weight(650.0)]);
    // The settings that make up the style stay too.
    assert_eq!(resolve(options().with_style("Heavy")), [weight(900.0)]);
    // As for the font's own typeface, variations take the place of the style.
    let asked = options().with_style("Heavy").with_variation(wide);
    assert_eq!(resolve(asked), [wide]);
}

#[test]
fn b2_script_and_emoji_fallback_keep_the_variations() {
    let fonts = collection(&[
        TestFont::new("Test", "Regular", "a"),
        TestFont::new("Greek", "Regular", "α").wider_when_bold(100),
        TestFont::new("Faces", "Regular", "☺").wider_when_bold(100),
    ]);
    let greek = FontTag::new(b"Grek");
    fonts.set_script_fallback(greek, None, &["Greek"]).unwrap();
    fonts
        .set_default_family(DefaultFamily::Emoji, "Faces")
        .unwrap();
    let bold = FontVariation::new(WGHT, 700.0);
    let font = Font::new_in(options().with_variation(bold), &fonts);
    let found: Vec<_> = (FallbackResolver::resolve(&font, "aα☺\u{FE0F}", None))
        .map(|(_, found)| {
            (
                found.typeface().family().to_owned(),
                found.variations().to_vec(),
            )
        })
        .collect();
    let expected = [
        ("Test", vec![]),
        ("Greek", vec![bold]),
        ("Faces", vec![bold]),
    ];
    assert_eq!(found, expected.map(|(family, at)| (family.to_owned(), at)));
}
