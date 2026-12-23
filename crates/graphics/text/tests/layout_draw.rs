// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B3: alignment and drawing of attributed text.
//!
//! A space is 50 pixels wide, `a` 60 and `b` 70, and Hebrew letters 80 and 90. Lines reach 80 up
//! and 20 down.

mod common;

use common::TestFont;
use syrp_geom::{AffineTransform, Justification, Point, Rect};
use syrp_gfx::Graphics;
use syrp_gfx_api::{BrushKind, Colour, DisplayList, FontHandle, Op};
use syrp_text::{
    AttributedString, Direction, Font, FontCollection, FontOptions, FontRegistry, TextLayout,
};

const RED: Colour = Colour::from_rgba(255, 0, 0, 255);
const BLUE: Colour = Colour::from_rgba(0, 0, 255, 255);
const JUSTIFIED: Justification = Justification::HORIZONTALLY_JUSTIFIED;

fn font_with(options: FontOptions) -> Font {
    let test = TestFont::new("Test", "Regular", " abאב").build();
    let fonts = FontCollection::from_fonts([test]).unwrap();
    Font::new_in(options.with_name("Test").with_point_height(100.0), &fonts)
}

fn font() -> Font {
    font_with(FontOptions::new())
}

fn attributed(source: &str, justification: Justification) -> AttributedString {
    let mut text = AttributedString::new();
    text.append(source, &font(), RED);
    text.set_justification(justification);
    text
}

/// The left end of each line, and the x of its glyphs, in the layout.
fn places(layout: &TextLayout) -> Vec<(f32, Vec<f32>)> {
    let line = |line: syrp_text::LayoutLine<'_>| {
        let glyphs = line.runs().flat_map(|run| run.glyphs());
        let xs = glyphs.map(|glyph| line.origin().x + glyph.x());
        (line.origin().x, xs.collect())
    };
    layout.lines().map(line).collect()
}

/// What was drawn: glyph runs with their font, size, colour and points, and everything else.
#[derive(Debug, PartialEq)]
enum Drawn {
    Glyphs(FontHandle, f32, Colour, Vec<(f32, f32)>),
    Rect(Rect<f32>, Colour),
    Transform(AffineTransform),
    Pop,
}

fn draw(layout: &TextLayout, fonts: &FontRegistry, area: Rect<f32>) -> Vec<Drawn> {
    let mut list = DisplayList::new();
    layout.draw(
        &mut Graphics::new(&mut list, Rect::new(0, 0, 1000, 1000)),
        fonts,
        area,
    );
    drawn(&list)
}

fn drawn(list: &DisplayList) -> Vec<Drawn> {
    let solid = |kind| match kind {
        BrushKind::Solid(colour) => colour,
        other => panic!("{other:?}"),
    };
    let op = |op| match op {
        Op::DrawGlyphs {
            font,
            size,
            glyphs,
            brush,
            ..
        } => {
            let at = glyphs
                .iter()
                .map(|glyph| (glyph.origin().x, glyph.origin().y));
            Drawn::Glyphs(font, size, solid(brush.kind()), at.collect())
        }
        Op::FillRect { rect, brush, .. } => Drawn::Rect(rect, solid(brush.kind())),
        Op::PushTransform { transform, .. } => Drawn::Transform(transform),
        Op::Pop => Drawn::Pop,
        other => panic!("{other:?}"),
    };
    list.ops().map(op).collect()
}

#[test]
fn b3_lines_are_placed_left_right_and_centred() {
    // Lines of 170, 60 and 0 pixels, the first with a space that hangs over its end.
    let place = |justification| {
        let layout = TextLayout::create(&attributed("a a a\n", justification), 200.0);
        assert_eq!(layout.width(), 170.0);
        places(&layout)
    };
    let left = vec![
        (0.0, vec![0.0, 60.0, 110.0, 170.0]),
        (0.0, vec![0.0, 60.0]),
        (0.0, vec![]),
    ];
    assert_eq!(place(Justification::LEFT), left);
    assert_eq!(place(Justification::BOTTOM), left);
    let starts = |justification| {
        let places = place(justification).into_iter();
        places.map(|(start, _)| start).collect::<Vec<_>>()
    };
    assert_eq!(starts(Justification::RIGHT), [0.0, 110.0, 170.0]);
    assert_eq!(starts(Justification::CENTRED), [0.0, 55.0, 85.0]);
}

#[test]
fn b3_justified_lines_fill_the_width_but_for_the_last_of_a_paragraph() {
    // "a a a" is 280 wide, and "a a" 170.
    let source = "a a a a a a\nbb bb a";
    let mut text = attributed(source, JUSTIFIED);
    let layout = TextLayout::create(&text, 300.0);
    assert_eq!(layout.width(), 300.0);
    let widths = |layout: &TextLayout| layout.lines().map(|l| l.width()).collect::<Vec<_>>();
    assert_eq!(widths(&layout), [300.0, 280.0, 140.0, 250.0]);
    let first = &places(&layout)[0].1;
    // Each of the two spaces is 10 wider, and what comes after has moved.
    assert_eq!(first[..5], [0.0, 60.0, 120.0, 180.0, 240.0]);
    let space = layout
        .lines()
        .next()
        .unwrap()
        .runs()
        .next()
        .unwrap()
        .glyphs()[1];
    assert_eq!(space.width(), 60.0);

    text.set_justify_last_lines(true);
    let layout = TextLayout::create(&text, 300.0);
    // "bb" has no space to widen.
    assert_eq!(widths(&layout), [300.0, 300.0, 140.0, 300.0]);
}

#[test]
fn b3_justified_text_without_a_width_is_not_stretched() {
    let mut text = attributed("a a\na", JUSTIFIED);
    text.set_justify_last_lines(true);
    let layout = TextLayout::create(&text, f32::INFINITY);
    assert_eq!(layout.width(), 170.0);
    assert_eq!(places(&layout)[0].1, [0.0, 60.0, 110.0, 170.0]);
}

#[test]
fn b3_the_last_line_of_justified_text_starts_where_its_paragraph_does() {
    // Two lines of Hebrew, the first stretched from 210 to 220, and a short one of Latin.
    let layout = TextLayout::create(&attributed("א א א\na", JUSTIFIED), 220.0);
    let lines: Vec<_> = (layout.lines())
        .map(|line| (line.origin().x, line.width()))
        .collect();
    assert_eq!(lines, [(0.0, 220.0), (140.0, 80.0), (0.0, 60.0)]);
    // The first line is Hebrew, so the whole goes to the right of a wider area.
    let origin = layout.origin_in(Rect::new(10.0, 0.0, 300.0, 300.0));
    assert_eq!(origin, Point::new(90.0, 0.0));
}

#[test]
fn b3_the_text_is_placed_in_the_height_of_an_area() {
    let area = Rect::new(10.0, 20.0, 300.0, 500.0);
    let origin = |justification| {
        // 170 wide and 200 high.
        let layout = TextLayout::create(&attributed("a a\nb", justification), 300.0);
        let origin = layout.origin_in(area);
        (origin.x, origin.y)
    };
    assert_eq!(origin(Justification::TOP_LEFT), (10.0, 20.0));
    assert_eq!(origin(Justification::LEFT), (10.0, 20.0));
    assert_eq!(origin(Justification::CENTRED), (75.0, 170.0));
    assert_eq!(origin(Justification::BOTTOM_RIGHT), (140.0, 320.0));
    assert_eq!(origin(JUSTIFIED | Justification::BOTTOM), (10.0, 320.0));
    // A text larger than the area reaches out of it on the far side, or on both.
    let layout = TextLayout::create(&attributed("a a", Justification::CENTRED), 300.0);
    let small = layout.origin_in(Rect::new(0.0, 0.0, 100.0, 50.0));
    assert_eq!(small, Point::new(-35.0, -25.0));
}

#[test]
fn b3_every_run_is_drawn_in_its_colour() {
    let mut text = attributed("ab אב\na", Justification::BOTTOM_RIGHT);
    text.set_colour(1..2, BLUE).unwrap();
    let layout = TextLayout::create(&text, f32::INFINITY);
    let fonts = FontRegistry::new();
    let handle = font().handle(&fonts);
    // The text is 350 by 200 and ends at 400, 300. Its corner is at 50, 100.
    let calls = draw(&layout, &fonts, Rect::new(0.0, 0.0, 400.0, 300.0));
    // This registry has not seen the layout's own collection.
    let Drawn::Glyphs(own, ..) = calls[0] else {
        panic!("{calls:?}")
    };
    assert_ne!(own, handle);
    let glyphs = |colour, xs: &[f32], y| {
        let at = xs.iter().map(|x| (*x, y)).collect();
        Drawn::Glyphs(own, 100.0, colour, at)
    };
    assert_eq!(
        calls,
        [
            glyphs(RED, &[50.0], 180.0),
            glyphs(BLUE, &[110.0], 180.0),
            glyphs(RED, &[180.0], 180.0),
            glyphs(RED, &[230.0, 320.0], 180.0),
            // The line break, as a space without width.
            glyphs(RED, &[400.0], 180.0),
            glyphs(RED, &[340.0], 280.0),
        ]
    );
}

#[test]
fn b3_drawing_leaves_the_fill_of_the_context_alone() {
    let layout = TextLayout::create(&attributed("a", Justification::LEFT), 300.0);
    let mut list = DisplayList::new();
    let mut g = Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    g.set_colour(BLUE);
    let area = Rect::new(0.0, 0.0, 100.0, 100.0);
    layout.draw(&mut g, &FontRegistry::new(), area);
    g.fill_rect(area);
    drop(g);
    assert_eq!(drawn(&list)[1], Drawn::Rect(area, BLUE));
}

#[test]
fn b3_narrow_fonts_draw_narrow_glyphs() {
    let narrow = font_with(FontOptions::new().with_horizontal_scale(0.5));
    let mut text = AttributedString::new();
    text.append("ab", &narrow, RED);
    text.append("a", &font(), RED);
    let layout = TextLayout::create(&text, 300.0);
    let calls = draw(
        &layout,
        &FontRegistry::new(),
        Rect::new(10.0, 0.0, 300.0, 100.0),
    );
    // The second glyph is 30 to the right of the first. The transform halves both.
    assert_eq!(calls[0], Drawn::Transform(AffineTransform::scale(0.5, 1.0)));
    let xs = |drawn: &Drawn| match drawn {
        Drawn::Glyphs(_, 100.0, RED, at) => at.iter().map(|at| at.0).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(xs(&calls[1]), [20.0, 80.0]);
    assert_eq!(calls[2], Drawn::Pop);
    assert_eq!(xs(&calls[3]), [75.0]);
    assert_eq!(calls.len(), 4);
}

#[test]
fn b3_underlined_fonts_get_a_line_below_the_text_syrp_choice() {
    let mut text = AttributedString::new();
    let underlined = font_with(FontOptions::new().with_underline(true));
    text.append("a", &font(), RED);
    text.append("b a ", &underlined, BLUE);
    let layout = TextLayout::create(&text, 1000.0);
    let calls = draw(
        &layout,
        &FontRegistry::new(),
        Rect::new(10.0, 0.0, 500.0, 100.0),
    );
    // From b to the last a, and not below the space at the end.
    let line = Rect::new(70.0, 90.0, 180.0, 5.0);
    assert_eq!(calls[2], Drawn::Rect(line, BLUE));
    assert_eq!(calls.len(), 3);
}

#[test]
fn b3_right_to_left_text_goes_where_the_justification_says() {
    let mut text = attributed("a a", Justification::LEFT);
    text.set_reading_direction(Direction::RightToLeft);
    let layout = TextLayout::create(&text, 100.0);
    // The space that ends the first line hangs over its left end.
    assert_eq!(places(&layout), [(0.0, vec![-50.0, 0.0]), (0.0, vec![0.0])]);
}
