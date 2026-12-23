// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The immediate-mode front-end: [`Graphics`] records drawing calls into a
//! [`DisplayList`].

mod clip;
mod draw;
mod error;
mod state;
mod tiles;

use std::rc::Rc;

use syrp_geom::{AffineTransform, Coord, Rect};
use syrp_gfx_api::{Brush, Colour, DisplayList, ImageHandle, Path};

pub use error::GraphicsError;
pub use state::ScopedSaveState;

use crate::{ColourExt, ColourGradient, FillType};
use clip::Clip;
use state::{Frame, Scratch};

/// What shapes are filled with, in the form the display list takes. Shared, so that saving the
/// state never copies a gradient.
#[derive(Clone, Debug)]
enum Paint {
    Solid(Colour),
    Gradient(Rc<Brush>),
    Tiled(Tile),
}

/// A tiled image, checked when it was set: the size is positive.
#[derive(Clone, Copy, Debug)]
struct Tile {
    image: ImageHandle,
    width: f32,
    height: f32,
    transform: AffineTransform,
    opacity: f32,
}

/// Everything that `save_state` keeps and `restore_state` brings back.
#[derive(Clone, Debug)]
struct State {
    clip: Clip,
    paint: Paint,
    /// What images are blended with.
    opacity: f32,
    /// Display-list scopes opened since the state was last saved.
    scopes: u32,
}

/// A drawing context that records into a [`DisplayList`], with the calls of JUCE's `Graphics`.
///
/// It keeps a current fill (opaque black at first), transform and clip region, and a stack of
/// saved states. Coordinates are in user space: they go through every transform added since the
/// context was made.
///
/// # What each call records
///
/// | Call | Display-list ops |
/// |---|---|
/// | [`add_transform`](Graphics::add_transform), [`set_origin`](Graphics::set_origin) | `push_transform`; nothing for the identity |
/// | [`reduce_clip_region`](Graphics::reduce_clip_region) | `push_clip_rect` |
/// | [`reduce_clip_region_to_list`](Graphics::reduce_clip_region_to_list) | `push_clip_rect` for up to one rectangle, else `push_clip_path` |
/// | [`reduce_clip_region_to_path`](Graphics::reduce_clip_region_to_path) | `push_clip_path` |
/// | [`reduce_clip_region_to_image`](Graphics::reduce_clip_region_to_image) | `push_clip_mask` |
/// | [`exclude_clip_region`](Graphics::exclude_clip_region) | `push_clip_path`, even-odd; nothing if the area is outside the clip |
/// | [`begin_transparency_layer`](Graphics::begin_transparency_layer) | `push_layer` |
/// | [`save_state`](Graphics::save_state) | nothing |
/// | [`restore_state`](Graphics::restore_state), [`end_transparency_layer`](Graphics::end_transparency_layer) | one `pop` per scope opened since the matching call |
/// | [`fill_all`](Graphics::fill_all), [`fill_rect`](Graphics::fill_rect), [`draw_horizontal_line`](Graphics::draw_horizontal_line), [`draw_vertical_line`](Graphics::draw_vertical_line) | `fill_rect` |
/// | [`fill_rect_list`](Graphics::fill_rect_list) | one `fill_rect` per rectangle |
/// | [`draw_rect`](Graphics::draw_rect) | `fill_path`, even-odd; `fill_rect` if the lines meet |
/// | [`fill_path`](Graphics::fill_path), [`fill_ellipse`](Graphics::fill_ellipse), [`fill_rounded_rectangle`](Graphics::fill_rounded_rectangle), [`draw_line`](Graphics::draw_line), [`draw_dashed_line`](Graphics::draw_dashed_line), [`draw_arrow`](Graphics::draw_arrow) | `fill_path` |
/// | [`stroke_path`](Graphics::stroke_path), [`draw_ellipse`](Graphics::draw_ellipse), [`draw_rounded_rectangle`](Graphics::draw_rounded_rectangle) | `stroke_path` |
/// | [`fill_checker_board`](Graphics::fill_checker_board) | one `fill_path` per colour |
/// | [`draw_image`](Graphics::draw_image) | `draw_image`, inside `push_layer` and `pop` if the opacity is below 1 |
/// | [`draw_glyphs`](Graphics::draw_glyphs) | `draw_glyphs` |
///
/// Glyphs cannot be drawn with a tiled image as the fill. Each fill or stroke with one becomes a clip to the shape
/// (`push_clip_rect` or `push_clip_path`; a stroke's outline), a `push_layer` if the opacity is
/// below 1, a `push_transform` if the tiles are moved, one `draw_image` per visible tile, and the
/// matching `pop`s.
///
/// Drawing records nothing while the clip region is empty. Dropping the context pops every scope
/// it opened, so the list is always balanced; scopes that were already open are left alone.
///
/// # The clip bounds
///
/// The bounds of the clip region are tracked here, so asking for them needs no renderer. They
/// are exact for rectangles under transforms that keep edges horizontal and vertical. Under
/// other transforms, and for paths, they are a rectangle that contains the region; an image
/// mask leaves them unchanged.
///
/// # Allocation
///
/// Working memory is kept per thread between contexts, so recording the same frame again into a
/// cleared list allocates only when a gradient is set, or a tiled image fills a stroke.
/// ```
/// use syrp_geom::Rect;
/// use syrp_gfx::{Graphics, colours};
/// use syrp_gfx_api::DisplayList;
/// let mut list = DisplayList::new();
/// {
///     let mut g = Graphics::new(&mut list, Rect::new(0, 0, 100, 50));
///     g.fill_all_with(colours::WHITE);
///     g.save_state();
///     g.reduce_clip_region(Rect::new(10, 10, 20, 20));
///     g.set_colour(colours::RED);
///     g.fill_all();
/// }
/// // Dropping the context closed the clip that was still open.
/// assert_eq!(list.len(), 4); // fill, clip, fill, pop
/// assert_eq!(list.open_scopes(), 0);
/// ```
#[derive(Debug)]
pub struct Graphics<'a> {
    list: &'a mut DisplayList,
    state: State,
    frames: Vec<Frame>,
    /// Reused for shapes on their way into the list.
    path: Path,
    error: Option<GraphicsError>,
}

impl<'a> Graphics<'a> {
    /// A context that appends to `list`. `clip_bounds` is the area that can be drawn on, which
    /// becomes the first clip region. It is not recorded: whoever renders the list already
    /// limits it to that area.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 50));
    /// assert_eq!(g.clip_bounds(), Rect::new(0.0, 0.0, 100.0, 50.0));
    /// ```
    pub fn new<T: Coord>(list: &'a mut DisplayList, clip_bounds: Rect<T>) -> Self {
        let Scratch { frames, path } = Scratch::take();
        Graphics {
            list,
            state: State {
                clip: Clip::new(clip_bounds.cast()),
                paint: Paint::Solid(Colour::BLACK),
                opacity: 1.0,
                scopes: 0,
            },
            frames,
            path,
            error: None,
        }
    }

    /// Draws with a solid colour from now on.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{Graphics, colours};
    /// use syrp_gfx_api::{BrushKind, Op};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// g.set_colour(colours::RED);
    /// g.fill_all();
    /// drop(g);
    /// let Some(Op::FillRect { brush, .. }) = list.get(0) else { panic!() };
    /// assert_eq!(brush.kind(), BrushKind::Solid(colours::RED));
    /// ```
    #[doc(alias = "setColour")]
    pub fn set_colour(&mut self, colour: Colour) {
        self.state.paint = Paint::Solid(colour);
        self.state.opacity = colour.float_alpha();
    }

    /// Replaces the opacity of the current colour or tiled image, and the one images are drawn
    /// with (0 to 1; NaN is 0). It does not multiply. A gradient fill is not affected.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{ColourExt, Graphics, colours};
    /// use syrp_gfx_api::{BrushKind, Op};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// g.set_colour(colours::RED.with_alpha(0.1));
    /// g.set_opacity(0.5);
    /// g.fill_all();
    /// drop(g);
    /// let Some(Op::FillRect { brush, .. }) = list.get(0) else { panic!() };
    /// assert_eq!(brush.kind(), BrushKind::Solid(colours::RED.with_alpha(0.5)));
    /// ```
    #[doc(alias = "setOpacity")]
    pub fn set_opacity(&mut self, opacity: f32) {
        // The comparison is false for NaN.
        let opacity = if opacity > 0.0 { opacity.min(1.0) } else { 0.0 };
        self.state.opacity = opacity;
        match &mut self.state.paint {
            Paint::Solid(c) => *c = c.with_alpha(opacity),
            Paint::Gradient(_) => {}
            Paint::Tiled(tile) => tile.opacity = opacity,
        }
    }

    /// Fills with a gradient from now on. Images are drawn at full opacity again.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{ColourGradient, Graphics, colours};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// g.set_gradient_fill(&ColourGradient::vertical(colours::RED, 0.0, colours::BLUE, 9.0));
    /// g.fill_all();
    /// ```
    #[doc(alias = "setGradientFill")]
    pub fn set_gradient_fill(&mut self, gradient: &ColourGradient) {
        self.state.paint = Paint::Gradient(Rc::new(gradient.to_brush()));
        self.state.opacity = 1.0;
    }

    /// Fills with `fill` from now on. Its opacity is also the one images are drawn with.
    ///
    /// # Errors
    /// [`GraphicsError::UnusableTile`] for a tiled image without a
    /// [tile size](FillType::with_tile_size), or whose transform cannot be undone. The current
    /// fill then stays.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{FillType, Graphics, colours};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// g.set_fill_type(&FillType::from_colour(colours::RED).with_opacity(0.5))?;
    /// g.fill_all();
    /// # Ok::<(), syrp_gfx::GraphicsError>(())
    /// ```
    #[doc(alias = "setFillType")]
    #[doc(alias = "setTiledImageFill")]
    pub fn set_fill_type(&mut self, fill: &FillType) -> Result<(), GraphicsError> {
        if let Some(colour) = fill.colour() {
            self.set_colour(colour.with_multiplied_alpha(fill.opacity()));
        } else if let Some(brush) = fill.as_brush() {
            self.state.paint = Paint::Gradient(Rc::new(brush));
            self.state.opacity = fill.opacity();
        } else if let Some((image, transform)) = fill.tiled_image() {
            let size = fill.tile_size().filter(|_| transform.inverted().is_some());
            let (width, height) = size.ok_or(GraphicsError::UnusableTile)?;
            let opacity = fill.opacity();
            self.state.paint = Paint::Tiled(Tile {
                image,
                width,
                height,
                transform,
                opacity,
            });
            self.state.opacity = opacity;
        }
        Ok(())
    }

    /// The first problem that made a drawing call draw nothing, if any. Drawing calls do not
    /// return errors one by one, so check this after a frame.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{Graphics, GraphicsError, colours};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = Graphics::new(&mut list, Rect::new(0, 0, 999, 999));
    /// assert_eq!(g.error(), None);
    /// let area = Rect::new(0.0, 0.0, 999.0, 999.0);
    /// g.fill_checker_board(area, 0.01, 0.01, colours::WHITE, colours::BLACK);
    /// assert_eq!(g.error(), Some(GraphicsError::TooManyTiles));
    /// ```
    pub fn error(&self) -> Option<GraphicsError> {
        self.error
    }

    /// Fills the whole clip region (its [`clip_bounds`](Graphics::clip_bounds)) with the current
    /// fill.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx_api::Op;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9)).fill_all();
    /// let Some(Op::FillRect { rect, .. }) = list.get(0) else { panic!() };
    /// assert_eq!(rect, Rect::new(0.0, 0.0, 9.0, 9.0));
    /// ```
    #[doc(alias = "fillAll")]
    pub fn fill_all(&mut self) {
        self.fill_rect(self.clip_bounds());
    }

    /// Fills the whole clip region with `colour`, leaving the current fill as it is.
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx::{Graphics, colours};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// Graphics::new(&mut list, Rect::new(0, 0, 9, 9)).fill_all_with(colours::WHITE);
    /// assert_eq!(list.len(), 1);
    /// ```
    #[doc(alias = "fillAll")]
    pub fn fill_all_with(&mut self, colour: Colour) {
        if !self.is_clip_empty() {
            self.list.fill_rect(self.clip_bounds(), colour);
        }
    }

    /// Calls `f` with `path` moved by `transform`, copying it only if it does move.
    fn with_moved_path(
        &mut self,
        path: syrp_gfx_api::PathView<'_>,
        transform: &AffineTransform,
        f: impl FnOnce(&mut Self, syrp_gfx_api::PathView<'_>),
    ) {
        if transform.is_identity() {
            return f(self, path);
        }
        let mut moved = std::mem::take(&mut self.path);
        moved.clear();
        moved.set_fill_rule(path.fill_rule());
        crate::PathExt::add_path(&mut moved, path, transform);
        f(self, moved.as_view());
        self.path = moved;
    }
}

impl Drop for Graphics<'_> {
    fn drop(&mut self) {
        while self.unwind_one() {}
        Scratch {
            frames: std::mem::take(&mut self.frames),
            path: std::mem::take(&mut self.path),
        }
        .give_back();
    }
}
