// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! What a document may load while it is parsed: embedded images, and for a file those near it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use usvg::roxmltree::Node;
use usvg::{ImageHrefResolver, ImageKind, Options, Resolvers};

use super::guard::levels;
use super::{Losses, SvgLoss, parse_xml};

/// SVG images may be nested in SVG images this deep.
const MAX_NESTED: u32 = 3;
/// Levels that the parser may go down for one of them.
const LEVELS_EACH: u32 = 256;
/// Levels for all that are nested in one document.
pub(super) const NESTED_LEVELS: u32 = MAX_NESTED * LEVELS_EACH;

/// Counts the documents that are being parsed inside each other.
struct Nested<'a>(&'a AtomicU32);

impl<'a> Nested<'a> {
    fn enter(depth: &'a AtomicU32) -> Option<Self> {
        // One thread parses, so nothing changes the count between the two calls.
        if depth.load(Ordering::Relaxed) >= MAX_NESTED {
            return None;
        }
        depth.fetch_add(1, Ordering::Relaxed);
        Some(Self(depth))
    }
}

impl Drop for Nested<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) fn resolver(directory: Option<PathBuf>, losses: Losses) -> ImageHrefResolver<'static> {
    let load = Arc::new({
        let (depth, lost) = (AtomicU32::new(0), losses.clone());
        let load = ImageHrefResolver::default_data_resolver();
        move |mime: &str, data: Arc<Vec<u8>>, options: &Options, resolvers: &Resolvers<'_>| {
            let _nested = Nested::enter(&depth)?;
            if let Ok(text) = std::str::from_utf8(&data) {
                // This is an SVG document or nothing that can be read.
                let document = parse_xml(text).ok()?;
                if levels(&document) > LEVELS_EACH {
                    return None;
                }
                if document.descendants().any(shows_a_file) {
                    // The parser leaves those out here without asking.
                    lost.add(SvgLoss::Image);
                }
            }
            load(mime, data, options, resolvers)
        }
    });
    let kept = move |kind: Option<ImageKind>| {
        let kind = kind.filter(has_size);
        if kind.is_none() {
            losses.add(SvgLoss::Image);
        }
        kind
    };
    ImageHrefResolver {
        resolve_data: Box::new({
            let (load, kept) = (load.clone(), kept.clone());
            move |mime, data, options, resolvers| kept(load(mime, data, options, resolvers))
        }),
        resolve_string: Box::new(move |href, options, resolvers| {
            // Only called for the outermost document.
            let data = directory
                .as_deref()
                .and_then(|directory| read_near(directory, href));
            // With this type the kind is found from the data.
            kept(data.and_then(|data| load("text/plain", Arc::new(data), options, resolvers)))
        }),
    }
}

fn shows_a_file(node: Node<'_, '_>) -> bool {
    let href = node.attributes().find(|a| a.name() == "href");
    node.tag_name().name() == "image" && href.is_some_and(|a| !a.value().starts_with("data:"))
}

/// The parser silently drops images that fail this.
fn has_size(kind: &ImageKind) -> bool {
    match kind {
        ImageKind::JPEG(data)
        | ImageKind::PNG(data)
        | ImageKind::GIF(data)
        | ImageKind::WEBP(data) => imagesize::blob_size(data).is_ok(),
        ImageKind::SVG(_) => true,
    }
}

/// The file `href` if it is in `directory`, which is canonical, or below it.
fn read_near(directory: &Path, href: &str) -> Option<Vec<u8>> {
    let path = std::fs::canonicalize(directory.join(href)).ok()?;
    let near = path.starts_with(directory) && path.is_file();
    near.then(|| std::fs::read(path).ok()).flatten()
}
