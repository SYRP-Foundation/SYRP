// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The two settings whose defaults follow what JUCE 9.0.4 was observed to do.

/// How a gradient mixes stops of different opacity.
///
/// It makes no difference while all stops are equally opaque.
/// ```
/// use syrp_render_cpu::{CpuRenderer, GradientSpace};
/// assert_eq!(CpuRenderer::new().gradient_space(), GradientSpace::Straight);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GradientSpace {
    /// Mixes colours that are already multiplied by their alpha: a stop counts by its opacity, so
    /// the colour of a fully transparent stop never shows.
    Premultiplied,
    /// Mixes colour and alpha separately: the colour of a transparent stop shows on the way. The
    /// default, as JUCE does.
    #[default]
    Straight,
}

/// What a rectangular clip does with pixels that it covers in part.
///
/// Other shapes, and rectangles under any rotation (a quarter turn too) or shear, always have
/// smooth edges.
/// ```
/// use syrp_render_cpu::{ClipEdges, CpuRenderer};
/// assert_eq!(CpuRenderer::new().clip_edges(), ClipEdges::WholePixels);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ClipEdges {
    /// Lets drawing through in proportion to the covered part.
    Smooth,
    /// Lets drawing through in full wherever the clip touches a pixel, so a clip narrower than a
    /// pixel still shows one. An overlap below a thousandth of a pixel does not count, so rounding
    /// errors add no row. An empty clip hides everything. The default, as JUCE does.
    #[default]
    WholePixels,
}

/// The choices of one renderer.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Choices {
    pub(crate) gradient_space: GradientSpace,
    pub(crate) clip_edges: ClipEdges,
}
