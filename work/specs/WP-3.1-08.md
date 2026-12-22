# WP-3.1-08: syrp-render-gpu: GPU renderer for the DisplayList on vello_gpu and wgpu

## Purpose
Wave 3.1 item 8: `syrp-render-gpu` from master plan §4.6, §5.7 and §8 (the default renderer once validated per platform). It implements the frozen `syrp_gfx_api::Renderer` trait (WP-0.2-07) with `vello_gpu` on `wgpu`, drawing a `DisplayList` into an **offscreen** texture and reading it back; drawing into a window surface needs the platform peers (WP-3.1-10 to 12) and is a later WP. It reuses `syrp-render-cpu`'s resource stores (`ImageStore`, `GlyphOutlines`) so callers fill one set of stores for either renderer, and its output is checked against `syrp-render-cpu` on the same lists. Model: design-heavy (Opus): GPU resource lifetime, readback and CPU/GPU agreement carry the risk. This WP creates `syrp-render-gpu`. Delivery: 3 PRs, each at most 1,200 changed lines (B1–B2, then B3–B4, then B5–B6).

## Behaviour
- B1. Device and renderer: `GpuContext::new(options) -> Result<GpuContext, GpuRenderError>` picks a `wgpu` adapter (backends and power preference from options; `force_fallback_adapter` allowed) and reports which adapter and backend it got; no adapter is a coded error, never a panic. `GpuRenderer::new(&GpuContext)` implements `Renderer`. `render(list, target)` draws into an offscreen texture of the target's physical size and, for a target made with `RenderTarget::with_pixels`, reads the result back into its buffer as premultiplied RGBA8 (the contract's layout), compositing source-over onto the existing pixels like `CpuRenderer` does. Errors use `SYRP-GFX-0250` to `SYRP-GFX-0299` in `errors/gfx.toml`, carried by `GpuRenderError`, which maps onto `RenderError::Backend` for the trait.
- B2. Op playback: every contract `Op` that `CpuRenderer` plays (fills, strokes with dashes, transforms, rect, path and mask clips, layers with opacity and blend modes, solid and gradient brushes) maps onto `vello_gpu`; open scopes close at the end, an unmatched `Pop` is ignored and an unknown op is skipped and counted in `RenderStats`, all exactly as WP-3.1-07 pinned them. Where `vello_gpu` cannot express an op (for example a blend mode it lacks), the renderer falls back for that layer by rendering it with `syrp-render-cpu` into an image and drawing that, and counts it in `RenderStats::cpu_fallbacks`; the crate `AGENTS.md` lists every such op.
- B3. Resources: images from `ImageStore` and glyph outlines from `GlyphOutlines` (both from `syrp-render-cpu`) are uploaded on first use and cached per `GpuRenderer` with a bounded size; `ImageStore` changes are picked up by handle generation, and a removed image is freed. Missing handles give the contract's `UnknownImage` and `UnknownFont`.
- B4. CPU/GPU agreement: a test suite renders WP-3.1-07's golden scenes with both renderers at 1x and 2x and compares them with the golden rule, with a looser budget (`per_channel = 2`, `max_ratio = 0.01`, Syrp's choice, pinned and listed); a scene outside it fails with a diff PNG and exit code 6. These tests need an adapter: when `GpuContext::new` finds none they print why and pass as skipped, so headless CI without a GPU stays green. Ask the PR manager (change request) to install a software Vulkan driver (Mesa lavapipe) on the Linux CI job so the suite really runs there; record the request in the PR.
- B5. Performance and threading: `GpuRenderer` is `Send`, rendering blocks the calling thread until readback completes, and a `render_async`-style split (`submit` then `read_back`) lets a caller overlap work. A benchmark (`criterion`, not run in CI) renders a 1,000-op list at 1920×1080 on both renderers and prints both times.
- B6. Docs: rustdoc with examples that skip gracefully without an adapter; crate `AGENTS.md` with the ledger row, the adapter rules, the CPU-fallback list, each `syrp_choice`, the pinned `vello_gpu` and `wgpu` versions (an upgrade re-runs B4 in its own PR) and known gaps (window surfaces, WebGL2/WebGPU in the browser).

## Not in this WP
Window surfaces and presentation (with the peers), web targets, CoreGraphics or Direct2D native renderers, and making GPU the default anywhere.

## Third-party crates (candidates)
The implementer verifies the current version, licence (against `deny.toml`'s allow list), maintenance and build needs of each before adding it, and records them in the crate `AGENTS.md`:
- `vello_gpu` (Apache-2.0 OR MIT; master plan §4.6 names 0.3): the renderer. Pin exactly.
- `wgpu` (Apache-2.0 OR MIT; §4.6 names 30): device, textures, readback. Pin to the version `vello_gpu` requires.
- `pollster` (Apache-2.0 OR MIT) if blocking on futures is needed.

## Crate setup
Create `crates/graphics/render-gpu/` with `Cargo.toml` (inherit `version`, `edition`, `rust-version`, `repository`, `authors`, `publish` from the workspace; `[lints] workspace = true`), `[package.metadata.syrp] layer = "L3"` and `wp = "WP-3.1-08"`, an `AGENTS.md` following `docs/agents/crate-agents-template.md`, and `src/lib.rs` with modules `context`, `renderer`, `resources` and `readback`. Dependencies: `syrp-gfx-api`, `syrp-render-cpu`, `syrp-geom`, `syrp-error`, `vello_gpu`, `wgpu` (explicit versions; list them in `deps_added`).
Licence: `license = "AGPL-3.0-only OR BUSL-1.1"`.

## Rules that apply to every WP
- Clean room: work only from this spec, the master plan (`docs/design/master-plan.md`) and public JUCE *documentation* for behaviour. Never fetch or recall JUCE source code.
- Name every test after the behaviour it proves, prefixed with its id, for example `b4_scene_07_matches_cpu_within_budget`.
- Run `cargo syrp wp show WP-3.1-08` first and `cargo syrp wp check WP-3.1-08` last. A PR is ready only when that command exits 0.
- Shared files (workspace `Cargo.toml`, CI, `deny.toml`) are not yours. If you need a new third-party dependency in `[workspace.dependencies]`, declare it with an explicit version in your crate's own `Cargo.toml` and list it in the PR front matter `deps_added`; the adversarial verifier reviews it.
