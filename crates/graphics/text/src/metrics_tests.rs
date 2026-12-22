// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: which table each kind of metrics comes from. In the crate so that the Windows rule
//! is tested on every system.

#[path = "../tests/common/mod.rs"]
mod common;

use common::{Os2Values, TestFont};
use skrifa::FontRef;

use crate::metrics::MetricsTable;
use crate::{Typeface, TypefaceMetrics, TypefaceMetricsKind};

const HHEA: (i16, i16, i16) = (900, -300, 50);
const OS2: Os2Values = Os2Values {
    typo: (750, -250, 200),
    win: (1100, 400),
    use_typo: false,
};
const NO_TYPO: Os2Values = Os2Values {
    typo: (0, 0, 0),
    ..OS2
};

/// Portable, legacy on Windows and legacy elsewhere, as (ascent, descent, gap) in font units.
fn rules(hhea: (i16, i16, i16), os2: Option<Os2Values>) -> [(f32, f32, f32); 3] {
    let data = font(hhea, os2).build();
    let table = MetricsTable::read(&FontRef::new(&data).unwrap(), 1000, &[]).unwrap();
    let units = |m: TypefaceMetrics| {
        let unit = |em: f32| (em * 1000.0).round();
        (
            unit(m.em_ascent()),
            unit(m.em_descent()),
            unit(m.em_line_gap()),
        )
    };
    [
        units(table.get(TypefaceMetricsKind::Portable, true)),
        units(table.get(TypefaceMetricsKind::Legacy, true)),
        units(table.get(TypefaceMetricsKind::Legacy, false)),
    ]
}

fn font(hhea: (i16, i16, i16), os2: Option<Os2Values>) -> TestFont {
    let mut font = TestFont::new("T", "Regular", "A");
    (font.hhea, font.os2) = (hhea, os2);
    font
}

#[test]
fn b2_portable_is_the_same_on_every_system() {
    let data = font(HHEA, Some(OS2)).build();
    let table = MetricsTable::read(&FontRef::new(&data).unwrap(), 1000, &[]).unwrap();
    let kind = TypefaceMetricsKind::Portable;
    assert_eq!(table.get(kind, true), table.get(kind, false));
    let face = Typeface::from_bytes(data, 0).unwrap();
    assert_eq!(face.metrics(kind), table.get(kind, false));
    assert_eq!(
        face.metrics(TypefaceMetricsKind::Legacy),
        table.get(TypefaceMetricsKind::Legacy, cfg!(windows))
    );
}

#[test]
fn b2_portable_uses_hhea_unless_the_font_asks_for_typo_syrp_choice() {
    assert_eq!(rules(HHEA, Some(OS2))[0], (900.0, 300.0, 50.0));
    let use_typo = Os2Values {
        use_typo: true,
        ..OS2
    };
    assert_eq!(rules(HHEA, Some(use_typo))[0], (750.0, 250.0, 200.0));
    assert_eq!(rules(HHEA, None)[0], (900.0, 300.0, 50.0));
}

#[test]
fn b2_portable_skips_tables_without_height_syrp_choice() {
    assert_eq!(rules((0, 0, 70), Some(OS2))[0], (750.0, 250.0, 200.0));
    // The win box is taller than the empty hhea line, so no gap is left.
    assert_eq!(rules((0, 0, 0), Some(NO_TYPO))[0], (1100.0, 400.0, 0.0));
    let use_typo = Os2Values {
        use_typo: true,
        ..NO_TYPO
    };
    assert_eq!(rules(HHEA, Some(use_typo))[0], (900.0, 300.0, 50.0));
    assert_eq!(rules((0, 0, 0), None)[0], (0.0, 0.0, 0.0));
}

#[test]
fn b2_legacy_on_windows_uses_the_win_box() {
    // hhea line 1250 is inside the win box of 1500, so the external leading is 0.
    assert_eq!(rules(HHEA, Some(OS2))[1], (1100.0, 400.0, 0.0));
    // hhea line 1250 less a win box of 1150 leaves 100.
    let small = Os2Values {
        win: (850, 300),
        ..OS2
    };
    assert_eq!(rules(HHEA, Some(small))[1], (850.0, 300.0, 100.0));
    // The typo flag does not matter to it.
    let use_typo = Os2Values {
        use_typo: true,
        ..small
    };
    assert_eq!(rules(HHEA, Some(use_typo))[1], (850.0, 300.0, 100.0));
}

#[test]
fn b2_legacy_elsewhere_uses_hhea_syrp_choice() {
    let use_typo = Os2Values {
        use_typo: true,
        ..OS2
    };
    assert_eq!(rules(HHEA, Some(use_typo))[2], (900.0, 300.0, 50.0));
    assert_eq!(rules((0, 0, 0), Some(OS2))[2], (750.0, 250.0, 200.0));
}

#[test]
fn b2_legacy_on_windows_without_a_win_box_uses_hhea_syrp_choice() {
    assert_eq!(rules(HHEA, None)[1], (900.0, 300.0, 50.0));
    let no_win = Os2Values { win: (0, 0), ..OS2 };
    assert_eq!(rules(HHEA, Some(no_win))[1], (900.0, 300.0, 50.0));
}

#[test]
fn b2_values_are_normalised_by_units_per_em() {
    let mut font = font(HHEA, None);
    font.units_per_em = 2000;
    let m = Typeface::from_bytes(font.build(), 0)
        .unwrap()
        .metrics(TypefaceMetricsKind::Portable);
    assert_eq!(
        (m.em_ascent(), m.em_descent(), m.em_line_gap()),
        (0.45, 0.15, 0.025)
    );
}

#[test]
fn b2_proportions_of_height_add_up_to_one() {
    let face = Typeface::from_bytes(font(HHEA, None).build(), 0).unwrap();
    let m = face.metrics(TypefaceMetricsKind::Portable);
    assert!((m.ascent() - 0.75).abs() < 1e-6 && (m.descent() - 0.25).abs() < 1e-6);
    assert!((m.line_gap() - 50.0 / 1200.0).abs() < 1e-6);
    assert!((m.height_to_points() - 1000.0 / 1200.0).abs() < 1e-6);
}

#[test]
fn b2_a_font_without_height_has_infinite_height_to_points() {
    let m = TypefaceMetrics::from_em(0.0, 0.0, 0.0);
    assert_eq!((m.ascent(), m.descent(), m.line_gap()), (0.0, 0.0, 0.0));
    assert_eq!(m.height_to_points(), f32::INFINITY);
}
