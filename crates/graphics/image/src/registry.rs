// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ImageRegistry`]: handles that renderers resolve to read-only pixels.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use syrp_gfx_api::ImageHandle;

use crate::image::PixelData;
use crate::{Image, PixelFormat};

/// Read-only pixels a renderer got from [`ImageRegistry::resolve`]. It keeps the pixel data
/// alive while it exists, and never changes: writing to the source image makes a private copy.
///
/// ```
/// use syrp_image::{Image, ImageRegistry, PixelFormat};
/// let reg = ImageRegistry::new();
/// let img = Image::new(PixelFormat::Argb, 2, 3, true).unwrap();
/// let view = reg.resolve(reg.handle_for(&img).unwrap()).unwrap();
/// assert_eq!((view.width(), view.height(), view.line_stride()), (2, 3, 8));
/// assert_eq!(view.bytes().len(), 24);
/// ```
#[derive(Clone, Debug)]
pub struct ImagePixels {
    data: Arc<PixelData>,
}

impl ImagePixels {
    /// Width in pixels.
    ///
    /// ```
    /// # use syrp_image::*;
    /// # let reg = ImageRegistry::new();
    /// # let img = Image::new(PixelFormat::Rgb, 5, 1, true).unwrap();
    /// assert_eq!(reg.resolve(reg.handle_for(&img).unwrap()).unwrap().width(), 5);
    /// ```
    pub fn width(&self) -> u32 {
        self.data.width
    }
    /// Height in pixels.
    ///
    /// ```
    /// # use syrp_image::*;
    /// # let reg = ImageRegistry::new();
    /// # let img = Image::new(PixelFormat::Rgb, 5, 2, true).unwrap();
    /// assert_eq!(reg.resolve(reg.handle_for(&img).unwrap()).unwrap().height(), 2);
    /// ```
    pub fn height(&self) -> u32 {
        self.data.height
    }
    /// The pixel format.
    ///
    /// ```
    /// # use syrp_image::*;
    /// # let reg = ImageRegistry::new();
    /// # let img = Image::new(PixelFormat::Rgb, 1, 1, true).unwrap();
    /// assert_eq!(reg.resolve(reg.handle_for(&img).unwrap()).unwrap().format(), PixelFormat::Rgb);
    /// ```
    pub fn format(&self) -> PixelFormat {
        self.data.format
    }
    /// Bytes between lines (lines are packed, top row first).
    ///
    /// ```
    /// # use syrp_image::*;
    /// # let reg = ImageRegistry::new();
    /// # let img = Image::new(PixelFormat::Rgb, 5, 2, true).unwrap();
    /// assert_eq!(reg.resolve(reg.handle_for(&img).unwrap()).unwrap().line_stride(), 15);
    /// ```
    pub fn line_stride(&self) -> usize {
        self.data.stride()
    }
    /// All pixel bytes, `line_stride() * height()` of them.
    ///
    /// ```
    /// # use syrp_image::*;
    /// # let reg = ImageRegistry::new();
    /// # let img = Image::new(PixelFormat::Argb, 1, 1, true).unwrap();
    /// assert_eq!(reg.resolve(reg.handle_for(&img).unwrap()).unwrap().bytes(), &[0, 0, 0, 0]);
    /// ```
    pub fn bytes(&self) -> &[u8] {
        &self.data.bytes
    }
}

/// Hands out [`ImageHandle`]s for images' pixel data and resolves them again.
///
/// A handle names pixel data, not an `Image` value: copies share one handle. Ids come from one
/// process-wide counter that starts at 1 and is never reset, so a handle is never reused, even
/// across registries (Syrp's choice). Dropping the last `Image` (and `ImagePixels`) for some
/// data makes its handle resolve to `None`. The registry holds only weak references. It is
/// thread-safe, and no lock is held while a caller uses the result.
///
/// ```
/// use syrp_image::{Image, ImageRegistry, PixelFormat};
/// let reg = ImageRegistry::new();
/// let img = Image::new(PixelFormat::Argb, 2, 2, true).unwrap();
/// let h = reg.handle_for(&img).unwrap();
/// assert_eq!(h, reg.handle_for(&img.clone()).unwrap());
/// drop(img);
/// assert!(reg.resolve(h).is_none());
/// ```
#[derive(Debug, Default)]
pub struct ImageRegistry {
    live: Mutex<HashMap<u64, Weak<PixelData>>>,
}

impl ImageRegistry {
    /// An empty registry.
    ///
    /// ```
    /// assert!(syrp_image::ImageRegistry::new().is_empty());
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Weak<PixelData>>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The handle of `image`'s pixel data, registering it on first use. `None` for a null image.
    ///
    /// Registering keeps a weak reference, so the next write through the image makes a private
    /// copy with a new handle: a renderer holding the old handle sees the pixels as they were
    /// (Syrp's choice, pinned by a test).
    ///
    /// ```
    /// use syrp_image::{Image, ImageRegistry, PixelFormat};
    /// let reg = ImageRegistry::new();
    /// assert!(reg.handle_for(&Image::null()).is_none());
    /// ```
    pub fn handle_for(&self, image: &Image) -> Option<ImageHandle> {
        let data = image.data.as_ref()?;
        let mut live = self.lock();
        live.retain(|_, w| w.strong_count() > 0);
        live.insert(data.id, Arc::downgrade(data));
        Some(ImageHandle::from_raw(data.id))
    }

    /// The pixels `handle` names, or `None` if it was never registered here or its data is gone.
    ///
    /// ```
    /// assert!(syrp_image::ImageRegistry::new().resolve(syrp_gfx_api::ImageHandle::from_raw(1)).is_none());
    /// ```
    pub fn resolve(&self, handle: ImageHandle) -> Option<ImagePixels> {
        // Upgrade under the lock, then let the lock go before returning the data.
        let data = self.lock().get(&handle.raw())?.upgrade()?;
        Some(ImagePixels { data })
    }

    /// How many registered images are still alive.
    ///
    /// ```
    /// assert_eq!(syrp_image::ImageRegistry::new().len(), 0);
    /// ```
    pub fn len(&self) -> usize {
        self.lock()
            .values()
            .filter(|w| w.strong_count() > 0)
            .count()
    }

    /// Whether no registered image is alive.
    ///
    /// ```
    /// assert!(syrp_image::ImageRegistry::new().is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
