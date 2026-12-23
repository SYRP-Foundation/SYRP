# Lay out and fit text

Two recipes with `syrp-text`: a label in two fonts, and a text that has to fit in a box. Both
record their drawing in a `DisplayList`, which any Syrp renderer can play back.

You need `syrp-text`, `syrp-gfx`, `syrp-gfx-api` and `syrp-geom`. Every example on this page is
compiled and run by the tests of `syrp-text`.

| Your text | Use |
|---|---|
| has several fonts or colours, or needs a caret | `AttributedString` and `TextLayout` |
| has one font and must fit in a box | `GlyphArrangement::add_fitted_text` |
| is one line at a place you know | `GlyphArrangement::add_line_of_text` |

## A label in two fonts

1. Append each part of the text with its font and colour.
2. Lay it out in the width you have. Keep the layout until the text or the width changes.
3. Draw it in an area. The justification of the text places it there.

```rust
use syrp_geom::{Justification, Point, Rect};
use syrp_gfx::Graphics;
use syrp_gfx_api::{Colour, DisplayList};
use syrp_text::{AttributedString, Font, FontOptions, FontRegistry, TextLayout};

let name = Font::new(FontOptions::new().with_height(18.0).with_style("Bold"));
let value = Font::new(FontOptions::new().with_height(13.0));

let mut text = AttributedString::new();
text.append("Cutoff\n", &name, Colour::from_rgba(240, 240, 240, 255));
text.append("1.2 kHz", &value, Colour::from_rgba(150, 200, 255, 255));
text.set_justification(Justification::CENTRED);

let area = Rect::new(10.0, 10.0, 120.0, 60.0);
let layout = TextLayout::create(&text, area.width());
assert_eq!(layout.lines().len(), 2);

// The renderer finds typefaces in the same registry.
let fonts = FontRegistry::new();
let mut list = DisplayList::new();
let mut g = Graphics::new(&mut list, Rect::new(0, 0, 140, 80));
layout.draw(&mut g, &fonts, area);

// The glyph under the mouse, and the character it stands for.
let corner = layout.origin_in(area);
let mouse = Point::new(60.0, 25.0);
let glyph = layout.glyph_index_at(Point::new(mouse.x - corner.x, mouse.y - corner.y));
let _character = glyph.and_then(|index| {
    text.text()[layout.glyph(index)?.cluster()..].chars().next()
});

// A caret before "kHz".
let (x, y, height) = layout.caret_position("Cutoff\n1.2 ".len());
g.fill_rect(Rect::new(corner.x + x, corner.y + y, 1.0, height));
```

## Fit text in a box

`add_fitted_text` tries, in this order: as many lines as you allow and the height has room for,
squashing the text sideways down to a least scale, breaking long words, and an ellipsis.

```rust
use syrp_geom::{Justification, Rect};
use syrp_gfx::{Graphics, colours};
use syrp_gfx_api::DisplayList;
use syrp_text::{Font, FontOptions, FontRegistry, GlyphArrangement};

let font = Font::new(FontOptions::new().with_height(14.0));
let button = Rect::new(4.0, 4.0, 72.0, 32.0);

let mut glyphs = GlyphArrangement::new();
// At most 2 lines, and never narrower than 80 %.
glyphs.add_fitted_text(&font, "Reset all parameters", button, Justification::CENTRED, 2, 0.8);

let fonts = FontRegistry::new();
let mut list = DisplayList::new();
let mut g = Graphics::new(&mut list, Rect::new(0, 0, 80, 40));
g.set_colour(colours::WHITE);
glyphs.draw(&mut g, &fonts);

// Or as one path, to stroke it or to fill it with a gradient.
let _outline = glyphs.to_path();
```

## Check it

```sh
cargo syrp test --crate syrp-text
```

## Common errors

- **Text is laid out again for every repaint.** Shaping is the slow part. Keep the `TextLayout` or
  the `GlyphArrangement`, and draw that.
- **Clicks hit the wrong character.** `glyph_index_at` and `caret_position` work in the layout:
  subtract or add `origin_in(area)`, as above.
- **The renderer shows no text.** Draw with the `FontRegistry` that the renderer has.
- **The caret jumps in Hebrew or Arabic text.** It should: each caret is at the edge where its
  character starts to be read.
- **A label shows nothing at all.** Not even an ellipsis fits in the box.
