# syrp-text

## Purpose
Fonts and text (master plan §4.7, §5.7). WP-3.1-04 covers fonts: JUCE's `Typeface`,
`TypefaceMetrics`, `FontVariableSetting` (`FontVariation`), and in later increments
`FontOptions`, `Font`, system fonts and fallback. Shaping is WP-3.1-05, layout is WP-3.1-06.

## Ledger rows
juce_graphics/Typeface, juce_graphics/TypefaceMetrics, juce_graphics/Font,
juce_graphics/FontOptions, juce_graphics/FontVariableSetting

## Invariants
- A `Typeface` is an immutable shared handle. Equality is identity, never content.
- `Typeface::from_bytes` proves that `cmap`, `head`, `hhea`, `hmtx` and `maxp` parse. Every later
  read can still meet damaged data: it returns nothing, 0 or a `TextError`, and never panics.
- `size` is always an em size in pixels (JUCE's "point height"), not JUCE's font height.
- Outlines are drawn in font units and scaled in `PathPen`: unhinted, y down, exactly linear in
  size. Every renderer must take outlines from here, or CPU and GPU pictures drift apart.
- No type of skrifa or read-fonts appears in the public API.
- `TypefaceMetrics` stores proportions of the em. `ascent`, `descent` and `line_gap` are JUCE's
  proportions of the height; the `em_` accessors are the font's values over its units per em.
- Test fonts are built in `tests/common` with `write-fonts`. Commit no font files.

## Metric rules
The first source in the row whose ascent and descent are not both 0 is used.

| Kind | Sources | Line gap |
|---|---|---|
| Portable | `hhea`, typo, win; typo first when `USE_TYPO_METRICS` is set | the source's own |
| Legacy, Windows | win, `hhea`, typo | GDI external leading for win |
| Legacy, elsewhere | `hhea`, typo, win | the source's own |

Microsoft's OpenType recommendations document the GDI (win, external leading) and Macintosh
(`hhea`) sources. JUCE's documentation names no tables for either kind.

## Thread affinity
Everything is `Send + Sync` and any-thread. Nothing is RT-safe: loading does file I/O, and
outlines allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-text
cargo syrp wp check WP-3.1-04
```

## Third-party crates
- `skrifa` 0.49 (MIT OR Apache-2.0, Google Fonts): tables, character maps, outlines. It brings
  `read-fonts` 0.46, used through its `raw` re-export. 0.49 rather than 0.50 because fontique
  0.13 is built on read-fonts 0.46, and fontique 0.14 needs Rust 1.96 (the workspace has 1.95).
- `write-fonts` 0.55 (MIT OR Apache-2.0): tests only.

## Open questions (Syrp's choices; the public documentation is silent)
Pinned by `*_syrp_choice` tests:
- which table wins for Portable metrics, for Legacy metrics outside Windows, and when a table's
  values are 0;
- names: typographic family and style before the plain ones, English before other languages,
  `Regular` for a missing style;
- `has_glyphs_for` ignores joiners and variation selectors.

## Known gaps
- Advances and metrics ignore variations (`HVAR`, `MVAR`): `glyph_advance` and `metrics` answer
  for the default instance. WP-3.1-05's shaper needs varied advances.
- Not covered: named instances, glyph bounds, colour glyph formats and layers (WP-3.1-06),
  hinting (never), WOFF and `.dfont` files.
- skrifa reads some truncated simple glyphs as blank, so they are not reported as damaged.
