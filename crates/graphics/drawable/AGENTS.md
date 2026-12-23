# syrp-drawable

## Purpose
Layer L3. JUCE's `Drawable` family as a tree of plain values: a `Drawable` has a name, transform,
opacity and clip path, and is one of four kinds. It draws through `syrp_gfx::Graphics` and is not
a UI component. SVG documents are parsed with `usvg` and become such trees.

## Modules
| Module | What |
|---|---|
| `tree` | `Drawable` (drawing, bounds, colours, images) and `DrawableComposite` |
| `shape` | `ShapeStyle`, `DrawablePath`, `DrawableRectangle` |
| `image` | `DrawableImage`, and `onto`, the rectangle-to-parallelogram transform |
| `hit` | `hit_test`, `find_by_name` |
| `fit` | `draw_within`, `set_transform_to_fit`, `outline_as_path` |
| `extent` | the bounding box that measuring uses |
| `svg` | `Drawable::from_svg`, `from_svg_file`, `SvgOptions`, `SvgImport`, `SvgLoss` |
| `svg::guard` | counts the stack that parsing needs, and provides it |
| `svg::convert`, `svg::paint` | from usvg's tree to drawables; colours and gradients |
| `svg::fonts`, `svg::resources` | fonts from `syrp-text`; which images may be loaded |
| `error` | `DrawableError` (`errors/drawable.toml`) |

## Ledger rows
juce_graphics/Drawable, juce_graphics/DrawableComposite, juce_graphics/DrawablePath,
juce_graphics/DrawableShape, juce_graphics/DrawableImage, juce_graphics/DrawableRectangle,
juce_graphics/SVGParser

## Invariants
- A point goes through the composite's placement, then the node's transform, then its parent's.
  The clip path is in the node's own coordinates.
- `draw` leaves the state of the `Graphics` as it was, whatever happens.
- Opacity applies to the finished node: a layer is recorded only where two paints can overlap.
- `bounds` measures curves after the whole transform, so it is tight under rotation.
- Images are recorded with the handle that `syrp_image::ImageRegistry` gives the same pixels
  (`Image::data_id`); a test pins that they agree.
- A document never makes a panic or a stack overflow. usvg recurses without a limit through
  patterns, markers, masks, clip paths and filters that refer to each other, so `svg::guard`
  bounds the levels first and runs the parser on a thread with that much stack. The tree that
  comes out has at most 128 levels, because every later walk uses the caller's stack.
- Only `import_file` reads files, and only from the directory of the SVG file or below it.

## SVG mapping
| SVG | Drawable |
|---|---|
| document | composite; its content area is the document's size; what lies outside is not cut off |
| `g`, `use`, `symbol`, `svg`, `switch`, `a` | composite with the transform, opacity and clip path; usvg drops groups that do nothing |
| `path` and the basic shapes | `DrawablePath`, with the fill rule |
| stroke | width, cap, join, mitre limit, dashes; `arcs` and `miter-clip` joins become mitres |
| `paint-order` with the stroke first | composite of two paths |
| linear gradient | exact, also under a skew |
| radial gradient | exact; an ellipse becomes a path in the gradient's coordinates with a transform |
| `fr` | exact, by moving the stops |
| `spreadMethod` | exact: the stops are written out over the shape, up to 64 repeats, else `pad` and listed |
| `clipPath` | clip path; several shapes are united; a clipped clip path becomes a composite in a composite |
| `image` with PNG, JPEG, GIF, WebP | composite with a `DrawableImage` |
| `image` with SVG | composite cut to the size of that document; three deep at most |
| `text` | paths, with the fonts of `SvgOptions` |
| `style`, CSS, inheritance, `marker` | resolved by usvg |
| `id` | the name |
| filter, mask, blend mode, pattern | left out and listed |
| focal point, `linearRGB` gradient, clip path on a shape in a clip path | drawn without it and listed |
| animation, script, links | left out |

## Third-party crates
- `usvg` 0.51 (Apache-2.0 OR MIT), default features off, `text` on. Its font lookup is a trait,
  so `syrp-text`'s `FontCollection` supplies the fonts and `fontdb` is not built.
- `imagesize` 0.15 (MIT), which usvg uses too: finds images that usvg would drop silently.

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
- Text looks for its families in order, then for the default sans serif, then for the serif.
- SVGZ is refused, because unpacking it has no size limit.
- Images outside the SVG file's directory, and any address on the web, are left out and listed.
- One document may have 8 million path points and 64 million image pixels.

## Known gaps
- `DrawableText` waits for WP-3.1-06's `TextLayout`; `DrawableButton` for `syrp-ui`.
- No listeners: a `Drawable` is a value, so its owner knows when it changes.
- Blend modes and luminance masks: `Graphics` layers only have an opacity so far.
- Time to parse has no limit: markers on the paths of other markers multiply (five levels of
  twelve take seconds). Import files that you do not trust where a long wait does no harm.
- The instances of variable fonts are not applied to SVG text; it uses the default instance.
- With `import_file`, a file could change between the check of its path and the read.
