// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The state stack, transforms, clipping and transparency layers of [`Graphics`].

use core::ops::{Deref, DerefMut};
use std::cell::Cell;

use syrp_geom::{AffineTransform, Coord, Point, Rect, RectList};
use syrp_gfx_api::{BlendMode, FillRule, ImageHandle, Path, PathView};

use super::{Graphics, GraphicsError, State};
use crate::{PathExt, PathQuery};

/// A saved state, and which call saved it.
#[derive(Debug)]
pub(super) struct Frame {
    state: State,
    is_layer: bool,
}

/// Buffers that outlive one context, so that the next one on this thread need not allocate.
#[derive(Default)]
pub(super) struct Scratch {
    pub(super) frames: Vec<Frame>,
    pub(super) path: Path,
}

thread_local! {
    static SCRATCH: Cell<Option<Scratch>> = const { Cell::new(None) };
}

impl Scratch {
    /// The thread's buffers, or new ones while another context is using them.
    pub(super) fn take() -> Self {
        let kept = SCRATCH.try_with(Cell::take).ok().flatten();
        kept.unwrap_or_default()
    }

    pub(super) fn give_back(self) {
        // This fails only while the thread is shutting down.
        let _ = SCRATCH.try_with(|s| s.set(Some(self)));
    }
}

impl<'a> Graphics<'a> {
    /// Saves the current fill, transform and clip region. Every call needs a matching
    /// [`restore_state`](Graphics::restore_state);
    /// [`scoped_save_state`](Graphics::scoped_save_state) does that by itself.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// g.save_state();
    /// g.reduce_clip_region(Rect::new(0, 0, 3, 3));
    /// g.restore_state()?;
    /// assert_eq!(g.clip_bounds(), Rect::new(0.0, 0.0, 9.0, 9.0));
    /// # Ok::<(), syrp_gfx::GraphicsError>(())
    /// ```
    #[doc(alias = "saveState")]
    pub fn save_state(&mut self) {
        self.push_frame(false);
    }

    /// Goes back to the state at the matching [`save_state`](Graphics::save_state).
    ///
    /// # Errors
    /// [`GraphicsError::NothingToRestore`] if the last state saved is not from `save_state`:
    /// there is none, or a transparency layer was begun after it.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// assert!(g.restore_state().is_err());
    /// g.save_state();
    /// assert!(g.restore_state().is_ok());
    /// ```
    #[doc(alias = "restoreState")]
    pub fn restore_state(&mut self) -> Result<(), GraphicsError> {
        self.pop_frame(false, GraphicsError::NothingToRestore)
    }

    /// Saves the state and restores it when the returned guard goes out of scope. Draw through
    /// the guard, which stands for this context.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// {
    ///     let mut g = g.scoped_save_state();
    ///     g.reduce_clip_region(Rect::new(0, 0, 3, 3));
    /// }
    /// assert_eq!(g.clip_bounds().width(), 9.0);
    /// ```
    #[doc(alias = "ScopedSaveState")]
    pub fn scoped_save_state(&mut self) -> ScopedSaveState<'_, 'a> {
        let depth = self.frames.len();
        self.save_state();
        ScopedSaveState {
            graphics: self,
            depth,
        }
    }

    /// Draws into a layer that is then blended onto what is below with `opacity` (0 to 1; NaN is
    /// 0). It also saves the state, until the matching
    /// [`end_transparency_layer`](Graphics::end_transparency_layer).
    /// ```
    /// use syrp_geom::Rect;
    /// use syrp_gfx_api::Op;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// g.begin_transparency_layer(0.5);
    /// g.fill_all();
    /// g.end_transparency_layer()?;
    /// drop(g);
    /// assert!(matches!(list.get(0), Some(Op::PushLayer { opacity: 0.5, .. })));
    /// # Ok::<(), syrp_gfx::GraphicsError>(())
    /// ```
    #[doc(alias = "beginTransparencyLayer")]
    pub fn begin_transparency_layer(&mut self, opacity: f32) {
        self.push_frame(true);
        self.list.push_layer(opacity, BlendMode::Normal);
        self.state.scopes += 1;
    }

    /// Finishes the layer and restores the state from before it.
    ///
    /// # Errors
    /// [`GraphicsError::NoLayerToEnd`] if the last state saved is not from
    /// [`begin_transparency_layer`](Graphics::begin_transparency_layer).
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
    /// g.save_state();
    /// assert!(g.end_transparency_layer().is_err());
    /// ```
    #[doc(alias = "endTransparencyLayer")]
    pub fn end_transparency_layer(&mut self) -> Result<(), GraphicsError> {
        self.pop_frame(true, GraphicsError::NoLayerToEnd)
    }

    /// Puts `transform` in front of the current one: coordinates from now on go through it
    /// first, then through what was there before.
    /// ```
    /// use syrp_geom::{AffineTransform, Rect};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// g.add_transform(&AffineTransform::scale(2.0, 4.0));
    /// assert_eq!(g.clip_bounds(), Rect::new(0.0, 0.0, 50.0, 25.0));
    /// ```
    #[doc(alias = "addTransform")]
    pub fn add_transform(&mut self, transform: &AffineTransform) {
        if transform.is_identity() {
            return;
        }
        self.list.push_transform(*transform);
        self.state.scopes += 1;
        self.state.clip.transform(transform);
    }

    /// Moves the origin: what was at `origin` is at (0, 0) from now on.
    /// ```
    /// use syrp_geom::{Point, Rect};
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// g.set_origin(Point::new(10, 20));
    /// assert_eq!(g.clip_bounds(), Rect::new(-10.0, -20.0, 100.0, 100.0));
    /// ```
    #[doc(alias = "setOrigin")]
    pub fn set_origin<T: Coord>(&mut self, origin: Point<T>) {
        let origin: Point<f64> = origin.cast();
        self.add_transform(&AffineTransform::translation(origin.x, origin.y));
    }

    /// Limits drawing to `area` as well. Returns whether any of the clip region is left.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// assert!(g.reduce_clip_region(Rect::new(50, 50, 100, 100)));
    /// assert_eq!(g.clip_bounds(), Rect::new(50.0, 50.0, 50.0, 50.0));
    /// assert!(!g.reduce_clip_region(Rect::new(0, 0, 10, 10)));
    /// ```
    #[doc(alias = "reduceClipRegion")]
    pub fn reduce_clip_region<T: Coord>(&mut self, area: Rect<T>) -> bool {
        self.list.push_clip_rect(area);
        self.state.scopes += 1;
        self.state.clip.reduce(area.cast());
        !self.is_clip_empty()
    }

    /// Limits drawing to the rectangles of `region` as well. Returns whether any of the clip
    /// region is left.
    /// ```
    /// use syrp_geom::{Rect, RectList};
    /// let mut region = RectList::from_rect(Rect::new(10, 10, 5, 5));
    /// region.add(Rect::new(30, 30, 5, 5));
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// assert!(g.reduce_clip_region_to_list(&region));
    /// assert_eq!(g.clip_bounds(), Rect::new(10.0, 10.0, 25.0, 25.0));
    /// ```
    #[doc(alias = "reduceClipRegion")]
    pub fn reduce_clip_region_to_list<T: Coord>(&mut self, region: &RectList<T>) -> bool {
        if region.len() <= 1 {
            return self.reduce_clip_region(region.bounds());
        }
        self.path.clear();
        self.path.set_fill_rule(FillRule::NonZero);
        for r in region {
            self.path.add_rectangle(*r);
        }
        self.list.push_clip_path(&self.path);
        self.state.scopes += 1;
        self.state
            .clip
            .reduce_to_any(region.iter().map(|r| r.cast()));
        !self.is_clip_empty()
    }

    /// Limits drawing to the inside of `path`, moved by `transform`, as well. Returns whether
    /// any of the clip bounds is left.
    /// ```
    /// use syrp_geom::{AffineTransform, Rect};
    /// use syrp_gfx::PathExt;
    /// let mut circle = syrp_gfx_api::Path::new();
    /// circle.add_ellipse(Rect::new(0, 0, 10, 10));
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// assert!(g.reduce_clip_region_to_path(&circle, &AffineTransform::translation(20.0, 0.0)));
    /// assert_eq!(g.clip_bounds().x(), 20.0);
    /// ```
    #[doc(alias = "reduceClipRegion")]
    pub fn reduce_clip_region_to_path<'p>(
        &mut self,
        path: impl Into<PathView<'p>>,
        transform: &AffineTransform,
    ) -> bool {
        self.with_moved_path(path.into(), transform, |g, path| {
            g.list.push_clip_path(path);
            g.state.scopes += 1;
            let bounds = path.bounds_transformed(&g.state.clip.transform_to_base());
            let bounds = bounds.map_or(Rect::default(), |b| b.cast());
            g.state.clip.reduce_in_base(bounds);
        });
        !self.is_clip_empty()
    }

    /// Limits drawing by the alpha channel of `image`, placed by `transform`, as well. The size
    /// of the image is not known here, so the clip bounds stay as they are. Returns whether any
    /// of them is left.
    /// ```
    /// use syrp_geom::{AffineTransform, Rect};
    /// use syrp_gfx_api::ImageHandle;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// let image = ImageHandle::from_raw(1);
    /// assert!(g.reduce_clip_region_to_image(image, &AffineTransform::IDENTITY));
    /// ```
    #[doc(alias = "reduceClipRegion")]
    pub fn reduce_clip_region_to_image(
        &mut self,
        image: ImageHandle,
        transform: &AffineTransform,
    ) -> bool {
        self.list.push_clip_mask(image, *transform);
        self.state.scopes += 1;
        !self.is_clip_empty()
    }

    /// Stops anything from being drawn inside `area`. It is recorded as an even-odd clip path: a
    /// rectangle around the whole clip region with `area` as a hole in it.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// g.exclude_clip_region(Rect::new(0, 0, 100, 40));
    /// assert_eq!(g.clip_bounds(), Rect::new(0.0, 40.0, 100.0, 60.0));
    /// ```
    #[doc(alias = "excludeClipRegion")]
    pub fn exclude_clip_region<T: Coord>(&mut self, area: Rect<T>) {
        if !self.clip_region_intersects(area) {
            return;
        }
        self.path.clear();
        self.path.set_fill_rule(FillRule::EvenOdd);
        // One unit of slack, so that rounding cannot shave the edge of the region.
        self.path
            .add_rectangle(self.clip_bounds().expanded(1.0, 1.0));
        self.path.add_rectangle(area);
        self.list.push_clip_path(&self.path);
        self.state.scopes += 1;
        self.state.clip.exclude(area.cast());
    }

    /// The smallest known rectangle around the clip region, in current coordinates. Empty if
    /// nothing can be drawn. See the [type's documentation](Graphics#the-clip-bounds) for when
    /// it is exact.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// g.reduce_clip_region(Rect::new(0.0, 0.0, 9.5, 9.5));
    /// assert_eq!(g.clip_bounds(), Rect::new(0.0, 0.0, 9.5, 9.5));
    /// ```
    #[doc(alias = "getClipBounds")]
    pub fn clip_bounds(&self) -> Rect<f32> {
        self.state.clip.user_bounds()
    }

    /// True if nothing can be drawn: the clip region is empty, or the transform flattens
    /// everything to a line.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// g.reduce_clip_region(Rect::new(200, 0, 10, 10));
    /// assert!(g.is_clip_empty());
    /// ```
    #[doc(alias = "isClipEmpty")]
    pub fn is_clip_empty(&self) -> bool {
        self.state.clip.is_empty()
    }

    /// Whether `area` overlaps the clip bounds. If not, drawing there has no effect and can be
    /// skipped.
    /// ```
    /// use syrp_geom::Rect;
    /// let mut list = syrp_gfx_api::DisplayList::new();
    /// let g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 100, 100));
    /// assert!(g.clip_region_intersects(Rect::new(90, 90, 50, 50)));
    /// assert!(!g.clip_region_intersects(Rect::new(100, 0, 50, 50)));
    /// ```
    #[doc(alias = "clipRegionIntersects")]
    pub fn clip_region_intersects<T: Coord>(&self, area: Rect<T>) -> bool {
        self.state.clip.intersects(area.cast())
    }

    fn push_frame(&mut self, is_layer: bool) {
        let state = self.state.clone();
        self.frames.push(Frame { state, is_layer });
        self.state.scopes = 0;
    }

    fn pop_frame(&mut self, is_layer: bool, error: GraphicsError) -> Result<(), GraphicsError> {
        if self.frames.last().is_none_or(|f| f.is_layer != is_layer) {
            return Err(error);
        }
        self.unwind_one();
        Ok(())
    }

    /// Closes the scopes of the current state and goes back to the one saved before it, whatever
    /// saved it. False when that was the first state.
    pub(super) fn unwind_one(&mut self) -> bool {
        for _ in 0..std::mem::take(&mut self.state.scopes) {
            self.list.pop();
        }
        let Some(frame) = self.frames.pop() else {
            return false;
        };
        self.state = frame.state;
        true
    }
}

/// Restores a [`Graphics`] state when dropped, with anything saved after it that was not
/// restored. Made by [`Graphics::scoped_save_state`], and used like the context itself.
/// ```
/// use syrp_geom::Rect;
/// let mut list = syrp_gfx_api::DisplayList::new();
/// let mut g = syrp_gfx::Graphics::new(&mut list, Rect::new(0, 0, 9, 9));
/// let mut inner = g.scoped_save_state();
/// inner.save_state(); // never restored
/// inner.reduce_clip_region(Rect::new(0, 0, 1, 1));
/// drop(inner);
/// assert_eq!(g.clip_bounds().width(), 9.0);
/// ```
#[derive(Debug)]
pub struct ScopedSaveState<'g, 'a> {
    graphics: &'g mut Graphics<'a>,
    /// How many states were saved before this one.
    depth: usize,
}

impl<'a> Deref for ScopedSaveState<'_, 'a> {
    type Target = Graphics<'a>;
    fn deref(&self) -> &Graphics<'a> {
        self.graphics
    }
}

impl<'a> DerefMut for ScopedSaveState<'_, 'a> {
    fn deref_mut(&mut self) -> &mut Graphics<'a> {
        self.graphics
    }
}

impl Drop for ScopedSaveState<'_, '_> {
    fn drop(&mut self) {
        while self.graphics.frames.len() > self.depth && self.graphics.unwind_one() {}
    }
}
