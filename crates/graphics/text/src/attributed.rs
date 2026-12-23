// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AttributedString`]: a text in several fonts and colours, and how to lay it out.

use std::ops::{Bound, Range, RangeBounds};

use icu_segmenter::GraphemeClusterSegmenter;
use syrp_geom::Justification;
use syrp_gfx_api::Colour;

use crate::{Direction, Font, FontOptions, TextError};

/// Where a line that is too long goes on.
///
/// ```
/// assert_eq!(syrp_text::WordWrap::default(), syrp_text::WordWrap::ByWord);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WordWrap {
    /// Lines end only at line breaks in the text, however long they are.
    None,
    /// Lines end between words, as for [`break_lines`](crate::break_lines).
    #[default]
    ByWord,
    /// Lines end after the last character that fits, in a word or not.
    #[doc(alias = "byChar")]
    ByCharacter,
}

/// A stretch of an [`AttributedString`] in one font and one colour.
///
/// ```
/// # fn f(text: &syrp_text::AttributedString) {
/// for run in text.runs() {
///     println!("{:?} is in {}", &text.text()[run.range()], run.font().options().name());
/// }
/// # }
/// ```
#[doc(alias = "Attribute")]
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeRun {
    range: Range<usize>,
    font: Font,
    colour: Colour,
}

impl AttributeRun {
    /// The bytes of the text it covers. Never empty.
    /// ```
    /// # fn f(run: &syrp_text::AttributeRun) {
    /// let bytes = run.range().len();
    /// # }
    /// ```
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    /// The font.
    /// ```
    /// # fn f(run: &syrp_text::AttributeRun) {
    /// let height = run.font().height();
    /// # }
    /// ```
    pub fn font(&self) -> &Font {
        &self.font
    }

    /// The colour of the text.
    /// ```
    /// # fn f(run: &syrp_text::AttributeRun) {
    /// let is_black = run.colour() == syrp_gfx_api::Colour::BLACK;
    /// # }
    /// ```
    pub fn colour(&self) -> Colour {
        self.colour
    }

    fn looks_like(&self, other: &Self) -> bool {
        self.colour == other.colour && self.font == other.font
    }
}

/// A text with a font and a colour for each part of it, and the settings to lay it out with
/// ([`TextLayout`](crate::TextLayout)).
///
/// The [`runs`](Self::runs) always cover the whole text, in order, without gaps or overlaps.
/// Neighbouring runs differ. A run never ends inside a grapheme cluster (what a reader sees as
/// one character, such as a letter with its accent): a range that does is made wider, to take in
/// the whole character.
///
/// Ranges are in bytes, as for `str`.
///
/// ```
/// use syrp_gfx_api::Colour;
/// use syrp_text::{AttributedString, Font, FontOptions};
/// let font = Font::new(FontOptions::new().with_height(16.0));
/// let mut text = AttributedString::new();
/// text.append("Cutoff ", &font, Colour::BLACK);
/// text.append("440 Hz", &font.with_bold(true), Colour::BLACK);
/// text.set_colour(7..10, Colour::from_rgba(200, 0, 0, 255))?;
/// let parts: Vec<_> = text.runs().iter().map(|run| &text.text()[run.range()]).collect();
/// assert_eq!(parts, ["Cutoff ", "440", " Hz"]);
/// # Ok::<(), syrp_text::TextError>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct AttributedString {
    text: String,
    runs: Vec<AttributeRun>,
    justification: Justification,
    word_wrap: WordWrap,
    direction: Direction,
    line_spacing: f32,
    justify_last_lines: bool,
}

impl AttributedString {
    /// An empty text, to be placed left and at the top, with lines that end between words.
    /// ```
    /// assert!(syrp_text::AttributedString::new().text().is_empty());
    /// ```
    pub fn new() -> Self {
        AttributedString {
            text: String::new(),
            runs: Vec::new(),
            justification: Justification::LEFT,
            word_wrap: WordWrap::default(),
            direction: Direction::default(),
            line_spacing: 0.0,
            justify_last_lines: false,
        }
    }

    /// The whole text.
    /// ```
    /// # fn f(text: &syrp_text::AttributedString) {
    /// let bytes = text.text().len();
    /// # }
    /// ```
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The fonts and colours, in the order of the text. Empty only for an empty text.
    /// ```
    /// use syrp_gfx_api::Colour;
    /// use syrp_text::{AttributedString, Font, FontOptions};
    /// let font = Font::new(FontOptions::new());
    /// let mut text = AttributedString::new();
    /// text.append("one ", &font, Colour::BLACK);
    /// text.append("run", &font, Colour::BLACK);
    /// assert_eq!(text.runs().len(), 1);
    /// ```
    #[doc(alias = "getAttribute")]
    #[doc(alias = "getNumAttributes")]
    pub fn runs(&self) -> &[AttributeRun] {
        &self.runs
    }

    /// Replaces the text and leaves the fonts and colours where they are. What is past the end
    /// of a shorter text is dropped, and the last font and colour go on to the end of a longer
    /// one. A text that was empty becomes black, in the default font ([`FontOptions::new`]).
    /// ```
    /// let mut text = syrp_text::AttributedString::new();
    /// text.set_text("Volume");
    /// assert_eq!(text.runs()[0].range(), 0..6);
    /// ```
    pub fn set_text(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
        let end = text.len();
        self.runs.retain(|run| run.range.start < end);
        match self.runs.last_mut() {
            Some(last) => last.range.end = end,
            None if end > 0 => self.runs.push(AttributeRun {
                range: 0..end,
                font: Font::new(FontOptions::new()),
                colour: Colour::BLACK,
            }),
            None => {}
        }
        self.align_runs(0);
    }

    /// Adds text at the end.
    ///
    /// An accent, or anything else that joins the last character of the text so far, takes on
    /// that character's font and colour.
    /// ```
    /// use syrp_gfx_api::Colour;
    /// use syrp_text::{AttributedString, Font, FontOptions};
    /// let mut text = AttributedString::new();
    /// text.append("Gain", &Font::new(FontOptions::new()), Colour::BLACK);
    /// assert_eq!(text.text(), "Gain");
    /// ```
    pub fn append(&mut self, text: &str, font: &Font, colour: Colour) {
        let start = self.text.len();
        self.text.push_str(text);
        self.runs.push(AttributeRun {
            range: start..self.text.len(),
            font: font.clone(),
            colour,
        });
        self.align_runs(start);
    }

    /// Adds the text, fonts and colours of `other` at the end, but not its other settings.
    /// ```
    /// use syrp_text::AttributedString;
    /// let (mut a, mut b) = (AttributedString::new(), AttributedString::new());
    /// a.set_text("one ");
    /// b.set_text("two");
    /// a.append_string(&b);
    /// assert_eq!(a.text(), "one two");
    /// ```
    #[doc(alias = "append")]
    pub fn append_string(&mut self, other: &AttributedString) {
        let start = self.text.len();
        self.text.push_str(&other.text);
        self.runs.extend(other.runs.iter().map(|run| AttributeRun {
            range: start + run.range.start..start + run.range.end,
            ..run.clone()
        }));
        self.align_runs(start);
    }

    /// Removes the text with its fonts and colours. The other settings stay.
    /// ```
    /// let mut text = syrp_text::AttributedString::new();
    /// text.set_text("Gone");
    /// text.clear();
    /// assert!(text.runs().is_empty());
    /// ```
    pub fn clear(&mut self) {
        self.text.clear();
        self.runs.clear();
    }

    /// Sets the font of a part of the text, or of all of it with `..`.
    ///
    /// # Errors
    /// [`TextError::RangeOutOfBounds`] if the range is backwards or reaches past the end of the
    /// text. The text is then unchanged.
    /// ```
    /// use syrp_text::{AttributedString, Font, FontOptions};
    /// let mut text = AttributedString::new();
    /// text.set_text("Big and small");
    /// text.set_font(..3, &Font::new(FontOptions::new().with_height(40.0)))?;
    /// assert_eq!(text.runs()[0].font().height(), 40.0);
    /// # Ok::<(), syrp_text::TextError>(())
    /// ```
    pub fn set_font(
        &mut self,
        range: impl RangeBounds<usize>,
        font: &Font,
    ) -> Result<(), TextError> {
        self.change(&range, |run| run.font = font.clone())
    }

    /// Sets the colour of a part of the text, or of all of it with `..`.
    ///
    /// # Errors
    /// As for [`set_font`](Self::set_font).
    /// ```
    /// use syrp_error::Diagnostic;
    /// use syrp_gfx_api::Colour;
    /// let mut text = syrp_text::AttributedString::new();
    /// text.set_text("Peak");
    /// text.set_colour(.., Colour::WHITE)?;
    /// let error = text.set_colour(2..9, Colour::BLACK).unwrap_err();
    /// assert_eq!(error.code().as_str(), "SYRP-TEXT-0100");
    /// # Ok::<(), syrp_text::TextError>(())
    /// ```
    pub fn set_colour(
        &mut self,
        range: impl RangeBounds<usize>,
        colour: Colour,
    ) -> Result<(), TextError> {
        self.change(&range, |run| run.colour = colour)
    }

    /// Where to place the text: left at first.
    /// ```
    /// use syrp_geom::Justification;
    /// assert_eq!(syrp_text::AttributedString::new().justification(), Justification::LEFT);
    /// ```
    pub fn justification(&self) -> Justification {
        self.justification
    }

    /// Sets where to place the lines in the width, and the text in the height, of an area.
    ///
    /// With [`Justification::HORIZONTALLY_JUSTIFIED`], the spaces in a line are widened until it
    /// fills the width. The last line of each paragraph stays as it is, at the side where the
    /// paragraph starts, unless [`set_justify_last_lines`](Self::set_justify_last_lines) says
    /// otherwise.
    /// ```
    /// use syrp_geom::Justification;
    /// let mut text = syrp_text::AttributedString::new();
    /// text.set_justification(Justification::CENTRED);
    /// assert_eq!(text.justification(), Justification::CENTRED);
    /// ```
    pub fn set_justification(&mut self, justification: Justification) {
        self.justification = justification;
    }

    /// Whether justified text also stretches the last line of each paragraph: not at first.
    /// ```
    /// assert!(!syrp_text::AttributedString::new().justify_last_lines());
    /// ```
    pub fn justify_last_lines(&self) -> bool {
        self.justify_last_lines
    }

    /// Sets whether justified text also stretches the last line of each paragraph.
    /// ```
    /// let mut text = syrp_text::AttributedString::new();
    /// text.set_justify_last_lines(true);
    /// assert!(text.justify_last_lines());
    /// ```
    pub fn set_justify_last_lines(&mut self, stretch: bool) {
        self.justify_last_lines = stretch;
    }

    /// How lines that are too long are broken: between words at first.
    /// ```
    /// use syrp_text::{AttributedString, WordWrap};
    /// assert_eq!(AttributedString::new().word_wrap(), WordWrap::ByWord);
    /// ```
    pub fn word_wrap(&self) -> WordWrap {
        self.word_wrap
    }

    /// Sets how lines that are too long are broken.
    /// ```
    /// use syrp_text::{AttributedString, WordWrap};
    /// let mut text = AttributedString::new();
    /// text.set_word_wrap(WordWrap::None);
    /// assert_eq!(text.word_wrap(), WordWrap::None);
    /// ```
    pub fn set_word_wrap(&mut self, word_wrap: WordWrap) {
        self.word_wrap = word_wrap;
    }

    /// Which way the text reads: found for each paragraph at first.
    /// ```
    /// use syrp_text::{AttributedString, Direction};
    /// assert_eq!(AttributedString::new().reading_direction(), Direction::Auto);
    /// ```
    pub fn reading_direction(&self) -> Direction {
        self.direction
    }

    /// Sets which way every paragraph reads. [`Direction::Auto`], JUCE's `natural`, takes it
    /// from each paragraph's first letter that has one.
    /// ```
    /// use syrp_text::{AttributedString, Direction};
    /// let mut text = AttributedString::new();
    /// text.set_reading_direction(Direction::RightToLeft);
    /// assert_eq!(text.reading_direction(), Direction::RightToLeft);
    /// ```
    pub fn set_reading_direction(&mut self, direction: Direction) {
        self.direction = direction;
    }

    /// The extra distance between lines in pixels: 0 at first.
    /// ```
    /// assert_eq!(syrp_text::AttributedString::new().line_spacing(), 0.0);
    /// ```
    pub fn line_spacing(&self) -> f32 {
        self.line_spacing
    }

    /// Sets an extra distance between lines, in pixels. A negative one moves lines together. One
    /// that is not finite counts as 0.
    /// ```
    /// let mut text = syrp_text::AttributedString::new();
    /// text.set_line_spacing(4.0);
    /// assert_eq!(text.line_spacing(), 4.0);
    /// ```
    pub fn set_line_spacing(&mut self, distance: f32) {
        self.line_spacing = if distance.is_finite() { distance } else { 0.0 };
    }

    fn change(
        &mut self,
        range: &impl RangeBounds<usize>,
        change: impl Fn(&mut AttributeRun),
    ) -> Result<(), TextError> {
        let len = self.text.len();
        let start = match range.start_bound() {
            Bound::Included(start) => *start,
            Bound::Excluded(before) => before.saturating_add(1),
            Bound::Unbounded => 0,
        };
        let end = match range.end_bound() {
            Bound::Included(last) => last.saturating_add(1),
            Bound::Excluded(end) => *end,
            Bound::Unbounded => len,
        };
        if start > end || end > len {
            return Err(TextError::RangeOutOfBounds { start, end, len });
        }
        if start == end {
            return Ok(());
        }
        let first = self.split_at(cluster_around(&self.text, start).start);
        let last = self.split_at(cluster_around(&self.text, end).end);
        self.runs[first..last].iter_mut().for_each(change);
        // The runs on both sides may look the same now.
        let touched = first.saturating_sub(1)..(last + 1).min(self.runs.len());
        let merged = merged(self.runs[touched.clone()].iter().cloned());
        self.runs.splice(touched, merged);
        Ok(())
    }

    /// Makes a run start at `at`, which is between two clusters, and returns its index.
    fn split_at(&mut self, at: usize) -> usize {
        let index = self.runs.partition_point(|run| run.range.end <= at);
        match self.runs.get_mut(index) {
            Some(run) if run.range.start < at => {
                let mut head = run.clone();
                head.range.end = at;
                run.range.start = at;
                self.runs.insert(index, head);
                index + 1
            }
            _ => index,
        }
    }

    /// Moves the ends of runs that are inside a cluster to its end, and merges runs that look the
    /// same, after the text from byte `changed` on has changed.
    fn align_runs(&mut self, changed: usize) {
        let first = self.runs.partition_point(|run| run.range.end < changed);
        let mut start = self.runs.get(first).map_or(0, |run| run.range.start);
        let mut at = start.max(boundary_before(&self.text, changed));
        let clusters = GraphemeClusterSegmenter::new();
        let from = at;
        let mut ends = (clusters.segment_str(&self.text[from..])).map(|end| from + end);
        let mut tail: Vec<_> = self.runs.drain(first..).collect();
        for run in &mut tail {
            let end = run.range.end;
            at = if at < end {
                ends.find(|cluster_end| *cluster_end >= end).unwrap_or(end)
            } else {
                at.max(start)
            };
            run.range = start..at;
            start = at;
        }
        let from = self.runs.len().saturating_sub(1);
        let before = self.runs.drain(from..).collect::<Vec<_>>();
        self.runs.extend(merged(before.into_iter().chain(tail)));
    }
}

impl Default for AttributedString {
    fn default() -> Self {
        Self::new()
    }
}

/// Leaves out empty runs, and joins neighbours that look the same.
fn merged(runs: impl Iterator<Item = AttributeRun>) -> Vec<AttributeRun> {
    let mut out: Vec<AttributeRun> = Vec::new();
    for run in runs.filter(|run| !run.range.is_empty()) {
        match out.last_mut() {
            Some(last) if last.looks_like(&run) => last.range.end = run.range.end,
            _ => out.push(run),
        }
    }
    out
}

/// A place at or before `at` that is surely between two clusters. Only `\r\n` joins two ASCII
/// characters.
fn boundary_before(text: &str, at: usize) -> usize {
    let bytes = text.as_bytes();
    let between = |at: &usize| match (bytes.get(at - 1), bytes.get(*at)) {
        (Some(b'\r'), Some(b'\n')) => false,
        (Some(before), Some(after)) => before.is_ascii() && after.is_ascii(),
        _ => false,
    };
    (1..=at).rev().find(between).unwrap_or(0)
}

/// The cluster that `at` is inside of, or an empty range at `at` if it is between two.
fn cluster_around(text: &str, at: usize) -> Range<usize> {
    let mut start = boundary_before(text, at);
    if start == at || at == text.len() {
        return at..at;
    }
    let from = start;
    for end in GraphemeClusterSegmenter::new().segment_str(&text[from..]) {
        let end = from + end;
        if end == at {
            return at..at;
        }
        if end > at {
            return start..end;
        }
        start = end;
    }
    at..at
}
