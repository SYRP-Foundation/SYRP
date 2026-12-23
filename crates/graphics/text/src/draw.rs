// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Drawing glyphs through [`Graphics`], for layouts and arrangements.

use syrp_geom::{AffineTransform, Point, Rect};
use syrp_gfx::Graphics;
use syrp_gfx_api::{Colour, Glyph};

use crate::{Font, FontMatch, FontRegistry, GlyphId};

/// How far below the baseline an underline starts, and how thick it is, for an em of 1.
const UNDERLINE: (f32, f32) = (0.1, 0.05);

/// A stretch of a baseline.
pub(crate) struct Underline {
    pub left: f32,
    pub right: f32,
    pub baseline: f32,
}

pub(crate) struct RunPainter<'p, 'g> {
    g: &'p mut Graphics<'g>,
    fonts: &'p FontRegistry,
    glyphs: Vec<Glyph>,
}

impl<'p, 'g> RunPainter<'p, 'g> {
    pub fn new(g: &'p mut Graphics<'g>, fonts: &'p FontRegistry) -> Self {
        RunPainter {
            g,
            fonts,
            glyphs: Vec::new(),
        }
    }

    pub fn set_colour(&mut self, colour: Colour) {
        self.g.set_colour(colour);
    }

    /// Draws glyphs of `face` at the size of `font`.
    pub fn glyphs(
        &mut self,
        font: &Font,
        face: &FontMatch,
        glyphs: impl Iterator<Item = (GlyphId, Point<f32>)>,
    ) {
        // A display list knows only the size of a font, so narrow glyphs need a transform.
        let stretch = font.options().horizontal_scale();
        let place = |(id, at): (GlyphId, Point<f32>)| {
            Glyph::new(id.to_u32(), Point::new(at.x / stretch, at.y))
        };
        if stretch == 0.0 {
            return;
        }
        self.glyphs.clear();
        self.glyphs.extend(glyphs.map(place));
        let handle = self.fonts.register(face.typeface(), face.variations());
        let size = font.height_in_points();
        if stretch == 1.0 {
            self.g.draw_glyphs(handle, size, &self.glyphs);
        } else {
            let mut g = self.g.scoped_save_state();
            g.add_transform(&AffineTransform::scale(f64::from(stretch), 1.0));
            g.draw_glyphs(handle, size, &self.glyphs);
        }
    }

    /// Draws the line below a text, if `font` has one.
    pub fn underline(&mut self, font: &Font, at: Underline) {
        if font.options().underline() && at.right > at.left {
            let size = font.height_in_points();
            let (top, thickness) = (at.baseline + UNDERLINE.0 * size, UNDERLINE.1 * size);
            let line = Rect::new(at.left, top, at.right - at.left, thickness);
            self.g.fill_rect(line);
        }
    }
}
