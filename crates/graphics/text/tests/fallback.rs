// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: which typeface draws which part of a text. Every test uses `from_fonts`.

mod common;

use common::TestFont;
use syrp_error::Diagnostic;
use syrp_text::{DefaultFamily, FallbackResolver, Font, FontCollection, FontOptions, FontTag};

const GREK: FontTag = FontTag::new(b"Grek");
const HANI: FontTag = FontTag::new(b"Hani");

fn collection() -> FontCollection {
    FontCollection::from_fonts(
        [
            TestFont::new("Latin", "Regular", "abce .\u{301}☺"),
            TestFont::new("Greek", "Regular", "αβγ.\u{301}"),
            TestFont::new("Greek Two", "Regular", "αβγδ"),
            TestFont::new("Symbols", "Regular", "★☺✓👍🏽👩💻"),
            TestFont::new("Han", "Regular", "漢字。"),
            TestFont::new("Han Japan", "Regular", "漢字。"),
        ]
        .map(|font| font.build()),
    )
    .unwrap()
}

fn latin() -> FontOptions {
    FontOptions::new().with_name("Latin")
}

/// The runs as (text, family) pairs. Also checks that they cover the whole text in order and
/// that neighbours differ.
fn runs_in<'t>(font: &Font, text: &'t str, locale: Option<&str>) -> Vec<(&'t str, String)> {
    let mut end = 0;
    let mut out: Vec<(&str, String)> = Vec::new();
    for (range, found) in FallbackResolver::resolve(font, text, locale) {
        let face = found.typeface();
        assert_eq!(range.start, end);
        end = range.end;
        assert_ne!(out.last().map(|run| run.1.as_str()), Some(face.family()));
        out.push((&text[range], face.family().to_owned()));
    }
    assert_eq!(end, text.len());
    out
}

fn check(font: &Font, text: &str, expected: &[(&str, &str)]) {
    let runs = runs_in(font, text, None);
    let runs: Vec<_> = runs.iter().map(|(t, f)| (*t, f.as_str())).collect();
    assert_eq!(runs, expected);
}

#[test]
fn b5_the_fonts_own_typeface_comes_first() {
    let fonts = collection();
    fonts
        .set_script_fallback(GREK, None, &["Greek Two"])
        .unwrap();
    let options = latin().with_name("Greek").with_fallbacks(["Greek Two"]);
    let font = Font::new_in(options, &fonts);
    check(&font, "αβγ", &[("αβγ", "Greek")]);
    check(&font, "αδ", &[("α", "Greek"), ("δ", "Greek Two")]);
}

#[test]
fn b5_option_families_are_tried_in_order() {
    let fonts = collection();
    let with = |families: &[&str]| {
        let options = latin().with_fallbacks(families.iter().copied());
        Font::new_in(options, &fonts)
    };
    check(
        &with(&["Symbols", "Greek", "Greek Two"]),
        "aα★δ",
        &[
            ("a", "Latin"),
            ("α", "Greek"),
            ("★", "Symbols"),
            ("δ", "Greek Two"),
        ],
    );
    check(&with(&["Greek Two", "Greek"]), "α", &[("α", "Greek Two")]);
    // A family that does not exist is passed over.
    check(&with(&["Nowhere", "Greek"]), "α", &[("α", "Greek")]);
}

#[test]
fn b5_option_families_come_before_script_families() {
    let fonts = collection();
    fonts
        .set_script_fallback(GREK, None, &["Greek Two"])
        .unwrap();
    let font = Font::new_in(latin().with_fallbacks(["Greek"]), &fonts);
    check(&font, "αδ", &[("α", "Greek"), ("δ", "Greek Two")]);
}

#[test]
fn b5_script_families_are_tried_in_order_and_only_for_their_script() {
    let fonts = collection();
    let font = Font::new_in(latin(), &fonts);
    check(&font, "aα", &[("aα", "Latin")]);
    fonts
        .set_script_fallback(GREK, None, &["Greek", "Greek Two"])
        .unwrap();
    check(
        &font,
        "aαδ漢",
        &[
            ("a", "Latin"),
            ("α", "Greek"),
            ("δ", "Greek Two"),
            ("漢", "Latin"),
        ],
    );
    fonts.rescan();
    check(&font, "α", &[("α", "Greek")]);
    fonts.set_script_fallback(GREK, None, &[]).unwrap();
    check(&font, "α", &[("α", "Latin")]);
}

#[test]
fn b5_the_locale_picks_between_families_of_one_script() {
    let fonts = collection();
    let set = |locale, family| {
        fonts.set_script_fallback(HANI, locale, &[family]).unwrap();
    };
    set(None, "Han");
    set(Some("ja"), "Han Japan");
    set(Some("zh-TW"), "Symbols");
    let font = Font::new_in(latin(), &fonts);
    let family = |locale| runs_in(&font, "漢", locale)[0].1.clone();
    assert_eq!(family(None), "Han");
    assert_eq!(family(Some("ja")), "Han Japan");
    assert_eq!(family(Some("JA-jp")), "Han Japan");
    assert_eq!(family(Some("zh-CN")), "Han");
    // The list for this locale has no such glyph, and it stands alone.
    assert_eq!(family(Some("zh-TW")), "Latin");
    assert_eq!(family(Some("not a locale")), "Han");
}

#[test]
fn b6_a_locale_is_shortened_until_a_list_fits() {
    let fonts = collection();
    let set = |locale, family| {
        fonts.set_script_fallback(HANI, locale, &[family]).unwrap();
    };
    let font = Font::new_in(latin(), &fonts);
    let family = |locale| runs_in(&font, "漢", Some(locale))[0].1.clone();
    set(None, "Han");
    set(Some("zh-Hant"), "Han Japan");
    assert_eq!(family("zh-Hant"), "Han Japan");
    assert_eq!(family("zh-Hant-TW"), "Han Japan");
    assert_eq!(family("zh_Hant_HK"), "Han Japan");
    // Neither a shorter tag nor another script of the language fits.
    assert_eq!(family("zh"), "Han");
    assert_eq!(family("zh-Hans-CN"), "Han");
    set(Some("zh_Hant_TW"), "Han");
    assert_eq!(family("zh-Hant-TW"), "Han");
    assert_eq!(family("zh-Hant-HK"), "Han Japan");
}

#[test]
fn b5_an_unknown_script_family_is_an_error_and_changes_nothing() {
    let fonts = collection();
    fonts.set_script_fallback(GREK, None, &["Greek"]).unwrap();
    let err = fonts
        .set_script_fallback(GREK, None, &["Greek Two", "Nowhere"])
        .unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-TEXT-0006");
    check(&Font::new_in(latin(), &fonts), "α", &[("α", "Greek")]);
}

#[test]
fn b5_text_that_no_font_has_stays_on_the_primary_typeface() {
    let font = Font::new_in(latin().with_fallbacks(["Greek"]), &collection());
    check(&font, "aжb", &[("aжb", "Latin")]);
    check(&font, "αж", &[("α", "Greek"), ("ж", "Latin")]);
}

#[test]
fn b5_disabled_fallback_uses_only_the_primary_typeface() {
    let fonts = collection();
    fonts.set_script_fallback(GREK, None, &["Greek"]).unwrap();
    let options = latin().with_fallbacks(["Greek", "Symbols"]);
    let font = Font::new_in(options.with_fallback_enabled(false), &fonts);
    check(&font, "aα★", &[("aα★", "Latin")]);
}

#[test]
fn b5_combining_marks_stay_with_their_base() {
    let fonts = collection();
    let font = Font::new_in(latin().with_fallbacks(["Greek Two", "Greek"]), &fonts);
    check(&font, "e\u{301}a", &[("e\u{301}a", "Latin")]);
    // Greek Two has the letter but not the accent, so the whole cluster goes to Greek.
    check(
        &font,
        "aα\u{301}α",
        &[("a", "Latin"), ("α\u{301}", "Greek"), ("α", "Greek Two")],
    );
    // No font has both, so the cluster is not split either.
    check(&font, "aδ\u{301}", &[("aδ\u{301}", "Latin")]);
}

#[test]
fn b5_emoji_stay_whole_with_their_selectors_and_joiners() {
    let fonts = collection();
    fonts
        .set_default_family(DefaultFamily::Emoji, "Symbols")
        .unwrap();
    let font = Font::new_in(latin(), &fonts);
    for emoji in ["★\u{FE0F}", "✓\u{FE0E}", "👍🏽", "👩\u{200D}💻"] {
        let text = format!("a{emoji}b");
        check(
            &font,
            &text,
            &[("a", "Latin"), (emoji, "Symbols"), ("b", "Latin")],
        );
    }
    // The primary face has this one, and the spec's order puts it first.
    check(&font, "a☺\u{FE0F}", &[("a☺\u{FE0F}", "Latin")]);
}

#[test]
fn b5_the_emoji_family_comes_first_only_for_emoji() {
    let fonts = FontCollection::from_fonts(
        [
            TestFont::new("Latin", "Regular", "a"),
            TestFont::new("Text", "Regular", "α★"),
            TestFont::new("Colour", "Regular", "α★"),
        ]
        .map(|font| font.build()),
    )
    .unwrap();
    fonts
        .set_default_family(DefaultFamily::Emoji, "Colour")
        .unwrap();
    fonts.set_script_fallback(GREK, None, &["Text"]).unwrap();
    let font = Font::new_in(latin(), &fonts);
    // The star has no script of its own, so it takes that of the text before it.
    check(&font, "α★", &[("α★", "Text")]);
    check(&font, "α★\u{FE0E}", &[("α★\u{FE0E}", "Text")]);
    check(
        &font,
        "α★\u{FE0F}",
        &[("α", "Text"), ("★\u{FE0F}", "Colour")],
    );
}

#[test]
fn b5_shared_punctuation_takes_the_script_around_it() {
    let fonts = collection();
    fonts.set_script_fallback(HANI, None, &["Han"]).unwrap();
    let font = Font::new_in(latin(), &fonts);
    check(&font, "a漢。", &[("a", "Latin"), ("漢。", "Han")]);
    check(&font, "。漢", &[("。漢", "Han")]);
    // The primary typeface has this full stop.
    check(&font, "漢.", &[("漢", "Han"), (".", "Latin")]);
}

#[test]
fn b5_invisible_characters_do_not_start_a_run_syrp_choice() {
    let font = Font::new_in(latin().with_fallbacks(["Greek"]), &collection());
    let text = "a\r\nb\tα\n\u{200E}β\u{AD}a";
    check(
        &font,
        text,
        &[
            ("a\r\nb\t", "Latin"),
            ("α\n\u{200E}β\u{AD}", "Greek"),
            ("a", "Latin"),
        ],
    );
    check(&font, "\nα", &[("\n", "Latin"), ("α", "Greek")]);
}

#[test]
fn b5_fallback_faces_follow_the_style() {
    let greek = |style: &str, weight| {
        let mut font = TestFont::new("Greek", style, "α");
        font.weight = weight;
        font.build()
    };
    let latin_font = TestFont::new("Latin", "Bold", "a").build();
    let fonts = FontCollection::from_fonts([latin_font, greek("Regular", 400), greek("Bold", 700)])
        .unwrap();
    let style = |options: FontOptions| {
        let font = Font::new_in(options.with_fallbacks(["Greek"]), &fonts);
        let (_, found) = FallbackResolver::resolve(&font, "α", None).next().unwrap();
        found.typeface().style().to_owned()
    };
    assert_eq!(style(latin()), "Regular");
    assert_eq!(style(latin().with_style("Bold")), "Bold");
    // A typeface given by hand brings its own style.
    let bold = fonts.find("Latin", "Bold").unwrap();
    assert_eq!(
        style(FontOptions::new().with_typeface(bold.typeface().clone())),
        "Bold"
    );
}

#[test]
fn b5_results_repeat_and_empty_input_has_no_runs() {
    let fonts = collection();
    let font = Font::new_in(latin().with_fallbacks(["Greek", "Symbols"]), &fonts);
    let resolve = |text| FallbackResolver::resolve(&font, text, None).collect::<Vec<_>>();
    assert_eq!(resolve("aα★ жb"), resolve("aα★ жb"));
    assert_eq!(resolve(""), []);

    let nothing = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    let font = Font::new_in(latin(), &nothing);
    assert_eq!(FallbackResolver::resolve(&font, "a", None).count(), 0);
}
