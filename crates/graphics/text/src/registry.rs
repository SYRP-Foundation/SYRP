// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`FontRegistry`]: from a drawing list's font handles back to typefaces.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use syrp_gfx_api::FontHandle;

use crate::{FontMatch, FontVariation, Typeface};

/// Gives out the [`FontHandle`]s that a display list draws with, and lets renderers turn them
/// back into typefaces.
///
/// A registry is a shared handle, so the code that records and the renderer can each hold a
/// clone. Handles count up from 1 in the order fonts are registered, so the same drawing code
/// gives the same handles in every run. A handle means nothing to another registry.
///
/// Registered typefaces stay loaded until the last clone of the registry is dropped.
///
/// ```no_run
/// use syrp_text::{Font, FontOptions, FontRegistry};
/// let registry = FontRegistry::new();
/// let handle = Font::new(FontOptions::new()).handle(&registry);
/// // In the renderer:
/// if let Some(font) = registry.resolve(handle) {
///     let face = font.typeface();
/// }
/// ```
#[derive(Clone, Debug, Default)]
pub struct FontRegistry(Arc<RwLock<Fonts>>);

#[derive(Debug, Default)]
struct Fonts {
    /// The font of handle `n` is at `n - 1`.
    fonts: Vec<FontMatch>,
    handles: HashMap<FontMatch, FontHandle>,
}

impl FontRegistry {
    /// The handle of a font that has no typeface. It never resolves.
    /// ```
    /// use syrp_text::FontRegistry;
    /// assert!(FontRegistry::new().resolve(FontRegistry::NO_FONT).is_none());
    /// ```
    pub const NO_FONT: FontHandle = FontHandle::from_raw(0);

    /// An empty registry.
    /// ```
    /// let _ = syrp_text::FontRegistry::new();
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// The handle for a typeface with these variations, the same one each time.
    ///
    /// Settings that make no difference to the typeface make none here: settings for axes it
    /// does not have, and settings equal to an axis's default.
    /// ```
    /// use syrp_text::FontRegistry;
    /// # fn f(registry: &FontRegistry, face: &syrp_text::Typeface) {
    /// assert_eq!(registry.register(face, &[]), registry.register(face, &[]));
    /// # }
    /// ```
    pub fn register(&self, typeface: &Typeface, variations: &[FontVariation]) -> FontHandle {
        let font = FontMatch::new(typeface.clone(), typeface.supported(variations));
        let known = self
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .handles
            .get(&font)
            .copied();
        if let Some(handle) = known {
            return handle;
        }
        let mut guard = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let Fonts { fonts, handles } = &mut *guard;
        // Another thread may have registered it since the read.
        *handles.entry(font).or_insert_with_key(|font| {
            fonts.push(font.clone());
            FontHandle::from_raw(fonts.len() as u64)
        })
    }

    /// The typeface and variations of a handle, or `None` when this registry did not give the
    /// handle out. Sizes come from the display list.
    /// ```
    /// use syrp_gfx_api::FontHandle;
    /// use syrp_text::FontRegistry;
    /// assert!(FontRegistry::new().resolve(FontHandle::from_raw(1)).is_none());
    /// ```
    pub fn resolve(&self, handle: FontHandle) -> Option<FontMatch> {
        let index = usize::try_from(handle.raw().checked_sub(1)?).ok()?;
        let fonts = self.0.read().unwrap_or_else(PoisonError::into_inner);
        fonts.fonts.get(index).cloned()
    }
}
