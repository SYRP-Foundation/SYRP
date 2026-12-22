// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`shape`]: text to positioned glyphs.

use std::ops::Range;

use harfrust::{Buffer, BufferFlags, Feature, ShapeOptions, ShaperFont};
use icu_properties::CodePointMapData;
use icu_properties::props::BidiClass;
use icu_segmenter::GraphemeClusterSegmenter;
use skrifa::raw::types::Tag;
use syrp_geom::Point;
use syrp_gfx_api::FontHandle;

use crate::fallback::{first_script, is_visible, script_tag};
use crate::{
    FallbackResolver, Font, FontMatch, FontRegistry, FontTag, FontVariation, GlyphId, TextError,
    Typeface,
};

/// Which way a text reads.
///
/// ```
/// use syrp_text::Direction;
/// assert_eq!(Direction::default(), Direction::Auto);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Direction {
    /// The way the first letter with a direction of its own reads: right to left for Hebrew
    /// and Arabic letters, left to right for most others and for a text without letters.
    #[default]
    Auto,
    /// Left to right.
    LeftToRight,
    /// Right to left.
    RightToLeft,
}

impl Direction {
    pub(crate) fn from_rtl(rtl: bool) -> Self {
        if rtl {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        }
    }

    /// This direction, with `Auto` settled for `text`.
    fn resolve(self, text: &str) -> Direction {
        let classes = CodePointMapData::<BidiClass>::new();
        match self {
            Direction::Auto if text.is_ascii() => Direction::LeftToRight,
            Direction::Auto => {
                match unicode_bidi::get_base_direction_full_with_data_source(&classes, text) {
                    unicode_bidi::Direction::Rtl => Direction::RightToLeft,
                    _ => Direction::LeftToRight,
                }
            }
            known => known,
        }
    }
}

/// A script (writing system), by its four-letter ISO 15924 code.
///
/// ```
/// use syrp_text::Script;
/// assert_eq!(Script::first_in("1. Привет"), Some(Script::new(b"Cyrl")));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Script(FontTag);

impl Script {
    /// The script with this code, such as `Latn` or `Arab`.
    /// ```
    /// assert_eq!(syrp_text::Script::new(b"Hebr").tag().to_string(), "Hebr");
    /// ```
    pub const fn new(code: &[u8; 4]) -> Self {
        Script(FontTag::new(code))
    }

    /// The script of the first character that belongs to one. Digits, punctuation and emoji
    /// belong to none.
    /// ```
    /// assert_eq!(syrp_text::Script::first_in("1 + 2"), None);
    /// ```
    pub fn first_in(text: &str) -> Option<Self> {
        first_script(text).map(|script| Script(script_tag(script)))
    }

    /// The code, as [`FontCollection::set_script_fallback`](crate::FontCollection::set_script_fallback) takes it.
    /// ```
    /// use syrp_text::{FontTag, Script};
    /// assert_eq!(Script::new(b"Grek").tag(), FontTag::new(b"Grek"));
    /// ```
    pub const fn tag(self) -> FontTag {
        self.0
    }
}

/// One glyph of a [`ShapedRun`], in pixels.
///
/// ```
/// # fn f(glyph: syrp_text::ShapedGlyph, pen_x: f32) {
/// let x = pen_x + glyph.offset().x;
/// let next_pen_x = pen_x + glyph.advance();
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    id: GlyphId,
    cluster: u32,
    advance: f32,
    offset: Point<f32>,
    /// Whether a line break before the cluster changes its glyphs or those before it.
    joined: bool,
    /// Whether it stands for a space that a justified line can stretch.
    space: bool,
}

impl ShapedGlyph {
    pub(crate) fn joined(self) -> bool {
        self.joined
    }

    pub(crate) fn space(self) -> bool {
        self.space
    }

    /// The glyph's number in the typeface of its [`GlyphRun`].
    /// ```
    /// # fn f(glyph: syrp_text::ShapedGlyph) {
    /// let is_missing = glyph.id() == syrp_text::GlyphId::MISSING;
    /// # }
    /// ```
    pub fn id(self) -> GlyphId {
        self.id
    }

    /// Where the characters behind this glyph start in the text, in bytes. Glyphs with the same
    /// cluster belong together, such as a letter and its accent. One glyph can stand for all of
    /// the text up to the next cluster, such as a ligature.
    /// ```
    /// # fn f(text: &str, glyph: syrp_text::ShapedGlyph) {
    /// let first = text[glyph.cluster()..].chars().next();
    /// # }
    /// ```
    pub fn cluster(self) -> usize {
        self.cluster as usize
    }

    /// How far the glyph moves the pen to the right.
    /// ```
    /// # fn f(glyphs: &[syrp_text::ShapedGlyph]) {
    /// let width: f32 = glyphs.iter().map(|glyph| glyph.advance()).sum();
    /// # }
    /// ```
    pub fn advance(self) -> f32 {
        self.advance
    }

    /// Where to draw the glyph, from the pen: x to the right and y down. Zero for most glyphs.
    /// ```
    /// # fn f(glyph: syrp_text::ShapedGlyph, baseline: f32) {
    /// let y = baseline + glyph.offset().y;
    /// # }
    /// ```
    pub fn offset(self) -> Point<f32> {
        self.offset
    }
}

/// A shaped text: glyphs in the order they are drawn, from left to right.
///
/// In a right-to-left run the glyphs of the last characters come first.
///
/// ```no_run
/// use syrp_text::{Direction, Font, FontOptions, shape};
/// let font = Font::new(FontOptions::new().with_height(16.0));
/// let text = shape(&font, "Office", Direction::Auto, None, None);
/// let mut pen_x = 0.0;
/// for run in text.runs() {
///     for glyph in run.glyphs() {
///         println!("glyph {} of {} at {pen_x}", glyph.id().to_u32(), run.typeface().family());
///         pen_x += glyph.advance();
///     }
/// }
/// assert_eq!(pen_x, text.width());
/// ```
#[doc(alias = "ShapedText")]
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedRun {
    direction: Direction,
    glyphs: Vec<ShapedGlyph>,
    parts: Vec<Part>,
}

/// Neighbouring glyphs of one face and one direction.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    /// Which of the paragraph's fonts it is in.
    font: usize,
    face: FontMatch,
    rtl: bool,
    text: Range<usize>,
    glyphs: Range<usize>,
}

impl ShapedRun {
    pub(crate) fn new(rtl: bool) -> Self {
        ShapedRun {
            direction: Direction::from_rtl(rtl),
            glyphs: Vec::new(),
            parts: Vec::new(),
        }
    }

    /// Adds glyphs on the right.
    pub(crate) fn push(&mut self, item: &Item, glyphs: impl IntoIterator<Item = ShapedGlyph>) {
        let start = self.glyphs.len();
        self.glyphs.extend(glyphs);
        let (rtl, end) = (item.rtl(), self.glyphs.len());
        let text = item.text.clone();
        match self.parts.last_mut() {
            // A change of script or of embedding alone is not worth a new run.
            Some(part)
                if part.font == item.font
                    && part.face == item.face
                    && part.rtl == rtl
                    && (part.text.start == text.end || part.text.end == text.start) =>
            {
                part.glyphs.end = end;
                part.text = part.text.start.min(text.start)..part.text.end.max(text.end);
            }
            _ => self.parts.push(Part {
                font: item.font,
                face: item.face.clone(),
                rtl,
                text,
                glyphs: start..end,
            }),
        }
    }

    /// Every glyph, from left to right.
    /// ```
    /// use syrp_text::{Direction, Font, FontOptions, shape};
    /// let font = Font::new(FontOptions::new());
    /// assert!(shape(&font, "", Direction::Auto, None, None).glyphs().is_empty());
    /// ```
    pub fn glyphs(&self) -> &[ShapedGlyph] {
        &self.glyphs
    }

    /// The glyphs grouped by typeface, from left to right.
    /// ```
    /// # fn f(text: &syrp_text::ShapedRun) {
    /// let faces_used = text.runs().count();
    /// # }
    /// ```
    pub fn runs(&self) -> impl ExactSizeIterator<Item = GlyphRun<'_>> + '_ {
        self.parts.iter().map(|part| GlyphRun {
            part,
            glyphs: &self.glyphs[part.glyphs.clone()],
        })
    }

    /// The sum of the glyphs' advances, in pixels.
    /// ```
    /// use syrp_text::{Direction, Font, FontOptions, shape};
    /// let font = Font::new(FontOptions::new());
    /// assert_eq!(shape(&font, "", Direction::Auto, None, None).width(), 0.0);
    /// ```
    pub fn width(&self) -> f32 {
        // `sum` starts from -0.0, which an empty text would show.
        (self.glyphs.iter()).fold(0.0, |pen, glyph| pen + glyph.advance)
    }

    /// Which way the text was read: for a [`Line`](crate::Line), its paragraph. Never
    /// [`Direction::Auto`].
    /// ```
    /// use syrp_text::{Direction, Font, FontOptions, shape};
    /// let font = Font::new(FontOptions::new());
    /// let text = shape(&font, "שלום", Direction::Auto, None, None);
    /// assert_eq!(text.direction(), Direction::RightToLeft);
    /// ```
    pub fn direction(&self) -> Direction {
        self.direction
    }
}

/// Neighbouring glyphs of a [`ShapedRun`] that one typeface draws and that read one way.
///
/// ```
/// # fn f(text: &syrp_text::ShapedRun, registry: &syrp_text::FontRegistry) {
/// for run in text.runs() {
///     println!("{:?}: {} glyphs", run.handle(registry), run.glyphs().len());
/// }
/// # }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphRun<'a> {
    part: &'a Part,
    glyphs: &'a [ShapedGlyph],
}

impl<'a> GlyphRun<'a> {
    /// Which of the paragraph's fonts it is in.
    pub(crate) fn font(self) -> usize {
        self.part.font
    }

    pub(crate) fn face(self) -> &'a FontMatch {
        &self.part.face
    }

    /// The typeface the glyph numbers belong to.
    /// ```
    /// # fn f(run: syrp_text::GlyphRun<'_>, size: f32) {
    /// let first = run.typeface().glyph_outline(run.glyphs()[0].id(), size, run.variations());
    /// # }
    /// ```
    pub fn typeface(self) -> &'a Typeface {
        self.part.face.typeface()
    }

    /// The settings to draw a variable typeface with.
    /// ```
    /// # fn f(run: syrp_text::GlyphRun<'_>) {
    /// let is_default_instance = run.variations().is_empty();
    /// # }
    /// ```
    pub fn variations(self) -> &'a [FontVariation] {
        self.part.face.variations()
    }

    /// The glyphs, from left to right. Empty for text that draws nothing in a font without a
    /// space.
    /// ```
    /// # fn f(run: syrp_text::GlyphRun<'_>) {
    /// let width: f32 = run.glyphs().iter().map(|glyph| glyph.advance()).sum();
    /// # }
    /// ```
    pub fn glyphs(self) -> &'a [ShapedGlyph] {
        self.glyphs
    }

    /// The bytes of the text that these glyphs stand for.
    /// ```
    /// # fn f(text: &str, run: syrp_text::GlyphRun<'_>) {
    /// println!("{}", &text[run.text_range()]);
    /// # }
    /// ```
    pub fn text_range(self) -> Range<usize> {
        self.part.text.clone()
    }

    /// Which way this part reads. Never [`Direction::Auto`]. The clusters of its glyphs go up from
    /// left to right, or down when it reads right to left.
    /// ```
    /// # fn f(run: syrp_text::GlyphRun<'_>) {
    /// let is_rtl = run.direction() == syrp_text::Direction::RightToLeft;
    /// # }
    /// ```
    pub fn direction(self) -> Direction {
        Direction::from_rtl(self.part.rtl)
    }

    /// The handle to draw the glyphs with. A font whose text needs no fallback has the same
    /// [`handle`](Font::handle).
    /// ```
    /// # fn f(run: syrp_text::GlyphRun<'_>, registry: &syrp_text::FontRegistry) {
    /// let font = run.handle(registry);
    /// # }
    /// ```
    pub fn handle(self, registry: &FontRegistry) -> FontHandle {
        registry.register(self.typeface(), self.variations())
    }
}

/// Turns `text` into glyphs, as one run in one direction.
///
/// The text is split by [`FallbackResolver`] where the typeface changes and by script, never
/// inside a grapheme cluster (what a reader sees as one character). Each part is shaped with its
/// own typeface, with the features that are on by default and those of
/// [`FontOptions::with_feature`](crate::FontOptions::with_feature), then scaled to the font's
/// size. The font's kerning factor adds space after every cluster and turns ligatures off, and
/// its horizontal scale stretches advances and offsets.
///
/// - `script`: the script to shape all of the text as. `None` finds it, which suits all but
///   unusual texts.
/// - `language`: a language tag such as `ja` or `sr`, for fonts with forms for one language, and
///   for fallback.
///
/// Line breaks and other control characters take no space, and a tab is a space. For text that
/// mixes directions, `direction` is only right for one part of it: use
/// [`ShapedParagraph`](crate::ShapedParagraph).
///
/// The result is empty for an empty text and for a font without a [`typeface`](Font::typeface).
/// A part the shaper cannot handle gets one plain glyph per character: use [`try_shape`] to
/// learn of it.
///
/// ```no_run
/// use syrp_text::{Direction, Font, FontOptions, shape};
/// let font = Font::new(FontOptions::new());
/// let arabic = shape(&font, "سلام", Direction::Auto, None, Some("ar"));
/// // The first letter is drawn last, on the right.
/// assert_eq!(arabic.glyphs().last().unwrap().cluster(), 0);
/// ```
pub fn shape(
    font: &Font,
    text: &str,
    direction: Direction,
    script: Option<Script>,
    language: Option<&str>,
) -> ShapedRun {
    shape_run(font, text, direction, script, language).0
}

/// Like [`shape`], but a part that cannot be shaped is an error.
///
/// # Errors
/// [`TextError::ShapingFailed`].
/// ```
/// use syrp_text::{Direction, Font, FontOptions, try_shape};
/// # fn main() -> Result<(), syrp_text::TextError> {
/// let run = try_shape(&Font::new(FontOptions::new()), "Tempo", Direction::Auto, None, None)?;
/// # Ok(())
/// # }
/// ```
pub fn try_shape(
    font: &Font,
    text: &str,
    direction: Direction,
    script: Option<Script>,
    language: Option<&str>,
) -> Result<ShapedRun, TextError> {
    match shape_run(font, text, direction, script, language) {
        (run, None) => Ok(run),
        (_, Some(Range { start, end })) => Err(TextError::ShapingFailed { start, end }),
    }
}

/// The run, and the first part that got plain glyphs.
fn shape_run(
    font: &Font,
    text: &str,
    direction: Direction,
    script: Option<Script>,
    language: Option<&str>,
) -> (ShapedRun, Option<Range<usize>>) {
    let direction = direction.resolve(text);
    let rtl = direction == Direction::RightToLeft;
    let mut run = ShapedRun::new(rtl);
    // Glyphs count their clusters in 32 bits.
    if u32::try_from(text.len()).is_err() {
        return (run, Some(0..text.len()));
    }
    let mut items = itemise(font, text, script, language, u8::from(rtl));
    if rtl {
        items.reverse();
    }
    let mut shaper = Shaper::new(font, text, language);
    let mut glyphs = Vec::new();
    let mut failed: Option<Range<usize>> = None;
    for item in items {
        if !shaper.shape(&item, &mut glyphs) {
            let earliest = failed.take().filter(|f| f.start < item.text.start);
            failed = earliest.or(Some(item.text.clone()));
        }
        run.push(&item, glyphs.drain(..));
    }
    (run, failed)
}

/// A part of a text with one face, one script and one direction.
#[derive(Clone)]
pub(crate) struct Item {
    pub text: Range<usize>,
    /// Which of the paragraph's fonts it is in.
    pub font: usize,
    pub face: FontMatch,
    pub script: Option<Script>,
    /// The bidi embedding level: odd for right to left.
    pub level: u8,
}

impl Item {
    pub fn rtl(&self) -> bool {
        self.level % 2 == 1
    }
}

/// Splits `text` into items, in order and without gaps.
pub(crate) fn itemise(
    font: &Font,
    text: &str,
    script: Option<Script>,
    language: Option<&str>,
    level: u8,
) -> Vec<Item> {
    let scripts = match script {
        Some(_) => vec![(text.len(), script)],
        None => script_ends(text),
    };
    let mut scripts = scripts.into_iter().peekable();
    let mut items = Vec::new();
    for (range, face) in FallbackResolver::resolve(font, text, language) {
        let mut start = range.start;
        while let Some(&(end, script)) = scripts.peek() {
            let end_here = end.min(range.end);
            if start < end_here {
                items.push(Item {
                    text: start..end_here,
                    font: 0,
                    face: face.clone(),
                    script,
                    level,
                });
                start = end_here;
            }
            if end > range.end {
                break;
            }
            scripts.next();
        }
    }
    items
}

/// Where each stretch of one script ends. Characters without a script join the text before
/// them, and those at the start the text after them, as for fallback.
fn script_ends(text: &str) -> Vec<(usize, Option<Script>)> {
    let mut script = Script::first_in(text);
    let mut ends = Vec::new();
    // Every ASCII letter is Latin, so there is nothing to look for.
    if script.is_some() && !text.is_ascii() {
        let mut start = 0;
        for end in GraphemeClusterSegmenter::new().segment_str(text).skip(1) {
            let next = Script::first_in(&text[start..end]).or(script);
            if next != script {
                ends.push((start, script));
                script = next;
            }
            start = end;
        }
    }
    ends.push((text.len(), script));
    ends
}

/// Shapes parts of one text with one font.
pub(crate) struct Shaper<'a> {
    font: &'a Font,
    text: &'a str,
    language: Option<harfrust::Language>,
    features: Vec<Feature>,
    /// The size of the em in pixels.
    size: f32,
    /// Extra space after a cluster, in pixels, before stretching.
    spacing: f32,
    buffer: Buffer,
    /// The faces used so far, as the shaper reads them.
    faces: Vec<(FontMatch, harfrust::Font)>,
}

impl<'a> Shaper<'a> {
    pub fn new(font: &'a Font, text: &'a str, language: Option<&str>) -> Self {
        let options = font.options();
        let mut features = Vec::new();
        if options.kerning() != 0.0 {
            // Letters spread apart cannot share a glyph. A later setting of the same feature wins.
            features.extend([b"liga", b"clig"].map(|tag| Feature::new(Tag::new(tag), 0, ..)));
        }
        let asked = options.features().iter();
        features.extend(asked.map(|f| Feature::new(f.tag().raw(), f.value(), ..)));
        Shaper {
            font,
            text,
            language: language.and_then(harfrust::Language::new),
            features,
            size: font.height_in_points(),
            spacing: options.kerning() * font.height(),
            buffer: Buffer::new(),
            faces: Vec::new(),
        }
    }

    /// Adds the glyphs of `item` to `out`, from left to right. When the shaper gives up, adds
    /// plain glyphs and returns false.
    pub fn shape(&mut self, item: &Item, out: &mut Vec<ShapedGlyph>) -> bool {
        let rtl = item.rtl();
        let first = out.len();
        let shaped = self.shape_with_features(item, rtl, out);
        if !shaped {
            out.truncate(first);
            self.plain_glyphs(item, rtl, out);
        }
        self.finish(item, rtl, first, out);
        shaped
    }

    fn shape_with_features(&mut self, item: &Item, rtl: bool, out: &mut Vec<ShapedGlyph>) -> bool {
        let known = self.faces.iter().position(|(face, _)| *face == item.face);
        let index = match known {
            Some(index) => index,
            None => {
                let face = &item.face;
                let Some(font) = face.typeface().shaper_font(face.variations()) else {
                    return false;
                };
                self.faces.push((face.clone(), font));
                self.faces.len() - 1
            }
        };
        let font = ShaperFont::new(&self.faces[index].1);

        let Range { start, end } = item.text;
        let buffer = &mut self.buffer;
        buffer.reset();
        for (at, c) in self.text[start..end].char_indices() {
            buffer.push(c.into(), (start + at) as u32);
        }
        // Letters that join do so across a change of typeface.
        buffer.set_pre_context(&self.text[..start]);
        buffer.set_post_context(&self.text[end..]);
        let mut flags = BufferFlags::empty();
        flags.set(BufferFlags::BEGINNING_OF_TEXT, start == 0);
        flags.set(BufferFlags::END_OF_TEXT, end == self.text.len());
        buffer.set_flags(flags);
        buffer.set_direction(if rtl {
            harfrust::Direction::RightToLeft
        } else {
            harfrust::Direction::LeftToRight
        });
        let script = item.script.map(|script| script.tag().raw());
        buffer.set_script(script.and_then(harfrust::Script::from_iso15924_tag));
        buffer.set_language(self.language.clone());

        let options = ShapeOptions::new().features(&self.features);
        if harfrust::shape(&font, buffer, options).is_err() || !buffer.allocation_successful() {
            return false;
        }
        let scale = self.size / f32::from(item.face.typeface().units_per_em());
        let glyphs = buffer.glyph_infos().iter().zip(buffer.glyph_positions());
        out.extend(glyphs.map(|(info, at)| ShapedGlyph {
            id: GlyphId::new(info.glyph_id),
            cluster: info.cluster,
            advance: at.x_advance as f32 * scale,
            offset: Point::new(at.x_offset as f32 * scale, (0 - at.y_offset) as f32 * scale),
            joined: info.unsafe_to_break(),
            space: false,
        }));
        true
    }

    /// One glyph for each character that shows.
    fn plain_glyphs(&self, item: &Item, rtl: bool, out: &mut Vec<ShapedGlyph>) {
        let first = out.len();
        let chars = self.text[item.text.clone()].char_indices();
        for (at, c) in chars.filter(|(_, c)| c.is_control() || is_visible(*c)) {
            let id = item.face.typeface().glyph_for_char(c);
            let id = id.unwrap_or(GlyphId::MISSING);
            out.push(ShapedGlyph {
                id,
                cluster: (item.text.start + at) as u32,
                advance: self.advance(&item.face, id),
                offset: Point::default(),
                joined: false,
                space: false,
            });
        }
        if rtl {
            out[first..].reverse();
        }
    }

    fn advance(&self, face: &FontMatch, glyph: GlyphId) -> f32 {
        (face.typeface()).glyph_advance_at(glyph, self.size, face.variations())
    }

    /// Blanks the control characters among the glyphs from `first` on, spaces the clusters and
    /// stretches the result.
    fn finish(&self, item: &Item, rtl: bool, first: usize, out: &mut Vec<ShapedGlyph>) {
        let text = &self.text[item.text.clone()];
        if text.contains(char::is_control) {
            let space = item.face.typeface().glyph_for_char(' ');
            let mut kept = first;
            for index in first..out.len() {
                let mut glyph = out[index];
                let text = self.text.get(glyph.cluster()..);
                let c = text.and_then(|text| text.chars().next());
                if let Some(c) = c.filter(|c| c.is_control()) {
                    let Some(space) = space else { continue };
                    glyph.id = space;
                    glyph.offset = Point::default();
                    glyph.advance = match c {
                        '\t' => self.advance(&item.face, space),
                        _ => 0.0,
                    };
                }
                out[kept] = glyph;
                kept += 1;
            }
            out.truncate(kept);
        }

        if text.contains(is_space) {
            for glyph in &mut out[first..] {
                let text = self.text.get(glyph.cluster()..);
                glyph.space = text.is_some_and(|text| text.starts_with(is_space));
            }
        }

        let stretch = self.font.options().horizontal_scale();
        if self.spacing == 0.0 && stretch == 1.0 {
            return;
        }
        let mut clusters: Vec<_> = (out[first..])
            .chunk_by_mut(|a, b| a.cluster == b.cluster)
            .collect();
        if !rtl {
            clusters.reverse();
        }
        // From the end of the text to its start, so each cluster ends where the last began.
        let mut end = item.text.end;
        for cluster in clusters {
            let start = cluster[0].cluster();
            let shows = |c: char| c == '\t' || is_visible(c);
            if (self.text.get(start..end)).is_some_and(|text| text.contains(shows)) {
                cluster[cluster.len() - 1].advance += self.spacing;
            }
            for glyph in cluster {
                glyph.advance *= stretch;
                glyph.offset.x *= stretch;
            }
            end = start;
        }
    }
}

/// Whether `c` is a space between words, of whatever width.
fn is_space(c: char) -> bool {
    c.is_whitespace() && !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}')
}
