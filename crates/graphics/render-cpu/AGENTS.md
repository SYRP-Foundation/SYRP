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
| `convert` | Contract types to `kurbo`/`peniko` types; what a degenerate gradient paints |
| `error` | `CpuRenderError` (`SYRP-GFX-0200` to `0249`) and its mapping onto `RenderError` |

## Ledger rows
juce_graphics/LowLevelGraphicsContext, juce_graphics/LowLevelGraphicsSoftwareRenderer

## Invariants
- No list makes `render` panic, hang or run out of memory. `tests/b2_hostile.rs` fuzzes this with
  every `f32` magnitude; run it with `PROPTEST_CASES=60000` in release after touching `lower`.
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

## Open questions (Syrp's choices; the public documentation is silent)
Each is pinned by a `*_syrp_choice` test.
- Strokes are at least 0.25 physical pixels wide, measured along the direction the transform
  stretches most; a stroke of width 0 draws nothing.
- Blend modes see what the same list has drawn, not what the target held before.
- A gradient without extent (equal ends, radius 0) paints its last stop.
- Shapes and transforms that are not finite, and transforms that flatten everything, draw nothing;
  as clips they hide everything.
- An unmatched `Pop` is ignored.
- A stroke that needs more than 200,000 dashes (fewer when it is wide) is drawn solid. Curves with
  an end or control point more than 1,000,000 pixels out are drawn as lines, and strokes are at most that wide.

## Known gaps
- Images, clip masks (B3) and glyphs (B4) are the next increment: until then no handle resolves, so
  those ops fail with `UnknownImage` or `UnknownFont`.
- B5 (gradient and clip-edge settings), B6 (goldens) and B7 (cross-check, bench) follow.
- A side may be at most 65,408 pixels, the backend's limit; render larger images in tiles.
- Filters such as drop shadow and glow are not in the frozen display-list contract yet.
