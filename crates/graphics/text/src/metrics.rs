// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`TypefaceMetrics`] and the rules that choose them from a font's tables.

use skrifa::FontRef;
use skrifa::instance::NormalizedCoord;
use skrifa::raw::tables::os2::SelectionFlags;
use skrifa::raw::types::Tag;
use skrifa::raw::{ReadError, TableProvider};

/// Which of a font's several ascent and descent values to use.
///
/// ```
/// use syrp_text::TypefaceMetricsKind;
/// assert_eq!(TypefaceMetricsKind::default(), TypefaceMetricsKind::Portable);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum TypefaceMetricsKind {
    /// The same values on every operating system. The right choice for new projects.
    #[default]
    Portable,
    /// The values the operating system's classic text API reports, which can differ between
    /// systems for one font file: `OS/2` `usWinAscent` and `usWinDescent` on Windows, the
    /// `hhea` table elsewhere.
    Legacy,
}

/// How far a typeface reaches above and below the baseline, independent of size.
///
/// The values come in two scales. [`ascent`](Self::ascent), [`descent`](Self::descent) and
/// [`line_gap`](Self::line_gap) are proportions of the font's *height* (ascent plus descent),
/// so the first two add up to 1. [`em_ascent`](Self::em_ascent) and its siblings are
/// proportions of the *em*, the unit of a point size, and are the font's own numbers divided
/// by its units per em.
///
/// ```
/// use syrp_text::TypefaceMetrics;
/// let m = TypefaceMetrics::from_em(1.5, 0.5, 0.0);
/// assert_eq!((m.ascent(), m.descent()), (0.75, 0.25));
/// assert_eq!(m.em_ascent(), 1.5);
/// // A font 24 pixels high has an em of 12 pixels.
/// assert_eq!(24.0 * m.height_to_points(), 12.0);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypefaceMetrics {
    em_ascent: f32,
    em_descent: f32,
    em_line_gap: f32,
}

impl TypefaceMetrics {
    /// Metrics from proportions of the em. The descent is a distance, so it is positive for
    /// a font that reaches below the baseline; the sign of either distance is dropped.
    /// ```
    /// use syrp_text::TypefaceMetrics;
    /// let m = TypefaceMetrics::from_em(0.8, -0.2, 0.1);
    /// assert_eq!(m, TypefaceMetrics::from_em(0.8, 0.2, 0.1));
    /// ```
    pub const fn from_em(ascent: f32, descent: f32, line_gap: f32) -> Self {
        TypefaceMetrics {
            em_ascent: ascent.abs(),
            em_descent: descent.abs(),
            em_line_gap: line_gap,
        }
    }

    /// The part of the font's height above the baseline, from 0 to 1. It is 0 when the font
    /// has no height at all.
    /// ```
    /// assert_eq!(syrp_text::TypefaceMetrics::from_em(1.5, 0.5, 0.0).ascent(), 0.75);
    /// ```
    pub fn ascent(self) -> f32 {
        self.of_height(self.em_ascent)
    }

    /// The part of the font's height below the baseline, from 0 to 1. It is 0 when the font
    /// has no height at all.
    /// ```
    /// assert_eq!(syrp_text::TypefaceMetrics::from_em(1.5, 0.5, 0.0).descent(), 0.25);
    /// ```
    pub fn descent(self) -> f32 {
        self.of_height(self.em_descent)
    }

    /// The extra space the designer wants between lines, as a proportion of the font's height.
    /// ```
    /// assert_eq!(syrp_text::TypefaceMetrics::from_em(1.5, 0.5, 0.5).line_gap(), 0.25);
    /// ```
    #[doc(alias = "lineGap")]
    pub fn line_gap(self) -> f32 {
        self.of_height(self.em_line_gap)
    }

    /// What to multiply a font height by to get its point size (the size of its em). It is
    /// infinite when the font has no height at all.
    /// ```
    /// assert_eq!(syrp_text::TypefaceMetrics::from_em(1.5, 0.5, 0.0).height_to_points(), 0.5);
    /// ```
    #[doc(alias = "heightToPoints")]
    pub fn height_to_points(self) -> f32 {
        1.0 / (self.em_ascent + self.em_descent)
    }

    /// The ascent as a proportion of the em.
    /// ```
    /// assert_eq!(syrp_text::TypefaceMetrics::from_em(1.5, 0.5, 0.0).em_ascent(), 1.5);
    /// ```
    pub const fn em_ascent(self) -> f32 {
        self.em_ascent
    }

    /// The descent as a proportion of the em. Positive below the baseline.
    /// ```
    /// assert_eq!(syrp_text::TypefaceMetrics::from_em(1.5, 0.5, 0.0).em_descent(), 0.5);
    /// ```
    pub const fn em_descent(self) -> f32 {
        self.em_descent
    }

    /// The line gap as a proportion of the em.
    /// ```
    /// assert_eq!(syrp_text::TypefaceMetrics::from_em(1.5, 0.5, 0.1).em_line_gap(), 0.1);
    /// ```
    pub const fn em_line_gap(self) -> f32 {
        self.em_line_gap
    }

    fn of_height(self, em: f32) -> f32 {
        let height = self.em_ascent + self.em_descent;
        if height > 0.0 { em / height } else { 0.0 }
    }
}

/// The vertical values of the `hhea` and `OS/2` tables, in font units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Vertical {
    ascent: i32,
    descent: i32,
    line_gap: i32,
}

impl Vertical {
    fn has_height(self) -> bool {
        self.ascent != 0 || self.descent != 0
    }
}

/// The vertical metrics of every kind a font can answer for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MetricsTable {
    portable: TypefaceMetrics,
    legacy_windows: TypefaceMetrics,
    legacy_other: TypefaceMetrics,
}

impl MetricsTable {
    /// The metrics at a place in the font's design space; no coordinates mean the default one.
    pub(crate) fn read(
        font: &FontRef<'_>,
        units_per_em: u16,
        coords: &[NormalizedCoord],
    ) -> Result<Self, ReadError> {
        let mvar = font.mvar().ok().filter(|_| !coords.is_empty());
        let delta = |tag: &[u8; 4]| {
            let delta = (mvar.as_ref()).and_then(|t| t.metric_delta(Tag::new(tag), coords));
            delta.map_or(0, |delta| delta.to_i32())
        };
        // OpenType defines these three for the OS/2 typo values. `hhea` has no variations of its
        // own, and describes the same line.
        let line = Vertical {
            ascent: delta(b"hasc"),
            descent: delta(b"hdsc"),
            line_gap: delta(b"hlgp"),
        };
        let hhea = font.hhea()?;
        let hhea = Vertical {
            ascent: i32::from(hhea.ascender().to_i16()) + line.ascent,
            descent: i32::from(hhea.descender().to_i16()) + line.descent,
            line_gap: i32::from(hhea.line_gap().to_i16()) + line.line_gap,
        };
        // A font without a readable OS/2 table still has its hhea values.
        let os2 = font.os2().ok();
        let typo = os2.as_ref().map(|os2| Vertical {
            ascent: i32::from(os2.s_typo_ascender()) + line.ascent,
            descent: i32::from(os2.s_typo_descender()) + line.descent,
            line_gap: i32::from(os2.s_typo_line_gap()) + line.line_gap,
        });
        // Windows GDI's external leading: the part of the hhea line that the win box leaves.
        let win = os2.as_ref().map(|os2| {
            let ascent = i32::from(os2.us_win_ascent()) + delta(b"hcla");
            let descent = i32::from(os2.us_win_descent()) + delta(b"hcld");
            let line = hhea.ascent - hhea.descent + hhea.line_gap;
            Vertical {
                ascent,
                descent,
                line_gap: (line - (ascent + descent)).max(0),
            }
        });
        let use_typo = os2.as_ref().is_some_and(|os2| {
            os2.fs_selection()
                .contains(SelectionFlags::USE_TYPO_METRICS)
        });

        let first_with_height = |order: [Option<Vertical>; 3]| {
            let found = order
                .into_iter()
                .flatten()
                .find(|v| v.has_height())
                .unwrap_or(hhea);
            let em = f32::from(units_per_em);
            TypefaceMetrics::from_em(
                found.ascent as f32 / em,
                found.descent as f32 / em,
                found.line_gap as f32 / em,
            )
        };
        let hhea = Some(hhea);
        Ok(MetricsTable {
            portable: first_with_height(if use_typo {
                [typo, hhea, win]
            } else {
                [hhea, typo, win]
            }),
            legacy_windows: first_with_height([win, hhea, typo]),
            legacy_other: first_with_height([hhea, typo, win]),
        })
    }

    pub(crate) fn get(&self, kind: TypefaceMetricsKind, windows: bool) -> TypefaceMetrics {
        match (kind, windows) {
            (TypefaceMetricsKind::Portable, _) => self.portable,
            (TypefaceMetricsKind::Legacy, true) => self.legacy_windows,
            (TypefaceMetricsKind::Legacy, false) => self.legacy_other,
        }
    }
}
