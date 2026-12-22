// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`Typeface`]: a shared handle over one face of a font file.

use std::fmt;
use std::path::Path as FilePath;
use std::sync::{Arc, OnceLock};

use skrifa::charmap::MappingIndex;
use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, OutlinePen, pen::PathStyle};
use skrifa::raw::types::Tag;
use skrifa::raw::{FileRef, ReadError, TableProvider};
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};
use syrp_gfx_api::Path;

use crate::metrics::MetricsTable;
use crate::variation::{NamedInstance, axes_of, instances_of};
use crate::{
    FontCollection, FontTag, FontVariation, TextError, TypefaceMetrics, TypefaceMetricsKind,
    VariationAxis,
};

/// The number of a glyph in its typeface. Glyph 0 is the missing-glyph shape.
///
/// ```
/// use syrp_text::GlyphId;
/// assert_eq!(GlyphId::new(36).to_u32(), 36);
/// assert_eq!(GlyphId::MISSING, GlyphId::new(0));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphId(u32);

impl GlyphId {
    /// The glyph a font draws for characters it does not have.
    /// ```
    /// assert_eq!(syrp_text::GlyphId::MISSING.to_u32(), 0);
    /// ```
    pub const MISSING: GlyphId = GlyphId(0);

    /// The glyph with this number.
    /// ```
    /// let _ = syrp_text::GlyphId::new(3);
    /// ```
    pub const fn new(id: u32) -> Self {
        GlyphId(id)
    }

    /// The number, as [`syrp_gfx_api::Glyph::new`] takes it.
    /// ```
    /// use syrp_gfx_api::Glyph;
    /// use syrp_text::GlyphId;
    /// let glyph = Glyph::new(GlyphId::new(3).to_u32(), Default::default());
    /// assert_eq!(glyph.id(), 3);
    /// ```
    pub const fn to_u32(self) -> u32 {
        self.0
    }
}

/// One face of a font file, independent of size.
///
/// A `Typeface` is a handle: cloning it shares the font data, and it never changes, so it can
/// be used from any thread. Two handles are equal when one was cloned from the other. Loading
/// the same bytes twice gives two typefaces that are not equal.
///
/// Sizes here are em sizes ("point heights"): the size of the font's em square in pixels.
/// Glyphs are never hinted.
///
/// ```no_run
/// use syrp_text::{Typeface, TypefaceMetricsKind};
/// # fn main() -> Result<(), syrp_text::TextError> {
/// let face = Typeface::from_path("Inter.ttf", 0)?;
/// if let Some(glyph) = face.glyph_for_char('A') {
///     let path = face.glyph_outline(glyph, 16.0, &[]);
///     let width = face.glyph_advance(glyph, 16.0);
/// }
/// let ascent = face.metrics(TypefaceMetricsKind::Portable).em_ascent() * 16.0;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Typeface(Arc<Inner>);

struct Inner {
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    face_index: u32,
    family: String,
    style: String,
    units_per_em: u16,
    glyph_count: u32,
    charmap: MappingIndex,
    metrics: MetricsTable,
    axes: Box<[VariationAxis]>,
    instances: Box<[NamedInstance]>,
    /// The font as the shaper reads it, at its default settings. Made on first use.
    shaper: OnceLock<Option<harfrust::Font>>,
}

impl Typeface {
    /// The face `face_index` of a font file held in memory: TrueType, OpenType with CFF
    /// outlines, or a collection of either. Use 0 for a file that is not a collection.
    ///
    /// The typeface keeps `data`, so pass an owned buffer or a `&'static [u8]`.
    ///
    /// # Errors
    /// [`TextError::Malformed`], [`TextError::MissingTable`] or [`TextError::FaceIndex`].
    ///
    /// ```
    /// use syrp_text::{TextError, Typeface};
    /// let err = Typeface::from_bytes(vec![0; 64], 0).unwrap_err();
    /// assert!(matches!(err, TextError::Malformed { .. }));
    /// ```
    #[doc(alias = "createSystemTypefaceFor")]
    pub fn from_bytes(
        data: impl AsRef<[u8]> + Send + Sync + 'static,
        face_index: u32,
    ) -> Result<Self, TextError> {
        let bytes = data.as_ref();
        let count = Self::face_count(bytes)?;
        if face_index >= count {
            return Err(TextError::FaceIndex {
                index: face_index,
                count,
            });
        }
        let font = FontRef::from_index(bytes, face_index).map_err(read_error)?;

        let units_per_em = font.head().map_err(read_error)?.units_per_em();
        if !(16..=16384).contains(&units_per_em) {
            let reason = format!("{units_per_em} units per em is outside 16 to 16384");
            return Err(TextError::Malformed { reason });
        }
        let glyph_count = font.maxp().map_err(read_error)?.num_glyphs().into();
        font.hmtx().map_err(read_error)?;
        font.cmap().map_err(read_error)?;
        let metrics = MetricsTable::read(&font, units_per_em, &[]).map_err(read_error)?;

        let name = |ids: [StringId; 2]| ids.into_iter().find_map(|id| name_string(&font, id));
        let family = name([StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME]);
        let style = name([
            StringId::TYPOGRAPHIC_SUBFAMILY_NAME,
            StringId::SUBFAMILY_NAME,
        ]);
        Ok(Typeface(Arc::new(Inner {
            face_index,
            family: family.unwrap_or_default(),
            style: style.unwrap_or_else(|| "Regular".to_owned()),
            units_per_em,
            glyph_count,
            charmap: MappingIndex::new(&font),
            metrics,
            axes: axes_of(&font),
            instances: instances_of(&font),
            data: Arc::new(data),
            shaper: OnceLock::new(),
        })))
    }

    /// The face `face_index` of a font file on disk. The whole file is read into memory, so
    /// do not call this on the audio thread.
    ///
    /// # Errors
    /// [`TextError::Unreadable`] when the file cannot be read, and the errors of
    /// [`from_bytes`](Self::from_bytes).
    ///
    /// ```
    /// use syrp_text::{TextError, Typeface};
    /// let err = Typeface::from_path("/no/such/font.otf", 0).unwrap_err();
    /// assert!(matches!(err, TextError::Unreadable { .. }));
    /// ```
    pub fn from_path(path: impl AsRef<FilePath>, face_index: u32) -> Result<Self, TextError> {
        let path = path.as_ref();
        let data = std::fs::read(path).map_err(|error| TextError::Unreadable {
            path: path.to_owned(),
            reason: error.to_string(),
        })?;
        Self::from_bytes(data, face_index)
    }

    /// The installed face of `family` that fits `style` best, from
    /// [`FontCollection::system`]. A variable font comes back at its default settings:
    /// [`FontCollection::find`] also gives the settings that make up the style.
    ///
    /// # Errors
    /// [`TextError::NoSuchFamily`] when no family of that name is installed.
    ///
    /// ```no_run
    /// # fn main() -> Result<(), syrp_text::TextError> {
    /// let face = syrp_text::Typeface::from_system("Helvetica", "Bold")?;
    /// # Ok(())
    /// # }
    /// ```
    #[doc(alias = "createSystemTypefaceFor")]
    pub fn from_system(family: &str, style: &str) -> Result<Self, TextError> {
        let found = FontCollection::system().find(family, style);
        found
            .map(|found| found.typeface().clone())
            .ok_or_else(|| TextError::NoSuchFamily {
                family: family.to_owned(),
            })
    }

    /// How many faces a font file has: 1, or more for a collection.
    ///
    /// # Errors
    /// [`TextError::Malformed`].
    ///
    /// ```
    /// assert!(syrp_text::Typeface::face_count(b"not a font").is_err());
    /// ```
    pub fn face_count(data: &[u8]) -> Result<u32, TextError> {
        Ok(match FileRef::new(data).map_err(read_error)? {
            FileRef::Font(_) => 1,
            FileRef::Collection(fonts) => fonts.len(),
        })
    }

    /// The font family, such as `Noto Sans`: the typographic family name when the font has
    /// one, else the plain family name. English is preferred over other languages. Empty when
    /// the font has no name.
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// println!("{} {}", face.family(), face.style());
    /// # }
    /// ```
    #[doc(alias = "getName")]
    pub fn family(&self) -> &str {
        &self.0.family
    }

    /// The style within the family, such as `Bold Italic`, chosen like
    /// [`family`](Self::family). `Regular` when the font does not say.
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// let is_plain = face.style() == "Regular";
    /// # }
    /// ```
    #[doc(alias = "getStyle")]
    pub fn style(&self) -> &str {
        &self.0.style
    }

    /// Which face of the font file this is. 0 unless the file is a collection.
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// let same = syrp_text::Typeface::from_bytes(face.data().to_vec(), face.face_index());
    /// # }
    /// ```
    pub fn face_index(&self) -> u32 {
        self.0.face_index
    }

    /// The whole font file, for renderers and shapers that read tables themselves. Use it
    /// with [`face_index`](Self::face_index).
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// println!("{} bytes", face.data().len());
    /// # }
    /// ```
    pub fn data(&self) -> &[u8] {
        (*self.0.data).as_ref()
    }

    /// How many font units make one em.
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// let pixels_per_unit = 16.0 / f32::from(face.units_per_em());
    /// # }
    /// ```
    pub fn units_per_em(&self) -> u16 {
        self.0.units_per_em
    }

    /// The glyph the font draws for `c` on its own, or `None` when it has none.
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// let id = face.glyph_for_char('é').unwrap_or(syrp_text::GlyphId::MISSING);
    /// # }
    /// ```
    #[doc(alias = "getNominalGlyphForCodepoint")]
    pub fn glyph_for_char(&self, c: char) -> Option<GlyphId> {
        let font = self.font()?;
        let glyph = self.0.charmap.charmap(&font).map(c)?;
        (glyph.to_u32() != 0).then_some(GlyphId(glyph.to_u32()))
    }

    /// Whether the font has a glyph for every character of `text`. True for empty text.
    ///
    /// Variation selectors and the zero-width joiner and non-joiner draw nothing themselves,
    /// so the font may lack them.
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// assert!(face.has_glyphs_for(""));
    /// # }
    /// ```
    pub fn has_glyphs_for(&self, text: &str) -> bool {
        let Some(font) = self.font() else {
            return false;
        };
        let map = self.0.charmap.charmap(&font);
        text.chars()
            .all(|c| is_joiner_or_selector(c) || map.map(c).is_some_and(|g| g.to_u32() != 0))
    }

    /// How far `glyph` moves the pen at an em size of `size`, before kerning and with a
    /// variable font's axes at their defaults. 0 for a glyph the font does not have, and for
    /// a size that is not positive and finite.
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// assert_eq!(face.glyph_advance(syrp_text::GlyphId::new(1), 0.0), 0.0);
    /// # }
    /// ```
    pub fn glyph_advance(&self, glyph: GlyphId, size: f32) -> f32 {
        self.glyph_advance_at(glyph, size, &[])
    }

    /// Like [`glyph_advance`](Self::glyph_advance), for a variable font with these settings.
    /// Other axes keep their defaults. A setting moves an advance by whole font units.
    /// ```
    /// use syrp_text::{FontTag, FontVariation, GlyphId};
    /// # fn f(face: &syrp_text::Typeface) {
    /// let bold = FontVariation::new(FontTag::new(b"wght"), 700.0);
    /// let width = face.glyph_advance_at(GlyphId::new(36), 24.0, &[bold]);
    /// # }
    /// ```
    pub fn glyph_advance_at(&self, glyph: GlyphId, size: f32, variations: &[FontVariation]) -> f32 {
        let (Some(scale), Some(font)) = (self.scale(size), self.font()) else {
            return 0.0;
        };
        font.glyph_metrics(Size::unscaled(), &location(&font, variations))
            .advance_width(skrifa::GlyphId::new(glyph.0))
            .map_or(0.0, |advance| advance * scale)
    }

    /// The outline of `glyph` at an em size of `size`, unhinted, with y pointing down and the
    /// baseline at y = 0. Fill it with the non-zero rule, a new path's default.
    ///
    /// The path is empty for a blank glyph such as a space, a glyph the font does not have, a
    /// size that is not positive and finite, and a damaged outline. Use
    /// [`try_glyph_outline`](Self::try_glyph_outline) to tell the last case apart.
    /// ```
    /// use syrp_text::{FontTag, FontVariation, GlyphId};
    /// # fn f(face: &syrp_text::Typeface) {
    /// let bold = FontVariation::new(FontTag::new(b"wght"), 700.0);
    /// let path = face.glyph_outline(GlyphId::new(36), 24.0, &[bold]);
    /// # }
    /// ```
    #[doc(alias = "getOutlineForGlyph")]
    pub fn glyph_outline(&self, glyph: GlyphId, size: f32, variations: &[FontVariation]) -> Path {
        self.try_glyph_outline(glyph, size, variations)
            .unwrap_or_default()
    }

    /// Like [`glyph_outline`](Self::glyph_outline), but an outline that is known to be damaged is an error.
    ///
    /// # Errors
    /// [`TextError::BadOutline`].
    /// ```
    /// # fn f(face: &syrp_text::Typeface) -> Result<(), syrp_text::TextError> {
    /// let path = face.try_glyph_outline(syrp_text::GlyphId::new(36), 24.0, &[])?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_glyph_outline(
        &self,
        glyph: GlyphId,
        size: f32,
        variations: &[FontVariation],
    ) -> Result<Path, TextError> {
        let mut path = Path::new();
        let (Some(scale), Some(font)) = (self.scale(size), self.font()) else {
            return Ok(path);
        };
        let outlines = font.outline_glyphs();
        // A bitmap-only font has no outline format.
        if glyph.0 >= self.0.glyph_count || outlines.format().is_none() {
            return Ok(path);
        }
        let bad = |reason: String| TextError::BadOutline { glyph, reason };
        let outline = outlines
            .get(skrifa::GlyphId::new(glyph.0))
            .ok_or_else(|| bad("the glyph's data is damaged".to_owned()))?;
        let location = location(&font, variations);
        // Drawn in font units and scaled here, so an outline is exactly linear in its size. This
        // path style works in floating point, so a variation can move a point by part of a unit.
        let settings = DrawSettings::unhinted(Size::unscaled(), &location)
            .with_path_style(PathStyle::HarfBuzz);
        let mut pen = PathPen {
            path: &mut path,
            scale,
        };
        outline
            .draw(settings, &mut pen)
            .map_err(|error| bad(error.to_string()))?;
        Ok(path)
    }

    /// The axes of a variable font, sorted by tag. Empty for any other font.
    /// ```
    /// # fn f(face: &syrp_text::Typeface) {
    /// let is_variable = !face.variation_axes().is_empty();
    /// # }
    /// ```
    #[doc(alias = "getSupportedVariables")]
    pub fn variation_axes(&self) -> &[VariationAxis] {
        &self.0.axes
    }

    /// The font's ascent, descent and line gap, with a variable font's axes at their
    /// defaults. [`TypefaceMetricsKind`] says which of the font's values are used.
    /// ```
    /// use syrp_text::TypefaceMetricsKind;
    /// # fn f(face: &syrp_text::Typeface) {
    /// let metrics = face.metrics(TypefaceMetricsKind::Portable);
    /// let line_height = (metrics.em_ascent() + metrics.em_descent()) * 16.0;
    /// # }
    /// ```
    #[doc(alias = "getMetrics")]
    pub fn metrics(&self, kind: TypefaceMetricsKind) -> TypefaceMetrics {
        self.0.metrics.get(kind, cfg!(windows))
    }

    /// Like [`metrics`](Self::metrics), for a variable font with these settings. Other axes
    /// keep their defaults. Most variable fonts have the same metrics at every setting.
    /// ```
    /// use syrp_text::{FontTag, FontVariation, TypefaceMetricsKind};
    /// # fn f(face: &syrp_text::Typeface) {
    /// let caption = FontVariation::new(FontTag::new(b"opsz"), 8.0);
    /// let metrics = face.metrics_at(TypefaceMetricsKind::Portable, &[caption]);
    /// # }
    /// ```
    pub fn metrics_at(
        &self,
        kind: TypefaceMetricsKind,
        variations: &[FontVariation],
    ) -> TypefaceMetrics {
        let varied = || {
            let font = self.font().filter(|_| !variations.is_empty())?;
            let location = location(&font, variations);
            MetricsTable::read(&font, self.0.units_per_em, location.coords()).ok()
        };
        let table = varied().unwrap_or(self.0.metrics);
        table.get(kind, cfg!(windows))
    }

    /// The font for the shaper, with these settings. `None` only when the data changed since
    /// it was loaded, as for [`font`](Self::font).
    pub(crate) fn shaper_font(&self, variations: &[FontVariation]) -> Option<harfrust::Font> {
        let open = || {
            let blob = harfrust::font::Blob::from(self.0.data.clone());
            harfrust::Font::new(blob, self.0.face_index)
        };
        let font = self.0.shaper.get_or_init(open).as_ref()?;
        if variations.is_empty() {
            return Some(font.clone());
        }
        let settings = variations.iter().filter(|v| !v.value().is_nan());
        let settings =
            settings.map(|v| harfrust::font::variation::Variation::new(v.tag().raw(), v.value()));
        Some(font.instance_builder().variations(settings).build())
    }

    /// The named instances of a variable font: name, and settings sorted by tag.
    pub(crate) fn instances(&self) -> &[NamedInstance] {
        &self.0.instances
    }

    /// The settings as the font will take them: for its own axes only, clamped to their range,
    /// the last one of each axis, sorted by tag. Settings equal to the default are left out.
    pub(crate) fn supported(&self, variations: &[FontVariation]) -> Vec<FontVariation> {
        let mut kept = Vec::new();
        for axis in self.variation_axes() {
            let mut settings = variations.iter().rev();
            let Some(set) = settings.find(|v| v.tag() == axis.tag() && !v.value().is_nan()) else {
                continue;
            };
            // Not `clamp`, which panics when a damaged font has its limits the wrong way round.
            let value = set.value().min(axis.max()).max(axis.min());
            if value != axis.default_value() {
                kept.push(FontVariation::new(axis.tag(), value));
            }
        }
        kept
    }

    /// The parsed font. `from_bytes` has parsed the same bytes, so this is `Some` unless the
    /// caller's `AsRef` returns different bytes from call to call.
    fn font(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(self.data(), self.0.face_index).ok()
    }

    /// Pixels per font unit, for a usable size.
    fn scale(&self, size: f32) -> Option<f32> {
        (size.is_finite() && size > 0.0).then(|| size / f32::from(self.0.units_per_em))
    }
}

/// Equal when both are handles to the same loaded face.
impl PartialEq for Typeface {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Typeface {}

impl std::hash::Hash for Typeface {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl fmt::Debug for Typeface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Typeface")
            .field("family", &self.0.family)
            .field("style", &self.0.style)
            .field("face_index", &self.0.face_index)
            .finish_non_exhaustive()
    }
}

/// Where the settings put the font in its design space.
fn location(font: &FontRef<'_>, variations: &[FontVariation]) -> Location {
    let settings = variations.iter().filter(|v| !v.value().is_nan());
    font.axes()
        .location(settings.map(|v| (v.tag().raw(), v.value())))
}

/// Characters that only choose how their neighbours are drawn.
fn is_joiner_or_selector(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

/// The name with this id, in English if the font has it. `None` when absent or blank.
pub(crate) fn name_string(font: &FontRef<'_>, id: StringId) -> Option<String> {
    let name = font.localized_strings(id).english_or_first()?.to_string();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn read_error(error: ReadError) -> TextError {
    match error {
        ReadError::TableIsMissing(tag) => TextError::MissingTable {
            table: FontTag::new(&Tag::to_be_bytes(tag)),
        },
        other => TextError::Malformed {
            reason: other.to_string(),
        },
    }
}

/// Writes skrifa's y-up font units into a y-down path.
struct PathPen<'a> {
    path: &'a mut Path,
    scale: f32,
}

impl PathPen<'_> {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        // `0.0 - y` keeps the baseline at +0.0, which hashes like any other zero.
        (x * self.scale, (0.0 - y) * self.scale)
    }
}

impl OutlinePen for PathPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.line_to(x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let ((cx, cy), (x, y)) = (self.at(cx, cy), self.at(x, y));
        self.path.quad_to(cx, cy, x, y);
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let ((ax, ay), (bx, by), (x, y)) = (self.at(ax, ay), self.at(bx, by), self.at(x, y));
        self.path.cubic_to(ax, ay, bx, by, x, y);
    }

    fn close(&mut self) {
        self.path.close();
    }
}
