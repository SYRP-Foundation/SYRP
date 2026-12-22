# syrp-dsp-filters

## Purpose
Layer L3: the filters of JUCE's `juce_dsp` (master plan §4.9; WP-2.1-11) on `syrp-dsp-core`'s
processor model. Done: IIR coefficients, designs and filter (B1).

## Ledger rows
juce_dsp/dsp::IIR::Coefficients, juce_dsp/dsp::IIR::ArrayCoefficients,
juce_dsp/dsp::IIR::Filter

## Invariants
- ADR 0003: no public fields; filters are generic over `S: DspSample`, one channel per lane.
  Every pack path gives the scalar path's bits: plain `*`, `+`, `-` in the same order, no
  `mul_add`.
- Designs are computed in `f64` from the analogue prototype by the pre-warped bilinear
  transform and rounded to `T` once. Bad parameters are a `FilterError`, never a clamp.
- `IirCoefficients` is `Copy` with inline storage (order at most 16) and `a0 = 1`, and
  `IirFilter` keeps its state inline, so a published order change never allocates.
- `CoefficientsPublisher` gives each filter its own `syrp_rt::RtHandoff` of an `Arc`. The
  audio thread swaps with one atomic operation; the publisher frees what was replaced.
- `process` copies a non-replacing input to the output and works in place; channels beyond
  `LANES` are not filtered (use `ProcessorDuplicator`). Bypassed filters output their input
  and keep their state running.
- Kernels reached from `dispatch!` are `#[inline(always)]`.

## Open questions
The designs, their arguments and the filter structures were checked against JUCE's class
reference pages (2026-12-22). Those pages are silent on the following, which are Syrp's
choices for the parity harness to confirm:
- `make_band_pass` has unit peak gain (not a peak of `q`), gain factors are linear, array
  layout is `b` then `a` scaled to `a0 = 1` (`b1_design_conventions_syrp_choice`).
- `phase_for_frequency` is in radians, negative for lag.
- Default coefficients pass audio unchanged, where JUCE's give silence (deliberate).
- Bypassed behaviour, and the 1e-20 threshold of `snap_to_zero`.

## Thread affinity
Any thread. RT-safe: `process`, `process_sample`, `reset`, `snap_to_zero`,
`update_coefficients`, `CoefficientsSource::{current, latest}`, every `make_*` design and all
accessors. Not RT-safe: building a filter or source, `CoefficientsPublisher` methods, and
dropping any of them.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-dsp-filters
cargo syrp wp check WP-2.1-11
```
Responses are checked with the `filter` profile (±0.01 dB, ±0.1°, 20 Hz to 20 kHz, three
sample rates). RT tests install `syrp_rt::GuardedAllocator`.

## Known gaps
FIR (B2), `FilterDesign` (B3), TPT and state-variable filters (B4), Linkwitz-Riley, ladder and
ballistics (B5) and `DelayLine` (B6) arrive in later increments of WP-2.1-11.
