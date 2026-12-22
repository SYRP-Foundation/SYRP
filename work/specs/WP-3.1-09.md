# WP-3.1-09: syrp-drawable: the Drawable tree and SVG import through usvg

## Purpose
Wave 3.1 item 9: `syrp-drawable` from master plan §5.2 (L3 Graphics) and §4.6, covering JUCE's `Drawable` family (`DrawableComposite`, `DrawablePath`, `DrawableShape`, `DrawableImage`, `DrawableRectangle`) and its SVG loading (`Drawable::createFromSVG` and friends) as their documentation describes them. The tree draws through the `syrp-gfx` `Graphics` front-end (WP-3.1-01), uses `syrp-gfx` fills and strokes (WP-3.1-02) and `syrp-image` images (WP-3.1-03). SVG is parsed with `usvg` (§4.6 decides: reuse usvg, never a hand-written SVG parser). It is headless: a `Drawable` is data plus a `draw(&mut Graphics, transform, opacity)` call, not a UI component; `syrp-ui` wraps it later. Model: Sonnet is enough for the tree, but B4 (SVG mapping) is design-heavy, so the card is Opus. This WP creates `syrp-drawable`. Delivery: 3 PRs, each at most 1,200 changed lines (B1–B2, then B3–B4, then B5–B6).

## Behaviour
- B1. Tree (`#[doc(alias = "Drawable")]`): an enum-free node type `Drawable` with kinds `Composite`, `Path`, `Rectangle`, `Image`; each node has an optional name, a transform, an opacity and an optional clip path. `DrawableComposite` holds ordered children and an optional bounding box; `draw` visits children in order. `bounds()` returns the transformed drawn bounds (strokes included). `replace_colour(from, to) -> bool` walks the tree and swaps matching solid fills and strokes, as JUCE's `replaceColour` documentation describes. `clone` is deep. Errors use `SYRP-DRAWABLE-0001` to `SYRP-DRAWABLE-0049` in a new `errors/drawable.toml`.
- B2. Shapes (`#[doc(alias = "DrawableShape")]`): `DrawablePath` and `DrawableRectangle` (with corner radii) carry a fill (`FillType`) and an optional stroke (`PathStrokeType` plus `FillType`, dash pattern allowed); `DrawableImage` carries an `Image`, an opacity and an overlay colour, drawn into a target parallelogram. Tests draw each kind into the CPU renderer when it is on main (WP-3.1-07), or into a recording `Graphics` that logs calls otherwise, and compare against expected call logs.
- B3. Hit testing: `hit_test(point) -> bool` on paths (fill or stroke area), rectangles and images (inside the drawn area), and composites (any child, top-most first). `find_by_name(&str)` returns the first match in draw order.
- B4. SVG import (`#[doc(alias = "createFromSVG")]`): `Drawable::from_svg(&[u8]) -> Result<Drawable, DrawableError>` and `from_svg_file(&File)` parse with `usvg` and map its tree onto B1-B2: groups to composites (with their transform, opacity and clip paths), paths with fills and strokes (linear and radial gradients mapped to `ColourGradient`, including spread modes the gradient type supports; unsupported ones become the nearest supported form and are listed), embedded raster images to `DrawableImage`, and text to paths (usvg's text-to-path conversion; no live text). Malformed SVG is a coded error, never a panic. A corpus of 15 small hand-written SVGs in `tests/svg/` (each under 2 KB, written for this WP) covers each mapping; a fuzz target (`cargo fuzz` or `proptest` on random bytes) checks that parsing never panics.
- B5. Bounds and fitting: `draw_within(&mut Graphics, area, placement: RectanglePlacement, opacity)` scales the drawable's bounds into `area` as `RectanglePlacement`'s documentation describes, and `outline_as_path()` returns the union outline of all shapes (used for hit testing and for icons).
- B6. Docs: update the crate `AGENTS.md` with the ledger rows, the SVG mapping table (which SVG features map, which are dropped or approximated), each `syrp_choice` and known gaps (for example `DrawableText`, which waits for WP-3.1-06's `TextLayout`, filters, and animations).

## Not in this WP
`DrawableText` and `DrawableButton` (after WP-3.1-06 and `syrp-ui`), SVG filters and animation, writing SVG, and `Component`-based drawable views.

## Third-party crates (candidates)
The implementer verifies the current version, licence (against `deny.toml`'s allow list), maintenance and build needs of each before adding it, and records them in the crate `AGENTS.md`:
- `usvg` (Apache-2.0 OR MIT; master plan §4.6 names 0.49): SVG parsing and simplification. Turn off default features that pull system font loading if possible, and record which remain.

## Open questions (for the spec room and the maintainer)
- usvg's text-to-path needs fonts. If it pulls `fontdb` and system fonts, decide whether to feed it `syrp-text`'s collection instead; record the choice.

## Crate setup
Create `crates/graphics/drawable/` with `Cargo.toml` (inherit `version`, `edition`, `rust-version`, `repository`, `authors`, `publish` from the workspace; `[lints] workspace = true`), `[package.metadata.syrp] layer = "L3"` and `wp = "WP-3.1-09"`, an `AGENTS.md` following `docs/agents/crate-agents-template.md`, and `src/lib.rs` with modules `tree`, `shape`, `image`, `hit`, `svg` and `fit`. Workspace members are globbed, so no root edit is needed. Dependencies: `syrp-gfx`, `syrp-gfx-api`, `syrp-image`, `syrp-io`, `syrp-error` and `usvg` (explicit versions; list them in `deps_added`).
Licence: `license = "AGPL-3.0-only OR BUSL-1.1"`.

## Rules that apply to every WP
- Clean room: work only from this spec, the master plan (`docs/design/master-plan.md`) and public JUCE *documentation* for behaviour. Never fetch or recall JUCE source code.
- Name every test after the behaviour it proves, prefixed with its id, for example `b3_try_push_fails_when_full`.
- Run `cargo syrp wp show WP-3.1-09` first and `cargo syrp wp check WP-3.1-09` last. A PR is ready only when that command exits 0.
- Shared files (workspace `Cargo.toml`, CI, `deny.toml`) are not yours. If you need a new third-party dependency in `[workspace.dependencies]`, declare it with an explicit version in your crate's own `Cargo.toml` and list it in the PR front matter `deps_added`; the adversarial verifier reviews it.
