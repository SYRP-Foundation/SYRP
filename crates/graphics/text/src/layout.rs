// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`TextLayout`]: an [`AttributedString`] as lines of positioned glyphs.

use std::ops::Range;

use icu_segmenter::GraphemeClusterSegmenter;
use syrp_geom::{Justification, Point, Rect};
use syrp_gfx::Graphics;
use syrp_gfx_api::{Colour, FontHandle};

use crate::bidi::is_line_break;
use crate::draw::{RunPainter, Underline};
use crate::lines::lines_of;
use crate::{
    AttributeRun, AttributedString, Direction, Font, FontMatch, FontRegistry, FontVariation,
    GlyphId, GlyphRun, Line, ShapedGlyph, ShapedParagraph, Typeface, WordWrap,
};

/// A text in several fonts and colours, laid out in lines.
///
/// It holds [`LayoutLine`]s, those hold [`LayoutRun`]s in one font and colour, and those hold
/// [`LayoutGlyph`]s. All positions are in pixels, with x to the right and y down. The top left
/// corner of the text is at 0, 0. Lines are placed left, right, centred or justified within the
/// layout's own [`width`](Self::width), and [`draw`](Self::draw) places the whole in an area.
///
/// The space between two lines is the larger line gap of the fonts in the upper one, and the
/// [`line_spacing`](AttributedString::line_spacing).
///
/// ```no_run
/// use syrp_gfx_api::Colour;
/// use syrp_text::{AttributedString, Font, FontOptions, TextLayout};
/// let mut text = AttributedString::new();
/// text.append("A label of two or three lines", &Font::new(FontOptions::new()), Colour::BLACK);
/// let layout = TextLayout::create(&text, 100.0);
/// println!("{} lines, {} pixels high", layout.lines().len(), layout.height());
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextLayout {
    width: f32,
    height: f32,
    justification: Justification,
    lines: Vec<LineData>,
    /// The runs of all lines.
    runs: Vec<RunData>,
    /// The glyphs of all runs.
    pub(crate) glyphs: Vec<LayoutGlyph>,
    /// Where each grapheme cluster of the text starts.
    pub(crate) clusters: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
struct LineData {
    text: Range<usize>,
    runs: Range<usize>,
    origin: Point<f32>,
    width: f32,
    metrics: LineMetrics,
    /// Whether its paragraph reads right to left.
    rtl: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct RunData {
    font: Font,
    face: FontMatch,
    colour: Colour,
    text: Range<usize>,
    glyphs: Range<usize>,
    direction: Direction,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LineMetrics {
    ascent: f32,
    descent: f32,
    leading: f32,
}

impl LineMetrics {
    fn of(font: &Font) -> Self {
        LineMetrics {
            ascent: font.ascent(),
            descent: font.descent(),
            leading: font.metrics().line_gap() * font.height(),
        }
    }

    fn max(self, other: Self) -> Self {
        LineMetrics {
            ascent: self.ascent.max(other.ascent),
            descent: self.descent.max(other.descent),
            leading: self.leading.max(other.leading),
        }
    }
}

impl TextLayout {
    /// Lays a text out in lines at most `max_width` pixels wide, broken as its
    /// [`word_wrap`](AttributedString::word_wrap) says. Pass [`f32::INFINITY`] to break only at
    /// the line breaks in the text. A width that is not a number counts as 0.
    ///
    /// Bidirectional text is put in order over whole lines, whatever fonts and colours it has.
    /// Neighbouring runs in one font are shaped together, so a change of colour alone moves no
    /// glyph. A ligature has the colour of its first character.
    /// ```
    /// use syrp_text::{AttributedString, TextLayout};
    /// let layout = TextLayout::create(&AttributedString::new(), 100.0);
    /// assert_eq!((layout.width(), layout.height()), (0.0, 0.0));
    /// ```
    #[doc(alias = "createLayout")]
    pub fn create(text: &AttributedString, max_width: f32) -> Self {
        Self::create_with_max_height(text, max_width, f32::INFINITY)
    }

    /// Like [`create`](Self::create), but leaves out the first line that does not fit in
    /// `max_height` pixels and all lines after it. The first line of the text always stays. The
    /// [`text_range`](LayoutLine::text_range) of the last line tells how much of the text is left.
    /// ```no_run
    /// # fn f(text: &syrp_text::AttributedString) {
    /// let layout = syrp_text::TextLayout::create_with_max_height(text, 200.0, 50.0);
    /// let shown = layout.lines().last().map_or(0, |line| line.text_range().end);
    /// let is_cut_off = shown < text.text().len();
    /// # }
    /// ```
    #[doc(alias = "createLayout")]
    pub fn create_with_max_height(
        text: &AttributedString,
        max_width: f32,
        max_height: f32,
    ) -> Self {
        let mut layout = TextLayout {
            justification: text.justification(),
            ..TextLayout::default()
        };
        let runs = text.runs();
        if runs.is_empty() {
            return layout;
        }
        let (fonts, spans) = font_spans(runs);
        let metrics: Vec<_> = fonts.iter().map(LineMetrics::of).collect();
        let shaped =
            ShapedParagraph::with_fonts(fonts, &spans, text.text(), text.reading_direction(), None);
        let mut clusters: Vec<_> =
            (GraphemeClusterSegmenter::new().segment_str(text.text())).collect();
        clusters.pop();
        layout.clusters = clusters;
        let stretched = (text.justification()).contains(Justification::HORIZONTALLY_JUSTIFIED)
            && max_width.is_finite();
        let fill = stretched.then_some(max_width);
        let (max_width, anywhere) = match text.word_wrap() {
            WordWrap::None => (f32::INFINITY, false),
            WordWrap::ByWord => (max_width, false),
            WordWrap::ByCharacter => (max_width, true),
        };
        // As for the width: NaN is 0, and the margin is for rounding.
        let limit = f64::from(max_height.max(0.0)) * (1.0 + 1e-5);
        let mut top = 0.0;
        for line in lines_of(&shaped, max_width, anywhere) {
            let metrics = line_metrics(text.text(), &line, &spans, &metrics);
            let baseline = top + f64::from(metrics.ascent);
            let bottom = baseline + f64::from(metrics.descent);
            if bottom > limit && !layout.lines.is_empty() {
                break;
            }
            layout.height = layout.height.max(bottom as f32);
            let fill =
                fill.filter(|_| text.justify_last_lines() || !line.ends_paragraph(text.text()));
            layout.add_line(&line, fill, &shaped, runs, baseline as f32, metrics);
            top = bottom + f64::from(metrics.leading) + f64::from(text.line_spacing());
        }
        layout.align_lines();
        layout
    }

    /// Places each line in the width of the widest one.
    fn align_lines(&mut self) {
        let widths = self.lines.iter().map(|line| line.width);
        self.width = widths.fold(0.0, f32::max);
        for line in &mut self.lines {
            line.origin.x = align(self.justification, line.rtl, self.width - line.width);
        }
    }

    /// Adds a line, stretched to `fill` pixels if it has spaces to widen.
    fn add_line(
        &mut self,
        line: &Line,
        fill: Option<f32>,
        text: &ShapedParagraph,
        attributes: &[AttributeRun],
        baseline: f32,
        metrics: LineMetrics,
    ) {
        let first_run = self.runs.len();
        let stretched = fill.and_then(|width| Some((width, line.stretched_pens(width)?)));
        let (width, pens) = stretched
            .unwrap_or_else(|| (line.width(), line.pens(line.width(), Justification::LEFT)));
        let mut pens = pens.windows(2);
        for run in line.shaped().runs() {
            for part in split_by_colour(run, attributes) {
                let first = self.glyphs.len();
                let glyphs = run.glyphs()[part.glyphs].iter().zip(&mut pens);
                self.glyphs.extend(glyphs.map(|(glyph, pen)| LayoutGlyph {
                    id: glyph.id(),
                    cluster: glyph.cluster() as u32,
                    pen: pen[0],
                    advance: pen[1] - pen[0],
                    offset: glyph.offset(),
                }));
                self.runs.push(RunData {
                    font: text.fonts[run.font()].clone(),
                    face: run.face().clone(),
                    colour: part.colour,
                    text: part.text,
                    glyphs: first..self.glyphs.len(),
                    direction: run.direction(),
                });
            }
        }
        self.lines.push(LineData {
            text: line.text_range(),
            runs: first_run..self.runs.len(),
            origin: Point::new(0.0, baseline),
            width,
            metrics,
            rtl: line.shaped().direction() == Direction::RightToLeft,
        });
    }

    /// Draws the text in `area`, where the
    /// [`justification`](AttributedString::justification) of the text puts it: at the left, the
    /// right or in the middle, and at the top, the bottom or in the middle. A text larger than
    /// the area reaches out of it: reduce the clip region to cut it off.
    ///
    /// Each run is one [`Graphics::draw_glyphs`] in its colour, with the handles of `fonts`, the
    /// registry that the renderer finds typefaces in. Fonts with an
    /// [`underline`](crate::FontOptions::underline) get a line below the text. The fill of `g`
    /// is as before afterwards.
    ///
    /// ```no_run
    /// use syrp_geom::Rect;
    /// use syrp_gfx::Graphics;
    /// # fn f(layout: &syrp_text::TextLayout, fonts: &syrp_text::FontRegistry) {
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 200, 100));
    /// layout.draw(&mut g, fonts, Rect::new(10.0, 10.0, 180.0, 80.0));
    /// # }
    /// ```
    pub fn draw(&self, g: &mut Graphics<'_>, fonts: &FontRegistry, area: Rect<f32>) {
        let origin = self.origin_in(area);
        let mut g = g.scoped_save_state();
        let mut painter = RunPainter::new(&mut g, fonts);
        for line in self.lines() {
            let origin = Point::new(origin.x + line.origin().x, origin.y + line.origin().y);
            for run in line.runs() {
                painter.set_colour(run.colour());
                let place = |glyph: &LayoutGlyph| {
                    let at = Point::new(origin.x + glyph.x(), origin.y + glyph.y());
                    (glyph.id(), at)
                };
                painter.glyphs(run.font(), &run.run.face, run.glyphs().iter().map(place));
                let ends = run.glyphs().iter().flat_map(|glyph| {
                    // White space that hangs over the end of the line has no line below it.
                    [glyph.pen, glyph.pen + glyph.advance].map(|x| x.clamp(0.0, line.width()))
                });
                let (left, right) = ends.fold((f32::MAX, f32::MIN), |(left, right), x| {
                    (left.min(x), right.max(x))
                });
                painter.underline(
                    run.font(),
                    Underline {
                        left: origin.x + left,
                        right: origin.x + right,
                        baseline: origin.y,
                    },
                );
            }
        }
    }

    /// Where [`draw`](Self::draw) puts the layout's top left corner for this `area`. Take it off
    /// a position in the area to get one in the layout.
    ///
    /// Justified text goes to the left of an area that is wider than the text, or to the right if
    /// its first line reads right to left.
    /// ```
    /// use syrp_geom::{Point, Rect};
    /// # fn f(layout: &syrp_text::TextLayout, mouse: Point<f32>) {
    /// let corner = layout.origin_in(Rect::new(10.0, 10.0, 180.0, 80.0));
    /// let in_layout = Point::new(mouse.x - corner.x, mouse.y - corner.y);
    /// # }
    /// ```
    pub fn origin_in(&self, area: Rect<f32>) -> Point<f32> {
        let rtl = self.lines.first().is_some_and(|line| line.rtl);
        let size = Rect::new(0.0, 0.0, self.width, self.height);
        let y = self.justification.applied_to_rect(size, area).y();
        let x = area.x() + align(self.justification, rtl, area.width() - self.width);
        Point::new(x, y)
    }

    /// The width of the widest line in pixels, without white space at the ends of lines. For
    /// justified text, that is the width it was laid out in, if any line could be stretched.
    /// ```
    /// # fn f(layout: &syrp_text::TextLayout, available: f32) {
    /// let fits = layout.width() <= available;
    /// # }
    /// ```
    pub fn width(&self) -> f32 {
        self.width
    }

    /// The distance from the top of the first line to the bottom of the last, in pixels.
    /// ```
    /// # fn f(layout: &syrp_text::TextLayout, available: f32) {
    /// let fits = layout.height() <= available;
    /// # }
    /// ```
    pub fn height(&self) -> f32 {
        self.height
    }

    /// The lines, from top to bottom. There are none for an empty text, and an empty one after
    /// a line break at the end of a text.
    /// ```
    /// # fn f(layout: &syrp_text::TextLayout) {
    /// let widths: Vec<_> = layout.lines().map(|line| line.width()).collect();
    /// # }
    /// ```
    #[doc(alias = "getLine")]
    #[doc(alias = "getNumLines")]
    pub fn lines(&self) -> impl ExactSizeIterator<Item = LayoutLine<'_>> + DoubleEndedIterator {
        self.lines
            .iter()
            .map(|line| LayoutLine { layout: self, line })
    }
}

/// A line of a [`TextLayout`].
///
/// ```
/// # fn f(layout: &syrp_text::TextLayout, text: &str) {
/// for line in layout.lines() {
///     println!("{:?} has its baseline at {}", &text[line.text_range()], line.origin().y);
/// }
/// # }
/// ```
#[doc(alias = "Line")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutLine<'a> {
    layout: &'a TextLayout,
    line: &'a LineData,
}

impl<'a> LayoutLine<'a> {
    /// The bytes of the text that are on this line, with the white space or the line break that
    /// ends it. Each line starts where the last one ended.
    /// ```
    /// # fn f(text: &str, line: syrp_text::LayoutLine<'_>) {
    /// let shown = text[line.text_range()].trim_end();
    /// # }
    /// ```
    #[doc(alias = "stringRange")]
    pub fn text_range(self) -> Range<usize> {
        self.line.text.clone()
    }

    /// The left end of the line's baseline, in the layout.
    /// ```
    /// # fn f(line: syrp_text::LayoutLine<'_>) {
    /// let top = line.origin().y - line.ascent();
    /// # }
    /// ```
    #[doc(alias = "lineOrigin")]
    pub fn origin(self) -> Point<f32> {
        self.line.origin
    }

    /// The largest [ascent](Font::ascent) of the fonts on this line. The font of a line break
    /// counts only on a line that has nothing else.
    /// ```
    /// # fn f(line: syrp_text::LayoutLine<'_>) {
    /// let height = line.ascent() + line.descent();
    /// # }
    /// ```
    pub fn ascent(self) -> f32 {
        self.line.metrics.ascent
    }

    /// The largest [descent](Font::descent) of the fonts on this line.
    /// ```
    /// # fn f(line: syrp_text::LayoutLine<'_>) {
    /// let bottom = line.origin().y + line.descent();
    /// # }
    /// ```
    pub fn descent(self) -> f32 {
        self.line.metrics.descent
    }

    /// The space that the fonts on this line ask for between it and the next one: the largest
    /// [line gap](crate::TypefaceMetrics::line_gap), in pixels. It is not in
    /// [`TextLayout::height`] for the last line.
    /// ```
    /// # fn f(line: syrp_text::LayoutLine<'_>, spacing: f32) {
    /// let next_top = line.origin().y + line.descent() + line.leading() + spacing;
    /// # }
    /// ```
    pub fn leading(self) -> f32 {
        self.line.metrics.leading
    }

    /// The width in pixels, without the white space at the end.
    /// ```
    /// # fn f(line: syrp_text::LayoutLine<'_>) {
    /// let right = line.origin().x + line.width();
    /// # }
    /// ```
    pub fn width(self) -> f32 {
        self.line.width
    }

    /// The rectangle around the line in the layout: its [`width`](Self::width), and its height
    /// from the ascent to the descent.
    /// ```
    /// # fn f(line: syrp_text::LayoutLine<'_>) {
    /// let middle = line.bounds().centre();
    /// # }
    /// ```
    #[doc(alias = "getLineBounds")]
    pub fn bounds(self) -> Rect<f32> {
        let (origin, height) = (self.origin(), self.ascent() + self.descent());
        Rect::new(origin.x, origin.y - self.ascent(), self.width(), height)
    }

    /// The runs, from left to right.
    /// ```
    /// # fn f(line: syrp_text::LayoutLine<'_>) {
    /// let glyphs: usize = line.runs().map(|run| run.glyphs().len()).sum();
    /// # }
    /// ```
    pub fn runs(self) -> impl ExactSizeIterator<Item = LayoutRun<'a>> + DoubleEndedIterator {
        let layout = self.layout;
        let runs = layout.runs[self.line.runs.clone()].iter();
        runs.map(move |run| LayoutRun { layout, run })
    }
}

/// Neighbouring glyphs of a [`LayoutLine`] in one typeface and one colour, which read one way.
///
/// ```
/// # fn f(line: syrp_text::LayoutLine<'_>) {
/// for run in line.runs() {
///     println!("{} glyphs of {}", run.glyphs().len(), run.typeface().family());
/// }
/// # }
/// ```
#[doc(alias = "Run")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutRun<'a> {
    layout: &'a TextLayout,
    run: &'a RunData,
}

impl<'a> LayoutRun<'a> {
    /// The font that the text was given. Its typeface can lack some of the characters: the
    /// glyphs belong to [`typeface`](Self::typeface).
    /// ```
    /// # fn f(run: syrp_text::LayoutRun<'_>) {
    /// let size = run.font().height_in_points();
    /// # }
    /// ```
    pub fn font(self) -> &'a Font {
        &self.run.font
    }

    /// The typeface the glyph numbers belong to.
    /// ```
    /// # fn f(run: syrp_text::LayoutRun<'_>) {
    /// let is_fallback = Some(run.typeface()) != run.font().typeface();
    /// # }
    /// ```
    pub fn typeface(self) -> &'a Typeface {
        self.run.face.typeface()
    }

    /// The settings to draw a variable typeface with.
    /// ```
    /// # fn f(run: syrp_text::LayoutRun<'_>) {
    /// let is_default_instance = run.variations().is_empty();
    /// # }
    /// ```
    pub fn variations(self) -> &'a [FontVariation] {
        self.run.face.variations()
    }

    /// The handle to draw the glyphs with.
    /// ```
    /// # fn f(run: syrp_text::LayoutRun<'_>, registry: &syrp_text::FontRegistry) {
    /// let font = run.handle(registry);
    /// # }
    /// ```
    pub fn handle(self, registry: &FontRegistry) -> FontHandle {
        registry.register(self.typeface(), self.variations())
    }

    /// The colour of the text.
    /// ```
    /// # fn f(run: syrp_text::LayoutRun<'_>) {
    /// let is_black = run.colour() == syrp_gfx_api::Colour::BLACK;
    /// # }
    /// ```
    pub fn colour(self) -> Colour {
        self.run.colour
    }

    /// The bytes of the text that these glyphs stand for.
    /// ```
    /// # fn f(text: &str, run: syrp_text::LayoutRun<'_>) {
    /// println!("{}", &text[run.text_range()]);
    /// # }
    /// ```
    #[doc(alias = "stringRange")]
    pub fn text_range(self) -> Range<usize> {
        self.run.text.clone()
    }

    /// Which way this part reads. Never [`Direction::Auto`].
    /// ```
    /// # fn f(run: syrp_text::LayoutRun<'_>) {
    /// let is_rtl = run.direction() == syrp_text::Direction::RightToLeft;
    /// # }
    /// ```
    pub fn direction(self) -> Direction {
        self.run.direction
    }

    /// The glyphs, from left to right.
    /// ```
    /// # fn f(run: syrp_text::LayoutRun<'_>) {
    /// let first_x = run.glyphs()[0].x();
    /// # }
    /// ```
    pub fn glyphs(self) -> &'a [LayoutGlyph] {
        &self.layout.glyphs[self.run.glyphs.clone()]
    }
}

/// A glyph of a [`LayoutRun`], placed relative to the [`origin`](LayoutLine::origin) of its line.
///
/// ```
/// # fn f(line: syrp_text::LayoutLine<'_>, glyph: syrp_text::LayoutGlyph) {
/// let (x, y) = (line.origin().x + glyph.x(), line.origin().y + glyph.y());
/// # }
/// ```
#[doc(alias = "Glyph")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutGlyph {
    id: GlyphId,
    cluster: u32,
    /// The left end of the space it takes.
    pub(crate) pen: f32,
    advance: f32,
    /// From the pen to where it is drawn.
    offset: Point<f32>,
}

impl LayoutGlyph {
    /// The glyph's number in the typeface of its run.
    /// ```
    /// # fn f(glyph: syrp_text::LayoutGlyph) {
    /// let is_missing = glyph.id() == syrp_text::GlyphId::MISSING;
    /// # }
    /// ```
    #[doc(alias = "glyphCode")]
    pub fn id(self) -> GlyphId {
        self.id
    }

    /// Where the characters behind this glyph start in the text, in bytes, as for
    /// [`ShapedGlyph::cluster`](crate::ShapedGlyph::cluster).
    /// ```
    /// # fn f(text: &str, glyph: syrp_text::LayoutGlyph) {
    /// let first = text[glyph.cluster()..].chars().next();
    /// # }
    /// ```
    pub fn cluster(self) -> usize {
        self.cluster as usize
    }

    /// Where to draw it, from the left end of the line.
    /// ```
    /// # fn f(glyphs: &[syrp_text::LayoutGlyph]) {
    /// let xs: Vec<f32> = glyphs.iter().map(|glyph| glyph.x()).collect();
    /// # }
    /// ```
    #[doc(alias = "anchor")]
    pub fn x(self) -> f32 {
        self.pen + self.offset.x
    }

    /// Where to draw it, down from the baseline. 0 for most glyphs.
    /// ```
    /// # fn f(glyph: syrp_text::LayoutGlyph) {
    /// let is_raised = glyph.y() < 0.0;
    /// # }
    /// ```
    #[doc(alias = "anchor")]
    pub fn y(self) -> f32 {
        self.offset.y
    }

    /// The width of the space it takes on the line, in pixels.
    /// ```
    /// # fn f(glyphs: &[syrp_text::LayoutGlyph]) {
    /// let width: f32 = glyphs.iter().map(|glyph| glyph.width()).sum();
    /// # }
    /// ```
    pub fn width(self) -> f32 {
        self.advance
    }
}

/// How far from the left something goes that leaves `left_over` pixels free.
fn align(justification: Justification, rtl: bool, left_over: f32) -> f32 {
    let has = |flag| justification.contains(flag);
    if has(Justification::HORIZONTALLY_JUSTIFIED) {
        if rtl { left_over } else { 0.0 }
    } else if has(Justification::HORIZONTALLY_CENTRED) {
        left_over / 2.0
    } else if has(Justification::RIGHT) {
        left_over
    } else {
        0.0
    }
}

/// Each font once, and where each stretch of one font ends, with the font's index.
fn font_spans(runs: &[AttributeRun]) -> (Vec<Font>, Vec<(usize, usize)>) {
    let mut fonts: Vec<Font> = Vec::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for run in runs {
        // A text has few fonts.
        let known = fonts.iter().position(|font| font == run.font());
        let font = known.unwrap_or_else(|| {
            fonts.push(run.font().clone());
            fonts.len() - 1
        });
        match spans.last_mut() {
            Some((end, last)) if *last == font => *end = run.range().end,
            _ => spans.push((run.range().end, font)),
        }
    }
    (fonts, spans)
}

/// The largest metrics of the fonts on a line. `metrics` has those of each font.
fn line_metrics(
    text: &str,
    line: &Line,
    spans: &[(usize, usize)],
    metrics: &[LineMetrics],
) -> LineMetrics {
    let Range { start, end } = line.text_range();
    let shown = start + text[start..end].trim_end_matches(is_line_break).len();
    let first = spans.partition_point(|(end, _)| *end <= start);
    // An empty last line looks like the text before it.
    let first = first.min(spans.len() - 1);
    let others = spans[first..]
        .windows(2)
        .take_while(|pair| pair[0].0 < shown);
    let others = others.map(|pair| metrics[pair[1].1]);
    others.fold(metrics[spans[first].1], LineMetrics::max)
}

/// Neighbouring glyphs of a [`GlyphRun`] in one colour.
struct Part {
    glyphs: Range<usize>,
    text: Range<usize>,
    colour: Colour,
}

/// The parts of a run, from left to right.
fn split_by_colour(run: GlyphRun<'_>, attributes: &[AttributeRun]) -> Vec<Part> {
    let colour = |glyph: &ShapedGlyph| {
        let at = attributes.partition_point(|run| run.range().end <= glyph.cluster());
        attributes[at].colour()
    };
    let mut parts: Vec<Part> = Vec::new();
    for (index, glyph) in run.glyphs().iter().enumerate() {
        let (at, colour) = (glyph.cluster(), colour(glyph));
        match parts.last_mut() {
            Some(part) if part.colour == colour => {
                part.glyphs.end = index + 1;
                part.text.start = part.text.start.min(at);
            }
            _ => parts.push(Part {
                glyphs: index..index + 1,
                text: at..at,
                colour,
            }),
        }
    }
    // Each part goes on to where the next one in the text starts.
    let whole = run.text_range();
    let mut end = whole.end;
    let close = |part: &mut Part| {
        part.text.end = end;
        end = part.text.start;
    };
    match run.direction() {
        Direction::RightToLeft => {
            parts.iter_mut().for_each(close);
            parts.last_mut()
        }
        _ => {
            parts.iter_mut().rev().for_each(close);
            parts.first_mut()
        }
    }
    .into_iter()
    .for_each(|first| first.text.start = whole.start);
    parts
}
