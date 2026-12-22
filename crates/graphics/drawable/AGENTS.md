# syrp-drawable

## Purpose
Layer L3. JUCE's `Drawable` family as a tree of plain values: a `Drawable` has a name, transform,
opacity and clip path, and is one of four kinds. It draws through `syrp_gfx::Graphics` and is not
a UI component.

## Modules
| Module | What |
|---|---|
| `tree` | `Drawable` (drawing, bounds, colours, images) and `DrawableComposite` |
| `shape` | `ShapeStyle`, `DrawablePath`, `DrawableRectangle` |
| `image` | `DrawableImage`, and `onto`, the rectangle-to-parallelogram transform |
| `hit` | `hit_test`, `find_by_name` |
| `fit` | `draw_within`, `set_transform_to_fit`, `outline_as_path` |
| `extent` | the bounding box that measuring uses |
| `error` | `DrawableError` (`errors/drawable.toml`) |

## Ledger rows
juce_graphics/Drawable, juce_graphics/DrawableComposite, juce_graphics/DrawablePath,
juce_graphics/DrawableShape, juce_graphics/DrawableImage, juce_graphics/DrawableRectangle

## Invariants
- A point goes through the composite's placement, then the node's transform, then its parent's.
  The clip path is in the node's own coordinates.
- `draw` leaves the state of the `Graphics` as it was, whatever happens.
- Opacity applies to the finished node: a layer is recorded only where two paints can overlap.
- `bounds` measures curves after the whole transform, so it is tight under rotation.
- Images are recorded with the handle that `syrp_image::ImageRegistry` gives the same pixels
  (`Image::data_id`); a test pins that they agree.

## Thread affinity
Plain values: any thread. Drawing allocates (strokes, faded fills), so not on the audio thread.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-drawable`; `cargo syrp wp check WP-3.1-09`.

## Syrp's choices (the public documentation is silent)
- A new shape is filled with opaque black and has no stroke.
- A clip path is a `Path`, not another drawable.
- An empty clip path hides everything, and bounds are cut down to the clip's box.
- A path counts towards the bounds where its fill is invisible; an invisible stroke does not.
- `replace_colour` compares alpha too, keeps the fill's opacity, and leaves gradients, tiled
  images and overlays alone.
- A hit needs visible paint; an image is hit anywhere in its box; opacity makes no difference.
- `draw_within` and `set_transform_to_fit` fit what is drawn, not the content area.
- `outline_as_path` turns subpaths so that they add up, and ignores clip paths. There are no
  boolean path operations, so shapes that cross themselves can lose a part.
- An image's opacity fades its overlay as well.
- Without a content area a composite's bounding box has no effect.
- A tiled fill that cannot be placed is an error from `draw`; everything else is still drawn.

## Known gaps
- `DrawableText` waits for WP-3.1-06's `TextLayout`; `DrawableButton` for `syrp-ui`.
- No listeners: a `Drawable` is a value, so its owner knows when it changes.
- Blend modes and luminance masks: `Graphics` layers only have an opacity so far.
- SVG import is the next increment of WP-3.1-09.
