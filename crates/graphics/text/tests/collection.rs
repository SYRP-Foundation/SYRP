// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: listing and finding fonts. Every test uses `from_fonts`, so none depends on what is
//! installed.

mod common;

use common::{TestFont, collection};
use syrp_error::Diagnostic;
use syrp_text::{DefaultFamily, FontCollection, FontTag, FontVariation, TextError};

fn styled(family: &str, style: &str, weight: u16, italic: bool) -> Vec<u8> {
    let mut font = TestFont::new(family, style, "A");
    (font.weight, font.italic) = (weight, italic);
    font.build()
}

/// Two families, one of them with four styles.
fn fonts() -> FontCollection {
    FontCollection::from_fonts([
        styled("Zeta Sans", "Regular", 400, false),
        styled("Zeta Sans", "Bold Italic", 700, true),
        styled("Zeta Sans", "Bold", 700, false),
        styled("Zeta Sans", "Italic", 400, true),
        styled("Alpha Mono", "Regular", 400, false),
    ])
    .unwrap()
}

fn style_of(fonts: &FontCollection, family: &str, style: &str) -> String {
    fonts
        .find(family, style)
        .unwrap()
        .typeface()
        .style()
        .to_owned()
}

fn variable() -> FontCollection {
    let mut font = TestFont::new("Flex", "Regular", "A");
    font.variable = true;
    font.instances = vec![(300, "Regular", 400.0), (301, "Poster", 850.0)];
    FontCollection::from_fonts([font.build()]).unwrap()
}

fn weight(value: f32) -> FontVariation {
    FontVariation::new(FontTag::new(b"wght"), value)
}

#[test]
fn b4_names_and_styles_are_sorted_and_unique() {
    let fonts = fonts();
    assert_eq!(fonts.typeface_names(), ["Alpha Mono", "Zeta Sans"]);
    assert_eq!(
        fonts.typeface_styles("Zeta Sans"),
        ["Bold", "Bold Italic", "Italic", "Regular"]
    );
    assert_eq!(fonts.typeface_styles("zeta sans").len(), 4);
    assert!(fonts.typeface_styles("Unknown").is_empty());
}

#[test]
fn b4_from_fonts_never_sees_installed_fonts() {
    let none = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    assert!(none.typeface_names().is_empty());
    assert_eq!(none.default_family(DefaultFamily::SansSerif), None);
    assert!(none.find("sans-serif", "Regular").is_none());
}

#[test]
fn b4_finds_a_style_by_its_name() {
    let fonts = fonts();
    for style in ["Regular", "Bold", "Italic", "Bold Italic"] {
        assert_eq!(style_of(&fonts, "Zeta Sans", style), style);
        assert_eq!(style_of(&fonts, "ZETA SANS", &style.to_uppercase()), style);
    }
    assert!(fonts.find("Unknown", "Bold").is_none());
}

#[test]
fn b4_finds_the_nearest_style_syrp_choice() {
    let fonts = fonts();
    assert_eq!(style_of(&fonts, "Zeta Sans", "Heavy"), "Bold");
    assert_eq!(style_of(&fonts, "Zeta Sans", "Light"), "Regular");
    assert_eq!(
        style_of(&fonts, "Zeta Sans", "Black Oblique"),
        "Bold Italic"
    );
    assert_eq!(style_of(&fonts, "Zeta Sans", "No Such Style"), "Regular");
    assert_eq!(style_of(&fonts, "Alpha Mono", "Bold"), "Regular");
}

#[test]
fn b4_one_face_is_always_the_same_typeface() {
    let fonts = fonts();
    let first = fonts.find("Zeta Sans", "Bold").unwrap();
    assert_eq!(first, fonts.clone().find("Zeta Sans", "Bold").unwrap());
    fonts.rescan();
    assert_eq!(first, fonts.find("Zeta Sans", "Bold").unwrap());
    assert_eq!(fonts.typeface_names().len(), 2);
}

#[test]
fn b4_variable_fonts_take_named_instances_and_weights() {
    let fonts = variable();
    assert_eq!(fonts.typeface_styles("Flex"), ["Poster", "Regular"]);
    let settings = |style| fonts.find("Flex", style).unwrap().variations().to_vec();
    assert_eq!(settings("Regular"), []);
    assert_eq!(settings("poster"), [weight(850.0)]);
    assert_eq!(settings("Bold"), [weight(700.0)]);
    assert_eq!(settings("Extra Black"), [weight(900.0)]);
}

#[test]
fn b4_registered_fonts_are_found_at_once() {
    let fonts = fonts();
    assert_eq!(fonts.typeface_names().len(), 2);
    let two = collection(&[
        styled("Beta", "Regular", 400, false),
        styled("Beta", "Bold", 700, false),
    ]);
    let faces = fonts.register(two).unwrap();
    assert_eq!(faces.len(), 2);
    assert_eq!(fonts.typeface_names(), ["Alpha Mono", "Beta", "Zeta Sans"]);
    assert_eq!(fonts.find("Beta", "Bold").unwrap().typeface(), &faces[1]);
}

#[test]
fn b4_a_bad_font_is_an_error_and_changes_nothing() {
    let err = FontCollection::from_fonts([b"junk".to_vec()]).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-TEXT-0001");
    let fonts = fonts();
    let mut broken = styled("Beta", "Regular", 400, false);
    broken.truncate(200);
    assert!(fonts.register(broken).is_err());
    assert_eq!(fonts.typeface_names().len(), 2);
}

#[test]
fn b4_default_families_can_be_set() {
    let fonts = fonts();
    fonts
        .set_default_family(DefaultFamily::Monospaced, "alpha mono")
        .unwrap();
    assert_eq!(
        fonts.default_family(DefaultFamily::Monospaced).as_deref(),
        Some("Alpha Mono")
    );
    assert_eq!(
        fonts
            .find("Monospace", "Regular")
            .unwrap()
            .typeface()
            .family(),
        "Alpha Mono"
    );
    fonts.rescan();
    assert_eq!(
        fonts.default_family(DefaultFamily::Monospaced).as_deref(),
        Some("Alpha Mono")
    );

    let err = fonts
        .set_default_family(DefaultFamily::Serif, "Unknown")
        .unwrap_err();
    assert!(matches!(err, TextError::NoSuchFamily { .. }));
    assert_eq!(err.code().as_str(), "SYRP-TEXT-0006");
}

#[test]
fn b4_unset_defaults_are_the_first_registered_family_syrp_choice() {
    let fonts = fonts();
    for kind in [
        DefaultFamily::SansSerif,
        DefaultFamily::Serif,
        DefaultFamily::SystemUi,
    ] {
        assert_eq!(
            fonts.default_family(kind).as_deref(),
            Some("Zeta Sans"),
            "{kind:?}"
        );
    }
    fonts
        .set_default_family(DefaultFamily::SansSerif, "Alpha Mono")
        .unwrap();
    assert_eq!(
        fonts.default_family(DefaultFamily::Serif).as_deref(),
        Some("Alpha Mono")
    );
}

#[test]
fn b4_listing_can_run_on_another_thread() {
    let fonts = fonts();
    assert!(format!("{fonts:?}").contains("listed: false"));
    fonts.preload().unwrap().join().unwrap();
    assert!(format!("{fonts:?}").contains("listed: true"));
    assert_eq!(fonts.typeface_names().len(), 2);
}
