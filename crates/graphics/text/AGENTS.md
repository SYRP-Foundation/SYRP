# syrp-text

## Purpose
Fonts and text (master plan §4.7, §5.7). WP-3.1-04 covers fonts: JUCE's `Typeface`,
`TypefaceMetrics`, `FontVariableSetting` (`FontVariation`), `FontOptions`, `Font`, the static
lookups of `Font` (`FontCollection`), and fallback (`FallbackResolver`). WP-3.1-05 adds
`FontFeatureSetting` (`FontFeature`), shaping (`shape`), text in both directions broken into
lines (`ShapedParagraph`, `break_lines`), justification (`Line::glyph_offsets`) and measurement
(`Font::string_width`, `Font::glyph_positions`). WP-3.1-06 adds `AttributedString` and its
layout in lines (`TextLayout`), lists of placed glyphs (`GlyphArrangement`),
hit testing and carets.

## Ledger rows
juce_graphics/Typeface, juce_graphics/TypefaceMetrics, juce_graphics/Font,
juce_graphics/FontOptions, juce_graphics/FontVariableSetting, juce_graphics/FontFeatureSetting,
juce_graphics/ShapedText, juce_graphics/JustifiedText, juce_graphics/AttributedString,
juce_graphics/TextLayout, juce_graphics/GlyphArrangement, juce_graphics/PositionedGlyph

## Invariants
- A `Typeface` is an immutable shared handle. Equality is identity, never content.
- `Typeface::from_bytes` proves that `cmap`, `head`, `hhea`, `hmtx` and `maxp` parse. Every later
  read can still meet damaged data: it returns nothing, 0 or a `TextError`, and never panics.
- `size` is always an em size in pixels (JUCE's "point height"), not JUCE's font height.
- Outlines are drawn in font units and scaled in `PathPen`: unhinted, y down, exactly linear in
  size. Every renderer must take outlines from here, or CPU and GPU pictures drift apart.
- No type of skrifa, read-fonts, harfrust or unicode-bidi appears in the public API.
- `TypefaceMetrics` stores proportions of the em. `ascent`, `descent` and `line_gap` are JUCE's
  proportions of the height; the `em_` accessors are the font's values over its units per em.
- A `FontCollection` hands out one `Typeface` per face (file path or data, and face index) for
  as long as it lives, across rescans. Equal fonts can only get equal handles because of this.
- No fontique type appears in the public API. Its `SourceId`s change on a rescan: never key on them.
- `FontOptions` floats are finite and never `-0.0`, so options and fonts can be compared and
  hashed. Every new option must take part in equality: keep the derives.
- `Font` finds its typeface once. `resized` may share a found typeface because size never affects
  the lookup; anything else must make a new `Font`.
- A typeface comes before name and style; variations set by hand replace the style.
- `Font::metrics` and the fallback faces apply the font's variations. `Typeface` answers for the
  default instance unless a method takes variations (`glyph_advance_at`, `metrics_at`).
- `FontRegistry` handles are typeface plus normalised variations (`Typeface::supported`), never size.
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

In a variable font, `MVAR` moves typo (`hasc`, `hdsc`, `hlgp`) and win (`hcla`, `hcld`), as
OpenType says. `hhea` has no tags of its own: Syrp moves it with the typo ones.

## Fallback order
`FallbackResolver` gives each grapheme cluster to the first face that has all its visible characters:

1. the font's own typeface;
2. the families of `FontOptions::with_fallbacks`, in order;
3. families for the cluster's script and the locale: `FontCollection::set_script_fallback`, then
   fontique's answer from the system. The `DefaultFamily::Emoji` family comes before these for a
   cluster shown as emoji (`U+FE0F`, or emoji by default and no `U+FE0E`), else after them;
4. the font's own typeface, for its missing-glyph box.

A fallback face gets the settings that make up the style, then the font's own variations for the
axes it has. Variations set by hand replace the style here too.

With fallback disabled everything stays on the font's own typeface, as JUCE documents. Test fonts
have no system answer, so tests reach step 3 through `set_script_fallback`.

## Shaping rules
- A text is split where the face changes (`FallbackResolver`) and where the script changes, never
  inside a grapheme cluster. Each part sees the text around it, so Arabic joins across faces.
- `ShapedRun` holds glyphs in drawing order, left to right: clusters go down in right-to-left text.
- Sizes are harfrust's whole font units times pixels per unit. y points down, as for outlines.
- `shape` never fails; `try_shape` reports the parts that harfrust gave up on.

## Line rules
- `ShapedParagraph` keeps shaped items in text order; `break_lines` puts each line in drawing order
  (UAX 9, rules L1 and L2). Embedding levels change only between grapheme clusters.
- A `Unit` is the least a line can hold. Lines end where UAX 14 allows, else between two units.
- A line reuses the paragraph's glyphs. Where harfrust says that a cut changes them (kerning,
  joined letters), the item is shaped again with the whole text still as its context.
- `Line::glyph_offsets` moves glyphs and never reshapes. Only the last glyph of a space between
  words is widened, so marks, ligatures and joined letters stay together.
- `Font::string_width` is the width of the whole text as one line, equal to the sum of its shaped
  advances. Any other way to measure text must give the same number.

## Layout rules
- The runs of an `AttributedString` cover its text, differ from their neighbours and end between
  grapheme clusters. Every change of the text goes through `align_runs`, every change of a look
  through `change`: they keep this true.
- `ShapedParagraph` can hold several fonts (`with_fonts`, crate-private), so that bidi, joining and
  line breaking see the whole text. Do not lay out runs one by one.
- `TextLayout` keeps its lines, runs and glyphs in three arrays; the public types are views.
- Runs in one font are shaped as one and split by colour afterwards.
- Lines are placed in the layout's own width, and `origin_in` places the layout in an area, so that
  one offset turns positions in the area into positions in the layout.
- All drawing goes through `RunPainter`. A display list has no horizontal scale, so narrow fonts
  are drawn under a transform.
- A `GlyphArrangement` keeps each font once (`looks`), and glyphs refer to it by index. A changed
  horizontal scale is a new font from `Font::resized`, so outlines and widths follow from the font.
- Carets go by grapheme cluster (`TextLayout::clusters`), not by glyph cluster or `Unit`, which a
  ligature makes longer.
- The examples in `docs/cookbook/text-layout.md` are doctests of this crate.

## Thread affinity
Everything is `Send + Sync` and any-thread. A `FontCollection`'s first lookup lists the installed
fonts while holding its lock: use `preload` to keep that off the message thread. Nothing is RT-safe: loading does file I/O, and
outlines allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-text
cargo syrp wp check WP-3.1-06
```

## Third-party crates
- `skrifa` 0.49 (MIT OR Apache-2.0, Google Fonts): tables, character maps, outlines. It brings
  `read-fonts` 0.46, used through its `raw` re-export. 0.49 rather than 0.50 because fontique
  0.13 is built on read-fonts 0.46, and fontique 0.14 needs Rust 1.96 (the workspace has 1.95).
- `fontique` 0.13 (Apache-2.0 OR MIT, Linebender): listing, matching, fallback. It loads
  DirectWrite on Windows, CoreText on Apple systems, and on Linux the system's `libfontconfig`
  (MIT-style licence) with `dlopen`, through its `fontconfig-dlopen` feature. Without that
  library the installed-font list is empty. It memory-maps font files.
- `icu_segmenter` 2.4 (Unicode-3.0, Unicode): grapheme clusters and line breaks. Its `lstm`
  feature finds words in Thai, Lao, Khmer and Burmese; it adds `core_maths` and `libm` (MIT),
  and the models' data to the binary.
  parley was not used: it wants to do fallback and shaping itself.
- `icu_properties` 2.4 (Unicode-3.0, Unicode): scripts, emoji and invisible characters. Not in the
  spec's list: fontique looks system fallback up by script, but does not say a character's script.
- `harfrust` 0.15 (MIT, HarfBuzz project): shaping, following HarfBuzz 15.0.0. 0.15 because it is
  built on read-fonts 0.46; 0.16 needs 0.47. No unsafe code of its own.
- `unicode-bidi` 0.3.18 (MIT OR Apache-2.0, Servo): the bidi algorithm. Its data comes from `icu_properties`,
  so that both have one Unicode version.
- `write-fonts` 0.55 (MIT OR Apache-2.0): tests only.

## Open questions (Syrp's choices; the public documentation is silent)
Pinned by `*_syrp_choice` tests:
- which table wins for Portable metrics, for Legacy metrics outside Windows, and when a table's
  values are 0;
- names: typographic family and style before the plain ones, English before other languages,
  `Regular` for a missing style;
- style words (`Semi Bold`, `Narrow`, `Oblique`) mean the CSS weight, width and slant, and an
  unknown style means a regular one;
- default names are the CSS generic families. Without a system answer, sans-serif is the first
  registered family, else the first by name, and the other defaults are the sans-serif one;
- defaults JUCE's documentation leaves out: height 14, style `Regular`, no kerning; sizes that
  are negative or not finite are 0;
- a font whose collection is empty measures as 0.8 em up and 0.2 em down, and its handle is 0;
- registry handles count up from 1 in registration order;
- `has_glyphs_for` ignores joiners and variation selectors;
- characters shared between scripts take the script of the text before them, else after them;
- line breaks and other invisible characters stay in the run before them;
- control characters take no space, and a tab is as wide as a space;
- the kerning factor adds its space after every cluster, the last one too, and turns `liga` and
  `clig` off unless the options set them. The horizontal scale stretches that space as well;
- white space at the end of a line hangs past the width and is not measured. It goes to the far
  side in the paragraph's direction. White space at the start of a text counts;
- a line break at the end of a text leaves an empty line, and an empty text has one;
- a justified line is stretched whichever line of its paragraph it is: the caller decides about the
  last one. A line without spaces between words, or too wide, starts at its paragraph's edge;
- every paragraph separator starts a new paragraph for `Direction::Auto`;
- a range for a font or colour grows to whole grapheme clusters, and what is appended to a cluster
  takes on its look;
- `AttributedString::set_text` lets the last font and colour go on to the end of a longer text;
- a change of colour alone moves no glyph, and a ligature has the colour of its first character;
- a line is as high as the largest ascent and descent of its fonts as given, not of fallback faces;
  the font of its line break counts only if nothing else is on it. The line gap and the line
  spacing go between lines, not after the last;
- `create_with_max_height` keeps whole lines only, but always the first;
- the last line of a justified paragraph starts where the paragraph does, and a justified layout in
  a wider area goes to the side where its first line starts;
- an underline starts a tenth of the em below the baseline and is a twentieth thick, whatever the
  font's `post` table says. It leaves out white space that hangs over the end of a line;
- `GlyphArrangement` lines are the font's height apart, and the last line of each justified
  paragraph is not stretched;
- text is cut short with `…`, or `...` in a font without it. White space before it goes, and
  nothing is added if it does not fit itself;
- `add_fitted_text` prefers full width on fewer or more lines, then the largest horizontal scale
  at which the text fits (searched, not in steps), then broken words at the least scale, then an
  ellipsis. A least scale of 0 means 0.7. Lines are limited by the height too, but there is always
  one. Line breaks become spaces when there are more than there can be lines;
- a caret is at the edge of its character that is read first, and at the end of a text at the other
  edge of the last one. Where a line was broken it is on the lower line. A ligature is divided
  evenly between its characters.

## Known gaps
- No vertical text, no optical size chosen from the font's size, and no `trak` tracking (Apple's
  system fonts have it). A kerning factor pulls joined letters apart. Shape plans are not cached.
- Justification widens spaces only: Han and kana text without spaces, and Arabic, are not stretched.
- `AttributedString` has no language, so fallback for Han text in a `TextLayout` cannot be told one.
- No text pictures are compared with JUCE's: that waits for the shared font corpus.
- A caret has one place only: the second one, where the direction changes or a line was broken, is
  not told. The nearest caret to a point is for the text editor to work out.
- A line broken at a soft hyphen (`U+00AD`) shows no hyphen.
- A gradient fill is squashed with a font that has a horizontal scale (`GlyphArrangement::draw`).
- Not covered: named instances, glyph bounds, colour glyph formats and layers (COLR and
  CPAL, bitmaps, SVG), hinting (never), WOFF and `.dfont` files.
- `Font` has no ascent and descent overrides, no `setHeightWithoutChangingWidth`, no string form
  and no Direct2D hinting switch.
- A fallback family of static faces ignores a weight set as a variation: it gives its regular
  face. The system names one family per script: characters that it lacks
  are not searched for in every other installed font. Han text without a locale uses the
  system's default for Han, even next to kana.
- No synthetic bold or slant: a family without the style gives its nearest face.
- A font file cut short by another program while it is mapped can crash the process, as for
  every program that maps font files.
- skrifa reads some truncated simple glyphs as blank, so they are not reported as damaged.
