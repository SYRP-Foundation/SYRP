// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Where glyph outlines come from, and the cache in front of it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use syrp_gfx_api::{FontHandle, Path};

/// How many outlines the renderer keeps: several scripts' worth of text at a few sizes.
pub(crate) const CACHED_OUTLINES: usize = 4096;

/// Gives a [`CpuRenderer`](crate::CpuRenderer) the outlines behind the font handles and glyph
/// ids in a display list.
///
/// Outlines are drawn as they are, without hinting. The renderer keeps the ones it used last, so
/// the same question has to get the same answer until
/// [`set_glyph_outlines`](crate::CpuRenderer::set_glyph_outlines) is called again.
/// ```
/// use syrp_gfx_api::{FontHandle, Path};
/// use syrp_render_cpu::GlyphOutlines;
/// /// One font, in which every glyph is a box standing on the baseline.
/// struct Boxes(FontHandle);
/// impl GlyphOutlines for Boxes {
///     fn outline(&mut self, font: FontHandle, _glyph_id: u32, size: f32) -> Option<Path> {
///         (font == self.0).then(|| {
///             let mut p = Path::new();
///             p.move_to(0.0, 0.0);
///             p.line_to(0.5 * size, 0.0);
///             p.line_to(0.5 * size, -0.7 * size);
///             p.line_to(0.0, -0.7 * size);
///             p.close();
///             p
///         })
///     }
/// }
/// assert!(Boxes(FontHandle::from_raw(1)).outline(FontHandle::from_raw(2), 0, 10.0).is_none());
/// ```
#[doc(alias = "getOutlineForGlyph")]
pub trait GlyphOutlines: Send {
    /// The outline of a glyph at an em height of `size` user units, relative to its baseline
    /// origin, with y pointing down (so most of a letter has negative y).
    ///
    /// `None` means that the font is unknown and fails the render. A glyph without an outline,
    /// such as a space, is an empty path.
    /// ```
    /// # use syrp_gfx_api::{FontHandle, Path};
    /// # use syrp_render_cpu::GlyphOutlines;
    /// struct Blank;
    /// impl GlyphOutlines for Blank {
    ///     fn outline(&mut self, _: FontHandle, _: u32, _: f32) -> Option<Path> {
    ///         Some(Path::new())
    ///     }
    /// }
    /// assert!(Blank.outline(FontHandle::from_raw(1), 3, 12.0).unwrap().is_empty());
    /// ```
    fn outline(&mut self, font: FontHandle, glyph_id: u32, size: f32) -> Option<Path>;
}

/// Font, glyph and the bits of the size.
type Key = (FontHandle, u32, u32);

/// A [`GlyphOutlines`] behind a cache that forgets the least recently used outline first.
pub(crate) struct GlyphCache {
    source: Option<Box<dyn GlyphOutlines>>,
    capacity: usize,
    outlines: HashMap<Key, (u64, Arc<Path>)>,
    /// The keys by when they were last used.
    order: BTreeMap<u64, Key>,
    clock: u64,
}

impl GlyphCache {
    pub(crate) fn new(source: Option<Box<dyn GlyphOutlines>>, capacity: usize) -> Self {
        Self {
            source,
            capacity,
            outlines: HashMap::new(),
            order: BTreeMap::new(),
            clock: 0,
        }
    }

    /// The outline, or `None` if the source does not know the font.
    pub(crate) fn get(&mut self, font: FontHandle, id: u32, size: f32) -> Option<Arc<Path>> {
        let key = (font, id, size.to_bits());
        self.clock += 1;
        if let Some((used, outline)) = self.outlines.get_mut(&key) {
            self.order.remove(used);
            *used = self.clock;
            self.order.insert(self.clock, key);
            return Some(Arc::clone(outline));
        }
        let outline = Arc::new(self.source.as_mut()?.outline(font, id, size)?);
        if self.outlines.len() >= self.capacity
            && let Some((_, oldest)) = self.order.pop_first()
        {
            self.outlines.remove(&oldest);
        }
        self.order.insert(self.clock, key);
        self.outlines
            .insert(key, (self.clock, Arc::clone(&outline)));
        Some(outline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Knows font 1 only, and logs what it is asked.
    struct Log(Arc<Mutex<Vec<u32>>>);

    impl GlyphOutlines for Log {
        fn outline(&mut self, font: FontHandle, id: u32, _: f32) -> Option<Path> {
            self.0.lock().unwrap().push(id);
            (font.raw() == 1).then(Path::new)
        }
    }

    #[test]
    fn b4_the_cache_is_bounded_and_forgets_the_least_recently_used() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let mut cache = GlyphCache::new(Some(Box::new(Log(Arc::clone(&asked)))), 3);
        let font = FontHandle::from_raw(1);
        for id in [1, 2, 3, 1, 4, 1, 3, 2, 4] {
            assert!(cache.get(font, id, 10.0).is_some());
            assert!(cache.outlines.len() <= 3 && cache.order.len() == cache.outlines.len());
        }
        // 4 pushed out 2, then 2 pushed out 4, then 4 pushed out 1.
        assert_eq!(*asked.lock().unwrap(), [1, 2, 3, 4, 2, 4]);
        assert!(cache.get(font, 4, 10.5).is_some());
        assert_eq!(
            asked.lock().unwrap().len(),
            7,
            "another size is another outline"
        );
    }

    #[test]
    fn b4_unknown_fonts_are_not_cached() {
        let mut cache = GlyphCache::new(None, 3);
        assert!(cache.get(FontHandle::from_raw(1), 1, 10.0).is_none());
        cache = GlyphCache::new(Some(Box::new(Log(Arc::default()))), 3);
        assert!(cache.get(FontHandle::from_raw(2), 1, 10.0).is_none());
        assert!(cache.outlines.is_empty() && cache.order.is_empty());
    }
}
