// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Lets the parser take its fonts from `syrp-text`.

use std::sync::{Mutex, PoisonError};

use syrp_text::{
    DefaultFamily, FallbackResolver, Font, FontCollection, FontMatch, FontOptions, Typeface,
};
use usvg::{FontData, FontFamily, FontKey, FontResolver, FontStretch, FontStyle};

use super::{Losses, SvgLoss};

pub(super) struct Fonts {
    /// `None` is the shared collection of system fonts, which is not touched before it is needed.
    collection: Option<FontCollection>,
    losses: Losses,
    /// The faces given out: key `n` is at `n`.
    faces: Mutex<Vec<Typeface>>,
}

/// Font data that keeps its typeface loaded.
struct Data(Typeface);

impl AsRef<[u8]> for Data {
    fn as_ref(&self) -> &[u8] {
        self.0.data()
    }
}

impl Fonts {
    pub(super) fn new(collection: Option<FontCollection>, losses: Losses) -> Self {
        Self {
            collection,
            losses,
            faces: Mutex::default(),
        }
    }

    fn font(&self, options: FontOptions) -> Font {
        match &self.collection {
            Some(collection) => Font::new_in(options, collection),
            None => Font::new(options),
        }
    }

    fn key(&self, found: &FontMatch) -> FontKey {
        let mut faces = self.faces.lock().unwrap_or_else(PoisonError::into_inner);
        let known = faces.iter().position(|face| face == found.typeface());
        FontKey(known.unwrap_or_else(|| {
            faces.push(found.typeface().clone());
            faces.len() - 1
        }) as u64)
    }

    fn face(&self, key: FontKey) -> Option<Typeface> {
        let faces = self.faces.lock().unwrap_or_else(PoisonError::into_inner);
        faces.get(usize::try_from(key.0).ok()?).cloned()
    }
}

impl FontResolver for Fonts {
    fn select_font(&self, font: &usvg::Font) -> Option<FontKey> {
        let collection = self.font(FontOptions::new()).collection().clone();
        let style = style_name(font);
        let serif = DefaultFamily::Serif.placeholder();
        let sans = DefaultFamily::SansSerif.placeholder();
        let families = font.families().iter().filter_map(|family| match family {
            FontFamily::Named(name) => Some(name.as_str()),
            FontFamily::Serif => Some(serif),
            FontFamily::SansSerif => Some(sans),
            FontFamily::Monospace => Some(DefaultFamily::Monospaced.placeholder()),
            FontFamily::Cursive | FontFamily::Fantasy => None,
        });
        let mut families = families.chain([sans, serif]);
        let found = families.find_map(|family| collection.find(family, &style));
        if found.is_none() {
            self.losses.add(SvgLoss::Text);
        }
        found.map(|found| self.key(&found))
    }

    fn select_fallback(&self, c: char, font: &usvg::Font, used: &[FontKey]) -> Option<FontKey> {
        let first = self.face(*used.first()?)?;
        let options = FontOptions::new()
            .with_typeface(first)
            .with_style(style_name(font));
        let mut text = [0; 4];
        let text: &str = c.encode_utf8(&mut text);
        let mut runs = FallbackResolver::resolve(&self.font(options), text, None);
        let found = runs
            .next()
            .filter(|(_, found)| found.typeface().has_glyphs_for(text));
        if found.is_none() {
            self.losses.add(SvgLoss::Text);
        }
        found.map(|(_, found)| self.key(&found))
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        let face = self.face(key)?;
        let index = face.face_index();
        Some(FontData::new(Data(face), index))
    }
}

/// The words that `FontCollection::find` reads.
fn style_name(font: &usvg::Font) -> String {
    let weight = match font.weight() {
        0..=149 => "Thin",
        150..=249 => "ExtraLight",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "SemiBold",
        650..=749 => "Bold",
        750..=849 => "ExtraBold",
        _ => "Black",
    };
    let width = match font.stretch() {
        FontStretch::UltraCondensed => " UltraCondensed",
        FontStretch::ExtraCondensed => " ExtraCondensed",
        FontStretch::Condensed => " Condensed",
        FontStretch::SemiCondensed => " SemiCondensed",
        FontStretch::Normal => "",
        FontStretch::SemiExpanded => " SemiExpanded",
        FontStretch::Expanded => " Expanded",
        FontStretch::ExtraExpanded => " ExtraExpanded",
        FontStretch::UltraExpanded => " UltraExpanded",
    };
    let slant = match font.style() {
        FontStyle::Normal => "",
        FontStyle::Italic => " Italic",
        FontStyle::Oblique => " Oblique",
    };
    format!("{weight}{width}{slant}")
}
