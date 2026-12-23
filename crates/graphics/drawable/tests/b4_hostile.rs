// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: damaged and hostile documents give a coded error or a picture, never a panic.

use proptest::prelude::*;
use syrp_drawable::{Drawable, DrawableError, SvgOptions};
use syrp_error::Diagnostic;
use syrp_gfx::Graphics;
use syrp_text::FontCollection;

const CORPUS: [&[u8]; 15] = [
    include_bytes!("svg/approximated.svg"),
    include_bytes!("svg/clips.svg"),
    include_bytes!("svg/dropped.svg"),
    include_bytes!("svg/groups.svg"),
    include_bytes!("svg/image.svg"),
    include_bytes!("svg/linear.svg"),
    include_bytes!("svg/nested-image.svg"),
    include_bytes!("svg/paths.svg"),
    include_bytes!("svg/radial.svg"),
    include_bytes!("svg/reuse.svg"),
    include_bytes!("svg/shapes.svg"),
    include_bytes!("svg/spread.svg"),
    include_bytes!("svg/strokes.svg"),
    include_bytes!("svg/text.svg"),
    include_bytes!("svg/viewbox.svg"),
];

/// Imports without the system's fonts, and uses the result.
fn exercise(svg: &[u8]) -> Result<Drawable, DrawableError> {
    let fonts = FontCollection::from_fonts::<Vec<u8>>([]).unwrap();
    let options = SvgOptions::new().with_fonts(fonts);
    let drawable = options.import(svg)?.into_drawable();
    let mut list = syrp_gfx_api::DisplayList::new();
    let mut g = Graphics::new(&mut list, syrp_geom::Rect::new(0, 0, 64, 64));
    let _ = drawable.draw(&mut g, &syrp_geom::AffineTransform::IDENTITY, 0.5);
    let _ = (
        drawable.bounds(),
        drawable.hit_test(syrp_geom::Point::new(1.0, 1.0)),
    );
    Ok(drawable)
}

fn code(svg: &[u8]) -> String {
    exercise(svg).unwrap_err().code().as_str().to_string()
}

fn document(body: &str) -> Vec<u8> {
    let head = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="8" height="8">"#;
    format!("{head}{body}</svg>").into_bytes()
}

#[test]
fn b4_malformed_documents_are_coded_errors() {
    let cases: [&[u8]; 8] = [
        b"",
        b"not xml",
        b"<svg",
        b"<html/>",
        b"\xff\xfe\x00",
        b"<svg xmlns='http://www.w3.org/2000/svg' width='0' height='5'/>",
        b"<svg xmlns='http://www.w3.org/2000/svg'><g></svg>",
        b"\x1f\x8b\x08\x00\x00\x00\x00\x00", // gzip
    ];
    for svg in cases {
        assert_eq!(code(svg), "SYRP-DRAWABLE-0002", "{:?}", svg.escape_ascii());
    }
    let zipped = exercise(b"\x1f\x8b\x08\x00").unwrap_err().to_string();
    assert!(zipped.contains("SVGZ"), "{zipped}");
}

#[test]
fn b4_documents_that_grow_without_end_are_refused() {
    // Each level draws the one before it ten times: ten to the ninth shapes.
    let mut body = String::from(r#"<rect id="u0" width="1" height="1"/>"#);
    for level in 1..10 {
        let uses = format!(r##"<use xlink:href="#u{}"/>"##, level - 1).repeat(10);
        body += &format!(r#"<g id="u{level}">{uses}</g>"#);
    }
    assert_eq!(code(&document(&body)), "SYRP-DRAWABLE-0003");
}

#[test]
fn b4_deep_nesting_does_not_exhaust_the_stack() {
    let nested = |depth: usize| {
        let open = r#"<g opacity="0.9">"#.repeat(depth);
        document(&format!(
            r#"{open}<rect width="1" height="1"/>{}"#,
            "</g>".repeat(depth)
        ))
    };
    assert!(exercise(&nested(100)).is_ok());
    for depth in [200, 300, 100_000] {
        assert!(code(&nested(depth)).starts_with("SYRP-DRAWABLE-000"));
    }
}

/// Definitions that each refer to the one before, and a shape that uses the last one.
fn chain(kind: &str, count: usize) -> Vec<u8> {
    let link = |to: usize| match kind {
        "clipPath" => format!(r#"clip-path="url(#d{to})""#),
        "mask" => format!(r#"mask="url(#d{to})""#),
        "marker" => format!(r#"marker-end="url(#d{to})""#),
        _ => format!(r#"fill="url(#d{to})""#),
    };
    let mut body = String::new();
    for i in 0..count {
        let link = if i > 0 { link(i - 1) } else { String::new() };
        body += &format!(
            r#"<{kind} id="d{i}" width="9" height="9"><path d="M0 0H8V8" {link}/></{kind}>"#
        );
    }
    body += &format!(r#"<path d="M0 0H8V8" {}/>"#, link(count - 1));
    document(&body)
}

#[test]
fn b4_long_chains_of_definitions_do_not_exhaust_the_stack() {
    for kind in ["clipPath", "mask", "marker", "pattern"] {
        // Answers either way are fine: markers are copied into each other's groups.
        if let Err(error) = exercise(&chain(kind, 3_000)) {
            assert_eq!(error.code().as_str(), "SYRP-DRAWABLE-0003", "{kind}");
        }
        assert_eq!(code(&chain(kind, 6_000)), "SYRP-DRAWABLE-0003", "{kind}");
    }
}

#[test]
fn b4_definitions_that_refer_to_each_other_come_to_an_end() {
    for kind in ["clipPath", "mask", "marker", "pattern"] {
        let looped = String::from_utf8(chain(kind, 3)).unwrap();
        let looped = looped.replacen(r#"V8" />"#, r##"V8" clip-path="url(#d2)" mask="url(#d2)" marker-end="url(#d2)" stroke="url(#d2)" fill="url(#d2)"/>"##, 1);
        assert!(looped.contains("stroke"));
        let _ = exercise(looped.as_bytes());
    }
}

#[test]
fn b4_many_separate_definitions_are_fine() {
    let mut body = String::new();
    for i in 0..3_000 {
        body += &format!(
            r##"<clipPath id="c{i}"><rect width="4" height="4"/></clipPath><path d="M0 0H8V8" clip-path="url(#c{i})"/>"##
        );
    }
    assert!(exercise(&document(&body)).is_ok());
}

#[test]
fn b4_images_nested_in_images_stop_at_a_limit() {
    let mut svg = String::from_utf8(document(r#"<rect width="8" height="8"/>"#)).unwrap();
    for _ in 0..8 {
        let inner = svg
            .replace('%', "%25")
            .replace('<', "%3C")
            .replace('"', "%22");
        let inner = inner.replace('>', "%3E").replace('#', "%23");
        svg = String::from_utf8(document(&format!(
            r#"<image width="8" height="8" xlink:href="data:image/svg+xml;utf8,{inner}"/>"#
        )))
        .unwrap();
    }
    let import = SvgOptions::new().import(svg.as_bytes()).unwrap();
    assert_eq!(import.losses(), [syrp_drawable::SvgLoss::Image]);
}

#[test]
fn b4_strange_numbers_are_harmless() {
    for number in ["0", "-1", "1e-30", "1e30", "3e38", "1e999", "NaN"] {
        let body = format!(
            r##"<linearGradient id="l" x1="{number}" x2="{number}" spreadMethod="repeat"
            gradientTransform="scale({number} 1)"><stop offset="{number}"/><stop offset="1"
            stop-color="red"/></linearGradient>
            <radialGradient id="r" r="{number}" fr="{number}" spreadMethod="reflect"
            gradientTransform="skewX({number})"><stop offset="0"/><stop offset="{number}"
            stop-color="red"/></radialGradient>
            <rect width="4" height="4" fill="url(#l)" stroke="url(#r)" stroke-width="{number}"/>
            <path d="M{number} 0L5 {number}Q{number} 1 2 2" stroke="url(#l)"
            stroke-dasharray="{number} 1" transform="matrix({number} 0 0 1 {number} 0)"/>"##
        );
        let _ = exercise(&document(&body));
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 300, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn b4_random_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
        let _ = exercise(&bytes);
        let _ = exercise(&document(&String::from_utf8_lossy(&bytes)));
    }

    #[test]
    fn b4_damaged_documents_never_panic(
        file in 0..CORPUS.len(),
        edits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>(), 0..3u8), 1..6),
        from in any::<prop::sample::Index>(),
    ) {
        let mut svg = CORPUS[file].to_vec();
        for (at, byte, kind) in edits {
            let at = at.index(svg.len());
            match kind {
                // Digits keep the document well formed more often than any byte does.
                0 => svg[at] = b'0' + byte % 10,
                1 => svg[at] = byte,
                _ => {
                    let piece = &CORPUS[usize::from(byte) % CORPUS.len()];
                    let start = from.index(piece.len());
                    let end = piece.len().min(start + 40);
                    svg.splice(at..at, piece[start..end].iter().copied());
                }
            }
        }
        let _ = exercise(&svg);
    }
}
