// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`ImageCache`]: images kept by content hash and released when unused.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use crate::{Image, ImageError, load_from_bytes, load_from_path};

/// A source of time in milliseconds, so tests control how long an image has been idle.
///
/// ```
/// use syrp_image::{Clock, ManualClock};
/// let c = ManualClock::new();
/// c.advance(5);
/// assert_eq!(c.now_ms(), 5);
/// ```
pub trait Clock: Send + Sync {
    /// Milliseconds since some fixed moment; never goes backwards.
    fn now_ms(&self) -> u64;
}

/// The real clock.
///
/// ```
/// use syrp_image::{Clock, SystemClock};
/// let _ = SystemClock::new().now_ms();
/// ```
#[derive(Debug)]
pub struct SystemClock(Instant);

impl SystemClock {
    /// A clock that starts at 0 now.
    ///
    /// ```
    /// use syrp_image::Clock;
    /// assert!(syrp_image::SystemClock::new().now_ms() < 60_000);
    /// ```
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
}

/// A clock that moves only when told to.
///
/// ```
/// let c = syrp_image::ManualClock::new();
/// c.advance(10);
/// c.advance(5);
/// assert_eq!(syrp_image::Clock::now_ms(&c), 15);
/// ```
#[derive(Debug, Default)]
pub struct ManualClock(std::sync::atomic::AtomicU64);

impl ManualClock {
    /// A clock at 0.
    ///
    /// ```
    /// assert_eq!(syrp_image::Clock::now_ms(&syrp_image::ManualClock::new()), 0);
    /// ```
    pub fn new() -> Self {
        Self::default()
    }
    /// Moves the clock forward.
    ///
    /// ```
    /// syrp_image::ManualClock::new().advance(1);
    /// ```
    pub fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

struct Entry {
    image: Image,
    last_used: u64,
}

/// Keeps decoded images by a 64-bit hash so the same file or bytes decode once.
///
/// An image is released once nothing but the cache holds it and it has not been asked for
/// within the timeout (5000 ms by default; [`set_cache_timeout`](Self::set_cache_timeout)).
/// Syrp runs no timer thread: idle images are dropped whenever the cache is used or
/// [`release_unused_images`](Self::release_unused_images) is called. Hashes of bytes are 64-bit
/// FNV-1a and of paths FNV-1a over the path text (Syrp's choice).
///
/// ```
/// use std::sync::Arc;
/// use syrp_image::{Image, ImageCache, ManualClock, PixelFormat};
/// let clock = Arc::new(ManualClock::new());
/// let cache = ImageCache::with_clock(clock.clone());
/// cache.add_image_to_cache(Image::new(PixelFormat::Argb, 2, 2, true).unwrap(), 7);
/// assert!(cache.get_from_hash_code(7).is_some());
/// clock.advance(6000);
/// cache.release_unused_images();
/// assert!(cache.get_from_hash_code(7).is_none());
/// ```
pub struct ImageCache {
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

struct State {
    timeout_ms: u64,
    entries: HashMap<u64, Entry>,
}

fn fnv1a(seed: &[u8]) -> u64 {
    seed.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl ImageCache {
    /// A cache on the system clock with the default 5000 ms timeout.
    ///
    /// ```
    /// assert!(syrp_image::ImageCache::new().is_empty());
    /// ```
    pub fn new() -> Self {
        Self::with_clock(Arc::new(SystemClock::new()))
    }

    /// A cache on `clock`.
    ///
    /// ```
    /// let _ = syrp_image::ImageCache::with_clock(std::sync::Arc::new(syrp_image::ManualClock::new()));
    /// ```
    pub fn with_clock(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            state: Mutex::new(State {
                timeout_ms: 5000,
                entries: HashMap::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn purge(&self, st: &mut State) {
        let now = self.clock.now_ms();
        let timeout = st.timeout_ms;
        st.entries
            .retain(|_, e| e.image.is_shared() || now.saturating_sub(e.last_used) < timeout);
    }

    /// The hash that [`get_from_bytes`](Self::get_from_bytes) uses for `bytes`.
    ///
    /// ```
    /// assert_eq!(syrp_image::ImageCache::hash_of_bytes(b""), 0xcbf2_9ce4_8422_2325);
    /// ```
    pub fn hash_of_bytes(bytes: &[u8]) -> u64 {
        fnv1a(bytes)
    }

    /// Decodes `bytes` (or returns the cached image for the same bytes).
    ///
    /// ```
    /// use syrp_image::{Image, ImageCache, ImageFormat, PixelFormat, PngFormat};
    /// let mut png = Vec::new();
    /// PngFormat.encode(&Image::new(PixelFormat::Rgb, 2, 2, true).unwrap(), &mut png).unwrap();
    /// let cache = ImageCache::new();
    /// let a = cache.get_from_bytes(&png).unwrap();
    /// assert!(a.shares_data_with(&cache.get_from_bytes(&png).unwrap()));
    /// ```
    pub fn get_from_bytes(&self, bytes: &[u8]) -> Result<Image, ImageError> {
        self.get_or_load(fnv1a(bytes), || load_from_bytes(bytes))
    }

    /// Decodes the file at `path` (or returns the cached image for the same path text).
    ///
    /// ```
    /// assert!(syrp_image::ImageCache::new().get_from_path("/no/such.png").is_err());
    /// ```
    pub fn get_from_path(&self, path: impl AsRef<Path>) -> Result<Image, ImageError> {
        let path = path.as_ref();
        self.get_or_load(fnv1a(path.to_string_lossy().as_bytes()), || {
            load_from_path(path)
        })
    }

    fn get_or_load(
        &self,
        hash: u64,
        load: impl FnOnce() -> Result<Image, ImageError>,
    ) -> Result<Image, ImageError> {
        if let Some(img) = self.get_from_hash_code(hash) {
            return Ok(img);
        }
        // Decode without holding the lock.
        let img = load()?;
        self.add_image_to_cache(img.clone(), hash);
        Ok(img)
    }

    /// The image cached under `hash`, if any; this counts as using it.
    ///
    /// ```
    /// assert!(syrp_image::ImageCache::new().get_from_hash_code(1).is_none());
    /// ```
    pub fn get_from_hash_code(&self, hash: u64) -> Option<Image> {
        let mut st = self.lock();
        self.purge(&mut st);
        let now = self.clock.now_ms();
        let e = st.entries.get_mut(&hash)?;
        e.last_used = now;
        Some(e.image.clone())
    }

    /// Caches `image` under `hash`, replacing anything there.
    ///
    /// ```
    /// let c = syrp_image::ImageCache::new();
    /// c.add_image_to_cache(syrp_image::Image::null(), 3);
    /// assert_eq!(c.len(), 1);
    /// ```
    pub fn add_image_to_cache(&self, image: Image, hash: u64) {
        let mut st = self.lock();
        self.purge(&mut st);
        st.entries.insert(
            hash,
            Entry {
                image,
                last_used: self.clock.now_ms(),
            },
        );
    }

    /// Sets how long an unused image stays cached, in milliseconds.
    ///
    /// ```
    /// syrp_image::ImageCache::new().set_cache_timeout(100);
    /// ```
    pub fn set_cache_timeout(&self, ms: u64) {
        self.lock().timeout_ms = ms;
    }

    /// Drops every image that nothing else holds and that has been idle for the timeout.
    ///
    /// ```
    /// syrp_image::ImageCache::new().release_unused_images();
    /// ```
    pub fn release_unused_images(&self) {
        let mut st = self.lock();
        self.purge(&mut st);
    }

    /// How many images are cached.
    ///
    /// ```
    /// assert_eq!(syrp_image::ImageCache::new().len(), 0);
    /// ```
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// Whether the cache holds nothing.
    ///
    /// ```
    /// assert!(syrp_image::ImageCache::new().is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for ImageCache {
    fn default() -> Self {
        Self::new()
    }
}
