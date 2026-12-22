// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: loading typefaces and reading glyphs from them.

mod common;

use common::{ENGLISH, FRENCH, TestFont, collection};
use syrp_error::Diagnostic;
use syrp_gfx_api::{Path, PathEl};
use syrp_text::{FontTag, FontVariation, GlyphId, TextError, Typeface, TypefaceMetricsKind};

fn load(font: &TestFont) -> Typeface {
    Typeface::from_bytes(font.build(), 0).unwrap()
}

/// The outline as text: whole numbers keep the expected values readable.
fn svg(path: &Path) -> String {
    let mut out = Vec::new();
    for el in path.as_view().elements() {
        out.push(match el {
            PathEl::MoveTo(p) => format!("M{},{}", p.x, p.y),
            PathEl::LineTo(p) => format!("L{},{}", p.x, p.y),
            PathEl::QuadTo(c, p) => format!("Q{},{} {},{}", c.x, c.y, p.x, p.y),
            PathEl::CubicTo(a, b, p) => {
                format!("C{},{} {},{} {},{}", a.x, a.y, b.x, b.y, p.x, p.y)
            }
            PathEl::Close => "Z".into(),
        });
    }
    out.join(" ")
}

fn weight(value: f32) -> FontVariation {
    FontVariation::new(FontTag::new(b"wght"), value)
}

#[test]
fn b1_reads_names_from_a_truetype_font() {
    let face = load(&TestFont::new("Syrp Sans", "Bold", "AB"));
    assert_eq!(
        (face.family(), face.style(), face.face_index()),
        ("Syrp Sans", "Bold", 0)
    );
    assert_eq!(face.units_per_em(), 1000);
    assert_eq!(
        face.data(),
        TestFont::new("Syrp Sans", "Bold", "AB").build()
    );
}

#[test]
fn b1_names_prefer_typographic_then_english_syrp_choice() {
    let mut font = TestFont::new("Syrp Sans Light", "Regular", "A");
    font.names.push((16, ENGLISH, "Syrp Sans".into()));
    font.names.push((17, ENGLISH, "Light".into()));
    font.names.push((16, FRENCH, "Syrp Sans FR".into()));
    let face = load(&font);
    assert_eq!((face.family(), face.style()), ("Syrp Sans", "Light"));

    font.names = vec![(1, FRENCH, "Syrpe".into())];
    let face = load(&font);
    assert_eq!((face.family(), face.style()), ("Syrpe", "Regular"));

    font.names.clear();
    assert_eq!(load(&font).family(), "");
}

#[test]
fn b1_maps_characters_to_glyphs() {
    let face = load(&TestFont::new("T", "Regular", "AB\u{1F600}"));
    assert_eq!(face.glyph_for_char('A'), Some(GlyphId::new(1)));
    assert_eq!(face.glyph_for_char('B'), Some(GlyphId::new(2)));
    assert_eq!(face.glyph_for_char('\u{1F600}'), Some(GlyphId::new(3)));
    assert_eq!(face.glyph_for_char('C'), None);
    assert!(face.has_glyphs_for("ABBA"));
    assert!(face.has_glyphs_for(""));
    assert!(!face.has_glyphs_for("ABC"));
}

#[test]
fn b1_joiners_and_selectors_need_no_glyph_syrp_choice() {
    let face = load(&TestFont::new("T", "Regular", "A"));
    assert!(face.has_glyphs_for("A\u{FE0F}\u{200D}A\u{200C}\u{E0100}"));
    // A combining accent draws something, so it does need one.
    assert!(!face.has_glyphs_for("A\u{0301}"));
}

#[test]
fn b1_advances_scale_with_size() {
    let mut font = TestFont::new("T", "Regular", "AB");
    assert_eq!(load(&font).glyph_advance(GlyphId::new(1), 10.0), 5.0);
    assert_eq!(load(&font).glyph_advance(GlyphId::new(2), 20.0), 12.0);
    font.units_per_em = 2000;
    let face = load(&font);
    assert_eq!(face.glyph_advance(GlyphId::new(1), 10.0), 2.5);
    assert_eq!(face.glyph_advance(GlyphId::new(99), 10.0), 0.0);
    for size in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(face.glyph_advance(GlyphId::new(1), size), 0.0);
        assert!(face.glyph_outline(GlyphId::new(1), size, &[]).is_empty());
    }
}

#[test]
fn b1_truetype_outlines_are_y_down_from_the_baseline() {
    let face = load(&TestFont::new("T", "Regular", "AQ "));
    let path = face.glyph_outline(GlyphId::new(1), 10.0, &[]);
    assert_eq!(svg(&path), "M1,0 L4,0 L4,-7 L1,-7 Z");
    let path = face.glyph_outline(GlyphId::new(2), 10.0, &[]);
    assert_eq!(svg(&path), "M1,0 L4,0 Q2.5,-7 1,0 Z");
    assert!(
        face.try_glyph_outline(GlyphId::new(3), 10.0, &[])
            .unwrap()
            .is_empty()
    );
    assert!(
        face.try_glyph_outline(GlyphId::new(99), 10.0, &[])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn b1_cff_outlines_are_read() {
    let mut font = TestFont::new("T", "Regular", "A");
    font.cff = true;
    let face = load(&font);
    assert_eq!(face.glyph_for_char('A'), Some(GlyphId::new(1)));
    let path = face.try_glyph_outline(GlyphId::new(1), 10.0, &[]).unwrap();
    assert_eq!(svg(&path), "M1,0.5 L4,0.5 C4,-3.5 1,-3.5 1,0.5 Z");
}

#[test]
fn b1_outlines_are_unhinted_and_linear_in_size() {
    let face = load(&TestFont::new("T", "Regular", "A"));
    let points = |size| {
        let path = face.glyph_outline(GlyphId::new(1), size, &[]);
        path.as_view().points().to_vec()
    };
    for (small, big) in points(11.3).iter().zip(points(11.3 * 64.0)) {
        assert!((small.x * 64.0 - big.x).abs() < 1e-3 && (small.y * 64.0 - big.y).abs() < 1e-3);
    }
}

#[test]
fn b1_collections_give_each_face() {
    let mut second = TestFont::new("Two", "Italic", "B");
    second.cff = true;
    let data = collection(&[TestFont::new("One", "Regular", "A").build(), second.build()]);
    let one = Typeface::from_bytes(data.clone(), 0).unwrap();
    let two = Typeface::from_bytes(data.clone(), 1).unwrap();
    assert_eq!((one.family(), one.face_index()), ("One", 0));
    assert_eq!((two.family(), two.face_index()), ("Two", 1));
    assert!(one.has_glyphs_for("A") && !one.has_glyphs_for("B"));
    assert!(two.has_glyphs_for("B") && !two.glyph_outline(GlyphId::new(1), 9.0, &[]).is_empty());

    let err = Typeface::from_bytes(data, 2).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-TEXT-0002");
    assert_eq!(err.to_string(), "no font face 2: the file has 2 face(s)");
}

#[test]
fn b1_variable_fonts_list_their_axes_by_tag() {
    let mut font = TestFont::new("T", "Regular", "A");
    assert!(load(&font).variation_axes().is_empty());
    font.variable = true;
    let face = load(&font);
    let axes: Vec<_> = (face.variation_axes().iter())
        .map(|a| {
            (
                a.tag().to_string(),
                a.min(),
                a.default_value(),
                a.max(),
                a.name(),
            )
        })
        .collect();
    assert_eq!(
        axes,
        [
            ("wdth".to_owned(), 50.0, 100.0, 200.0, ""),
            ("wght".to_owned(), 100.0, 400.0, 900.0, "Weight"),
        ]
    );
}

#[test]
fn b1_variations_change_the_outline() {
    let mut font = TestFont::new("T", "Regular", "A");
    font.variable = true;
    let face = load(&font);
    let right = |variations: &[FontVariation]| {
        let path = face
            .try_glyph_outline(GlyphId::new(1), 10.0, variations)
            .unwrap();
        path.bounds().unwrap().right()
    };
    assert_eq!(right(&[]), 4.0);
    assert_eq!(right(&[weight(400.0)]), 4.0);
    assert_eq!(right(&[weight(650.0)]), 5.0);
    // Part of a font unit is kept, not rounded away.
    assert!((right(&[weight(401.0)]) - 4.004).abs() < 1e-4);
    assert_eq!(right(&[weight(900.0)]), 6.0);
    // Clamped, ignored, last one wins.
    assert_eq!(right(&[weight(5000.0)]), 6.0);
    assert_eq!(right(&[weight(f32::INFINITY)]), 6.0);
    assert_eq!(right(&[weight(f32::NAN)]), 4.0);
    assert_eq!(
        right(&[FontVariation::new(FontTag::new(b"slnt"), 900.0)]),
        4.0
    );
    assert_eq!(right(&[weight(400.0), weight(900.0)]), 6.0);
}

#[test]
fn b1_loads_from_a_path() {
    let path = std::env::temp_dir().join(format!("syrp-text-b1-{}.ttf", std::process::id()));
    std::fs::write(&path, TestFont::new("On Disk", "Regular", "A").build()).unwrap();
    let face = Typeface::from_path(&path, 0);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(face.unwrap().family(), "On Disk");

    let err = Typeface::from_path(&path, 0).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-TEXT-0003");
    assert!(err.to_string().contains("syrp-text-b1-"), "{err}");
}

#[test]
fn b1_a_typeface_is_a_shared_handle() {
    fn shared<T: Send + Sync + 'static>(_: &T) {}
    let font = TestFont::new("T", "Regular", "A");
    let face = load(&font);
    shared(&face);
    assert_eq!(face, face.clone());
    assert_eq!(face.data().as_ptr(), face.clone().data().as_ptr());
    assert_ne!(face, load(&font));
}

#[test]
fn b1_bad_data_is_a_coded_error() {
    let code = |data: Vec<u8>| {
        Typeface::from_bytes(data, 0)
            .unwrap_err()
            .code()
            .as_str()
            .to_owned()
    };
    assert_eq!(code(vec![]), "SYRP-TEXT-0001");
    assert_eq!(code(b"plain text, not a font".to_vec()), "SYRP-TEXT-0001");
    for units_per_em in [0, 15, 16385] {
        let mut font = TestFont::new("T", "Regular", "A");
        font.units_per_em = units_per_em;
        assert_eq!(code(font.build()), "SYRP-TEXT-0001");
    }
    for table in [b"cmap", b"head", b"hhea", b"hmtx", b"maxp"] {
        let mut data = TestFont::new("T", "Regular", "A").build();
        let at = data[..256].windows(4).position(|w| w == table).unwrap();
        // Lower the last letter so the directory stays sorted enough to be searched.
        data[at + 3] = b'!';
        let err = Typeface::from_bytes(data, 0).unwrap_err();
        assert!(matches!(&err, TextError::MissingTable { table: t, .. } if t.to_bytes() == *table));
        assert_eq!(err.code().as_str(), "SYRP-TEXT-0004");
    }
}

#[test]
fn b1_a_damaged_outline_is_an_error_or_empty() {
    let mut data = TestFont::new("T", "Regular", "A").build();
    let record = data[..256].windows(4).position(|w| w == b"loca").unwrap();
    let loca = u32::from_be_bytes(data[record + 8..record + 12].try_into().unwrap()) as usize;
    // Make glyph 1 end far outside the glyf table.
    data[loca + 4..loca + 6].copy_from_slice(&[0xFF, 0xFF]);
    let face = Typeface::from_bytes(data, 0).unwrap();
    let err = face
        .try_glyph_outline(GlyphId::new(1), 10.0, &[])
        .unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-TEXT-0005");
    assert!(face.glyph_outline(GlyphId::new(1), 10.0, &[]).is_empty());
    assert!(!face.glyph_outline(GlyphId::new(0), 10.0, &[]).is_empty());
}

/// Truncates and corrupts fonts in thousands of ways; nothing may panic or hang.
#[test]
fn b1_damaged_fonts_never_panic() {
    let mut variable = TestFont::new("T", "Regular", "AB");
    variable.variable = true;
    let mut cff = TestFont::new("T", "Regular", "AB");
    cff.cff = true;
    let (variable, cff) = (variable.build(), cff.build());
    let fonts = [collection(&[variable.clone(), cff.clone()]), variable, cff];

    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut random = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    let mut loaded = 0;
    for round in 0..6000 {
        let mut data = fonts[round % fonts.len()].clone();
        if round % 4 == 0 {
            data.truncate(random(data.len()));
        }
        for _ in 0..random(6) {
            if !data.is_empty() {
                let at = random(data.len());
                data[at] = [0, 0xFF, 0x80, random(256) as u8][random(4)];
            }
        }
        let Ok(face) = Typeface::from_bytes(data, (round % 2) as u32 * u32::from(round % 3 == 0))
        else {
            continue;
        };
        loaded += 1;
        for glyph in [0, 1, 2, 3, 0xFFFF, u32::MAX].map(GlyphId::new) {
            let _ = face.glyph_advance(glyph, 12.0);
            let _ = face.try_glyph_outline(glyph, 12.0, &[weight(700.0)]);
        }
        let _ = (
            face.has_glyphs_for("AB\u{1F600}"),
            face.metrics(TypefaceMetricsKind::Legacy),
        );
    }
    assert!(loaded > 1000, "only {loaded} damaged fonts still loaded");
}

#[test]
fn b1_every_error_code_is_catalogued() {
    let catalogue = include_str!("../../../../errors/text.toml");
    for code in 1..=5 {
        assert!(
            catalogue.contains(&format!("code = \"SYRP-TEXT-{code:04}\"")),
            "{code}"
        );
    }
}
