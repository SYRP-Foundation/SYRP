// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: images and fonts, and which of them a document may reach.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{draw_log, rect, render};
use syrp_drawable::{Drawable, DrawableKind, SvgImport, SvgLoss, SvgOptions};
use syrp_error::Diagnostic;
use syrp_io::File;
use syrp_text::FontCollection;
use write_fonts::FontBuilder;
use write_fonts::tables::cmap::Cmap;
use write_fonts::tables::glyf::{Contour, GlyfLocaBuilder, SimpleGlyph};
use write_fonts::tables::head::Head;
use write_fonts::tables::hhea::Hhea;
use write_fonts::tables::hmtx::{Hmtx, LongMetric};
use write_fonts::tables::maxp::Maxp;
use write_fonts::tables::name::{Name, NameRecord};
use write_fonts::types::{FWord, GlyphId, NameId};

const PICTURE: &[u8] = include_bytes!("svg/image.svg");

/// A font of 1,000 units in which A and B are boxes from 100 to `right`, 700 high, on an
/// advance of 1,000.
fn boxes(style: &str, right: i16) -> Vec<u8> {
    use write_fonts::read::tables::glyf::CurvePoint;
    let mut glyphs = GlyfLocaBuilder::new();
    let corners = [(100, 0), (100, 700), (right, 700), (right, 0)];
    let contour: Vec<_> = corners.map(|(x, y)| CurvePoint::on_curve(x, y)).into();
    let mut glyph = SimpleGlyph {
        contours: vec![Contour::from(contour)],
        ..SimpleGlyph::default()
    };
    glyph.recompute_bounding_box();
    for _ in 0..3 {
        glyphs.add_glyph(&glyph).unwrap();
    }
    let (glyf, loca, format) = glyphs.build();
    let name =
        |id, text: &str| NameRecord::new(3, 1, 0x409, NameId::new(id), text.to_string().into());
    let head = Head {
        units_per_em: 1000,
        index_to_loc_format: format as i16,
        ..Head::default()
    };
    let hhea = Hhea {
        ascender: FWord::new(800),
        descender: FWord::new(-200),
        number_of_h_metrics: 3,
        ..Hhea::default()
    };
    let maxp = Maxp {
        num_glyphs: 3,
        max_points: Some(4),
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
    let chars = [('A', GlyphId::new(1)), ('B', GlyphId::new(2))];
    let mut font = FontBuilder::new();
    font.add_table(&head).unwrap();
    font.add_table(&hhea).unwrap();
    font.add_table(&maxp).unwrap();
    font.add_table(&Hmtx::new(vec![LongMetric::new(1000, 100); 3], vec![]))
        .unwrap();
    font.add_table(&Cmap::from_mappings(chars).unwrap())
        .unwrap();
    font.add_table(&Name::new(vec![name(1, "Boxes"), name(2, style)]))
        .unwrap();
    font.add_table(&glyf).unwrap();
    font.add_table(&loca).unwrap();
    font.build()
}

#[test]
fn b4_text_becomes_paths_with_the_fonts_that_were_given() {
    let fonts = [boxes("Regular", 400), boxes("Bold", 800)];
    let options = SvgOptions::new().with_fonts(FontCollection::from_fonts(fonts).unwrap());
    let import = options.import(include_bytes!("svg/text.svg")).unwrap();
    assert_eq!(import.losses(), [SvgLoss::Text], "no font has a Z");
    let bounds = |name| import.drawable().find_by_name(name).unwrap().bounds();
    // Two boxes, 3 wide, 10 apart, on the baseline.
    assert_eq!(bounds("plain"), Some(rect(11.0, 13.0, 13.0, 7.0)));
    assert_eq!(bounds("bold"), Some(rect(51.0, 13.0, 7.0, 7.0)));
    let pixels = render(import.drawable(), 100, 40);
    assert_eq!(pixels[15 * 100 + 12], [255, 0, 0, 255]);
    assert_eq!(pixels[15 * 100 + 17], [0; 4]);
}

#[test]
fn b4_text_without_any_font_is_left_out_and_listed() {
    let none = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    let import = SvgOptions::new()
        .with_fonts(none)
        .import(include_bytes!("svg/text.svg"))
        .unwrap();
    assert_eq!(import.losses(), [SvgLoss::Text]);
    assert!(draw_log(import.drawable()).is_empty());
}

#[test]
fn b4_embedded_images_become_drawable_images() {
    let import = SvgOptions::new().import(PICTURE).unwrap();
    assert_eq!(import.losses(), [SvgLoss::Image], "one image is cut short");
    let picture = import.drawable().find_by_name("picture").unwrap();
    assert_eq!(picture.bounds(), Some(rect(0.0, 0.0, 8.0, 8.0)));
    assert_eq!(import.drawable().images().len(), 1);
    let pixels = render(import.drawable(), 8, 8);
    let corners = [0, 7, 56, 63].map(|i| pixels[i]);
    let expected = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [0; 4]];
    assert_eq!(corners, expected);
}

#[test]
fn b4_embedded_svg_images_are_cut_to_their_size() {
    let svg = Drawable::from_svg(include_bytes!("svg/nested-image.svg")).unwrap();
    let picture = svg.find_by_name("picture").unwrap();
    assert_eq!(picture.kind(), DrawableKind::Composite);
    assert_eq!(picture.bounds(), Some(rect(6.0, 4.0, 8.0, 10.0)));
}

/// A new directory for one test, removed at the end.
struct Directory(PathBuf);

impl Directory {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("syrp-svg-{name}-{}", std::process::id()));
        fs::create_dir_all(path.join("art/below")).unwrap();
        Self(path)
    }

    /// Imports `art/picture.svg` with an image that has this address.
    fn import(&self, href: &str) -> SvgImport {
        let path = self.0.join("art/picture.svg");
        fs::write(&path, with_image(href)).unwrap();
        let file = File::new(path.to_str().unwrap()).unwrap();
        SvgOptions::new().import_file(&file).unwrap()
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn with_image(href: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">
        <image width="9" height="9" href="{href}"/></svg>"#
    )
}

const RED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">
    <rect width="9" height="9" fill="red"/></svg>"#;

#[test]
fn b4_a_file_may_show_images_from_its_own_directory_only() {
    let dir = Directory::new("near");
    fs::write(dir.0.join("art/red.svg"), RED).unwrap();
    fs::write(dir.0.join("art/below/red.svg"), RED).unwrap();
    fs::write(dir.0.join("secret.svg"), RED).unwrap();
    for near in ["red.svg", "./below/red.svg", "below/../red.svg"] {
        let import = dir.import(near);
        assert_eq!(import.losses(), [], "{near}");
        assert_eq!(draw_log(import.drawable()).len(), 3, "{near}");
    }
    let absolute = dir.0.join("secret.svg");
    let absolute = absolute.to_str().unwrap();
    let web = "https://example.com/red.svg";
    for far in ["../secret.svg", absolute, web, "below", "none.svg", ""] {
        let import = dir.import(far);
        assert!(draw_log(import.drawable()).is_empty(), "{far}");
        if !far.is_empty() {
            assert_eq!(import.losses(), [SvgLoss::Image], "{far}");
        }
    }
}

#[cfg(unix)]
#[test]
fn b4_a_link_does_not_lead_out_of_the_directory() {
    let dir = Directory::new("link");
    fs::write(dir.0.join("secret.svg"), RED).unwrap();
    std::os::unix::fs::symlink(dir.0.join("secret.svg"), dir.0.join("art/link.svg")).unwrap();
    assert_eq!(dir.import("link.svg").losses(), [SvgLoss::Image]);
}

#[test]
fn b4_only_the_outermost_file_may_load_others() {
    let dir = Directory::new("nested");
    fs::write(dir.0.join("art/red.svg"), RED).unwrap();
    fs::write(dir.0.join("art/outer.svg"), with_image("red.svg")).unwrap();
    assert_eq!(dir.import("outer.svg").losses(), [SvgLoss::Image]);
    // Nor may bytes that came from nowhere in particular.
    let absolute = dir.0.join("art/red.svg");
    let svg = with_image(absolute.to_str().unwrap());
    let import = SvgOptions::new().import(svg.as_bytes()).unwrap();
    assert_eq!(import.losses(), [SvgLoss::Image]);
}

#[test]
fn b4_a_file_that_cannot_be_read_is_an_error() {
    let dir = Directory::new("missing");
    let path = dir.0.join("none.svg");
    let error = Drawable::from_svg_file(&File::new(path.to_str().unwrap()).unwrap()).unwrap_err();
    assert_eq!(error.code().as_str(), "SYRP-DRAWABLE-0004");
}
