// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: loading typefaces and reading glyphs from them.

mod common;

use common::{ENGLISH, FRENCH, TestFont, collection};
use syrp_error::Diagnostic;
use syrp_text::{GlyphId, TextError, Typeface};

fn load(font: &TestFont) -> Typeface {
    Typeface::from_bytes(font.build(), 0).unwrap()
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
    assert!(two.has_glyphs_for("B"));

    let err = Typeface::from_bytes(data, 2).unwrap_err();
    assert_eq!(err.code().as_str(), "SYRP-TEXT-0002");
    assert_eq!(err.to_string(), "no font face 2: the file has 2 face(s)");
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
        }
        let _ = face.has_glyphs_for("AB\u{1F600}");
    }
    assert!(loaded > 1000, "only {loaded} damaged fonts still loaded");
}

#[test]
fn b1_every_error_code_is_catalogued() {
    let catalogue = include_str!("../../../../errors/text.toml");
    for code in 1..=4 {
        assert!(
            catalogue.contains(&format!("code = \"SYRP-TEXT-{code:04}\"")),
            "{code}"
        );
    }
}
