// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`break_lines`]: shaped text in lines of a width.

use std::ops::Range;

use unicode_bidi::{BidiInfo, Level};

use crate::bidi::{Break, ShapedItem};
use crate::shape::{Item, Shaper};
use crate::{ShapedGlyph, ShapedParagraph, ShapedRun};

/// One line of a [`ShapedParagraph`], with its glyphs in the order they are drawn.
///
/// White space at the end of a line takes part in the line's text and glyphs, but not in its
/// [`width`](Self::width).
///
/// ```no_run
/// # fn f(text: &syrp_text::ShapedParagraph) {
/// for line in syrp_text::break_lines(text, 200.0) {
///     for run in line.shaped().runs() {
///         println!("{} glyphs of {}", run.glyphs().len(), run.typeface().family());
///     }
/// }
/// # }
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    shaped: ShapedRun,
    text: Range<usize>,
    /// Where the white space at the end starts.
    content_end: usize,
    width: f32,
    trailing_width: f32,
}

impl Line {
    /// The glyphs. In a paragraph that reads right to left, the white space at the end of the
    /// line comes first: start the pen [`trailing_width`](Self::trailing_width) further left to
    /// have it hang over the edge.
    /// ```
    /// # fn f(line: &syrp_text::Line) {
    /// let reads = line.shaped().direction();
    /// # }
    /// ```
    pub fn shaped(&self) -> &ShapedRun {
        &self.shaped
    }

    /// The bytes of the text that are on this line, with the white space or the line break that
    /// ends it. Each line starts where the last one ended.
    /// ```
    /// # fn f(text: &str, line: &syrp_text::Line) {
    /// let shown = text[line.text_range()].trim_end();
    /// # }
    /// ```
    pub fn text_range(&self) -> Range<usize> {
        self.text.clone()
    }

    /// The bytes of the text on this line without the white space at its end.
    /// ```
    /// # fn f(line: &syrp_text::Line) {
    /// let is_blank = line.content_range().is_empty();
    /// # }
    /// ```
    pub fn content_range(&self) -> Range<usize> {
        self.text.start..self.content_end
    }

    /// The width in pixels, without the white space at the end.
    /// ```
    /// # fn f(lines: &[syrp_text::Line]) {
    /// let widest = lines.iter().map(|line| line.width()).fold(0.0, f32::max);
    /// # }
    /// ```
    pub fn width(&self) -> f32 {
        self.width
    }

    /// The width of the white space at the end, in pixels.
    /// ```
    /// # fn f(line: &syrp_text::Line) {
    /// let everything = line.width() + line.trailing_width();
    /// # }
    /// ```
    pub fn trailing_width(&self) -> f32 {
        self.trailing_width
    }
}

/// Breaks a text into lines at most `max_width` pixels wide.
///
/// A line ends at the last place in it where Unicode's line breaking rules allow one. A word
/// wider than a line is broken where it reaches the edge, between two characters. A line has at
/// least one character, or one ligature, however narrow `max_width` is. White space at the end of
/// a line does not count, and can hang over the edge.
///
/// `\n`, `\r\n` and Unicode's other line breaks always end a line, and a text that ends with one
/// has an empty line after it. An empty text has one empty line. Pass [`f32::INFINITY`] to break
/// only there. A `max_width` that is not a number counts as 0.
///
/// Letters that join, and kerning, are shaped again where a line cuts them.
///
/// ```no_run
/// use syrp_text::{Direction, Font, FontOptions, ShapedParagraph, break_lines};
/// let font = Font::new(FontOptions::new());
/// let text = ShapedParagraph::new(&font, "One line\nand another", Direction::Auto, None);
/// assert_eq!(break_lines(&text, f32::INFINITY).len(), 2);
/// ```
pub fn break_lines(paragraph: &ShapedParagraph, max_width: f32) -> Vec<Line> {
    // NaN becomes 0 here. The margin is for sums of the same advances in another order.
    let limit = f64::from(max_width.max(0.0)) * (1.0 + 1e-5);
    let mut breaker = Breaker {
        shaper: Shaper::new(
            &paragraph.font,
            &paragraph.text,
            paragraph.language.as_deref(),
        ),
        paragraph,
    };
    let units = &paragraph.units;
    let mut lines = Vec::new();
    let mut start = 0;
    while start < units.len() {
        let mut end = breaker.fill(start, limit);
        let mut line = breaker.line(start, end);
        // Shaping the ends again can have made the line wider.
        while f64::from(line.width) > limit && end - start > 1 {
            end = breaker.shorter(start, end);
            line = breaker.line(start, end);
        }
        lines.push(line);
        start = end;
    }
    if paragraph.ends_with_line_break() {
        lines.push(breaker.line(start, start));
    }
    lines
}

struct Breaker<'a> {
    paragraph: &'a ShapedParagraph,
    shaper: Shaper<'a>,
}

impl Breaker<'_> {
    /// The unit that starts the next line, for a line from unit `start`.
    fn fill(&self, start: usize, limit: f64) -> usize {
        let units = &self.paragraph.units;
        let (mut width, mut allowed) = (0.0, None);
        for (index, unit) in units.iter().enumerate().skip(start) {
            if index > start {
                match unit.before {
                    Break::Required => return index,
                    Break::Allowed => allowed = Some(index),
                    Break::Emergency => {}
                }
            }
            width += f64::from(unit.width);
            if width > limit && !unit.blank {
                return allowed.unwrap_or(index.max(start + 1));
            }
        }
        units.len()
    }

    /// The next best end for a line that was to end at unit `end`.
    fn shorter(&self, start: usize, end: usize) -> usize {
        let inside = &self.paragraph.units[start + 1..end];
        let allowed = inside
            .iter()
            .rposition(|unit| unit.before == Break::Allowed);
        allowed.map_or(end - 1, |index| start + 1 + index)
    }

    /// The line of the units from `start` up to `end`.
    fn line(&mut self, start: usize, end: usize) -> Line {
        let ShapedParagraph { text, units, .. } = self.paragraph;
        let at = |unit: usize| units.get(unit).map_or(text.len(), |unit| unit.start);
        let content = units[start..end].iter().rposition(|unit| !unit.blank);
        let content_end = at(content.map_or(start, |last| start + last + 1));
        let line = at(start)..at(end);
        let base = self.paragraph.base_level(line.start);

        // Each piece, with its glyphs and whether it is before the white space at the end.
        let mut pieces = Vec::new();
        let items = &self.paragraph.items;
        let first = items.partition_point(|shaped| shaped.item.text.end <= line.start);
        for shaped in items[first..]
            .iter()
            .take_while(|s| s.item.text.start < line.end)
        {
            let Range { start, end } = shaped.item.text;
            let (start, end) = (start.max(line.start), end.min(line.end));
            let middle = content_end.clamp(start, end);
            for (part, level) in [(start..middle, shaped.item.level), (middle..end, base)] {
                if !part.is_empty() {
                    let item = Item {
                        text: part,
                        level,
                        ..shaped.item.clone()
                    };
                    let glyphs = self.glyphs(shaped, &item, &line);
                    pieces.push((item, glyphs));
                }
            }
        }

        let mut out = Line {
            shaped: ShapedRun::new(base % 2 == 1),
            text: line,
            content_end,
            width: 0.0,
            trailing_width: 0.0,
        };
        let levels: Vec<_> = (pieces.iter())
            .map(|(item, _)| Level::new(item.level).unwrap_or(Level::ltr()))
            .collect();
        for index in BidiInfo::reorder_visual(&levels) {
            let (item, glyphs) = &pieces[index];
            let width = if item.text.start < content_end {
                &mut out.width
            } else {
                &mut out.trailing_width
            };
            *width = glyphs
                .iter()
                .fold(*width, |pen, glyph| pen + glyph.advance());
            out.shaped.push(item, glyphs.iter().copied());
        }
        out
    }

    /// The glyphs of the part of a shaped item on a line: those the item has, unless an end of
    /// the line changes them.
    fn glyphs(&mut self, whole: &ShapedItem, part: &Item, line: &Range<usize>) -> Vec<ShapedGlyph> {
        let glyphs = &self.paragraph.glyphs[whole.glyphs.clone()];
        let units = &self.paragraph.units;
        let cut_changes = |at: usize| {
            let unit = units.binary_search_by_key(&at, |unit| unit.start);
            unit.is_ok_and(|unit| units[unit].joined)
        };
        let changed = (part.text.start == line.start && cut_changes(line.start))
            || (part.text.end == line.end && cut_changes(line.end));
        if part.rtl() == whole.item.rtl() && !changed {
            // Clusters go up in the glyphs, or down from right to left.
            let before = |at: usize| match part.rtl() {
                false => glyphs.partition_point(|glyph| glyph.cluster() < at),
                true => glyphs.partition_point(|glyph| glyph.cluster() >= at),
            };
            let (a, b) = (before(part.text.start), before(part.text.end));
            return glyphs[a.min(b)..a.max(b)].to_vec();
        }
        let mut glyphs = Vec::new();
        self.shaper.shape(part, &mut glyphs);
        glyphs
    }
}
