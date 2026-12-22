# syrp-dsp-filters

## Purpose
Layer L3: the filters of JUCE's `juce_dsp` (master plan §4.9; WP-2.1-11) on `syrp-dsp-core`'s
processor model. Done: IIR (B1) and FIR (B2) coefficients and filters,
`FilterDesign` (B3),
TPT state-variable and first-order filters and the legacy
`StateVariableFilter` (B4), Linkwitz-Riley, ladder and
ballistics (B5), `DelayLine` (B6).

## Ledger rows
juce_dsp/dsp::IIR::Coefficients, juce_dsp/dsp::IIR::ArrayCoefficients,
juce_dsp/dsp::IIR::Filter, juce_dsp/dsp::FIR::Coefficients, juce_dsp/dsp::FIR::Filter,
juce_dsp/dsp::FilterDesign, juce_dsp/dsp::StateVariableTPTFilter,
juce_dsp/dsp::FirstOrderTPTFilter, juce_dsp/dsp::StateVariableFilter::Filter,
juce_dsp/dsp::StateVariableFilter::Parameters, juce_dsp/dsp::LinkwitzRileyFilter,
juce_dsp/dsp::LadderFilter, juce_dsp/dsp::BallisticsFilter, juce_dsp/dsp::DelayLine,
juce_dsp/dsp::DelayLineInterpolationTypes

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
- `FirFilter` reserves history for `max_state_size` taps when built; the publisher rejects a
  longer set (`SYRP-DSP-0008`), so a swap never allocates. The history is stored twice so the
  dot product reads one contiguous window; eight partial sums keep it vectorisable and
  independent of the lane count.
- `FilterDesign` computes in `f64`; FIR results are exactly symmetric; orders are capped at
  16,384 (least squares 2,048, equiripple 4,094). The equiripple method is a Remez exchange in
  `t = cos²ω` for the smallest tap count.
- IIR designs meet the passband edge exactly (Chebyshev II: the stopband edge) with the lowest
  order, sections ordered from low to high Q, each with unit DC gain except the last section of
  an even-order equiripple passband.
- `process` copies a non-replacing input to the output and works in place; channels beyond
  `LANES` are not filtered (use `ProcessorDuplicator`). Bypassed filters output their input
  and keep their state running.
- The TPT filters (Zavalishin) keep one integrator state per pack of channels, allocated in
  `prepare`; channel `c` is lane `c % LANES` of pack `c / LANES`. Their parameters clamp instead
  of failing (cutoff 0.001 Hz to 0.499 of the rate), because they may change every sample.
- Linkwitz-Riley always computes both bands; its all-pass is the closed form of their sum.
- The ladder solves its loop without a delay, then saturates the loop input with
  `FastMathApproximations::tanh`; cutoff and resonance glide per pack.
- `DelayLine`: a delay is a kernel of up to 4 taps (plus one feedback term for Thiran) computed
  in `f64` when it changes; the read pointer moves only on a pop that updates it.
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
- FIR: `normalise` divides by the sum of the squared taps (not its root); the filter reports
  latency 0 and the taps report `order / 2` when linear phase
  (`b2_normalise_and_latency_syrp_choice`).
- `FilterDesign` (`b3_fir_conventions_syrp_choice`, `b3_iir_conventions_syrp_choice`):
  `frequency` is the middle of the transition band; the window method does not rescale to unit
  DC gain; Kaiser's published length and `beta` formulas; spline transition = `sinc^p`; least
  squares adds a 1e-13 ridge; even-order equiripple passbands peak at 0 dB; the polyphase
  delayed path starts with a pure one-sample delay section.
- TPT defaults (low-pass, 1 kHz, Q 0.707) and clamping; the band-pass peaks at Q.
  Linkwitz-Riley starts at 2 kHz, low-pass.
- Ladder: topology and saturation curve, 50 ms linear glide, band-pass mixes with a peak of 1,
  passband loss with resonance, defaults (LPF12, 200 Hz). Ballistics: a time is one time
  constant (63.2 %, of the square for RMS), RMS output is the root, defaults 1 ms and 100 ms.
- `DelayLine` (`b6_syrp_choices_rounding_clamping_and_latency`): delays clamp, `None` rounds to
  nearest, no type adds latency, Thiran keeps its all-pass delay in 0.618..1.618 where it can.

## Thread affinity
Any thread. RT-safe: `process`, `process_sample`, `reset`, `snap_to_zero`,
`update_coefficients`, `CoefficientsSource::{current, latest}`, every `make_*` design,
`set_coefficients` with an existing source that fits, and all accessors. Not RT-safe: building a filter, source or
`FilterDesign`, `CoefficientsPublisher` methods, `prepare`,
`DelayLine::set_maximum_delay_in_samples`, and dropping any of them.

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
None against the WP. The parity scenarios for the `filter` and `nonlinear` profiles need the
harness (WP-0.1-11).
