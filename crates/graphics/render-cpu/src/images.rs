// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `ImageStore`: the pixels behind the image handles in a display list.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use syrp_gfx_api::ImageHandle;
use vello_cpu::Pixmap;

use crate::error::CpuRenderError;

/// The images a [`CpuRenderer`](crate::CpuRenderer) can draw, by handle.
///
/// Pixels are premultiplied RGBA8 in rows of `width * 4` bytes, top row first: the layout of a
/// [`RenderTarget`](syrp_gfx_api::RenderTarget), so a rendered target can be inserted as it is.
/// The store copies them, and the same handle can be given new pixels at any time between
/// renders.
/// ```
/// use syrp_gfx_api::ImageHandle;
/// use syrp_render_cpu::{CpuRenderError, ImageStore};
/// let mut images = ImageStore::new();
/// let logo = ImageHandle::from_raw(1);
/// images.insert(logo, 1, 1, &[255, 0, 0, 255])?;
/// assert!(images.contains(logo));
/// # Ok::<(), CpuRenderError>(())
/// ```
#[doc(alias = "Image")]
#[derive(Clone, Default)]
pub struct ImageStore {
    images: HashMap<ImageHandle, Arc<Pixmap>>,
}

impl fmt::Debug for ImageStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sizes = self
            .images
            .iter()
            .map(|(h, p)| (h, (p.width(), p.height())));
        f.debug_map().entries(sizes).finish()
    }
}

impl ImageStore {
    /// An empty store.
    /// ```
    /// let images = syrp_render_cpu::ImageStore::new();
    /// assert!(!images.contains(syrp_gfx_api::ImageHandle::from_raw(1)));
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Copies an image in, replacing the one `handle` had. On error the store is unchanged.
    /// An image without pixels is allowed and draws nothing.
    ///
    /// # Errors
    /// - [`CpuRenderError::ImageTooLarge`] when a side is over 65,535 pixels;
    /// - [`CpuRenderError::ImageSizeMismatch`] unless `pixels` holds `width * height * 4` bytes;
    /// - [`CpuRenderError::NotPremultiplied`] when a pixel has a colour channel above its alpha.
    /// ```
    /// use syrp_gfx_api::ImageHandle;
    /// use syrp_render_cpu::{CpuRenderError, ImageStore};
    /// let straight_alpha = [255, 0, 0, 128];
    /// let result = ImageStore::new().insert(ImageHandle::from_raw(1), 1, 1, &straight_alpha);
    /// assert!(matches!(result, Err(CpuRenderError::NotPremultiplied { index: 0, .. })));
    /// ```
    pub fn insert(
        &mut self,
        handle: ImageHandle,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<(), CpuRenderError> {
        let (Ok(w), Ok(h)) = (u16::try_from(width), u16::try_from(height)) else {
            return Err(CpuRenderError::ImageTooLarge { width, height });
        };
        let expected = u64::from(width) * u64::from(height) * 4;
        if pixels.len() as u64 != expected {
            return Err(CpuRenderError::ImageSizeMismatch {
                expected,
                actual: pixels.len() as u64,
            });
        }
        let straight = |p: &[u8]| p[..3].iter().any(|&c| c > p[3]);
        if let Some(index) = pixels.chunks_exact(4).position(straight) {
            return Err(CpuRenderError::NotPremultiplied { index });
        }
        let mut pixmap = Pixmap::new(w, h);
        pixmap.data_as_u8_slice_mut().copy_from_slice(pixels);
        pixmap.recompute_may_have_transparency();
        self.images.insert(handle, Arc::new(pixmap));
        Ok(())
    }

    /// Forgets an image. Returns whether there was one.
    /// ```
    /// use syrp_gfx_api::ImageHandle;
    /// assert!(!syrp_render_cpu::ImageStore::new().remove(ImageHandle::from_raw(1)));
    /// ```
    pub fn remove(&mut self, handle: ImageHandle) -> bool {
        self.images.remove(&handle).is_some()
    }

    /// Whether `handle` has an image.
    /// ```
    /// use syrp_gfx_api::ImageHandle;
    /// assert!(!syrp_render_cpu::ImageStore::new().contains(ImageHandle::from_raw(1)));
    /// ```
    pub fn contains(&self, handle: ImageHandle) -> bool {
        self.images.contains_key(&handle)
    }

    pub(crate) fn get(&self, handle: ImageHandle) -> Option<&Arc<Pixmap>> {
        self.images.get(&handle)
    }
}
