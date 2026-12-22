// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The settings behind which the open parity questions sit.

/// How a gradient mixes stops of different opacity.
///
/// It makes no difference while all stops are equally opaque.
/// ```
/// use syrp_render_cpu::{CpuRenderer, GradientSpace};
/// assert_eq!(CpuRenderer::new().gradient_space(), GradientSpace::Premultiplied);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GradientSpace {
    /// Mixes colours that are already multiplied by their alpha: a stop counts by its opacity, so
    /// the colour of a fully transparent stop never shows. The default.
    #[default]
    Premultiplied,
    /// Mixes colour and alpha separately: the colour of a transparent stop shows on the way.
    Straight,
}

/// What a rectangular clip does with pixels that it covers in part.
///
/// Other shapes, and rectangles under a rotation or shear, always have smooth edges.
/// ```
/// use syrp_render_cpu::{ClipEdges, CpuRenderer};
/// assert_eq!(CpuRenderer::new().clip_edges(), ClipEdges::Smooth);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ClipEdges {
    /// Lets drawing through in proportion to the covered part. The default.
    #[default]
    Smooth,
    /// Moves each edge to the nearest pixel boundary, halves away from zero, so that no pixel is
    /// covered in part. A clip narrower than a pixel can close up entirely.
    WholePixels,
}

/// The choices of one renderer.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Choices {
    pub(crate) gradient_space: GradientSpace,
    pub(crate) clip_edges: ClipEdges,
}
