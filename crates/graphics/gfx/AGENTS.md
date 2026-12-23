# syrp-gfx

## Purpose
Layer L3 colour and fill layer over the frozen `syrp-gfx-api` contract (master plan §4.6, §5.7).
`ColourExt` adds JUCE's `Colour` behaviour to the contract's `Colour` (straight-alpha ARGB8);
`colours` holds the named colours of JUCE's `Colours` namespace; `ColourGradient` and `FillType`
describe fills. WP-3.1-01 owns the crate now and added `path` (`PathExt`,
shapes and queries), `stroke` and `graphics` (the `Graphics` front-end).

## Modules
| Module | What |
|---|---|
| `colour`, `colours`, `gradient`, `fill` | WP-3.1-02's value types |
| `path` | `PathExt` (building, in `path/shapes.rs`), `PathQuery` (`path/query.rs`), `PathFlattener` (`path/flatten.rs`) and the per-subpath edits (`path/segments.rs`) |
| `stroke` | `stroke_to_path`, `dashed`, `stroke_with_arrowheads`; the outline is built in `stroke/outline.rs`, whose header explains why it never leaves holes |
| `graphics` | `Graphics`: the state stack (`state.rs`), clip bounds without a renderer (`clip.rs`), the drawing calls (`draw.rs`), tiled fills and checkerboards (`tiles.rs`), `GraphicsError` (`error.rs`) |

## Ledger rows
juce_graphics/Colour, juce_graphics/ColourGradient, juce_graphics/FillType (WP-3.1-02);
juce_graphics/Path and juce_graphics/PathFlatteningIterator, juce_graphics/PathStrokeType and
juce_graphics/StrokeOptions, juce_graphics/Graphics (WP-3.1-01).

## Invariants
- The contract owns `Colour` storage; this crate never wraps it, it extends it with a trait.
- Floats are clamped to their documented range, NaN is 0. Hue is clamped except in
  `with_rotated_hue`, which wraps. 8-bit results round to nearest.
- The contract owns `Path` storage too; `PathExt` only calls its public verbs.
- Path geometry is computed in `f64` and rounded to `f32` once, when a point is recorded.
- `PathFlattener` allocates nothing and cuts each curve into equal steps of `t`, with the count
  from the control points' second differences: the error bound is proven, not sampled. `kurbo` is
  not used for paths; the bound and the lazy iterator are simpler without it.
- The stroker is ours, not `kurbo`'s: it works on the flattened path, keeps true tangents at caps
  and corners, and its outline has a winding number of at least 1 everywhere in the stroke (two
  property tests compare it with the definition of a stroke). Fill it with the non-zero rule.
- `Graphics` counts the display-list scopes it opens per saved state, so `restore_state` and `Drop`
  pop exactly those. The table of calls and ops is in the rustdoc of `Graphics`; keep it current.
- Clip bounds always contain the clip region. They live in the space the context started in.
- Working buffers of `Graphics` are kept per thread, so a new context does not allocate.
  Two tests record a frame twice under `syrp_rt::no_alloc`.
- Every drawing call has a line in `tests/golden/{draw,tile}_hashes.txt`: the content hash of what
  it records. After an intended change, write them again with `SYRP_REGEN_GOLDEN=1`.
- Closed shapes wind clockwise on screen. Cubics span at most 45 degrees of arc.
- Colour names are JUCE's spelling (`grey`, not `gray`) and match case-insensitively.
- Named values come from the W3C CSS Color Level 4 list, never from JUCE.

## Thread affinity
Pure value code: any thread, no allocation except the string forms.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-gfx`; `cargo syrp wp check WP-3.1-01`. The golden is
`tests/golden/named_colours.json`; the parity scenarios are `parity/scenarios/gfx/colours/` and
`parity/scenarios/gfx/paths/`. `tests/path_scenarios.rs` runs the path ones; with
`SYRP_PATH_DUMP=<directory>` it writes Syrp's outlines there, for the comparison with JUCE's.

## Colour method map (JUCE name -> Syrp name, on `ColourExt`)
fromRGB `from_rgb`; fromFloatRGBA `from_float_rgba`; fromHSV `from_hsb`; fromHSL `from_hsl`;
greyLevel `grey_level`; getRed/Green/Blue/Alpha `red`/`green`/`blue`/`alpha` (+ `float_*`);
getHue/Saturation/Brightness/Lightness `hue`/`saturation`/`brightness`/`lightness`;
getSaturationHSL `saturation_hsl`; getPerceivedBrightness `perceived_brightness`;
getHSB/getHSL `hsb`/`hsl`; withAlpha `with_alpha` (float) / `with_alpha_u8`; withMultipliedAlpha
`with_multiplied_alpha`; withHue, withSaturation, withBrightness, withLightness, withRotatedHue,
withMultipliedSaturation/Brightness `with_*`; brighter/darker; contrasting `contrasting`,
`contrasting_with`, `contrasting_both`; interpolatedWith `interpolated_with`; overlaidWith
`overlaid_with`; toString `to_string_hex`; toDisplayString `to_display_string`; fromString
`from_string` (strict, coded error) and `from_string_lenient`; findColourForName
`colours::find_by_name` and `colour_from_name`.

## Open questions (Syrp's choices; the public documentation is silent)
Pinned by `*_syrp_choice` tests: perceived brightness weights (0.299/0.587/0.114); `brighter`
= `1-(1-b)/(1+a)` and `darker` = `b/(1+a)` on HSB brightness; `contrasting(amount)` blends
towards black or white; `contrasting_with` nudges linearly in perceived brightness;
`contrasting_both` picks from black, grey, white; interpolation and overlay are per-channel
straight alpha; `to_string_hex` lower case, `to_display_string` upper case; the lenient parser;
`transparentBlack` 0x00000000 and `transparentWhite` 0x00ffffff.

Paths, pinned by `b1_..._syrp_choice` tests or the rustdoc: an arc joined to an empty path starts
at the arc; sweeps above one turn reduce to between one and two turns; a full pie has no seam and
its hole winds the other way; non-finite angles, zero-length lines and polygons or stars with
fewer than two points add nothing; corner sizes clamp to half a side; an arrowhead is no longer
than its line; polygons and stars start at 12 o'clock and run clockwise.
Queries: the default tolerances are 0.25 (testing) and 0.1 (measuring), because the documentation
names the constants but not their values; every closed subpath flattens to a last segment that
closes it, even one with no length; `contains` closes open subpaths, as filling does;
`scale_to_fit` measures `tight_bounds`; `clip_line_to_fill` trims the two ends and never splits;
`with_rounded_corners` uses true arcs that take at most half of each line.
Strokes: a transform moves the points, not the width; a cusp inside a curve is rounded whatever
the join; a dot with a square cap is upright; segments without length are ignored by joins.
Dashes: the pattern carries on across subpaths; an odd list swaps on and off at each repeat; a
closed subpath's first and last dash are not merged; a dash without length is an upright dot.
Arrowheads: every open subpath gets both, tip at the end point, base centred on the path; heads
longer than the path share it.
Graphics: `exclude_clip_region` is an even-odd clip path around the clip bounds, grown by one unit;
the starting clip bounds are not recorded; the first fill is opaque black; nothing is drawn while
the clip bounds are empty or the transform is singular; unmatched restores are errors, not panics.
Drawing: images are blended with the alpha of the last colour, fill or `set_opacity`; `set_opacity`
replaces and leaves gradients alone; `draw_rect` lines lie inside, all other outlines are centred;
a path's transform moves neither the line width nor the brush; `draw_dashed_line` with an odd
first index begins with a gap; a checkerboard's first colour is top left. A tiled fill needs
`FillType::with_tile_size`, since an `ImageHandle` has no size. Calls that would need over 100,000
tiles draw nothing and set `Graphics::error`, and so does `draw_glyphs` with a tiled fill.

## Gradient and fill notes
`ColourGradient` keeps stops sorted by proportion, equal proportions in insertion order (a hard
edge; the later stop wins at exactly that proportion). Syrp's choices, pinned by tests: an empty
gradient is transparent black; `vertical`/`horizontal` put the line at `x = 0`/`y = 0`;
`FillType::with_opacity` replaces rather than multiplies; `as_brush` bakes the opacity into alpha.

## Known gaps
The clip bounds ignore an image mask's shape: `reduce_clip_region_to_image` keeps the old bounds.
JUCE's `Path::addBubble` is not in the WP-3.1-01 spec and has no Syrp form yet.
A tiled-image `FillType` has no `Brush` form in the frozen contract; its `as_brush()` returns
`None` and `Graphics` draws it as a clip plus one `draw_image` per tile. Radial gradients are
circular only (the contract's `Brush` has no elliptical form).
