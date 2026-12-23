// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: fitting into an area, and the outline of a whole tree.

mod common;

use common::{log, rect, rect_path, solid};
use syrp_drawable::{Drawable, DrawableComposite, DrawablePath, DrawableRectangle, ShapeStyle};
use syrp_geom::{AffineTransform, Point, Rect, RectanglePlacement as Fit};
use syrp_gfx::{Graphics, PathExt, PathQuery, colours};
use syrp_gfx_api::{DisplayList, FillRule, Path, Stroke};

fn within(drawable: &Drawable, placement: Fit) -> Vec<String> {
    let mut list = DisplayList::new();
    let mut g = Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    let area = rect(10.0, 10.0, 40.0, 20.0);
    drawable.draw_within(&mut g, area, placement, 1.0).unwrap();
    drop(g);
    log(&list)
}

fn shape(path: Path) -> Drawable {
    DrawablePath::new(path).into()
}

#[test]
fn b5_draw_within_follows_the_placement() {
    let square = Drawable::from(DrawableRectangle::new(rect(5.0, 5.0, 10.0, 10.0)));
    let first = |placement| within(&square, placement)[0].clone();
    // 10 by 10 at (5, 5) into 40 by 20 at (10, 10).
    assert_eq!(first(Fit::CENTRED), "transform +10,0 x2,2");
    assert_eq!(first(Fit::X_LEFT | Fit::Y_TOP), "transform +0,0 x2,2");
    assert_eq!(first(Fit::STRETCH_TO_FIT), "transform +-10,0 x4,2");
    assert_eq!(
        first(Fit::CENTRED | Fit::ONLY_REDUCE_IN_SIZE),
        "transform +20,10 x1,1"
    );
}

#[test]
fn b5_strokes_and_the_own_transform_count_when_fitting() {
    let style = ShapeStyle::default().with_stroke(Stroke::new(2.0), solid(colours::RED));
    let stroked = DrawableRectangle::new(rect(1.0, 1.0, 8.0, 8.0)).with_style(style);
    let mut stroked = Drawable::from(stroked).with_transform(AffineTransform::scale(2.0, 2.0));
    // It is drawn over 20 by 20 from the origin.
    assert_eq!(within(&stroked, Fit::CENTRED)[0], "transform +20,10 x2,2");
    stroked.set_transform_to_fit(rect(0.0, 0.0, 30.0, 30.0), Fit::CENTRED);
    assert_eq!(stroked.bounds(), Some(rect(0.0, 0.0, 30.0, 30.0)));
}

#[test]
fn b5_nothing_to_fit_draws_nothing() {
    assert!(within(&DrawableComposite::new().into(), Fit::CENTRED).is_empty());
    let line = Drawable::from(DrawableRectangle::new(rect(0.0, 0.0, 10.0, 0.0)));
    assert!(within(&line, Fit::CENTRED).is_empty());
    let mut empty = Drawable::from(DrawableComposite::new());
    empty.set_transform_to_fit(rect(0.0, 0.0, 5.0, 5.0), Fit::CENTRED);
    assert!(empty.transform().is_identity());
}

/// The outline agrees with hit testing on a grid of points away from the edges.
fn assert_covers_what_is_hit(drawable: &Drawable) {
    let outline = drawable.outline_as_path();
    for i in 0..30 * 30 {
        let point = Point::new((i % 30) as f32 + 0.47, (i / 30) as f32 + 0.53);
        let hit = drawable.hit_test(point);
        assert_eq!(outline.contains(point, 0.01), hit, "{point:?}");
    }
}

#[test]
fn b5_the_outline_is_the_union_of_opposite_windings_and_rules() {
    let ring = |rule| {
        let mut path = rect_path(0.0, 0.0, 20.0, 20.0);
        path.add_rectangle(rect(5.0, 5.0, 10.0, 10.0));
        path.set_fill_rule(rule);
        path
    };
    let square = || rect_path(10.0, 10.0, 18.0, 18.0);
    let mirror = AffineTransform::new(-1.0, 0.0, 25.0, 0.0, 1.0, 0.0);
    for other in [square(), square().reversed()] {
        for rule in [FillRule::EvenOdd, FillRule::NonZero] {
            let group = DrawableComposite::new()
                .with_child(shape(ring(rule)))
                .with_child(shape(other.clone()));
            assert_covers_what_is_hit(&group.clone().into());
            assert_covers_what_is_hit(&Drawable::from(group).with_transform(mirror));
        }
    }
}

#[test]
fn b5_the_outline_has_strokes_and_leaves_out_invisible_fills() {
    let clear = ShapeStyle::filled(solid(colours::TRANSPARENT_BLACK));
    let style = clear.with_stroke(Stroke::new(3.0), solid(colours::RED));
    let mut circle = Path::new();
    circle.add_ellipse(rect(4.0, 4.0, 20.0, 20.0));
    let ring = Drawable::from(DrawablePath::new(circle).with_style(style));
    assert_covers_what_is_hit(&ring);
    assert!(!ring.outline_as_path().contains(Point::new(14.0, 14.0), 0.1));
    let mirrored = AffineTransform::new(-1.0, 0.0, 28.0, 0.0, 1.0, 0.0);
    let pair = DrawableComposite::new()
        .with_child(ring.with_transform(mirrored))
        .with_child(shape(rect_path(2.0, 12.0, 12.0, 4.0)));
    assert_covers_what_is_hit(&pair.into());
}
