// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`GlyphArrangement`]: a list of placed glyphs.

use std::ops::{Bound, Range, RangeBounds};

use syrp_geom::{AffineTransform, Justification, Point, Rect};
use syrp_gfx::{Graphics, PathExt};
use syrp_gfx_api::Path;

use crate::draw::{RunPainter, Underline};
use crate::lines::{glyph_ranges, lines_of, single_line};
use crate::{
    Direction, Font, FontMatch, FontRegistry, FontVariation, GlyphId, Line, ShapedParagraph,
    Typeface,
};

/// A list of glyphs, each with a font and a place, that can be changed glyph by glyph.
///
/// Use it to place lines of text by hand, or to turn text into a path.
/// For text in several fonts or colours, or that will be edited, use a
/// [`TextLayout`](crate::TextLayout).
///
/// Positions are in pixels, with y down. Each line is added from left to right, whichever way it
/// reads. Methods that take a range of glyphs ignore what is past the end of the list.
///
/// ```no_run
/// use syrp_geom::{Justification, Rect};
/// use syrp_text::{Font, FontOptions, GlyphArrangement};
/// let font = Font::new(FontOptions::new().with_height(16.0));
/// let mut glyphs = GlyphArrangement::new();
/// glyphs.add_line_of_text(&font, "Reset all", 0.0, 0.0);
/// let button = Rect::new(0.0, 0.0, 80.0, 24.0);
/// glyphs.justify_glyphs(.., button, Justification::CENTRED);
/// let outline = glyphs.to_path();
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlyphArrangement {
    glyphs: Vec<GlyphData>,
    /// The fonts of the glyphs, each once.
    looks: Vec<Look>,
}

#[derive(Clone, Debug, PartialEq)]
struct Look {
    font: Font,
    face: FontMatch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GlyphData {
    id: GlyphId,
    look: u32,
    /// The left end of the space it takes, on its baseline.
    pen: Point<f32>,
    width: f32,
    /// From the pen to where it is drawn.
    offset: Point<f32>,
    text: (u32, u32),
    is_space: bool,
}

/// Where and how a line is added to an arrangement.
pub(crate) struct Placed<'a> {
    pub line: &'a Line,
    /// The text of the line's paragraph.
    pub text: &'a str,
    /// As [`Line::pens`] gives them.
    pub pens: &'a [f32],
    /// How much to squash the line.
    pub scale: f32,
    /// Where the line's x of 0 and its baseline go.
    pub at: Point<f32>,
    /// The part of the caller's text that the paragraph starts with.
    pub source: Range<usize>,
}

impl GlyphArrangement {
    /// An empty list.
    /// ```
    /// assert!(syrp_text::GlyphArrangement::new().is_empty());
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// How many glyphs there are.
    /// ```
    /// # fn f(glyphs: &syrp_text::GlyphArrangement) {
    /// let last = glyphs.glyph(glyphs.len() - 1);
    /// # }
    /// ```
    #[doc(alias = "getNumGlyphs")]
    pub fn len(&self) -> usize {
        self.glyphs.len()
    }

    /// Whether there are no glyphs.
    /// ```
    /// # fn f(glyphs: &syrp_text::GlyphArrangement) {
    /// let has_text = !glyphs.is_empty();
    /// # }
    /// ```
    pub fn is_empty(&self) -> bool {
        self.glyphs.is_empty()
    }

    /// One of the glyphs.
    /// ```
    /// assert!(syrp_text::GlyphArrangement::new().glyph(0).is_none());
    /// ```
    #[doc(alias = "getGlyph")]
    pub fn glyph(&self, index: usize) -> Option<PositionedGlyph<'_>> {
        self.glyphs.get(index).map(|glyph| self.view(glyph))
    }

    /// Every glyph, in the order they were added.
    /// ```
    /// # fn f(glyphs: &syrp_text::GlyphArrangement) {
    /// let right = glyphs.glyphs().map(|glyph| glyph.bounds().right()).fold(0.0, f32::max);
    /// # }
    /// ```
    pub fn glyphs(&self) -> impl ExactSizeIterator<Item = PositionedGlyph<'_>> + '_ {
        self.glyphs.iter().map(|glyph| self.view(glyph))
    }

    fn view<'a>(&'a self, glyph: &'a GlyphData) -> PositionedGlyph<'a> {
        PositionedGlyph {
            glyph,
            look: &self.looks[glyph.look as usize],
        }
    }

    /// Removes every glyph.
    /// ```
    /// let mut glyphs = syrp_text::GlyphArrangement::new();
    /// glyphs.clear();
    /// assert_eq!(glyphs.len(), 0);
    /// ```
    pub fn clear(&mut self) {
        self.glyphs.clear();
        self.looks.clear();
    }

    /// Adds a text as one line, with its left end at `x` and its baseline at `y`. Line breaks in
    /// the text are ignored.
    /// ```no_run
    /// use syrp_text::{Font, FontOptions, GlyphArrangement};
    /// let mut glyphs = GlyphArrangement::new();
    /// glyphs.add_line_of_text(&Font::new(FontOptions::new()), "Tempo", 10.0, 20.0);
    /// assert_eq!(glyphs.glyph(0).unwrap().x(), 10.0);
    /// ```
    pub fn add_line_of_text(&mut self, font: &Font, text: &str, x: f32, y: f32) {
        let paragraph = ShapedParagraph::new(font, text, Direction::Auto, None);
        self.add_whole_line(font, text, &single_line(&paragraph), Point::new(x, y));
    }

    pub(crate) fn add_whole_line(&mut self, font: &Font, text: &str, line: &Line, at: Point<f32>) {
        let pens = line.pens(line.width(), Justification::LEFT);
        self.add_line(
            font,
            &Placed {
                line,
                text,
                pens: &pens,
                scale: 1.0,
                // White space at the end of a right-to-left text is on the left, and counts.
                at: Point::new(at.x - pens[0], at.y),
                source: 0..text.len(),
            },
        );
    }

    /// Adds a text in lines at most `max_width` pixels wide, broken between words and at the line
    /// breaks in the text. `y` is the baseline of the first line, and each other line is the
    /// font's [height](Font::height) below the one before.
    ///
    /// The horizontal flags of `justification` place each line between `x` and `x + max_width`.
    /// With [`Justification::HORIZONTALLY_JUSTIFIED`], every line but the last of a paragraph is
    /// stretched to fill the width. Without a finite width, every line starts at `x`.
    /// ```no_run
    /// use syrp_geom::Justification;
    /// use syrp_text::{Font, FontOptions, GlyphArrangement};
    /// let font = Font::new(FontOptions::new());
    /// let mut glyphs = GlyphArrangement::new();
    /// let help = "Turn the knob to set the time between two echoes.";
    /// glyphs.add_justified_text(&font, help, 0.0, 20.0, 150.0, Justification::RIGHT);
    /// ```
    pub fn add_justified_text(
        &mut self,
        font: &Font,
        text: &str,
        x: f32,
        y: f32,
        max_width: f32,
        justification: Justification,
    ) {
        let paragraph = ShapedParagraph::new(font, text, Direction::Auto, None);
        let mut baseline = y;
        for line in lines_of(&paragraph, max_width, false) {
            let width = if max_width.is_finite() {
                max_width
            } else {
                line.width()
            };
            let pens = line.pens_in_paragraph(text, width, justification);
            self.add_line(
                font,
                &Placed {
                    line: &line,
                    text,
                    pens: &pens,
                    scale: 1.0,
                    at: Point::new(x, baseline),
                    source: 0..text.len(),
                },
            );
            baseline += font.height();
        }
    }

    /// Adds the glyphs of `other` at the end.
    /// ```
    /// # fn f(mut glyphs: syrp_text::GlyphArrangement, more: &syrp_text::GlyphArrangement) {
    /// glyphs.add_glyph_arrangement(more);
    /// # }
    /// ```
    #[doc(alias = "addGlyph")]
    pub fn add_glyph_arrangement(&mut self, other: &GlyphArrangement) {
        let looks: Vec<_> = (other.looks.iter())
            .map(|look| self.look(&look.font, &look.face))
            .collect();
        self.glyphs
            .extend(other.glyphs.iter().map(|glyph| GlyphData {
                look: looks[glyph.look as usize],
                ..*glyph
            }));
    }

    fn look(&mut self, font: &Font, face: &FontMatch) -> u32 {
        // Most often it is one of the last.
        let same = |look: &Look| look.face == *face && look.font == *font;
        let index = self.looks.iter().rposition(same).unwrap_or_else(|| {
            self.looks.push(Look {
                font: font.clone(),
                face: face.clone(),
            });
            self.looks.len() - 1
        });
        index as u32
    }

    pub(crate) fn add_line(&mut self, font: &Font, placed: &Placed<'_>) {
        let Placed {
            line, scale, at, ..
        } = *placed;
        let mut places = placed.pens.windows(2).zip(glyph_ranges(line));
        let kept = placed.source.len();
        for run in line.shaped().runs() {
            let look = self.look(font, run.face());
            for (glyph, (pen, text)) in run.glyphs().iter().zip(&mut places) {
                let is_space = placed.text[text.clone()].chars().all(char::is_whitespace);
                let source = |at: usize| (placed.source.start + at.min(kept)) as u32;
                self.glyphs.push(GlyphData {
                    id: glyph.id(),
                    look,
                    pen: Point::new(at.x + pen[0] * scale, at.y),
                    width: (pen[1] - pen[0]) * scale,
                    offset: Point::new(glyph.offset().x * scale, glyph.offset().y),
                    text: (source(text.start), source(text.end)),
                    is_space,
                });
            }
        }
    }

    /// Moves some of the glyphs by `dx` pixels to the right and `dy` down.
    /// ```
    /// # fn f(glyphs: &mut syrp_text::GlyphArrangement) {
    /// glyphs.move_range_of_glyphs(.., 0.0, 10.0);
    /// # }
    /// ```
    pub fn move_range_of_glyphs(&mut self, range: impl RangeBounds<usize>, dx: f32, dy: f32) {
        let range = self.inside(&range);
        for glyph in &mut self.glyphs[range] {
            glyph.pen = glyph.pen.translated(dx, dy);
        }
    }

    /// Removes some of the glyphs. The others stay where they are.
    /// ```
    /// # fn f(glyphs: &mut syrp_text::GlyphArrangement) {
    /// glyphs.remove_range_of_glyphs(10..);
    /// # }
    /// ```
    pub fn remove_range_of_glyphs(&mut self, range: impl RangeBounds<usize>) {
        let range = self.inside(&range);
        self.glyphs.drain(range);
    }

    /// Makes some of the glyphs `factor` times as wide, and the spaces between them too. The
    /// leftmost of them stays in its place. A factor that is not above 0 changes nothing.
    /// ```
    /// # fn f(glyphs: &mut syrp_text::GlyphArrangement) {
    /// glyphs.stretch_range_of_glyphs(0..5, 0.9);
    /// # }
    /// ```
    pub fn stretch_range_of_glyphs(&mut self, range: impl RangeBounds<usize>, factor: f32) {
        let range = self.inside(&range);
        if !(factor > 0.0 && factor.is_finite()) {
            return;
        }
        let pens = self.glyphs[range.clone()].iter().map(|glyph| glyph.pen.x);
        let left = pens.fold(f32::INFINITY, f32::min);
        let mut last = None;
        for index in range {
            let old = self.glyphs[index].look;
            let look = match last {
                Some((from, to)) if from == old => to,
                _ => {
                    let Look { font, face } = self.looks[old as usize].clone();
                    let options = font.options();
                    let scale = options.horizontal_scale() * factor;
                    let font = font.resized(options.clone().with_horizontal_scale(scale));
                    self.look(&font, &face)
                }
            };
            last = Some((old, look));
            let glyph = &mut self.glyphs[index];
            glyph.look = look;
            glyph.pen.x = left + (glyph.pen.x - left) * factor;
            glyph.width *= factor;
            glyph.offset.x *= factor;
        }
    }

    /// Moves some of the glyphs as one block to where `justification` puts it in `area`. White
    /// space at the ends of the block does not count.
    ///
    /// With [`Justification::HORIZONTALLY_JUSTIFIED`], the spaces inside each line are also
    /// widened until it fills the width. Neighbouring glyphs on one baseline are a line.
    /// ```
    /// use syrp_geom::{Justification, Rect};
    /// # fn f(glyphs: &mut syrp_text::GlyphArrangement) {
    /// glyphs.justify_glyphs(.., Rect::new(0.0, 0.0, 200.0, 50.0), Justification::CENTRED);
    /// # }
    /// ```
    pub fn justify_glyphs(
        &mut self,
        range: impl RangeBounds<usize>,
        area: Rect<f32>,
        justification: Justification,
    ) {
        let range = self.inside(&range);
        let mut block = self.bounding_box(range.clone(), false);
        if block == Rect::default() {
            block = self.bounding_box(range.clone(), true);
        }
        let target = justification.applied_to_rect(block, area);
        let (dx, dy) = (target.x() - block.x(), target.y() - block.y());
        self.move_range_of_glyphs(range.clone(), dx, dy);
        if justification.contains(Justification::HORIZONTALLY_JUSTIFIED) {
            for line in self.glyphs[range].chunk_by_mut(|a, b| a.pen.y == b.pen.y) {
                stretch_spaces(line, area);
            }
        }
    }

    /// The smallest rectangle around some of the glyphs: from the left of the first to the right
    /// of the last, and from the ascent to the descent of their fonts. Outlines can reach out of
    /// it. Without `include_whitespace`, spaces are left out. A rectangle without a size, at 0,
    /// if there is nothing to go round.
    /// ```
    /// # fn f(glyphs: &syrp_text::GlyphArrangement) {
    /// let width = glyphs.bounding_box(.., false).width();
    /// # }
    /// ```
    #[doc(alias = "getBoundingBox")]
    pub fn bounding_box(
        &self,
        range: impl RangeBounds<usize>,
        include_whitespace: bool,
    ) -> Rect<f32> {
        let glyphs = self.glyphs[self.inside(&range)].iter();
        let shown = glyphs.filter(|glyph| include_whitespace || !glyph.is_space);
        let boxes = shown.map(|glyph| self.view(glyph).bounds());
        // Not `union`, which leaves out glyphs without a width.
        let around = boxes.reduce(|a, b| {
            Rect::from_ltrb(
                a.x().min(b.x()),
                a.y().min(b.y()),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
        });
        around.unwrap_or_default()
    }

    /// The outlines of all glyphs as one path, to be filled with the non-zero rule. They are
    /// those of [`Typeface::glyph_outline`], which renderers draw too. Underlines are not in it.
    /// ```no_run
    /// use syrp_text::{Font, FontOptions, GlyphArrangement};
    /// let mut glyphs = GlyphArrangement::new();
    /// glyphs.add_line_of_text(&Font::new(FontOptions::new()), "Logo", 0.0, 40.0);
    /// let outline = glyphs.to_path();
    /// ```
    #[doc(alias = "createPath")]
    pub fn to_path(&self) -> Path {
        let mut path = Path::new();
        for glyph in self.glyphs() {
            let font = glyph.font();
            let size = font.height_in_points();
            let outline = (glyph.typeface()).glyph_outline(glyph.id(), size, glyph.variations());
            let stretch = f64::from(font.options().horizontal_scale());
            let place = AffineTransform::scale(stretch, 1.0)
                .translated(f64::from(glyph.x()), f64::from(glyph.y()));
            path.add_path(&outline, &place);
        }
        path
    }

    /// Draws the glyphs with the current fill of `g`, which can be a colour or a gradient.
    /// Neighbouring glyphs in one font are one [`Graphics::draw_glyphs`], with the handles of
    /// `fonts`, the registry that the renderer finds typefaces in. Fonts with an
    /// [`underline`](crate::FontOptions::underline) get a line below the text.
    ///
    /// A gradient is squashed together with a font that has a
    /// [`horizontal_scale`](crate::FontOptions::horizontal_scale). Fill the
    /// [path](Self::to_path) where that shows.
    /// ```no_run
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{Graphics, colours};
    /// # fn f(glyphs: &syrp_text::GlyphArrangement, fonts: &syrp_text::FontRegistry) {
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 200, 100));
    /// g.set_colour(colours::WHITE);
    /// glyphs.draw(&mut g, fonts);
    /// # }
    /// ```
    pub fn draw(&self, g: &mut Graphics<'_>, fonts: &FontRegistry) {
        let mut painter = RunPainter::new(g, fonts);
        for run in self.glyphs.chunk_by(|a, b| a.look == b.look) {
            let look = &self.looks[run[0].look as usize];
            let place = |glyph: &GlyphData| {
                let at = glyph.pen.translated(glyph.offset.x, glyph.offset.y);
                (glyph.id, at)
            };
            painter.glyphs(&look.font, &look.face, run.iter().map(place));
            for line in run.chunk_by(|a, b| a.pen.y == b.pen.y) {
                let ends = |glyph: &GlyphData| (glyph.pen.x, glyph.pen.x + glyph.width);
                let around = |a: (f32, f32), b: (f32, f32)| (a.0.min(b.0), a.1.max(b.1));
                let ends = line.iter().map(ends).reduce(around);
                let (left, right) = ends.unwrap_or_default();
                let baseline = line[0].pen.y;
                painter.underline(
                    &look.font,
                    Underline {
                        left,
                        right,
                        baseline,
                    },
                );
            }
        }
    }

    /// The part of a range that is in the list.
    fn inside(&self, range: &impl RangeBounds<usize>) -> Range<usize> {
        let len = self.glyphs.len();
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
        let end = end.min(len);
        start.min(end)..end
    }
}

/// Widens the spaces between the words of a line until it reaches from the left to the right of
/// `area`. A line that has none, or is too wide, stays as it is.
fn stretch_spaces(line: &mut [GlyphData], area: Rect<f32>) {
    let is_word = |glyph: &GlyphData| !glyph.is_space;
    let Some((first, last)) = line
        .iter()
        .position(is_word)
        .zip(line.iter().rposition(is_word))
    else {
        return;
    };
    let gaps = (line[first..last].iter()).filter(|g| g.is_space).count();
    let left = line[first].pen.x;
    let left_over = area.width() - (line[last].pen.x + line[last].width - left);
    if gaps == 0 || left_over <= 0.0 {
        return;
    }
    let stretch = left_over / gaps as f32;
    let mut shift = area.x() - left;
    for (index, glyph) in line.iter_mut().enumerate() {
        glyph.pen.x += shift;
        if glyph.is_space && (first..last).contains(&index) {
            glyph.width += stretch;
            shift += stretch;
        }
    }
}

/// A glyph of a [`GlyphArrangement`].
///
/// ```
/// # fn f(glyphs: &syrp_text::GlyphArrangement) {
/// for glyph in glyphs.glyphs() {
///     println!("glyph {} at {}, {}", glyph.id().to_u32(), glyph.x(), glyph.y());
/// }
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph<'a> {
    glyph: &'a GlyphData,
    look: &'a Look,
}

impl<'a> PositionedGlyph<'a> {
    /// The glyph's number in its [`typeface`](Self::typeface).
    /// ```
    /// # fn f(glyph: syrp_text::PositionedGlyph<'_>) {
    /// let is_missing = glyph.id() == syrp_text::GlyphId::MISSING;
    /// # }
    /// ```
    #[doc(alias = "getGlyphIndex")]
    pub fn id(self) -> GlyphId {
        self.glyph.id
    }

    /// The font the text was given, with the horizontal scale that the glyph has now.
    /// ```
    /// # fn f(glyph: syrp_text::PositionedGlyph<'_>) {
    /// let is_squashed = glyph.font().options().horizontal_scale() < 1.0;
    /// # }
    /// ```
    pub fn font(self) -> &'a Font {
        &self.look.font
    }

    /// The typeface the glyph number belongs to: that of the font, or a fallback.
    /// ```
    /// # fn f(glyph: syrp_text::PositionedGlyph<'_>) {
    /// let is_fallback = Some(glyph.typeface()) != glyph.font().typeface();
    /// # }
    /// ```
    pub fn typeface(self) -> &'a Typeface {
        self.look.face.typeface()
    }

    /// The settings to draw a variable typeface with.
    /// ```
    /// # fn f(glyph: syrp_text::PositionedGlyph<'_>) {
    /// let is_default_instance = glyph.variations().is_empty();
    /// # }
    /// ```
    pub fn variations(self) -> &'a [FontVariation] {
        self.look.face.variations()
    }

    /// Where to draw it.
    /// ```
    /// # fn f(glyph: syrp_text::PositionedGlyph<'_>) {
    /// let start = syrp_geom::Point::new(glyph.x(), glyph.y());
    /// # }
    /// ```
    pub fn x(self) -> f32 {
        self.glyph.pen.x + self.glyph.offset.x
    }

    /// Where to draw it: the baseline, but for accents and others that the font moves.
    /// ```
    /// # fn f(glyph: syrp_text::PositionedGlyph<'_>) {
    /// let start = syrp_geom::Point::new(glyph.x(), glyph.y());
    /// # }
    /// ```
    #[doc(alias = "getBaselineY")]
    pub fn y(self) -> f32 {
        self.glyph.pen.y + self.glyph.offset.y
    }

    /// The width of the space it takes on its line, in pixels.
    /// ```
    /// # fn f(glyphs: &syrp_text::GlyphArrangement) {
    /// let widths: Vec<f32> = glyphs.glyphs().map(|glyph| glyph.width()).collect();
    /// # }
    /// ```
    pub fn width(self) -> f32 {
        self.glyph.width
    }

    /// The bytes that it stands for in the text that was added with it. Empty for an ellipsis
    /// that was not in the text: it is at the end of what is shown.
    /// ```
    /// # fn f(text: &str, glyph: syrp_text::PositionedGlyph<'_>) {
    /// let characters = &text[glyph.char_range()];
    /// # }
    /// ```
    #[doc(alias = "getCharacter")]
    pub fn char_range(self) -> Range<usize> {
        self.glyph.text.0 as usize..self.glyph.text.1 as usize
    }

    /// Whether it stands for white space.
    /// ```
    /// # fn f(glyphs: &syrp_text::GlyphArrangement) {
    /// let shown = glyphs.glyphs().filter(|glyph| !glyph.is_whitespace()).count();
    /// # }
    /// ```
    pub fn is_whitespace(self) -> bool {
        self.glyph.is_space
    }

    /// The space it takes on its line: its [`width`](Self::width), and the height of its font.
    /// ```
    /// # fn f(glyph: syrp_text::PositionedGlyph<'_>) {
    /// let right = glyph.bounds().right();
    /// # }
    /// ```
    #[doc(alias = "getBounds")]
    pub fn bounds(self) -> Rect<f32> {
        let (pen, font) = (self.glyph.pen, self.font());
        Rect::new(pen.x, pen.y - font.ascent(), self.width(), font.height())
    }
}
