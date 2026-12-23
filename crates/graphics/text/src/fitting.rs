// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Making text fit: cutting a line short, and squashing or breaking a text to fill a rectangle.

use std::ops::Range;

use syrp_geom::{Justification, Point, Rect};

use crate::arrangement::Placed;
use crate::lines::{lines_of, single_line};
use crate::{Direction, Font, GlyphArrangement, Line, ShapedParagraph};

/// The least horizontal scale of a fitted text whose caller names none.
const MIN_SCALE: f32 = 0.7;
/// How often the range of scales is halved in the search for the best one.
const SCALE_STEPS: u32 = 8;

impl GlyphArrangement {
    /// Like [`add_line_of_text`](Self::add_line_of_text), but a text wider than `max_width`
    /// pixels is cut short. With `use_ellipsis`, an ellipsis takes the place of what is missing.
    /// White space at the end of the text does not count.
    ///
    /// Nothing is added when there is no room for a character, or for the ellipsis.
    /// ```no_run
    /// use syrp_text::{Font, FontOptions, GlyphArrangement};
    /// let mut glyphs = GlyphArrangement::new();
    /// let font = Font::new(FontOptions::new());
    /// glyphs.add_curtailed_line_of_text(&font, "A long file name.wav", 0.0, 20.0, 60.0, true);
    /// ```
    pub fn add_curtailed_line_of_text(
        &mut self,
        font: &Font,
        text: &str,
        x: f32,
        y: f32,
        max_width: f32,
        use_ellipsis: bool,
    ) {
        let paragraph = ShapedParagraph::new(font, text, Direction::Auto, None);
        let line = single_line(&paragraph);
        if line.width() <= max_width {
            self.add_whole_line(font, text, &line, Point::new(x, y));
        } else if let Some(cut) = curtailed_line(&paragraph, &line, max_width, use_ellipsis) {
            let pens = cut.line.pens(cut.line.width(), Justification::LEFT);
            self.add_line(
                font,
                &Placed {
                    line: &cut.line,
                    text: &cut.text,
                    pens: &pens,
                    scale: 1.0,
                    at: Point::new(x, y),
                    source: 0..cut.kept,
                },
            );
        }
    }

    /// Fits a text into a rectangle, as well as it can be done:
    ///
    /// 1. on one line, or on up to `max_lines` lines that fit in the height, broken between words;
    /// 2. squashed sideways, no more than is needed and never below `min_horizontal_scale` times
    ///    its width;
    /// 3. at that scale, with words broken that are wider than the rectangle;
    /// 4. cut short, with an ellipsis at the end.
    ///
    /// A `min_horizontal_scale` of 1 never squashes, and 0 means 0.7. A `max_lines` of 0 counts
    /// as 1. White space at both ends of the text is left out, and a text with more line breaks
    /// than there can be lines has spaces in their place. `justification` places the lines in the
    /// rectangle, as for [`add_justified_text`](Self::add_justified_text), and the block of lines
    /// in its height.
    /// ```no_run
    /// use syrp_geom::{Justification, Rect};
    /// use syrp_text::{Font, FontOptions, GlyphArrangement};
    /// let font = Font::new(FontOptions::new());
    /// let knob = Rect::new(0.0, 60.0, 50.0, 30.0);
    /// let mut glyphs = GlyphArrangement::new();
    /// glyphs.add_fitted_text(&font, "Filter resonance", knob, Justification::CENTRED, 2, 0.0);
    /// ```
    pub fn add_fitted_text(
        &mut self,
        font: &Font,
        text: &str,
        area: Rect<f32>,
        justification: Justification,
        max_lines: usize,
        min_horizontal_scale: f32,
    ) {
        let fitted = fitted_lines(font, text, area, max_lines, min_horizontal_scale);
        if fitted.lines.is_empty() {
            return;
        }
        let options = font.options();
        let scale = options.horizontal_scale() * fitted.scale;
        let squashed = font.resized(options.clone().with_horizontal_scale(scale));
        let block = Rect::new(0.0, 0.0, 0.0, fitted.lines.len() as f32 * font.height());
        let top = justification.applied_to_rect(block, area).y();
        for (index, part) in fitted.lines.iter().enumerate() {
            let width = area.width() / fitted.scale;
            let pens = part
                .line
                .pens_in_paragraph(&part.text, width, justification);
            let baseline = top + font.ascent() + index as f32 * font.height();
            self.add_line(
                &squashed,
                &Placed {
                    line: &part.line,
                    text: &part.text,
                    pens: &pens,
                    scale: fitted.scale,
                    at: Point::new(area.x(), baseline),
                    source: part.source.clone(),
                },
            );
        }
    }
}

/// A line that was cut short.
struct Curtailed {
    line: Line,
    /// What the line shows, with the ellipsis.
    text: String,
    /// How much of the original text is in it.
    kept: usize,
}

/// As much of a text as fits in `max_width`, and an ellipsis. `whole` is the text as one line.
fn curtailed_line(
    paragraph: &ShapedParagraph,
    whole: &Line,
    max_width: f32,
    use_ellipsis: bool,
) -> Option<Curtailed> {
    let (font, text, units) = (paragraph.font(), paragraph.text(), &paragraph.units);
    let dots = match (use_ellipsis, font.typeface()) {
        (false, _) => "",
        (true, Some(face)) if face.has_glyphs_for("…") => "…",
        (true, _) => "...",
    };
    // The ellipsis goes to the end in the direction that the whole text reads.
    let direction = whole.shaped().direction();
    let cut = |count: usize| {
        let kept = &text[..units.get(count).map_or(text.len(), |unit| unit.start)];
        let kept = if use_ellipsis { kept.trim_end() } else { kept };
        let shown = format!("{kept}{dots}");
        let line = single_line(&ShapedParagraph::new(font, &shown, direction, None));
        let fits = !shown.is_empty() && line.width() <= max_width;
        fits.then_some(Curtailed {
            line,
            text: shown,
            kept: kept.len(),
        })
    };
    // The widths of the characters tell about how many fit. Shaping the cut text decides.
    let mut left = max_width - font.string_width(dots);
    let guess = units.iter().take_while(|unit| {
        left -= unit.width;
        left >= 0.0
    });
    let guess = guess.count();
    let least = usize::from(!use_ellipsis);
    let mut count = guess;
    let mut best = cut(count);
    while best.is_none() && count > least {
        count -= 1;
        best = cut(count);
    }
    while best.is_some() && count >= guess && count + 1 < units.len() {
        let Some(longer) = cut(count + 1) else { break };
        best = Some(longer);
        count += 1;
    }
    best
}

/// A text made to fit a rectangle.
#[derive(Default)]
struct Fitted {
    lines: Vec<FittedLine>,
    /// How much the lines are to be squashed.
    scale: f32,
}

struct FittedLine {
    line: Line,
    /// The text that the line is a part of.
    text: String,
    /// The part of the caller's text that `text` starts with.
    source: Range<usize>,
}

/// See [`GlyphArrangement::add_fitted_text`].
fn fitted_lines(
    font: &Font,
    text: &str,
    area: Rect<f32>,
    max_lines: usize,
    min_scale: f32,
) -> Fitted {
    let start = text.len() - text.trim_start().len();
    let text = text.trim();
    if text.is_empty() || area.is_empty() {
        return Fitted::default();
    }
    let width = area.width();
    let min_scale = match min_scale {
        scale if scale > 0.0 => scale.min(1.0),
        _ => MIN_SCALE,
    };
    // Saturates, and is 0 for a font without a height.
    let room = (area.height() / font.height() + 1e-3) as usize;
    let max_lines = max_lines.min(room).max(1);

    let shape = |text: &str| ShapedParagraph::new(font, text, Direction::Auto, None);
    let mut paragraph = shape(text);
    if lines_of(&paragraph, f32::INFINITY, false)
        .nth(max_lines)
        .is_some()
    {
        paragraph = shape(&without_line_breaks(text));
    }
    // The lines at a scale, if there are not too many and no word is broken.
    let lines_at = |scale: f32| {
        let width = width / scale;
        let lines: Vec<_> = (lines_of(&paragraph, width, false))
            .take(max_lines + 1)
            .collect();
        let fits = |(index, line): (usize, &Line)| {
            index < max_lines
                && line.width() <= width * (1.0 + 1e-5)
                && (index == 0 || paragraph.allows_break_at(line.text_range().start))
        };
        lines.iter().enumerate().all(fits).then_some(lines)
    };
    let finish = |lines: Vec<Line>, scale| Fitted {
        lines: (lines.into_iter())
            .map(|line| FittedLine {
                line,
                text: paragraph.text().to_owned(),
                source: start..start + text.len(),
            })
            .collect(),
        scale,
    };

    if let Some(lines) = lines_at(1.0) {
        return finish(lines, 1.0);
    }
    if let Some(mut best) = lines_at(min_scale) {
        // The only line needs no search: it is as wide as it is.
        let steps = if max_lines == 1 { 0 } else { SCALE_STEPS };
        let (mut fits, mut too_wide) = (min_scale, 1.0);
        for _ in 0..steps {
            let scale = (fits + too_wide) / 2.0;
            match lines_at(scale) {
                Some(lines) => (best, fits) = (lines, scale),
                None => too_wide = scale,
            }
        }
        // The widest of these lines may leave some room.
        let widest = best.iter().map(Line::width).fold(0.0, f32::max);
        return finish(best, (width / widest).clamp(fits, 1.0));
    }

    let squashed = width / min_scale;
    let mut lines: Vec<_> = lines_of(&paragraph, squashed, false)
        .take(max_lines + 1)
        .collect();
    if lines.len() <= max_lines {
        return finish(lines, min_scale);
    }
    lines.truncate(max_lines);
    let last = lines.pop();
    let mut fitted = finish(lines, min_scale);
    if let Some(last) = last {
        let from = last.text_range().start;
        let direction = last.shaped().direction();
        let rest = without_line_breaks(&paragraph.text()[from..]);
        let rest = ShapedParagraph::new(font, &rest, direction, None);
        if let Some(cut) = curtailed_line(&rest, &single_line(&rest), squashed, true) {
            fitted.lines.push(FittedLine {
                line: cut.line,
                text: cut.text,
                source: start + from..start + from + cut.kept,
            });
        }
    }
    fitted
}

/// The text with spaces for its line breaks. No byte moves.
fn without_line_breaks(text: &str) -> String {
    text.replace(['\n', '\r', '\u{B}', '\u{C}'], " ")
}
