// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What the words of a style name ask for.

use fontique::{FontStyle, FontWeight, FontWidth};

/// The weight, width and slant that a style name such as `Semi Bold Condensed Italic` means.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StyleRequest {
    pub(crate) weight: FontWeight,
    pub(crate) width: FontWidth,
    pub(crate) slant: FontStyle,
}

/// Longer words come before the words they contain.
const WEIGHTS: [(&str, FontWeight); 18] = [
    ("extrablack", FontWeight::EXTRA_BLACK),
    ("ultrablack", FontWeight::EXTRA_BLACK),
    ("extrabold", FontWeight::EXTRA_BOLD),
    ("ultrabold", FontWeight::EXTRA_BOLD),
    ("semibold", FontWeight::SEMI_BOLD),
    ("demibold", FontWeight::SEMI_BOLD),
    ("extralight", FontWeight::EXTRA_LIGHT),
    ("ultralight", FontWeight::EXTRA_LIGHT),
    ("semilight", FontWeight::SEMI_LIGHT),
    ("demilight", FontWeight::SEMI_LIGHT),
    ("hairline", FontWeight::THIN),
    ("thin", FontWeight::THIN),
    ("light", FontWeight::LIGHT),
    ("medium", FontWeight::MEDIUM),
    ("black", FontWeight::BLACK),
    ("heavy", FontWeight::BLACK),
    ("bold", FontWeight::BOLD),
    ("demi", FontWeight::SEMI_BOLD),
];

const WIDTHS: [(&str, FontWidth); 11] = [
    ("ultracondensed", FontWidth::ULTRA_CONDENSED),
    ("extracondensed", FontWidth::EXTRA_CONDENSED),
    ("semicondensed", FontWidth::SEMI_CONDENSED),
    ("condensed", FontWidth::CONDENSED),
    ("narrow", FontWidth::CONDENSED),
    ("ultraexpanded", FontWidth::ULTRA_EXPANDED),
    ("extraexpanded", FontWidth::EXTRA_EXPANDED),
    ("semiexpanded", FontWidth::SEMI_EXPANDED),
    ("expanded", FontWidth::EXPANDED),
    ("extended", FontWidth::EXPANDED),
    ("wide", FontWidth::EXPANDED),
];

impl StyleRequest {
    /// Reads the words of `style`. Case, spaces and hyphens do not matter, and words it does
    /// not know are ignored, so any other text means a regular style.
    pub(crate) fn parse(style: &str) -> Self {
        let letters = style.chars().filter(|c| c.is_alphanumeric());
        let text: String = letters.flat_map(char::to_lowercase).collect();
        let has = |word: &str| text.contains(word);
        StyleRequest {
            weight: (WEIGHTS.iter().find(|(word, _)| has(word)))
                .map_or(FontWeight::NORMAL, |(_, weight)| *weight),
            width: (WIDTHS.iter().find(|(word, _)| has(word)))
                .map_or(FontWidth::NORMAL, |(_, width)| *width),
            slant: if has("italic") {
                FontStyle::Italic
            } else if has("oblique") || has("slanted") {
                FontStyle::Oblique(None)
            } else {
                FontStyle::Normal
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b4_style_words_are_read_in_any_spelling_syrp_choice() {
        let parse = |style| {
            let s = StyleRequest::parse(style);
            (s.weight.value(), s.width.percentage(), s.slant)
        };
        let (upright, italic) = (FontStyle::Normal, FontStyle::Italic);
        assert_eq!(parse("Regular"), (400.0, 100.0, upright));
        assert_eq!(parse(""), (400.0, 100.0, upright));
        assert_eq!(parse("Book"), (400.0, 100.0, upright));
        assert_eq!(parse("Bold Italic"), (700.0, 100.0, italic));
        for style in ["SemiBold", "semi bold", "Semi-Bold", "Demibold"] {
            assert_eq!(parse(style), (600.0, 100.0, upright), "{style}");
        }
        assert_eq!(parse("Extra Condensed Light Italic"), (300.0, 62.5, italic));
        assert_eq!(parse("ExtraLight"), (200.0, 100.0, upright));
        assert_eq!(
            parse("Black Oblique"),
            (900.0, 100.0, FontStyle::Oblique(None))
        );
    }
}
