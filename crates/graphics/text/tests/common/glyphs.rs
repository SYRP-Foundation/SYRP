// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! A font and helpers for glyph arrangements.
//!
//! A space is 50 pixels wide, `a` 60, `b` 70, the ellipsis 80, and the Hebrew letters 90 and
//! 100. Lines reach 80 up and 20 down, and glyphs are boxes from 10 to 40 pixels right and 70 up.

#![allow(dead_code, unreachable_pub)]

use syrp_geom::Rect;
use syrp_text::{Font, FontCollection, FontOptions, GlyphArrangement};

use crate::common::TestFont;

pub fn font_of(test: &TestFont, options: FontOptions) -> Font {
    let fonts = FontCollection::from_fonts([test.build()]).unwrap();
    Font::new_in(options.with_name("Test").with_point_height(100.0), &fonts)
}

pub fn font() -> Font {
    let test = TestFont::new("Test", "Regular", " ab…אב");
    font_of(&test, FontOptions::new())
}

pub fn r(x: f32, y: f32, w: f32, h: f32) -> Rect<f32> {
    Rect::new(x, y, w, h)
}

pub fn xs(glyphs: &GlyphArrangement) -> Vec<f32> {
    glyphs.glyphs().map(|glyph| glyph.x()).collect()
}

/// The text of each glyph, `~` for one that the text does not have, and lines apart.
pub fn shown(text: &str, glyphs: &GlyphArrangement) -> Vec<String> {
    let mut lines: Vec<(f32, String)> = Vec::new();
    for glyph in glyphs.glyphs() {
        let part = &text[glyph.char_range()];
        let part = if part.is_empty() { "~" } else { part };
        match lines.last_mut() {
            Some((y, line)) if *y == glyph.y() => line.push_str(part),
            _ => lines.push((glyph.y(), part.to_owned())),
        }
    }
    lines.into_iter().map(|(_, line)| line).collect()
}
