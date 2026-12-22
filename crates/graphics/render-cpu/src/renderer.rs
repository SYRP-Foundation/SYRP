// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `CpuRenderer`: owns the backend's reusable state and draws lists into targets.

use std::fmt;

use syrp_geom::AffineTransform;
use syrp_gfx_api::{DisplayList, RenderError, RenderTarget, Renderer};
use vello_cpu::{
    Level, PixmapMut, RasterizerSettings, RenderContext, RenderSettings, Resources, TargetInit,
};

use crate::choices::{Choices, ClipEdges, GradientSpace};
use crate::error::CpuRenderError;
use crate::glyphs::{CACHED_OUTLINES, GlyphCache, GlyphOutlines};
use crate::images::ImageStore;
use crate::lower::Lowering;

/// The longest side the backend can address: it counts pixels in `u16`, in blocks of 128.
pub(crate) const MAX_SIDE: u32 = 65_408;

/// How [`CpuRenderer`] trades repeatability for speed.
/// ```
/// assert_eq!(syrp_render_cpu::RenderMode::default(), syrp_render_cpu::RenderMode::Deterministic);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RenderMode {
    /// One thread and the instruction set every CPU of the architecture has (SSE2 on x86-64,
    /// NEON on arm64), so a list gives the same bytes on all of them. Between architectures a
    /// channel can differ by one unit. The default, and what goldens use.
    #[default]
    Deterministic,
    /// The best instruction set the running CPU has, and worker threads. Pixels can differ
    /// from `Deterministic` by rounding.
    #[non_exhaustive]
    Fast {
        /// Worker threads besides the calling one. 0 stays on the calling thread; more than the
        /// machine can run at once are not started.
        threads: u16,
    },
}

impl RenderMode {
    /// [`Fast`](RenderMode::Fast) with `threads` worker threads.
    /// ```
    /// use syrp_render_cpu::RenderMode;
    /// assert!(matches!(RenderMode::fast(3), RenderMode::Fast { threads: 3, .. }));
    /// ```
    pub const fn fast(threads: u16) -> Self {
        Self::Fast { threads }
    }

    fn settings(self) -> RenderSettings {
        match self {
            Self::Deterministic => RenderSettings {
                level: Level::baseline(),
                num_threads: 0,
            },
            Self::Fast { threads } => {
                let cores = std::thread::available_parallelism().map_or(1, usize::from);
                // The backend numbers its workers with a `u8`.
                let most = u16::try_from(cores).unwrap_or(u16::MAX).min(255);
                RenderSettings {
                    level: Level::new(),
                    num_threads: threads.min(most),
                }
            }
        }
    }
}

/// What a render did, from [`CpuRenderer::render_with_stats`].
/// ```
/// use syrp_gfx_api::{DisplayList, RenderTarget};
/// use syrp_render_cpu::{CpuRenderError, CpuRenderer};
/// let mut target = RenderTarget::with_pixels(1, 1, 1.0)?;
/// let stats = CpuRenderer::new().render_with_stats(&DisplayList::new(), &mut target)?;
/// assert_eq!((stats.ops(), stats.skipped_ops()), (0, 0));
/// # Ok::<(), CpuRenderError>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    ops: usize,
    skipped_ops: usize,
}

impl RenderStats {
    /// How many ops the list held.
    /// ```
    /// assert_eq!(syrp_render_cpu::RenderStats::default().ops(), 0);
    /// ```
    pub fn ops(self) -> usize {
        self.ops
    }

    /// A warning when it is not 0: how many of the ops are newer than this renderer, which left
    /// them out.
    /// ```
    /// assert_eq!(syrp_render_cpu::RenderStats::default().skipped_ops(), 0);
    /// ```
    pub fn skipped_ops(self) -> usize {
        self.skipped_ops
    }
}

/// Draws a [`DisplayList`] into the pixels of a [`RenderTarget`] on the CPU.
///
/// - The target needs a pixel buffer ([`RenderTarget::with_pixels`]); see the
///   [crate documentation](crate) for its layout. The target's scale is the outermost transform.
/// - A render draws **over** what the target already holds (source-over), so clear it first for a
///   fresh frame. Blend modes see only what the same list has drawn, not the earlier contents.
/// - Nothing is drawn when a render fails.
/// - Reuse one renderer for many frames: it keeps its buffers and worker threads.
/// ```
/// use syrp_gfx_api::{Colour, DisplayList, RenderError, RenderTarget, Renderer};
/// use syrp_render_cpu::CpuRenderer;
/// let mut list = DisplayList::new();
/// list.fill_rect(syrp_geom::Rect::new(0, 0, 2, 2), Colour::WHITE);
/// let mut target = RenderTarget::from_logical(4.0, 4.0, 2.0, true)?;
/// CpuRenderer::new().render(&list, &mut target)?;
/// let row = target.pixels().unwrap().chunks_exact(4).take(8);
/// assert_eq!(row.filter(|pixel| *pixel == [255; 4]).count(), 4); // 2 units at scale 2
/// # Ok::<(), RenderError>(())
/// ```
#[doc(alias = "LowLevelGraphicsSoftwareRenderer")]
#[doc(alias = "LowLevelGraphicsContext")]
pub struct CpuRenderer {
    mode: RenderMode,
    /// Kept between renders for its buffers and threads.
    ctx: Option<RenderContext>,
    resources: Resources,
    choices: Choices,
    images: ImageStore,
    glyphs: GlyphCache,
}

impl fmt::Debug for CpuRenderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CpuRenderer")
            .field("mode", &self.mode)
            .field("choices", &self.choices)
            .field("images", &self.images)
            .finish_non_exhaustive()
    }
}

impl Default for CpuRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuRenderer {
    /// A renderer in [`RenderMode::Deterministic`].
    /// ```
    /// use syrp_render_cpu::{CpuRenderer, RenderMode};
    /// assert_eq!(CpuRenderer::new().mode(), RenderMode::Deterministic);
    /// ```
    pub fn new() -> Self {
        Self::with_mode(RenderMode::Deterministic)
    }

    /// A renderer in `mode`. Worker threads start with the first render.
    /// ```
    /// use syrp_render_cpu::{CpuRenderer, RenderMode};
    /// let _fast = CpuRenderer::with_mode(RenderMode::fast(2));
    /// ```
    pub fn with_mode(mode: RenderMode) -> Self {
        Self {
            mode,
            ctx: None,
            resources: Resources::new(),
            choices: Choices::default(),
            images: ImageStore::new(),
            glyphs: GlyphCache::new(None, CACHED_OUTLINES),
        }
    }

    /// How gradients mix stops of different opacity.
    /// ```
    /// use syrp_render_cpu::{CpuRenderer, GradientSpace};
    /// assert_eq!(CpuRenderer::new().gradient_space(), GradientSpace::default());
    /// ```
    pub fn gradient_space(&self) -> GradientSpace {
        self.choices.gradient_space
    }

    /// Sets how gradients mix stops of different opacity, from the next render on.
    /// ```
    /// use syrp_render_cpu::{CpuRenderer, GradientSpace};
    /// let mut renderer = CpuRenderer::new();
    /// renderer.set_gradient_space(GradientSpace::Straight);
    /// assert_eq!(renderer.gradient_space(), GradientSpace::Straight);
    /// ```
    pub fn set_gradient_space(&mut self, space: GradientSpace) {
        self.choices.gradient_space = space;
    }

    /// What rectangular clips do with partly covered pixels.
    /// ```
    /// use syrp_render_cpu::{ClipEdges, CpuRenderer};
    /// assert_eq!(CpuRenderer::new().clip_edges(), ClipEdges::default());
    /// ```
    pub fn clip_edges(&self) -> ClipEdges {
        self.choices.clip_edges
    }

    /// Sets what rectangular clips do with partly covered pixels, from the next render on.
    /// ```
    /// use syrp_render_cpu::{ClipEdges, CpuRenderer};
    /// let mut renderer = CpuRenderer::new();
    /// renderer.set_clip_edges(ClipEdges::WholePixels);
    /// assert_eq!(renderer.clip_edges(), ClipEdges::WholePixels);
    /// ```
    pub fn set_clip_edges(&mut self, edges: ClipEdges) {
        self.choices.clip_edges = edges;
    }

    /// The images this renderer resolves handles with.
    /// ```
    /// use syrp_gfx_api::ImageHandle;
    /// let renderer = syrp_render_cpu::CpuRenderer::new();
    /// assert!(!renderer.images().contains(ImageHandle::from_raw(1)));
    /// ```
    pub fn images(&self) -> &ImageStore {
        &self.images
    }

    /// The images, to add and remove some.
    /// ```
    /// use syrp_geom::{Rect, RectanglePlacement};
    /// use syrp_gfx_api::{DisplayList, ImageHandle, RenderTarget, ResamplingQuality};
    /// use syrp_render_cpu::{CpuRenderError, CpuRenderer};
    /// let image = ImageHandle::from_raw(1);
    /// let mut renderer = CpuRenderer::new();
    /// renderer.images_mut().insert(image, 1, 1, &[9, 8, 7, 255])?;
    /// let mut list = DisplayList::new();
    /// let (fit, quality) = (RectanglePlacement::STRETCH_TO_FIT, ResamplingQuality::Low);
    /// list.draw_image(image, Rect::new(0, 0, 2, 1), fit, quality);
    /// let mut target = RenderTarget::with_pixels(2, 1, 1.0)?;
    /// renderer.render_with_stats(&list, &mut target)?;
    /// assert_eq!(target.pixels().unwrap(), &[9, 8, 7, 255, 9, 8, 7, 255]);
    /// # Ok::<(), CpuRenderError>(())
    /// ```
    pub fn images_mut(&mut self) -> &mut ImageStore {
        &mut self.images
    }

    /// Sets where glyph outlines come from, and forgets the ones kept from an earlier source.
    /// A new renderer has no source, so it knows no font.
    /// ```
    /// use syrp_gfx_api::{Colour, DisplayList, FontHandle, Glyph, Path, RenderTarget};
    /// use syrp_render_cpu::{CpuRenderError, CpuRenderer, GlyphOutlines};
    /// struct Blank;
    /// impl GlyphOutlines for Blank {
    ///     fn outline(&mut self, _: FontHandle, _: u32, _: f32) -> Option<Path> {
    ///         Some(Path::new())
    ///     }
    /// }
    /// let mut renderer = CpuRenderer::new();
    /// renderer.set_glyph_outlines(Blank);
    /// let mut list = DisplayList::new();
    /// let space = Glyph::new(0, Default::default());
    /// list.draw_glyphs(FontHandle::from_raw(1), 12.0, &[space], Colour::BLACK);
    /// renderer.render_with_stats(&list, &mut RenderTarget::with_pixels(9, 9, 1.0)?)?;
    /// # Ok::<(), CpuRenderError>(())
    /// ```
    pub fn set_glyph_outlines(&mut self, source: impl GlyphOutlines + 'static) {
        self.glyphs = GlyphCache::new(Some(Box::new(source)), CACHED_OUTLINES);
    }

    /// The mode this renderer was made with.
    /// ```
    /// use syrp_render_cpu::{CpuRenderer, RenderMode};
    /// assert_eq!(CpuRenderer::with_mode(RenderMode::fast(0)).mode(), RenderMode::fast(0));
    /// ```
    pub fn mode(&self) -> RenderMode {
        self.mode
    }

    /// [`Renderer::render`], also returning what the render did.
    ///
    /// # Errors
    /// [`CpuRenderError::Render`] when the target has no pixel buffer or a handle does not
    /// resolve; [`CpuRenderError::TargetTooLarge`] when a side is over 65,408 pixels.
    /// ```
    /// use syrp_gfx_api::{Colour, DisplayList, RenderTarget};
    /// use syrp_render_cpu::{CpuRenderError, CpuRenderer};
    /// let mut list = DisplayList::new();
    /// list.fill_rect(syrp_geom::Rect::new(0, 0, 1, 1), Colour::BLACK);
    /// let mut target = RenderTarget::with_pixels(1, 1, 1.0)?;
    /// let stats = CpuRenderer::new().render_with_stats(&list, &mut target)?;
    /// assert_eq!(stats.ops(), 1);
    /// # Ok::<(), CpuRenderError>(())
    /// ```
    pub fn render_with_stats(
        &mut self,
        list: &DisplayList,
        target: &mut RenderTarget,
    ) -> Result<RenderStats, CpuRenderError> {
        let (width, height, scale) = (target.width(), target.height(), target.scale());
        let pixels = target.pixels_mut().ok_or(RenderError::InvalidTarget)?;
        let side = |n: u32| {
            u16::try_from(n)
                .ok()
                .filter(|_| n <= MAX_SIDE)
                .ok_or(CpuRenderError::TargetTooLarge { width, height })
        };
        let (w, h) = (side(width)?, side(height)?);

        // Taken out, so that a failed render drops the half-recorded context.
        let mut ctx = match self.ctx.take() {
            Some(mut ctx) => {
                ctx.reset_and_resize(w, h);
                ctx
            }
            None => RenderContext::new_with(w, h, self.mode.settings()),
        };
        let root = AffineTransform::scale(scale, scale);
        let (ops, skipped_ops) =
            Lowering::new(&mut ctx, root, self.choices, &self.images, &mut self.glyphs)
                .play(list.ops())?;
        ctx.flush();
        let out = PixmapMut::new(w, h, pixels).ok_or(RenderError::InvalidTarget)?;
        let settings = RasterizerSettings {
            target_init: TargetInit::SrcOver,
            ..RasterizerSettings::default()
        };
        ctx.render_with(out, &mut self.resources, settings);
        self.ctx = Some(ctx);
        Ok(RenderStats { ops, skipped_ops })
    }
}

impl Renderer for CpuRenderer {
    fn render(&mut self, list: &DisplayList, target: &mut RenderTarget) -> Result<(), RenderError> {
        self.render_with_stats(list, target)?;
        Ok(())
    }
}
