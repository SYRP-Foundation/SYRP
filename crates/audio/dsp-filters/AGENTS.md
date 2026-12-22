# syrp-dsp-filters

## Purpose
Layer L3: the filters of JUCE's `juce_dsp` (master plan §4.9; WP-2.1-11) on `syrp-dsp-core`'s
processor model. Done: IIR coefficients and designs (B1, first part).

## Ledger rows
juce_dsp/dsp::IIR::Coefficients, juce_dsp/dsp::IIR::ArrayCoefficients

## Invariants
- ADR 0003 D3: no public fields.
- Designs are computed in `f64` from the analogue prototype by the pre-warped bilinear
  transform and rounded to `T` once. Bad parameters are a `FilterError`, never a clamp.
- `IirCoefficients` is `Copy` with inline storage (order at most 16) and `a0 = 1`, so designing
  one never allocates and its size never depends on the order.

## Open questions
The designs, their arguments and the filter structures were checked against JUCE's class
reference pages (2026-12-22). Those pages are silent on the following, which are Syrp's
choices for the parity harness to confirm:
- `make_band_pass` has unit peak gain (not a peak of `q`), gain factors are linear, array
  layout is `b` then `a` scaled to `a0 = 1` (`b1_design_conventions_syrp_choice`).
- `phase_for_frequency` is in radians, negative for lag.
- Default coefficients pass audio unchanged, where JUCE's give silence (deliberate).

## Thread affinity
Any thread. RT-safe: everything (nothing here allocates, locks or does I/O).

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-dsp-filters
cargo syrp wp check WP-2.1-11
```
Responses are checked with the `filter` profile (±0.01 dB, ±0.1°, 20 Hz to 20 kHz, three
sample rates).

## Known gaps
`IirFilter` (B1), FIR (B2), `FilterDesign` (B3), TPT and state-variable filters (B4), Linkwitz-Riley, ladder and
ballistics (B5) and `DelayLine` (B6) arrive in later increments of WP-2.1-11.
