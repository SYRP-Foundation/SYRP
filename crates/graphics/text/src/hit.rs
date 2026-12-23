// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! From points to glyphs, and from places in the text to carets.

use syrp_geom::{Point, Rect};

use crate::{Direction, GlyphArrangement, LayoutGlyph, LayoutLine, TextLayout};

impl TextLayout {
    /// One of the glyphs, counted from left to right and then from line to line, as
    /// [`glyph_index_at`](Self::glyph_index_at) does.
    /// ```
    /// assert!(syrp_text::TextLayout::default().glyph(0).is_none());
    /// ```
    pub fn glyph(&self, index: usize) -> Option<LayoutGlyph> {
        self.glyphs.get(index).copied()
    }

    /// The glyph whose space on its line has `point` in it, if there is one: it is as high as the
    /// line, and as wide as the glyph's [`width`](LayoutGlyph::width). White space counts.
    ///
    /// The point is in the layout: take [`origin_in`](Self::origin_in) off a point in the area
    /// that the text is drawn in.
    /// ```
    /// use syrp_geom::Point;
    /// # fn f(layout: &syrp_text::TextLayout, text: &str, in_layout: Point<f32>) {
    /// let glyph = layout.glyph_index_at(in_layout).and_then(|index| layout.glyph(index));
    /// let clicked = glyph.and_then(|glyph| text[glyph.cluster()..].chars().next());
    /// # }
    /// ```
    pub fn glyph_index_at(&self, point: Point<f32>) -> Option<usize> {
        let mut first = 0;
        for line in self.lines() {
            let glyphs = || line.runs().flat_map(|run| run.glyphs());
            let (left, bounds) = (line.origin().x, line.bounds());
            let hit = glyphs().position(|glyph| {
                let space = Rect::new(left + glyph.pen, bounds.y(), glyph.width(), bounds.height());
                has(space, point)
            });
            if let Some(index) = hit {
                return Some(first + index);
            }
            first += glyphs().count();
        }
        None
    }

    /// Where a caret goes that stands before the character at byte `index` of the text: the x of
    /// the caret, the y of its top, and its height, which is that of the line.
    ///
    /// It is at the edge of the character that is read first: the left one, or the right one of a
    /// character that reads right to left. At the end of the text it is at the other edge of the
    /// last character. So where the direction changes within a line, the caret jumps. Where a
    /// line was broken it is at the start of the lower line, and inside a ligature it is part of
    /// the way along.
    ///
    /// An index inside a grapheme cluster counts as the start of the cluster, and one after the
    /// last line of the layout as the end of that line. White space that hangs over the end of a
    /// line takes the caret with it. A layout without lines gives zeros.
    /// ```
    /// # fn f(g: &mut syrp_gfx::Graphics<'_>, layout: &syrp_text::TextLayout, index: usize) {
    /// let (x, y, height) = layout.caret_position(index);
    /// g.fill_rect(syrp_geom::Rect::new(x, y, 1.0, height));
    /// # }
    /// ```
    pub fn caret_position(&self, index: usize) -> (f32, f32, f32) {
        let below = |line: &LayoutLine<'_>| line.text_range().start > index;
        let Some(line) = self.lines().rev().find(|line| !below(line)) else {
            return (0.0, 0.0, 0.0);
        };
        let bounds = line.bounds();
        let x = line.origin().x + self.caret_in_line(line, index);
        (x, bounds.y(), bounds.height())
    }

    /// The x of a caret from the left end of a line that starts at or before `index`.
    fn caret_in_line(&self, line: LayoutLine<'_>, index: usize) -> f32 {
        let text = line.text_range();
        let first = self.clusters.partition_point(|start| *start < text.start);
        let end = self.clusters.partition_point(|start| *start < text.end);
        // The grapheme clusters on the line, and which one the caret stands before.
        let clusters = &self.clusters[first..end];
        if clusters.is_empty() {
            return 0.0;
        }
        let is_past = index >= text.end;
        let at = match is_past {
            true => clusters.len() - 1,
            false => clusters.partition_point(|start| *start <= index) - 1,
        };
        // The font can have one glyph for several of them, and several glyphs for one.
        let glyphs = || {
            let runs = line.runs();
            runs.flat_map(|run| run.glyphs().iter().map(move |glyph| (run, glyph)))
        };
        let starts = || glyphs().map(|(_, glyph)| glyph.cluster());
        let shape_start = starts().filter(|start| *start <= clusters[at]).max();
        let next = clusters.get(at + 1).copied().unwrap_or(text.end);
        let shape_end = starts().filter(|start| *start >= next).min();
        let shape = shape_start.unwrap_or(text.start)..shape_end.unwrap_or(text.end);
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        let mut rtl = false;
        for (run, glyph) in glyphs().filter(|(_, glyph)| shape.contains(&glyph.cluster())) {
            left = left.min(glyph.pen);
            right = right.max(glyph.pen + glyph.width());
            rtl = run.direction() == Direction::RightToLeft;
        }
        if left > right {
            return 0.0;
        }
        let shared = (clusters.iter()).filter(|start| shape.contains(start));
        let before = shared.clone().filter(|start| **start < clusters[at]);
        let passed = before.count() + usize::from(is_past);
        let part = passed as f32 / shared.count() as f32;
        let part = if rtl { 1.0 - part } else { part };
        left + (right - left) * part
    }
}

impl GlyphArrangement {
    /// The first glyph whose [`bounds`](crate::PositionedGlyph::bounds) have a point in them, if
    /// there is one. White space counts.
    /// ```
    /// # fn f(glyphs: &syrp_text::GlyphArrangement, mouse: syrp_geom::Point<f32>) {
    /// if let Some(index) = glyphs.find_glyph_index_at(mouse.x, mouse.y) {
    ///     println!("glyph {index} is under the mouse");
    /// }
    /// # }
    /// ```
    pub fn find_glyph_index_at(&self, x: f32, y: f32) -> Option<usize> {
        let point = Point::new(x, y);
        self.glyphs().position(|glyph| has(glyph.bounds(), point))
    }
}

/// Whether a point is in a rectangle. The right and bottom edges belong to the neighbours.
fn has(space: Rect<f32>, point: Point<f32>) -> bool {
    (space.x()..space.right()).contains(&point.x) && (space.y()..space.bottom()).contains(&point.y)
}
