# syrp-image

## Purpose
CPU images (master plan §4.6, §5.7). WP-3.1-03 covers JUCE's `Image`, its pixel types and
`BitmapData`, and the handle registry renderers use (this increment); codecs, `ImageCache`,
convolution and effects follow in the next two increments.

## Ledger rows
juce_graphics/Image, juce_graphics/ImagePixelData, juce_graphics/ImageType,
juce_graphics/SoftwareImageType, juce_graphics/PixelARGB, juce_graphics/PixelRGB,
juce_graphics/PixelAlpha, juce_graphics/ImageFileFormat, juce_graphics/PNGImageFormat,
juce_graphics/JPEGImageFormat, juce_graphics/GIFImageFormat, juce_graphics/WebPImageFormat,
juce_graphics/ImageCache, juce_graphics/ImageConvolutionKernel, juce_graphics/ImageEffectFilter,
juce_graphics/DropShadow, juce_graphics/DropShadowEffect, juce_graphics/GlowEffect

## Invariants
- Pixels are packed, top row first: Argb is premultiplied R, G, B, A bytes (as render targets
  store them); Rgb is 3 bytes with no alpha; SingleChannel is 1 alpha byte.
- `Image` clones share pixel data (`Arc`); every write goes through `Image::data_mut`, which
  first copies the data if anything else (a clone, a registry's weak reference) can see it.
- A pixel size is at most 2^28 pixels, checked before allocating (`try_reserve_exact`).
- Handle ids come from one process-wide counter starting at 1 and are never reused.
- No lock is held while a caller uses a resolved `ImagePixels`.

## Syrp choices (JUCE's documentation is silent)
- Handles: registering an image's data makes its next write copy it, so the written image gets a
  new handle and a renderer's `ImagePixels` never changes (test `b2_..._syrp_choice`).
- `clipped` copies; JUCE's may refer to the original.
- `desaturate` weights 0.299 / 0.587 / 0.114; Rgb conversions composite over black;
  single-channel colour is black.
- `new(.., clear)` always zeroes.

## Thread affinity
Any thread; nothing is RT-safe (allocation).

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-image
cargo syrp wp check WP-3.1-03
```

## Third-party crates
None yet (`proptest` in dev-dependencies). Codec crates arrive with B3.

## Known gaps
Codecs, `ImageCache`, convolution and effects (next increments); `NativeImageType` and GPU
upload (WP-3.1-07/08); animated formats.

## Open questions
Handle id scheme and copy-on-write of registered images (above).
