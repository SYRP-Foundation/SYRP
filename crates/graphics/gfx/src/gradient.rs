// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ColourGradient`]: a linear or radial gradient with an ordered list of colour stops.
//!
//! The public documentation names the operations but not every edge case. Syrp's choices are
//! written on the methods and pinned by `*_syrp_choice` tests: stops are kept sorted by
//! proportion with equal proportions in insertion order, `colour_at_position` of an empty
//! gradient is transparent black, and `vertical`/`horizontal` put the gradient's line at `x = 0`
//! or `y = 0`.

use syrp_geom::{AffineTransform, Point};
use syrp_gfx_api::{Brush, Colour, GradientStop};

use crate::ColourExt;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Linear {
        start: Point<f32>,
        end: Point<f32>,
    },
    Radial {
        centre: Point<f32>,
        edge: Point<f32>,
    },
}

fn unit(v: f32) -> f32 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
}

/// A linear gradient between two points, or a radial one from a centre to an edge point, with
/// colour stops at proportions in `0..=1`. Two stops at the same proportion make a hard edge.
/// ```
/// use syrp_geom::Point;
/// use syrp_gfx::{colours, ColourGradient};
/// let g = ColourGradient::linear(colours::BLACK, Point::new(0.0, 0.0), colours::WHITE, Point::new(10.0, 0.0));
/// assert_eq!(g.colour_at_position(0.5).argb(), 0xff80_8080);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct ColourGradient {
    shape: Shape,
    stops: Vec<(f32, Colour)>,
}

impl ColourGradient {
    fn two(shape: Shape, c1: Colour, c2: Colour) -> Self {
        ColourGradient {
            shape,
            stops: vec![(0.0, c1), (1.0, c2)],
        }
    }

    /// A linear gradient from `c1` at `p1` to `c2` at `p2`.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::{colours, ColourGradient};
    /// let g = ColourGradient::linear(colours::RED, Point::new(0.0, 0.0), colours::BLUE, Point::new(1.0, 1.0));
    /// assert_eq!(g.num_colours(), 2);
    /// assert!(!g.is_radial());
    /// ```
    pub fn linear(c1: Colour, p1: Point<f32>, c2: Colour, p2: Point<f32>) -> Self {
        Self::two(Shape::Linear { start: p1, end: p2 }, c1, c2)
    }

    /// A radial gradient from `c1` at `centre` to `c2` at the point `edge`.
    /// ```
    /// use syrp_geom::Point;
    /// use syrp_gfx::{colours, ColourGradient};
    /// let g = ColourGradient::radial(colours::RED, Point::new(0.0, 0.0), colours::BLUE, Point::new(5.0, 0.0));
    /// assert!(g.is_radial());
    /// ```
    pub fn radial(c1: Colour, centre: Point<f32>, c2: Colour, edge: Point<f32>) -> Self {
        Self::two(Shape::Radial { centre, edge }, c1, c2)
    }

    /// A top-to-bottom gradient from `c1` at `y1` to `c2` at `y2`. Syrp's choice: the line is at
    /// `x = 0`, which does not matter for a vertical gradient.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let g = ColourGradient::vertical(colours::BLACK, 0.0, colours::WHITE, 4.0);
    /// assert_eq!(g.colour_at_position(1.0), colours::WHITE);
    /// ```
    pub fn vertical(c1: Colour, y1: f32, c2: Colour, y2: f32) -> Self {
        Self::linear(c1, Point::new(0.0, y1), c2, Point::new(0.0, y2))
    }

    /// A left-to-right gradient from `c1` at `x1` to `c2` at `x2` (the line is at `y = 0`).
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let g = ColourGradient::horizontal(colours::BLACK, 0.0, colours::WHITE, 4.0);
    /// assert_eq!(g.colour_at_position(0.0), colours::BLACK);
    /// ```
    pub fn horizontal(c1: Colour, x1: f32, c2: Colour, x2: f32) -> Self {
        Self::linear(c1, Point::new(x1, 0.0), c2, Point::new(x2, 0.0))
    }

    /// True for a radial gradient.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// assert!(!ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 1.0).is_radial());
    /// ```
    #[doc(alias = "isRadial")]
    pub fn is_radial(&self) -> bool {
        matches!(self.shape, Shape::Radial { .. })
    }

    /// Adds a stop and returns its index. `proportion` is clamped to `0..=1` (NaN is 0). A stop
    /// at the same proportion as existing ones goes after them, so the hard edge keeps the
    /// order you added them in.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let mut g = ColourGradient::horizontal(colours::BLACK, 0.0, colours::WHITE, 1.0);
    /// assert_eq!(g.add_colour(0.5, colours::RED), 1);
    /// assert_eq!(g.num_colours(), 3);
    /// ```
    #[doc(alias = "addColour")]
    pub fn add_colour(&mut self, proportion: f32, colour: Colour) -> usize {
        let p = unit(proportion);
        let at = self.stops.partition_point(|&(q, _)| q <= p);
        self.stops.insert(at, (p, colour));
        at
    }

    /// Removes the stop at `index`; false (and no change) if there is none.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let mut g = ColourGradient::horizontal(colours::BLACK, 0.0, colours::WHITE, 1.0);
    /// assert!(g.remove_colour(0));
    /// assert!(!g.remove_colour(5));
    /// assert_eq!(g.num_colours(), 1);
    /// ```
    #[doc(alias = "removeColour")]
    pub fn remove_colour(&mut self, index: usize) -> bool {
        if index < self.stops.len() {
            self.stops.remove(index);
            true
        } else {
            false
        }
    }

    /// The number of stops.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// assert_eq!(ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 1.0).num_colours(), 2);
    /// ```
    #[doc(alias = "getNumColours")]
    pub fn num_colours(&self) -> usize {
        self.stops.len()
    }

    /// The colour of stop `index`, if it exists.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let g = ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 1.0);
    /// assert_eq!(g.colour_at(1), Some(colours::BLUE));
    /// assert_eq!(g.colour_at(2), None);
    /// ```
    #[doc(alias = "getColour")]
    pub fn colour_at(&self, index: usize) -> Option<Colour> {
        self.stops.get(index).map(|&(_, c)| c)
    }

    /// The proportion of stop `index`, if it exists.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let g = ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 1.0);
    /// assert_eq!(g.proportion_at(1), Some(1.0));
    /// ```
    #[doc(alias = "getColourPosition")]
    pub fn proportion_at(&self, index: usize) -> Option<f32> {
        self.stops.get(index).map(|&(p, _)| p)
    }

    /// Replaces the colour of stop `index`; false if there is none.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let mut g = ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 1.0);
    /// assert!(g.set_colour(0, colours::LIME));
    /// assert_eq!(g.colour_at(0), Some(colours::LIME));
    /// ```
    #[doc(alias = "setColour")]
    pub fn set_colour(&mut self, index: usize, colour: Colour) -> bool {
        match self.stops.get_mut(index) {
            Some(s) => {
                s.1 = colour;
                true
            }
            None => false,
        }
    }

    /// The colour at `proportion` (clamped to `0..=1`): the first stop's colour before it, the
    /// last stop's after it, and a straight blend between neighbouring stops in between. At a
    /// hard edge (equal proportions) the later stop wins at exactly that proportion. An empty
    /// gradient gives transparent black (Syrp's choice).
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let mut g = ColourGradient::horizontal(colours::BLACK, 0.0, colours::WHITE, 1.0);
    /// g.add_colour(0.5, colours::RED);
    /// assert_eq!(g.colour_at_position(0.5), colours::RED);
    /// assert_eq!(g.colour_at_position(-3.0), colours::BLACK);
    /// ```
    #[doc(alias = "getColourAtPosition")]
    pub fn colour_at_position(&self, proportion: f32) -> Colour {
        let p = unit(proportion);
        let Some(&(_, first)) = self.stops.first() else {
            return Colour::TRANSPARENT;
        };
        let i = self.stops.partition_point(|&(q, _)| q <= p);
        if i == 0 {
            return first;
        }
        let (p0, c0) = self.stops[i - 1];
        let Some(&(p1, c1)) = self.stops.get(i) else {
            return c0;
        };
        c0.interpolated_with(c1, (p - p0) / (p1 - p0))
    }

    /// Multiplies every stop's alpha by `multiplier`.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient, ColourExt};
    /// let mut g = ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 1.0);
    /// g.multiply_opacity(0.5);
    /// assert_eq!(g.colour_at(0).unwrap().alpha(), 128);
    /// ```
    #[doc(alias = "multiplyOpacity")]
    pub fn multiply_opacity(&mut self, multiplier: f32) {
        for s in &mut self.stops {
            s.1 = s.1.with_multiplied_alpha(multiplier);
        }
    }

    /// True when there is at least one stop and every stop is fully opaque.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// assert!(ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 1.0).is_opaque());
    /// ```
    #[doc(alias = "isOpaque")]
    pub fn is_opaque(&self) -> bool {
        !self.stops.is_empty() && self.stops.iter().all(|&(_, c)| c.is_opaque())
    }

    /// True when every stop is fully transparent (and for an empty gradient).
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// let g = ColourGradient::vertical(colours::TRANSPARENT_BLACK, 0.0, colours::TRANSPARENT_WHITE, 1.0);
    /// assert!(g.is_invisible());
    /// ```
    #[doc(alias = "isInvisible")]
    pub fn is_invisible(&self) -> bool {
        self.stops.iter().all(|&(_, c)| c.is_transparent())
    }

    /// The gradient with its points moved by `transform`; stops are unchanged.
    /// ```
    /// use syrp_geom::AffineTransform;
    /// use syrp_gfx::{colours, ColourGradient};
    /// let g = ColourGradient::horizontal(colours::RED, 0.0, colours::BLUE, 2.0);
    /// let moved = g.with_transform(&AffineTransform::translation(1.0, 1.0));
    /// assert_ne!(g, moved);
    /// assert_eq!(g.with_transform(&AffineTransform::IDENTITY), g);
    /// ```
    pub fn with_transform(&self, transform: &AffineTransform) -> Self {
        let m = |p: Point<f32>| transform.transform_point(p);
        let shape = match self.shape {
            Shape::Linear { start, end } => Shape::Linear {
                start: m(start),
                end: m(end),
            },
            Shape::Radial { centre, edge } => Shape::Radial {
                centre: m(centre),
                edge: m(edge),
            },
        };
        ColourGradient {
            shape,
            stops: self.stops.clone(),
        }
    }

    /// The contract [`Brush`]: linear, or radial with the radius the distance from centre to
    /// edge. Stops are sorted stably by the contract, so hard edges survive.
    /// ```
    /// use syrp_gfx::{colours, ColourGradient};
    /// use syrp_gfx_api::BrushKind;
    /// let g = ColourGradient::horizontal(colours::RED, 0.0, colours::BLUE, 2.0);
    /// let b = g.to_brush();
    /// assert!(matches!(b.as_view().kind(), BrushKind::Linear { .. }));
    /// assert_eq!(b.as_view().stops().len(), 2);
    /// ```
    pub fn to_brush(&self) -> Brush {
        let stops = self.stops.iter().map(|&(p, c)| GradientStop::new(p, c));
        match self.shape {
            Shape::Linear { start, end } => Brush::linear(start, end, stops),
            Shape::Radial { centre, edge } => {
                let (dx, dy) = (edge.x - centre.x, edge.y - centre.y);
                Brush::radial(centre, dx.hypot(dy), stops)
            }
        }
    }
}
