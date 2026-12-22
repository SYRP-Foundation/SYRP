// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Fonts built in code, with every table value known to the test.
#![allow(dead_code, unreachable_pub)]

pub mod layout;

use skrifa::raw::tables::glyf::CurvePoint;
use write_fonts::FontBuilder;
use write_fonts::tables::cmap::Cmap;
use write_fonts::tables::fvar::{AxisInstanceArrays, Fvar, InstanceRecord, VariationAxisRecord};
use write_fonts::tables::glyf::{GlyfLocaBuilder, Glyph, SimpleGlyph};
use write_fonts::tables::gvar::{GlyphDelta, GlyphDeltas, GlyphVariations, Gvar};
use write_fonts::tables::head::Head;
use write_fonts::tables::hhea::Hhea;
use write_fonts::tables::hmtx::{Hmtx, LongMetric};
use write_fonts::tables::maxp::Maxp;
use write_fonts::tables::name::{Name, NameRecord};
use write_fonts::tables::os2::{Os2, SelectionFlags};
use write_fonts::tables::variations::Tent;
use write_fonts::types::{F2Dot14, FWord, Fixed, GlyphId, NameId, Tag};

/// The `OS/2` vertical values: typo (ascender, descender, gap), win (ascent, descent).
#[derive(Clone, Copy)]
pub struct Os2Values {
    pub typo: (i16, i16, i16),
    pub win: (u16, u16),
    pub use_typo: bool,
}

/// A named instance: name id, name, `wght` value.
pub type Instance = (u16, &'static str, f64);

#[derive(Clone)]
pub struct TestFont {
    /// Name table records: id, Windows language id, text.
    pub names: Vec<(u16, u16, String)>,
    pub units_per_em: u16,
    pub hhea: (i16, i16, i16),
    pub os2: Option<Os2Values>,
    /// The `OS/2` weight class, and whether the italic bit is set.
    pub weight: u16,
    pub italic: bool,
    /// Named instances of a variable font.
    pub instances: Vec<Instance>,
    /// Glyph 1 is the first of these, glyph 2 the second, and so on.
    pub chars: Vec<char>,
    /// Adds a `wght` axis (100, 400, 900) that widens every box by 200 units at 900, and a `wdth`
    /// axis (50, 100, 200) that changes nothing. Every character must have a box glyph.
    pub variable: bool,
    /// CFF outlines in place of TrueType ones.
    pub cff: bool,
    /// More tables: tag and bytes.
    pub tables: Vec<([u8; 4], Vec<u8>)>,
}

pub const ENGLISH: u16 = 0x0409;
pub const FRENCH: u16 = 0x040C;

impl TestFont {
    pub fn new(family: &str, style: &str, chars: &str) -> Self {
        TestFont {
            names: vec![(1, ENGLISH, family.into()), (2, ENGLISH, style.into())],
            units_per_em: 1000,
            hhea: (800, -200, 0),
            os2: None,
            weight: 400,
            italic: false,
            instances: vec![],
            chars: chars.chars().collect(),
            variable: false,
            cff: false,
            tables: vec![],
        }
    }

    /// Glyph `n` is `400 + 100 * n` units wide.
    pub fn advance(glyph: u16) -> u16 {
        400 + 100 * glyph
    }

    pub fn build(&self) -> Vec<u8> {
        let count = self.chars.len() as u16 + 1;
        let mut font = FontBuilder::new();
        let mut head = Head {
            units_per_em: self.units_per_em,
            ..Default::default()
        };

        let metrics = (0..count)
            .map(|g| LongMetric::new(Self::advance(g), 100))
            .collect();
        font.add_table(&Hmtx::new(metrics, vec![])).unwrap();
        let (ascender, descender, line_gap) = self.hhea;
        let hhea = Hhea {
            ascender: FWord::new(ascender),
            descender: FWord::new(descender),
            line_gap: FWord::new(line_gap),
            number_of_h_metrics: count,
            ..Default::default()
        };
        font.add_table(&hhea).unwrap();
        let glyphs = self.chars.iter().zip(1..);
        font.add_table(&Cmap::from_mappings(glyphs.map(|(c, g)| (*c, GlyphId::new(g)))).unwrap())
            .unwrap();
        if self.os2.is_some() || self.weight != 400 || self.italic {
            let values = self.os2.unwrap_or(Os2Values {
                typo: self.hhea,
                win: (0, 0),
                use_typo: false,
            });
            let mut fs_selection = SelectionFlags::empty();
            if values.use_typo {
                fs_selection.insert(SelectionFlags::USE_TYPO_METRICS);
            }
            if self.italic {
                fs_selection.insert(SelectionFlags::ITALIC);
            }
            let os2 = Os2 {
                us_weight_class: self.weight,
                s_typo_ascender: values.typo.0,
                s_typo_descender: values.typo.1,
                s_typo_line_gap: values.typo.2,
                us_win_ascent: values.win.0,
                us_win_descent: values.win.1,
                fs_selection,
                ..Default::default()
            };
            font.add_table(&os2).unwrap();
        }
        let mut names = self.names.clone();
        if self.variable {
            names.push((256, ENGLISH, "Weight".into()));
            names.extend(
                self.instances
                    .iter()
                    .map(|(id, name, _)| (*id, ENGLISH, (*name).into())),
            );
        }
        let mut records: Vec<_> = (names.into_iter())
            .map(|(id, language, text)| {
                NameRecord::new(3, 1, language, NameId::new(id), text.into())
            })
            .collect();
        records.sort();
        font.add_table(&Name::new(records)).unwrap();

        if self.cff {
            font.add_table(&Maxp::new(count)).unwrap();
            font.add_raw(Tag::new(b"CFF "), cff_table(count));
        } else {
            let mut builder = GlyfLocaBuilder::new();
            builder.add_glyph(&Glyph::Simple(boxed())).unwrap();
            for c in &self.chars {
                let glyph = match c {
                    ' ' => Glyph::Empty,
                    'Q' => Glyph::Simple(curved()),
                    _ => Glyph::Simple(boxed()),
                };
                builder.add_glyph(&glyph).unwrap();
            }
            let (glyf, loca, format) = builder.build();
            head.index_to_loc_format = format as i16;
            font.add_table(&glyf).unwrap().add_table(&loca).unwrap();
            let maxp = Maxp {
                num_glyphs: count,
                max_points: Some(8),
                max_contours: Some(1),
                max_composite_points: Some(0),
                max_composite_contours: Some(0),
                max_zones: Some(2),
                max_twilight_points: Some(0),
                max_storage: Some(0),
                max_function_defs: Some(0),
                max_instruction_defs: Some(0),
                max_stack_elements: Some(0),
                max_size_of_instructions: Some(0),
                max_component_elements: Some(0),
                max_component_depth: Some(0),
            };
            font.add_table(&maxp).unwrap();
        }
        font.add_table(&head).unwrap();
        for (tag, bytes) in &self.tables {
            font.add_raw(Tag::new(tag), bytes.clone());
        }
        if self.variable {
            self.add_variations(&mut font);
        }
        font.build()
    }

    fn add_variations(&self, font: &mut FontBuilder<'_>) {
        let axis = |tag, min, default, max, name| {
            let fixed = |v: f64| Fixed::from_f64(v);
            let name = NameId::new(name);
            VariationAxisRecord::new(
                Tag::new(tag),
                fixed(min),
                fixed(default),
                fixed(max),
                0,
                name,
            )
        };
        let axes = vec![
            axis(b"wght", 100.0, 400.0, 900.0, 256),
            axis(b"wdth", 50.0, 100.0, 200.0, 999),
        ];
        let instances = (self.instances.iter())
            .map(|(name, _, weight)| InstanceRecord {
                subfamily_name_id: NameId::new(*name),
                flags: 0,
                coordinates: vec![Fixed::from_f64(*weight), Fixed::from_f64(100.0)],
                post_script_name_id: None,
            })
            .collect();
        font.add_table(&Fvar::new(AxisInstanceArrays::new(axes, instances)))
            .unwrap();
        let variations = (0..=self.chars.len() as u32)
            .map(|glyph| {
                // Points 1 and 2 are the right-hand corners; the last four are phantom points.
                let deltas = [0, 200, 200, 0, 0, 0, 0, 0].map(|x| GlyphDelta::required(x, 0));
                let peak = |v| Tent::new(F2Dot14::from_f32(v), None);
                let deltas = GlyphDeltas::new(vec![peak(1.0), peak(0.0)], deltas.to_vec());
                GlyphVariations::new(GlyphId::new(glyph), vec![deltas])
            })
            .collect();
        font.add_table(&Gvar::new(variations, 2).unwrap()).unwrap();
    }
}

/// A box from (100, 0) to (400, 700), y up.
fn boxed() -> SimpleGlyph {
    outline(&[
        (100, 0, true),
        (400, 0, true),
        (400, 700, true),
        (100, 700, true),
    ])
}

/// One quadratic arch over the baseline.
fn curved() -> SimpleGlyph {
    outline(&[(100, 0, true), (400, 0, true), (250, 700, false)])
}

/// One contour of (x, y, on the curve) points.
fn outline(points: &[(i16, i16, bool)]) -> SimpleGlyph {
    let points: Vec<_> = points
        .iter()
        .map(|&(x, y, on)| CurvePoint::new(x, y, on))
        .collect();
    let mut glyph = SimpleGlyph {
        contours: vec![points.into()],
        ..Default::default()
    };
    glyph.recompute_bounding_box();
    glyph
}

/// A CFF table whose every glyph starts at (100, -50), goes right 300, then curves back.
fn cff_table(glyphs: u16) -> Vec<u8> {
    fn index(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = (items.len() as u16).to_be_bytes().to_vec();
        if items.is_empty() {
            return out;
        }
        out.push(2);
        let mut offset = 1u16;
        out.extend(offset.to_be_bytes());
        for item in items {
            offset += item.len() as u16;
            out.extend(offset.to_be_bytes());
        }
        out.extend(items.concat());
        out
    }
    fn number(out: &mut Vec<u8>, value: i16) {
        out.push(28);
        out.extend(value.to_be_bytes());
    }
    let mut glyph = Vec::new();
    for (args, op) in [
        (&[100, -50][..], 21u8),          // rmoveto
        (&[300, 0], 5),                   // rlineto
        (&[0, 400, -300, 0, 0, -400], 8), // rrcurveto
        (&[], 14),                        // endchar
    ] {
        args.iter().for_each(|v| number(&mut glyph, *v));
        glyph.push(op);
    }
    let char_strings = index(&vec![glyph; usize::from(glyphs)]);

    let header = [1, 0, 4, 2];
    let names = index(&[b"Test".to_vec()]);
    let top = |char_strings: i16, private: i16| {
        let mut dict = Vec::new();
        number(&mut dict, char_strings);
        dict.push(17);
        number(&mut dict, 0);
        number(&mut dict, private);
        dict.push(18);
        index(&[dict])
    };
    let no_items = index(&[]);
    let start = header.len() + names.len() + top(0, 0).len() + 2 * no_items.len();
    let end = start + char_strings.len();
    let top = top(start as i16, end as i16);
    [
        &header[..],
        &names,
        &top,
        &no_items,
        &no_items,
        &char_strings,
    ]
    .concat()
}

/// A font collection of whole font files.
pub fn collection(fonts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"ttcf\0\x01\0\0".to_vec();
    out.extend((fonts.len() as u32).to_be_bytes());
    let mut base = out.len() + 4 * fonts.len();
    for font in fonts {
        out.extend((base as u32).to_be_bytes());
        base += font.len();
    }
    for font in fonts {
        // Table offsets count from the start of the collection file.
        let base = out.len() as u32;
        let mut font = font.clone();
        for record in 0..usize::from(u16::from_be_bytes([font[4], font[5]])) {
            let at = 12 + 16 * record + 8;
            let offset = u32::from_be_bytes(font[at..at + 4].try_into().unwrap());
            font[at..at + 4].copy_from_slice(&(offset + base).to_be_bytes());
        }
        out.extend(font);
    }
    out
}
