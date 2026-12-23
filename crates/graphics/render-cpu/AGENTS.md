# syrp-render-cpu

## Purpose
The reference renderer (master plan §4.6, §5.7; ADR 0004 is normative): `CpuRenderer` implements
`syrp_gfx_api::Renderer` by playing a `DisplayList` into a premultiplied RGBA8 `RenderTarget` with
`vello_cpu`. It has the role of JUCE's `LowLevelGraphicsSoftwareRenderer`. Goldens and headless
renders use it.

## Modules
| Module | What |
|---|---|
| `renderer` | `CpuRenderer`, `RenderMode`, `RenderStats`; owns the backend context it reuses |
| `lower` | One walk over the ops: scopes, transforms, strokes, and the guards for unusable numbers |
| `images` | `ImageStore`: checked, premultiplied pixels by `ImageHandle` |
| `glyphs` | `GlyphOutlines`, the trait fonts come in by, and the LRU cache in front of it |
| `choices` | `GradientSpace` and `ClipEdges`, the settings whose defaults follow JUCE |
| `golden` | Feature `golden`: tolerance comparison with PNG files, diff pictures, updates |
| `convert` | Contract types to `kurbo`/`peniko` types; what a degenerate gradient paints |
| `error` | `CpuRenderError` (`SYRP-GFX-0200` to `0249`) and its mapping onto `RenderError` |

## Ledger rows
juce_graphics/LowLevelGraphicsContext, juce_graphics/LowLevelGraphicsSoftwareRenderer

## Invariants
- No list makes `render` panic, hang or run out of memory. `tests/b2_hostile.rs` fuzzes this with
  every `f32` magnitude; after touching `lower`, run it in release with `PROPTEST_CASES=60000` and
  `CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true`, or it misses overflows inside the backend.
- A failed render leaves the target alone: ops are recorded first, pixels are written last.
- `Deterministic` is one thread, the `u8` pipeline and the baseline SIMD level. Never compare
  renders by hash: SIMD families differ by one unit (ADR 0004).
- `vello_cpu` is pinned with `=`. An upgrade may move pixels, so it gets its own PR, which also
  regenerates every golden.
- Strokes are lowered in a space of about one unit per pixel, because the backend derives its curve
  tolerance from two of the transform's four coefficients and is too coarse under rotation.
- The crate depends on the contract, `syrp-geom` and `syrp-error` only: never on `syrp-gfx`,
  `syrp-image` or `syrp-text`.

## Thread affinity
Any thread; not real-time safe (it allocates). `Fast { threads }` starts its workers at the first
render and keeps them until the renderer is dropped.

## Stability
experimental

## How to test
`cargo syrp test --crate syrp-render-cpu`; `cargo syrp wp check WP-3.1-07`.

Goldens: `tests/goldens/<scene>@<scale>x.png`, drawn from `tests/scenes/mod.rs`. A mismatch writes
`<scene>@<scale>x.diff.png` and `.actual.png` to `target/tmp/golden-diffs/`. After an intended
change, run `SYRP_UPDATE_GOLDENS=1 cargo test -p syrp-render-cpu --test b6_goldens`, look at every
changed file, and commit them in a PR that says why they moved.

Cross-check: `tests/b7_cross_check.rs` draws every scene with `tiny-skia` too (`tests/oracle/`), a
test-only renderer that is never a backend, and compares within 32 steps and 2% of the pixels. It
runs with `ClipEdges::Smooth`, because the oracle's clips have smooth edges.

What JUCE 9.0.4 drew for `parity/scenarios/gfx/render/` (Linux, issue #446) is in
`tests/observed/render.json`; `tests/b5_choices.rs` compares the defaults with it.

Times: `cargo bench -p syrp-render-cpu` (per scene, 1x and 2x). Nothing gates on them.

## Open questions (Syrp's choices; the public documentation is silent)
Each is pinned by a `*_syrp_choice` test.
- Strokes are at least 0.25 physical pixels wide, measured along the direction the transform
  stretches most; a stroke of width 0 draws nothing.
- Blend modes see what the same list has drawn, not what the target held before.
- A gradient without extent (equal ends, radius 0) paints its last stop.
- Shapes and transforms that are not finite, and transforms that flatten everything, draw nothing;
  as clips they hide everything.
- An unmatched `Pop` is ignored.
- A stroke that needs more than 30,000 dashes and gaps (fewer when it is wide) is drawn solid. Curves with
  an end or control point more than 1,000,000 pixels out are drawn as lines, and strokes are at most that wide.
- An overlap below a thousandth of a pixel does not count as touching a pixel when a rectangular
  clip takes whole pixels (`ClipEdges::WholePixels`).
- Image quality: `Low` is nearest neighbour, `Medium` bilinear, `High` the backend's bicubic. An
  image that lands exactly on whole pixels is copied, whatever the quality.
- With `FILL_DESTINATION` the image is cut at the destination rectangle.
- Clip masks are sampled bilinearly; outside the mask image nothing shows. A layer under a mask is
  masked once, as a whole.
- The clip masks of one render have a budget: 2^29 bytes, at one byte per target pixel and mask, and
  2^27 pixels covered by mask images. At 1920 x 1080 that is 258 small masks or 64 that cover the
  target. 16 masks always fit. The backend keeps masks until the render ends, so closed ones count
  too. A mask over that budget hides everything in its scope.
- Glyphs are filled one by one, unhinted and at fractional positions, so translucent glyphs that
  overlap add up. The brush spans the whole run.

## Observed in JUCE 9.0.4, so the defaults do the same
- Gradients mix colour and alpha separately (`GradientSpace::Straight`).
- Under a move or a scale a rectangular clip takes every pixel it touches, in full
  (`ClipEdges::WholePixels`); under any rotation, a quarter turn too, its edges are smooth.

## Known gaps
- Four of the 16 recorded cases are further from JUCE than the scenarios' 2 steps: smooth clip edges
  (`quarter_turn` 3, `rotated` 21) and gradients (`faint_red_to_green` 3,
  `radial_red_to_clear_blue` 4). The coverage and gradient rounding is the backend's.
- `syrp-text` has no `GlyphOutlines` adapter yet; it goes where the two crates meet.
- Images shrunk to less than half their size alias.
- A golden mismatch makes `cargo syrp test` exit with 1, not 6: the CLI does not yet look for
  `SYRP-GFX-0204` in the test output, and it belongs to another WP. #397 changes that; drop this
  line once it has merged.
- A side may be at most 65,408 pixels, the backend's limit; render larger images in tiles.
- Filters such as drop shadow and glow are not in the frozen display-list contract yet.
