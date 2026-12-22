# WP-3.1-05: syrp-text: shaping, font features, bidi, line breaking and string measurement

## Purpose
Wave 3.1 item 5: the shaping half of `syrp-text` (master plan §4.7 and §5.7). It turns a string and a `Font` (WP-3.1-04) into positioned glyphs: shaping through `harfrust`, font features and variable-font settings applied, bidirectional reordering, grapheme-safe fallback runs from WP-3.1-04's `FallbackResolver`, line breaking, and string measurement. It covers what JUCE's documentation describes for `Font::getStringWidth`-style measurement, `FontFeatureSetting`, and the shaped and justified text that JUCE 8 and later lay out with HarfBuzz and SheenBidi. `AttributedString`, `TextLayout` and `GlyphArrangement` are WP-3.1-06, which builds on this. Model: design-heavy (Opus): shaping parity decides whether text goldens can pass. This WP extends `syrp-text` and adds the `shape`, `features`, `bidi` and `lines` modules; it never changes WP-3.1-04's modules except to re-export and to fix the known gaps listed below. Delivery: 3 PRs, each at most 1,200 changed lines (B1–B2, then B3–B4, then B5–B6).

## Behaviour
- B1. Shaping: `shape(font: &Font, text: &str, direction: Direction, script: Option<Script>, language: Option<&str>) -> ShapedRun` returns glyphs with cluster indices (byte offsets into `text`), advances and offsets in font units scaled to the font's size, after applying the font's features (B2) and variations. Text spanning several faces is split by `FallbackResolver` first and each run shaped with its own face; runs never split a grapheme cluster. Tests use fonts built with `write-fonts` with known `GSUB`/`GPOS` tables (a ligature, a kerning pair, a mark attachment) and check exact glyph ids and positions. Errors use `SYRP-TEXT-0050` to `SYRP-TEXT-0099` in `errors/text.toml`.
- B2. Font features (`#[doc(alias = "FontFeatureSetting")]`): `FontFeature { tag, value }` set on `FontOptions` (for example `liga` off, `smcp` on); features apply over the whole run, and the documented default features (`liga`, `kern`, `calt` and so on, as harfrust applies them) stay on unless disabled. Variable-font settings from WP-3.1-04 now also apply to advances and metrics (fixes WP-3.1-04's known gap), and `FallbackResolver` keeps the requested variations on the faces it returns (fixes the second known gap).
- B3. Bidi: paragraphs are split into directional runs with `unicode-bidi` (or `icu_properties`, whichever the implementer records), reordered visually per line, with mirrored glyphs for paired brackets; `Direction::Auto` takes the paragraph direction from the first strong character. Tests cover Hebrew and Arabic in a Latin paragraph, numbers inside right-to-left text, and nested embeddings.
- B4. Line breaking: `break_lines(&ShapedParagraph, max_width) -> Vec<Line>` breaks at Unicode line-break opportunities (`icu_segmenter`), never inside a cluster, falls back to a character break when one word is wider than the line, and keeps trailing spaces out of the measured width. Explicit newlines start new lines. Where JUCE's documentation leaves a rule open (for example whether a trailing space can hang past `max_width`), pin Syrp's rule with a `b4_..._syrp_choice` test and list it under "Open questions" in the crate `AGENTS.md`.
- B5. Measurement: `Font::string_width(&str) -> f32` and `Font::glyph_positions(&str)` (with `#[doc(alias = "getStringWidthFloat")]` and the matching JUCE names) use the shaper, so measured width equals the sum of shaped advances. Justification for a line: left, right, centred and justified (inter-word space distributed), as `JustifiedText`'s documentation describes, returning per-glyph x offsets.
- B6. Platform and docs: tests on Linux, macOS and Windows CI shape a Latin, a CJK and an Arabic string with the system's fallback fonts and check only invariants (clusters monotonic in logical order, no zero-advance base glyphs, width equals sum of advances), skipping with a message when a script has no font. Also fix the locale-fallback gap from the WP-3.1-04 review: a `zh-Hant-TW` locale must use an entry set with `set_script_fallback` for `zh-Hant`. Update the crate `AGENTS.md` with the ledger rows, shaping rules, each `syrp_choice` and known gaps.

## Not in this WP
`AttributedString`, `TextLayout`, `GlyphArrangement` and colour glyph layers (WP-3.1-06), text editing and caret movement (`syrp-ui`), hinting, vertical text (listed as a known gap), and text goldens against JUCE (they need the font corpus from WP-3.1-04's open question).

## Third-party crates (candidates)
The implementer verifies the current version, licence (against `deny.toml`'s allow list), maintenance and build needs of each before adding it, and records them in the crate `AGENTS.md`:
- `harfrust` (MIT; master plan §4.7 names 0.15): shaping, matching HarfBuzz semantics.
- `icu_segmenter` and `icu_properties` (Unicode-3.0; §4.7 names 2.4): line breaks, grapheme clusters, bidi classes.
- `unicode-bidi` (MIT OR Apache-2.0; §4.7 names 0.3): the bidi algorithm, unless `icu_properties` covers it.
- `parley` (Apache-2.0 OR MIT; §4.7 names 0.12) may be used internally for line breaking if it fits the API above; record the choice. Syrp's public types never expose parley's.

## Open questions (for the spec room and the maintainer)
- JUCE 8 ships its own HarfBuzz; harfrust tracks HarfBuzz 15.0.0. Small shaping differences may appear in goldens. Record any found by parity scenarios as known gaps rather than patching around them.

## Crate setup
Add modules `shape`, `features`, `bidi` and `lines` to `crates/graphics/text/src/lib.rs`. Dependencies: the crates above (explicit versions; list them in `deps_added`).

## Rules that apply to every WP
- Clean room: work only from this spec, the master plan (`docs/design/master-plan.md`) and public JUCE *documentation* for behaviour. Never fetch or recall JUCE source code.
- Name every test after the behaviour it proves, prefixed with its id, for example `b3_try_push_fails_when_full`.
- Run `cargo syrp wp show WP-3.1-05` first and `cargo syrp wp check WP-3.1-05` last. A PR is ready only when that command exits 0.
- Shared files (workspace `Cargo.toml`, CI, `deny.toml`) are not yours. If you need a new third-party dependency in `[workspace.dependencies]`, declare it with an explicit version in your crate's own `Cargo.toml` and list it in the PR front matter `deps_added`; the adversarial verifier reviews it.
