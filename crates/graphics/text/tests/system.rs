// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B6: the fonts installed on this computer. What is installed differs from one computer to
//! the next, so each test that needs a font says so and stops when there is none.

use syrp_text::{
    DefaultFamily, Direction, FallbackResolver, Font, FontCollection, FontOptions, ShapedParagraph,
    break_lines, shape,
};

/// The installed fonts, or `None` with a message on a computer without any.
fn system() -> Option<FontCollection> {
    let fonts = FontCollection::system();
    if fonts.typeface_names().is_empty() {
        eprintln!("skipped: this computer has no fonts");
        return None;
    }
    Some(fonts)
}

/// Checks that the default font and fallback cover `text`. Skips when no installed family has
/// all of it.
fn covers(text: &str, locale: &str) {
    let Some(fonts) = system() else { return };
    let has = |family: &String| {
        let found = fonts.find(family, "Regular");
        found.is_some_and(|found| found.typeface().has_glyphs_for(text))
    };
    let names = fonts.typeface_names();
    let Some(family) = names.iter().find(|name| has(name)) else {
        eprintln!("skipped: this computer has no font for {text}");
        return;
    };
    let font = Font::new(FontOptions::new());
    for (range, found) in FallbackResolver::resolve(&font, text, Some(locale)) {
        let face = found.typeface();
        let (part, name) = (&text[range], face.family());
        assert!(
            face.has_glyphs_for(part),
            "{name} lacks some of {part}, which {family} has"
        );
        println!("{part}: {name}");
    }
}

#[test]
fn b6_installed_families_are_listed_with_their_styles() {
    // A runner without fonts would make every test here pass without testing anything.
    #[cfg(any(windows, target_os = "macos"))]
    assert!(!FontCollection::system().typeface_names().is_empty());

    let Some(fonts) = system() else { return };
    let names = fonts.typeface_names();
    assert!(names.is_sorted());
    let styled = names
        .iter()
        .filter(|f| !fonts.typeface_styles(f).is_empty());
    assert!(styled.count() > 0);
}

#[test]
fn b6_every_default_family_resolves() {
    let Some(fonts) = system() else { return };
    let kinds = [
        DefaultFamily::SansSerif,
        DefaultFamily::Serif,
        DefaultFamily::Monospaced,
        DefaultFamily::SystemUi,
        DefaultFamily::Emoji,
    ];
    for kind in kinds {
        let name = fonts.default_family(kind).unwrap();
        println!("{kind:?}: {name}");
        assert!(fonts.find(&name, "Regular").is_some(), "{kind:?}: {name}");
        assert!(fonts.find(kind.placeholder(), "Regular").is_some());
    }
    let font = Font::new(FontOptions::new());
    assert!(font.typeface().is_some() && font.ascent() > 0.0);
}

#[test]
fn b6_a_latin_text_is_covered() {
    covers("Hello, world", "en");
}

#[test]
fn b6_a_cjk_text_is_covered() {
    covers("漢字", "ja");
    covers("汉字", "zh-CN");
}

/// Shapes `text` with the default font and the system's fallback, and checks what holds for any
/// font. Skips when no installed font covers it.
fn shapes(text: &str, language: &str, direction: Direction) {
    if system().is_none() {
        return;
    }
    let font = Font::new(FontOptions::new());
    let mut faces = FallbackResolver::resolve(&font, text, Some(language));
    if !faces.all(|(range, found)| found.typeface().has_glyphs_for(&text[range])) {
        eprintln!("skipped: this computer has no font for {text}");
        return;
    }
    let shaped = shape(&font, text, Direction::Auto, None, Some(language));
    assert_eq!(shaped.direction(), direction);
    let glyphs = shaped.glyphs();
    assert!(!glyphs.is_empty());
    for run in shaped.runs() {
        println!("{}: {}", run.typeface().family(), &text[run.text_range()]);
    }

    let in_order = glyphs.is_sorted_by(|a, b| match direction {
        Direction::RightToLeft => a.cluster() >= b.cluster(),
        _ => a.cluster() <= b.cluster(),
    });
    assert!(in_order, "{glyphs:?}");
    // Marks may take no space, but what they sit on does.
    for cluster in glyphs.chunk_by(|a, b| a.cluster() == b.cluster()) {
        assert!(
            cluster.iter().any(|glyph| glyph.advance() > 0.0),
            "{cluster:?}"
        );
    }
    let sum: f32 = glyphs.iter().map(|glyph| glyph.advance()).sum();
    assert_eq!(shaped.width(), sum);

    let paragraph = ShapedParagraph::new(&font, text, Direction::Auto, Some(language));
    let lines = break_lines(&paragraph, sum / 2.0);
    assert!(lines.len() > 1, "{lines:?}");
    assert!(lines.iter().all(|line| line.width() <= sum / 2.0 + 0.01));
    let end = lines.iter().fold(0, |end, line| {
        assert_eq!(line.text_range().start, end);
        line.text_range().end
    });
    assert_eq!(end, text.len());
}

#[test]
fn b6_a_latin_text_is_shaped() {
    shapes("Office waveform, 120 bpm", "en", Direction::LeftToRight);
}

#[test]
fn b6_a_cjk_text_is_shaped() {
    shapes("漢字かな交じり文", "ja", Direction::LeftToRight);
}

#[test]
fn b6_an_arabic_text_is_shaped() {
    shapes("السلام عليكم", "ar", Direction::RightToLeft);
}
