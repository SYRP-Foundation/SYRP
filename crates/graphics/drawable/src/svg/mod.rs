// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! SVG import: parsing with `usvg`, then mapping its simplified tree onto drawables.

mod convert;
mod guard;
mod paint;

use std::sync::{Arc, Mutex, PoisonError};

use usvg::roxmltree::{Document, Node, ParsingOptions};

use crate::{Drawable, DrawableError};
use convert::Converter;

/// Elements may be nested this deep, counting `use` as two levels.
const MAX_DEPTH: u32 = 256;

/// A part of an SVG document that a drawable cannot show, or can only show in a simpler form.
/// ```
/// use syrp_drawable::{SvgLoss, SvgOptions};
/// let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
///   <filter id="f"><feGaussianBlur stdDeviation="2"/></filter>
///   <rect width="8" height="8" filter="url(#f)"/></svg>"#;
/// let import = SvgOptions::new().import(svg.as_bytes())?;
/// assert_eq!(import.losses(), [SvgLoss::Filter]);
/// # Ok::<(), syrp_drawable::DrawableError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum SvgLoss {
    /// A filter was left out; its element is drawn without it.
    Filter,
    /// A mask was left out; its element is drawn unmasked.
    Mask,
    /// A blend mode other than normal was left out.
    BlendMode,
    /// A pattern fill or stroke was left out.
    Pattern,
    /// A radial gradient with a focal point away from its centre is drawn without one.
    FocalPoint,
    /// A gradient that repeats or reflects too often to be written out ends in its last colour.
    GradientSpread,
    /// A gradient that asks for linear RGB is mixed in sRGB.
    GradientColourSpace,
    /// A clip path inside a clip path's shapes was left out.
    NestedClip,
    /// Text was left out.
    Text,
    /// An image was left out.
    Image,
}

/// What came out of [`SvgOptions::import`].
/// ```
/// use syrp_drawable::SvgOptions;
/// let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"/>"#;
/// let import = SvgOptions::new().import(svg)?;
/// assert!(import.losses().is_empty());
/// # Ok::<(), syrp_drawable::DrawableError>(())
/// ```
#[derive(Clone, Debug)]
pub struct SvgImport {
    drawable: Drawable,
    losses: Vec<SvgLoss>,
}

impl SvgImport {
    /// The picture: always a composite.
    /// ```
    /// # let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"/>"#;
    /// # let import = syrp_drawable::SvgOptions::new().import(svg)?;
    /// assert!(import.drawable().as_composite().is_some());
    /// # Ok::<(), syrp_drawable::DrawableError>(())
    /// ```
    pub fn drawable(&self) -> &Drawable {
        &self.drawable
    }

    /// The picture, to keep.
    /// ```
    /// # let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"/>"#;
    /// # let import = syrp_drawable::SvgOptions::new().import(svg)?;
    /// let logo = import.into_drawable().with_name("logo");
    /// # Ok::<(), syrp_drawable::DrawableError>(())
    /// ```
    pub fn into_drawable(self) -> Drawable {
        self.drawable
    }

    /// What the picture does not show as the document asks, each kind once and in a fixed order.
    /// ```
    /// # let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"/>"#;
    /// # let import = syrp_drawable::SvgOptions::new().import(svg)?;
    /// for loss in import.losses() {
    ///     println!("the icon loses something: {loss:?}");
    /// }
    /// # Ok::<(), syrp_drawable::DrawableError>(())
    /// ```
    pub fn losses(&self) -> &[SvgLoss] {
        &self.losses
    }
}

/// How to import an SVG document. [`Drawable::from_svg`] uses the defaults.
/// ```
/// use syrp_drawable::SvgOptions;
/// let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"/>"#;
/// assert!(SvgOptions::new().import(svg)?.losses().is_empty());
/// # Ok::<(), syrp_drawable::DrawableError>(())
/// ```
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct SvgOptions {}

impl SvgOptions {
    /// The defaults.
    /// ```
    /// let options = syrp_drawable::SvgOptions::new();
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads an SVG document and says what was lost.
    ///
    /// # Errors
    /// - [`DrawableError::InvalidSvg`] if this is not an SVG document that can be read;
    /// - [`DrawableError::SvgTooComplex`] if it is over the limits on nesting and size.
    /// ```
    /// use syrp_drawable::SvgOptions;
    /// assert!(SvgOptions::new().import(b"<svg").is_err());
    /// ```
    pub fn import(&self, svg: &[u8]) -> Result<SvgImport, DrawableError> {
        if svg.starts_with(&[0x1f, 0x8b]) {
            return Err(invalid("it is compressed (SVGZ); unpack it first"));
        }
        let text = std::str::from_utf8(svg).map_err(|_| invalid("it is not UTF-8"))?;
        let document = parse_xml(text)?;
        guard::with_stack(&document, || convert(&document))
    }
}

fn convert(document: &Document<'_>) -> Result<SvgImport, DrawableError> {
    let losses = Losses::default();
    let options = usvg::Options {
        max_depth: MAX_DEPTH,
        ..usvg::Options::default()
    };
    // The parser asks here for every image, embedded or not.
    let (embedded, linked) = (losses.clone(), losses.clone());
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(move |_, _, _, _| {
                embedded.add(SvgLoss::Image);
                None
            }),
            resolve_string: Box::new(move |_, _, _| {
                linked.add(SvgLoss::Image);
                None
            }),
        },
    };
    let text = |node: Node<'_, '_>| node.tag_name().name() == "text";
    if document.descendants().any(text) {
        losses.add(SvgLoss::Text);
    }
    let tree = usvg::Tree::from_xmltree(document, &options, &resolvers).map_err(|e| match e {
        usvg::Error::ElementsLimitReached
        | usvg::Error::ParsingFailed(usvg::roxmltree::Error::NodesLimitReached) => {
            DrawableError::SvgTooComplex {
                limit: "a million elements, or 256 levels of them",
            }
        }
        other => invalid(other),
    })?;
    let drawable = Converter::new(losses.clone()).document(&tree)?;
    Ok(SvgImport {
        drawable,
        losses: losses.sorted(),
    })
}

fn parse_xml(text: &str) -> Result<Document<'_>, DrawableError> {
    let options = ParsingOptions {
        // For entities, which some drawing programs write. The parser limits what they add.
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(text, options).map_err(invalid)
}

fn invalid(reason: impl ToString) -> DrawableError {
    DrawableError::InvalidSvg {
        reason: reason.to_string(),
    }
}

/// The losses so far, shared with the callbacks that the parser calls.
#[derive(Clone, Debug, Default)]
struct Losses(Arc<Mutex<Vec<SvgLoss>>>);

impl Losses {
    fn add(&self, loss: SvgLoss) {
        let mut losses = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(at) = losses.binary_search(&loss) {
            losses.insert(at, loss);
        }
    }

    fn sorted(&self) -> Vec<SvgLoss> {
        let losses = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        losses.clone()
    }
}

impl Drawable {
    /// Reads an SVG document into a composite of shapes and images. Its
    /// [content area](crate::DrawableComposite::content_area) is the size of the document, and
    /// each drawable is named after the `id` of its element.
    ///
    /// Not everything in SVG can be shown. [`SvgOptions::import`] says what was lost.
    ///
    /// # Errors
    /// As for [`SvgOptions::import`].
    /// ```
    /// use syrp_drawable::Drawable;
    /// use syrp_geom::Rect;
    /// let icon = Drawable::from_svg(br#"
    ///     <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24">
    ///       <path id="play" d="M8 5v14l11-7z"/>
    ///     </svg>"#)?;
    /// let play = icon.find_by_name("play").unwrap();
    /// assert_eq!(play.bounds(), Some(Rect::new(8.0, 5.0, 11.0, 14.0)));
    /// # Ok::<(), syrp_drawable::DrawableError>(())
    /// ```
    #[doc(alias = "createFromSVG")]
    #[doc(alias = "createFromSVGString")]
    pub fn from_svg(svg: &[u8]) -> Result<Self, DrawableError> {
        Ok(SvgOptions::new().import(svg)?.into_drawable())
    }
}
