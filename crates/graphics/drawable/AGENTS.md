# syrp-drawable

## Purpose
Layer L3. JUCE's `Drawable` family as a tree of plain values: a `Drawable` has a name,
transform and opacity, and is a composite or a path (rectangles and images are the next
increment). It draws through `syrp_gfx::Graphics` and is not a UI component.

## Modules
| Module | What |
|---|---|
| `tree` | `Drawable` (drawing, bounds) and `DrawableComposite` |
| `shape` | `ShapeStyle`, `DrawablePath` |
| `extent` | the bounding box that measuring uses |
| `error` | `DrawableError` (`errors/drawable.toml`) |

## Ledger rows
juce_graphics/Drawable, juce_graphics/DrawableComposite, juce_graphics/DrawablePath,
juce_graphics/DrawableShape

## Invariants
- A point goes through the node's transform, then its parent's.
- `draw` leaves the state of the `Graphics` as it was, whatever happens.
- Opacity applies to the finished node: a layer is recorded only where two paints can overlap.
- `bounds` measures curves after the whole transform, so it is tight under rotation.

## Thread affinity
Plain values: any thread. Drawing allocates (strokes, faded fills), so not on the audio thread.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-drawable`; `cargo syrp wp check WP-3.1-09`.

## Syrp's choices (the public documentation is silent)
- A new shape is filled with opaque black and has no stroke.
- A path counts towards the bounds where its fill is invisible; an invisible stroke does not.
- A tiled fill that cannot be placed is an error from `draw`; everything else is still drawn.

## Known gaps
- `DrawableText` waits for WP-3.1-06's `TextLayout`; `DrawableButton` for `syrp-ui`.
- No listeners: a `Drawable` is a value, so its owner knows when it changes.
- Blend modes and luminance masks: `Graphics` layers only have an opacity so far.
- Clip paths, rectangles, images, colour replacement, hit testing, fitting into an area and SVG import are the next increments of WP-3.1-09.
