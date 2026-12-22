# syrp-text

## Purpose
Fonts and text (master plan §4.7, §5.7). WP-3.1-04 covers fonts: JUCE's `Typeface`
now, and in later increments `TypefaceMetrics`, `FontVariableSetting`, `FontOptions`, `Font`,
system fonts and fallback. Shaping is WP-3.1-05, layout is WP-3.1-06.

## Ledger rows
juce_graphics/Typeface, juce_graphics/TypefaceMetrics, juce_graphics/Font,
juce_graphics/FontOptions, juce_graphics/FontVariableSetting

## Invariants
- A `Typeface` is an immutable shared handle. Equality is identity, never content.
- `Typeface::from_bytes` proves that `cmap`, `head`, `hhea`, `hmtx` and `maxp` parse. Every later
  read can still meet damaged data: it returns nothing, 0 or a `TextError`, and never panics.
- `size` is always an em size in pixels (JUCE's "point height"), not JUCE's font height.
- No type of skrifa or read-fonts appears in the public API.
- Test fonts are built in `tests/common` with `write-fonts`. Commit no font files.

## Thread affinity
Everything is `Send + Sync` and any-thread. Nothing is RT-safe: loading does file I/O
and allocates.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-text
cargo syrp wp check WP-3.1-04
```

## Third-party crates
- `skrifa` 0.49 (MIT OR Apache-2.0, Google Fonts): tables, character maps. It brings
  `read-fonts` 0.46, used through its `raw` re-export. 0.49 rather than 0.50 because fontique
  0.13 is built on read-fonts 0.46, and fontique 0.14 needs Rust 1.96 (the workspace has 1.95).
- `write-fonts` 0.55 (MIT OR Apache-2.0): tests only.

## Open questions (Syrp's choices; the public documentation is silent)
Pinned by `*_syrp_choice` tests:
- names: typographic family and style before the plain ones, English before other languages,
  `Regular` for a missing style;
- `has_glyphs_for` ignores joiners and variation selectors.

## Known gaps
- Later increments of WP-3.1-04: outlines, variable axes, metrics, `FontOptions` and `Font`,
  system fonts, fallback.
- Not covered: named instances, glyph bounds, colour glyph formats and layers (WP-3.1-06),
  hinting (never), WOFF and `.dfont` files.
