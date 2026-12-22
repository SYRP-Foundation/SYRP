// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: font options, fonts and the handles that display lists draw with.

mod common;

use std::collections::HashSet;

use common::{Os2Values, TestFont};
use syrp_gfx_api::FontHandle;
use syrp_text::{
    Font, FontCollection, FontOptions, FontRegistry, FontTag, FontVariation, Typeface,
    TypefaceMetricsKind,
};

/// `Sans` has an ascent of 0.9 em and a descent of 0.3 em, so its height is 1.2 em. By its win
/// values, which legacy metrics use on Windows, it is 1.0 and 0.5.
fn sans(style: &str, weight: u16, italic: bool) -> Vec<u8> {
    let mut font = TestFont::new("Sans", style, "A");
    (font.weight, font.italic, font.hhea) = (weight, italic, (900, -300, 0));
    font.os2 = Some(Os2Values {
        typo: (900, -300, 0),
        win: (1000, 500),
        use_typo: false,
    });
    font.build()
}

fn fonts() -> FontCollection {
    let mut flex = TestFont::new("Flex", "Regular", "A");
    flex.variable = true;
    FontCollection::from_fonts([
        sans("Regular", 400, false),
        sans("Bold", 700, false),
        sans("Italic", 400, true),
        sans("Bold Italic", 700, true),
        flex.build(),
        TestFont::new("Plain", "Regular", "A").build(),
    ])
    .unwrap()
}

fn style(font: &Font) -> (&str, &str) {
    let face = font.typeface().unwrap();
    (face.family(), face.style())
}

fn axis(tag: &[u8; 4], value: f32) -> FontVariation {
    FontVariation::new(FontTag::new(tag), value)
}

#[track_caller]
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-4, "{a} is not {b}");
}

#[test]
fn b3_options_have_the_documented_defaults() {
    let options = FontOptions::new();
    assert_eq!(options.metrics_kind(), TypefaceMetricsKind::Portable);
    assert_eq!(options.horizontal_scale(), 1.0);
    assert!(options.fallback_enabled());
    assert!(!options.underline());
    assert!(options.typeface().is_none());
    assert!(options.fallbacks().is_empty() && options.variations().is_empty());
    assert_eq!(options.name(), "sans-serif");
}

#[test]
fn b3_default_height_style_and_kerning_syrp_choice() {
    let options = FontOptions::new();
    assert_eq!(
        (options.height(), options.point_height()),
        (Some(14.0), None)
    );
    assert_eq!((options.style(), options.kerning()), ("Regular", 0.0));
}

#[test]
fn b3_options_reject_unusable_numbers_syrp_choice() {
    for bad in [-3.0, f32::NAN, f32::INFINITY] {
        assert_eq!(FontOptions::new().with_height(bad).height(), Some(0.0));
        assert_eq!(
            FontOptions::new().with_point_height(bad).point_height(),
            Some(0.0)
        );
    }
    assert_eq!(FontOptions::new().with_kerning(f32::NAN).kerning(), 0.0);
    assert_eq!(FontOptions::new().with_kerning(-0.1).kerning(), -0.1);
}

#[test]
fn b3_height_covers_ascent_and_descent() {
    let font = Font::new_in(
        FontOptions::new().with_name("Sans").with_height(24.0),
        &fonts(),
    );
    assert_eq!(font.height(), 24.0);
    near(font.ascent(), 18.0);
    near(font.descent(), 6.0);
    near(font.height_in_points(), 20.0);
}

#[test]
fn b3_point_height_is_the_em_size() {
    let options = FontOptions::new().with_name("Sans").with_point_height(20.0);
    let font = Font::new_in(options, &fonts());
    assert_eq!(font.height_in_points(), 20.0);
    near(font.height(), 24.0);
    near(font.ascent(), 18.0);
    near(font.with_height(12.0).height_in_points(), 10.0);
    near(font.with_point_height(10.0).height(), 12.0);
}

#[test]
fn b3_the_metrics_kind_reaches_the_font() {
    let options = FontOptions::new().with_name("Sans").with_point_height(10.0);
    let font = Font::new_in(
        options.with_metrics_kind(TypefaceMetricsKind::Legacy),
        &fonts(),
    );
    near(font.ascent(), if cfg!(windows) { 10.0 } else { 9.0 });
    near(font.height(), if cfg!(windows) { 15.0 } else { 12.0 });
}

#[test]
fn b3_bold_and_italic_pick_faces_of_the_family() {
    let regular = Font::new_in(FontOptions::new().with_name("Sans"), &fonts());
    assert_eq!(style(&regular), ("Sans", "Regular"));
    let bold = regular.with_bold(true);
    assert_eq!(style(&bold), ("Sans", "Bold"));
    let both = bold.with_italic(true);
    assert_eq!(style(&both), ("Sans", "Bold Italic"));
    assert!(both.is_bold() && both.is_italic());
    assert_eq!(style(&both.with_bold(false)), ("Sans", "Italic"));
    assert_eq!(style(&both.with_style("Regular")), ("Sans", "Regular"));
    // A family without a bold face keeps the face it has.
    let plain = Font::new_in(FontOptions::new().with_name("Plain"), &fonts());
    assert_eq!(style(&plain.with_bold(true)), ("Plain", "Regular"));
}

#[test]
fn b3_an_unknown_family_gives_the_default_one() {
    let options = FontOptions::new()
        .with_name("Not Installed")
        .with_style("Bold");
    assert_eq!(style(&Font::new_in(options, &fonts())), ("Sans", "Bold"));
}

#[test]
fn b3_a_typeface_comes_before_name_and_style() {
    let face = Typeface::from_bytes(TestFont::new("Own", "Regular", "A").build(), 0).unwrap();
    let options = FontOptions::new()
        .with_variation(axis(b"wght", 700.0))
        .with_typeface(face.clone())
        .with_name("Sans")
        .with_style("Bold");
    assert!(options.variations().is_empty());
    let font = Font::new_in(options.clone(), &fonts());
    assert_eq!(font.typeface(), Some(&face));
    let without = Font::new_in(options.with_typeface(None), &fonts());
    assert_eq!(style(&without), ("Sans", "Bold"));
}

#[test]
fn b3_the_typeface_is_found_once_and_kept() {
    let collection = fonts();
    let font = Font::new_in(FontOptions::new().with_name("Late"), &collection);
    let resized = font.with_height(40.0);
    assert_eq!(style(&font), ("Sans", "Regular"));
    collection
        .register(TestFont::new("Late", "Regular", "A").build())
        .unwrap();
    assert_eq!(style(&font), ("Sans", "Regular"));
    assert_eq!(font.typeface(), font.with_height(50.0).typeface());
    // This one had not been looked up yet.
    assert_eq!(style(&resized), ("Late", "Regular"));
}

#[test]
fn b3_variations_are_clamped_and_filtered() {
    let options = FontOptions::new().with_name("Flex").with_style("Bold");
    let font = |options| Font::new_in(options, &fonts());
    assert_eq!(font(options.clone()).variations(), [axis(b"wght", 700.0)]);
    let options = options
        .with_variation(axis(b"wght", 5000.0))
        .with_variation(axis(b"slnt", -5.0))
        .with_variation(axis(b"wdth", 150.0));
    let tags: Vec<_> = options
        .variations()
        .iter()
        .map(|v| v.tag().to_string())
        .collect();
    assert_eq!(tags, ["slnt", "wdth", "wght"]);
    let made = font(options.clone());
    assert_eq!(
        made.variations(),
        [axis(b"wdth", 150.0), axis(b"wght", 900.0)]
    );
    // Settings made by hand take the place of the style.
    let wide = options
        .without_variations()
        .with_variation(axis(b"wdth", 150.0));
    assert_eq!(font(wide).variations(), [axis(b"wdth", 150.0)]);
}

// Clippy sees the lock inside a collection, but a font hashes only what cannot change.
#[allow(clippy::mutable_key_type)]
#[test]
fn b3_fonts_compare_and_hash_by_their_options() {
    let collection = fonts();
    let font = |options: &FontOptions| Font::new_in(options.clone(), &collection);
    let base = FontOptions::new().with_name("Sans").with_height(20.0);
    assert_eq!(font(&base), font(&base));
    assert_eq!(font(&base).clone(), font(&base));
    assert_ne!(font(&base), Font::new_in(base.clone(), &fonts()));

    let face = font(&base).typeface().unwrap().clone();
    let different = [
        base.clone(),
        base.clone().with_name("Flex"),
        base.clone().with_style("Bold"),
        base.clone().with_typeface(face),
        base.clone().with_height(21.0),
        base.clone().with_point_height(20.0),
        base.clone().with_kerning(0.1),
        base.clone().with_horizontal_scale(0.9),
        base.clone().with_underline(true),
        base.clone().with_metrics_kind(TypefaceMetricsKind::Legacy),
        base.clone().with_fallback_enabled(false),
        base.clone().with_fallbacks(["Flex"]),
        base.clone().with_variation(axis(b"wght", 500.0)),
    ];
    let set: HashSet<Font> = different.iter().map(font).collect();
    assert_eq!(set.len(), different.len());
    assert!(set.contains(&font(&base.clone().with_kerning(-0.0))));
}

#[test]
fn b3_equal_fonts_get_equal_handles() {
    let (collection, registry) = (fonts(), FontRegistry::new());
    let font = |options: FontOptions| Font::new_in(options, &collection);
    let sans = FontOptions::new().with_name("Sans");
    let handle = font(sans.clone()).handle(&registry);
    assert_eq!(handle, font(sans.clone()).handle(&registry));
    // Size and spacing are not part of a handle.
    assert_eq!(
        handle,
        font(sans.clone().with_height(90.0).with_kerning(1.0)).handle(&registry)
    );
    let bold = font(sans.with_style("Bold"));
    assert_ne!(handle, bold.handle(&registry));

    let found = registry.clone().resolve(bold.handle(&registry)).unwrap();
    assert_eq!(Some(found.typeface()), bold.typeface());
    assert!(found.variations().is_empty());
    assert!(FontRegistry::new().resolve(handle).is_none());
}

#[test]
fn b3_handles_tell_variations_apart() {
    let (collection, registry) = (fonts(), FontRegistry::new());
    let handle = |weight: f32| {
        let options = FontOptions::new()
            .with_name("Flex")
            .with_variation(axis(b"wght", weight));
        Font::new_in(options, &collection).handle(&registry)
    };
    assert_ne!(handle(500.0), handle(600.0));
    assert_eq!(handle(900.0), handle(2000.0));
    let plain = Font::new_in(FontOptions::new().with_name("Flex"), &collection);
    assert_eq!(handle(400.0), plain.handle(&registry));
    let found = registry.resolve(handle(500.0)).unwrap();
    assert_eq!(found.variations(), [axis(b"wght", 500.0)]);
}

#[test]
fn b3_handles_count_up_from_one_syrp_choice() {
    let (collection, registry) = (fonts(), FontRegistry::new());
    let handles = ["Plain", "Flex", "Plain", "Sans"].map(|name| {
        Font::new_in(FontOptions::new().with_name(name), &collection)
            .handle(&registry)
            .raw()
    });
    assert_eq!(handles, [1, 2, 1, 3]);
    for unknown in [0, 4, u64::MAX] {
        assert!(registry.resolve(FontHandle::from_raw(unknown)).is_none());
    }
}

#[test]
fn b3_a_font_without_any_typeface_still_has_a_size_syrp_choice() {
    let none = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    let font = Font::new_in(FontOptions::new().with_height(10.0), &none);
    assert!(font.typeface().is_none() && font.variations().is_empty());
    assert_eq!(font.height(), 10.0);
    near(font.ascent(), 8.0);
    assert_eq!(font.handle(&FontRegistry::new()), FontRegistry::NO_FONT);
}

#[test]
fn b3_a_typeface_without_height_does_not_break_sizes() {
    let mut flat = TestFont::new("Flat", "Regular", "A");
    flat.hhea = (0, 0, 0);
    let collection = FontCollection::from_fonts([flat.build()]).unwrap();
    let font = Font::new_in(FontOptions::new().with_height(10.0), &collection);
    assert_eq!(
        (font.height(), font.height_in_points(), font.ascent()),
        (10.0, 0.0, 0.0)
    );
}
