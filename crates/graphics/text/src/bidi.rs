// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ShapedParagraph`]: shaped text in both directions, ready to be broken into lines.

use std::ops::Range;

use icu_properties::CodePointMapData;
use icu_properties::props::BidiClass;
use icu_segmenter::{GraphemeClusterSegmenter, LineSegmenter, options::LineBreakOptions};
use unicode_bidi::{InitialInfo, Level, ParagraphBidiInfo};

use crate::fallback::is_visible;
use crate::shape::{Item, Shaper, itemise};
use crate::{Direction, Font, ShapedGlyph};

/// A text shaped once, to be broken into lines of any width with [`break_lines`](crate::break_lines).
///
/// Parts that read left to right and parts that read right to left are found with the Unicode
/// Bidirectional Algorithm, and shaped as [`shape`](crate::shape) does. The text may have line
/// breaks in it. Each stretch between paragraph separators, such as `\n`, has its own direction.
///
/// ```no_run
/// use syrp_text::{Direction, Font, FontOptions, ShapedParagraph, break_lines};
/// let font = Font::new(FontOptions::new());
/// let text = ShapedParagraph::new(&font, "The word שלום means peace.", Direction::Auto, None);
/// for line in break_lines(&text, 120.0) {
///     println!("{} is {} wide", &text.text()[line.text_range()], line.width());
/// }
/// ```
#[derive(Clone)]
pub struct ShapedParagraph {
    /// At least one.
    pub(crate) fonts: Vec<Font>,
    pub(crate) text: Box<str>,
    pub(crate) language: Option<Box<str>>,
    /// In text order, without gaps. Empty when the font has no typeface.
    pub(crate) items: Vec<ShapedItem>,
    /// The glyphs of each item, from left to right.
    pub(crate) glyphs: Vec<ShapedGlyph>,
    /// In text order, without gaps.
    pub(crate) units: Vec<Unit>,
    /// Where each bidi paragraph ends, and its level.
    paragraphs: Vec<(usize, u8)>,
}

#[derive(Clone)]
pub(crate) struct ShapedItem {
    pub item: Item,
    pub glyphs: Range<usize>,
}

/// The least that a line can hold: one or more whole grapheme clusters whose glyphs cannot be
/// told apart.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Unit {
    pub start: usize,
    pub width: f32,
    /// Whether a line can or must start here.
    pub before: Break,
    /// Whether a line that starts here has other glyphs than the paragraph.
    pub joined: bool,
    /// Whether it draws nothing, and so does not count at the end of a line.
    pub blank: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Break {
    /// Only when nothing else fits.
    Emergency,
    Allowed,
    Required,
}

impl ShapedParagraph {
    /// Shapes `text`. `direction` is that of every paragraph in it; [`Direction::Auto`] takes
    /// each paragraph's from its first letter that has one. `language` is a tag such as `ja`, as
    /// for [`shape`](crate::shape).
    /// ```
    /// use syrp_text::{Direction, Font, FontOptions, ShapedParagraph};
    /// let font = Font::new(FontOptions::new());
    /// let text = ShapedParagraph::new(&font, "Tempo", Direction::Auto, None);
    /// assert_eq!(text.text(), "Tempo");
    /// ```
    pub fn new(font: &Font, text: &str, direction: Direction, language: Option<&str>) -> Self {
        let fonts = vec![font.clone()];
        Self::with_fonts(fonts, &[(text.len(), 0)], text, direction, language)
    }

    /// Shapes a text in several fonts. `spans` says where each stretch of one font ends, and
    /// the font's index in `fonts`. They cover the text and end between grapheme clusters.
    pub(crate) fn with_fonts(
        fonts: Vec<Font>,
        spans: &[(usize, usize)],
        text: &str,
        direction: Direction,
        language: Option<&str>,
    ) -> Self {
        let mut paragraph = ShapedParagraph {
            fonts: Vec::new(),
            text: text.into(),
            language: language.map(Into::into),
            items: Vec::new(),
            glyphs: Vec::new(),
            units: Vec::new(),
            paragraphs: Vec::new(),
        };
        let levels = paragraph.find_levels(direction);
        // Glyphs count their clusters in 32 bits.
        if u32::try_from(text.len()).is_ok() {
            let mut items = Vec::new();
            let mut start = 0;
            for &(end, font) in spans {
                for mut item in itemise(&fonts[font], &text[start..end], None, language, 0) {
                    item.text = start + item.text.start..start + item.text.end;
                    item.font = font;
                    items.push(item);
                }
                start = end;
            }
            let mut shapers = shapers(&fonts, text, language);
            for item in split_by_level(items, &levels) {
                let start = paragraph.glyphs.len();
                shapers[item.font].shape(&item, &mut paragraph.glyphs);
                let glyphs = start..paragraph.glyphs.len();
                paragraph.items.push(ShapedItem { item, glyphs });
            }
        }
        paragraph.fonts = fonts;
        paragraph.find_units();
        paragraph
    }

    /// The text.
    /// ```
    /// # fn f(paragraph: &syrp_text::ShapedParagraph) {
    /// let bytes = paragraph.text().len();
    /// # }
    /// ```
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The font it was shaped with.
    /// ```
    /// # fn f(paragraph: &syrp_text::ShapedParagraph) {
    /// let line_height = paragraph.font().height();
    /// # }
    /// ```
    pub fn font(&self) -> &Font {
        &self.fonts[0]
    }

    /// Whether a line that starts at byte `at` does so where Unicode allows a break.
    pub(crate) fn allows_break_at(&self, at: usize) -> bool {
        let unit = self.units.binary_search_by_key(&at, |unit| unit.start);
        unit.is_ok_and(|unit| self.units[unit].before != Break::Emergency)
    }

    /// Whether an empty line follows the last unit.
    pub(crate) fn ends_with_line_break(&self) -> bool {
        self.text.is_empty() || self.text.ends_with(is_line_break)
    }

    /// The embedding level of the bidi paragraph around byte `at`.
    pub(crate) fn base_level(&self, at: usize) -> u8 {
        let index = self.paragraphs.partition_point(|(end, _)| *end <= at);
        // An empty last line goes on in the direction of the text before it.
        let paragraph = self.paragraphs.get(index).or(self.paragraphs.last());
        paragraph.map_or(0, |(_, level)| *level)
    }

    /// Finds the bidi paragraphs, and where each stretch of one embedding level ends.
    fn find_levels(&mut self, direction: Direction) -> Vec<(usize, u8)> {
        let text = &*self.text;
        let base = match direction {
            Direction::Auto => None,
            Direction::LeftToRight => Some(Level::ltr()),
            Direction::RightToLeft => Some(Level::rtl()),
        };
        if text.is_empty() || (text.is_ascii() && base != Some(Level::rtl())) {
            let level = base.unwrap_or(Level::ltr()).number();
            self.paragraphs.push((text.len(), level));
            return vec![(text.len(), level)];
        }
        let classes = CodePointMapData::<BidiClass>::new();
        let mut ends: Vec<(usize, u8)> = Vec::new();
        for found in InitialInfo::new_with_data_source(&classes, text, base).paragraphs {
            let Range { start, end } = found.range;
            let part = &text[start..end];
            self.paragraphs.push((end, found.level.number()));
            let info = ParagraphBidiInfo::new_with_data_source(&classes, part, Some(found.level));
            // Applies the rule for tabs, which are at the paragraph's level wherever they are.
            let levels = info.reordered_levels(0..part.len());
            let mut clusters = GraphemeClusterSegmenter::new().segment_str(part);
            let mut at = clusters.next().unwrap_or(0);
            for next in clusters {
                let level = levels[at].number();
                match ends.last_mut() {
                    Some((end, last)) if *last == level => *end = start + next,
                    _ => ends.push((start + next, level)),
                }
                at = next;
            }
        }
        ends
    }

    /// Finds what lines can be made of.
    fn find_units(&mut self) {
        let text = &*self.text;
        let mut clusters = self.clusters().into_iter().peekable();
        let options = LineBreakOptions::default();
        let mut breaks = LineSegmenter::new_lstm(options)
            .segment_str(text)
            .peekable();
        let mut units: Vec<Unit> = Vec::new();
        let mut after_control = true;
        let mut start = 0;
        for end in GraphemeClusterSegmenter::new().segment_str(text).skip(1) {
            let part = &text[start..end];
            let control = part.starts_with(char::is_control);
            // The glyphs of a ligature start before this grapheme cluster, and none starts in it.
            let mut unit = None;
            while let Some((at, width, joined)) = clusters.next_if(|(at, ..)| *at < end) {
                let unit = unit.get_or_insert((0.0, at == start && joined));
                unit.0 += width;
            }
            // Characters without any glyph are not part of what is before them.
            if unit.is_none() && (control || after_control || self.items.is_empty()) {
                unit = Some((0.0, false));
            }
            while breaks.next_if(|at| *at < start).is_some() {}
            let before = match text[..start].chars().next_back() {
                Some(c) if is_line_break(c) => Break::Required,
                Some(_) if breaks.peek() == Some(&start) => Break::Allowed,
                _ => Break::Emergency,
            };
            let blank = part.chars().all(is_blank);
            match (unit, units.last_mut()) {
                (None, Some(last)) => last.blank &= blank,
                (unit, _) => {
                    let (width, joined) = unit.unwrap_or_default();
                    units.push(Unit {
                        start,
                        width,
                        before,
                        joined,
                        blank,
                    });
                }
            }
            after_control = control;
            start = end;
        }
        self.units = units;
    }

    /// The start, width and joining of each cluster, in text order.
    fn clusters(&self) -> Vec<(usize, f32, bool)> {
        let mut clusters: Vec<(usize, f32, bool)> = Vec::new();
        for ShapedItem { item, glyphs } in &self.items {
            let first = clusters.len();
            for same in self.glyphs[glyphs.clone()].chunk_by(|a, b| a.cluster() == b.cluster()) {
                let width = same.iter().fold(0.0, |pen, glyph| pen + glyph.advance());
                let joined = same.iter().any(|glyph| glyph.joined());
                // Every item is cut and shaped with its neighbours in view already.
                let joined = joined && same[0].cluster() != item.text.start;
                clusters.push((same[0].cluster(), width, joined));
            }
            if item.rtl() {
                clusters[first..].reverse();
            }
        }
        clusters
    }
}

impl std::fmt::Debug for ShapedParagraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShapedParagraph")
            .field("text", &self.text)
            .field("fonts", &self.fonts)
            .finish_non_exhaustive()
    }
}

/// One shaper for each font.
pub(crate) fn shapers<'a>(
    fonts: &'a [Font],
    text: &'a str,
    language: Option<&str>,
) -> Vec<Shaper<'a>> {
    let shaper = |font| Shaper::new(font, text, language);
    fonts.iter().map(shaper).collect()
}

/// Cuts items where the level changes.
fn split_by_level(items: Vec<Item>, levels: &[(usize, u8)]) -> Vec<Item> {
    let mut levels = levels.iter().peekable();
    let mut out = Vec::new();
    for mut item in items {
        while let Some(&&(end, level)) = levels.peek() {
            item.level = level;
            if end >= item.text.end {
                break;
            }
            levels.next();
            if end > item.text.start {
                let mut head = item.clone();
                head.text.end = end;
                item.text.start = end;
                out.push(head);
            }
        }
        out.push(item);
    }
    out
}

/// Whether a line ends after `c` in any case.
pub(crate) fn is_line_break(c: char) -> bool {
    matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Whether `c` draws nothing and may hang over the end of a line. No-break spaces may not.
fn is_blank(c: char) -> bool {
    let no_break = matches!(c, '\u{A0}' | '\u{2007}' | '\u{202F}');
    (c.is_whitespace() && !no_break) || !is_visible(c)
}
