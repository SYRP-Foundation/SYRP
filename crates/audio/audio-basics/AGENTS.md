# syrp-audio-basics

## Purpose
Layer L3 audio basics (master plan §5.2, ADR 0003). `AudioBuffer<T>` is the owned planar
buffer for `f32`/`f64` (JUCE's `AudioBuffer`); it lends `syrp-audio-api` views. `vector_ops`
covers JUCE's `FloatVectorOperations`. `control` holds control-rate DSP and `voice` the
`VoicePool`. `convert` covers JUCE's `AudioData`: packed sample formats to and from planar
blocks, and interleaving. `iir` designs and runs second-order filters, and `reverb` is a stereo
room reverb. `sources` is the pull-based `AudioSource` family. `channel_set` adds the parts of JUCE's `AudioChannelSet` that the
frozen `syrp-audio-api` `ChannelSet` lacks, as free functions.

Module and bench owners:

| Path | Owner |
|---|---|
| `src/buffer.rs`, `src/vector_ops.rs`, `benches/buffer.rs`, `tests/buffer.rs` | WP-2.1-01 |
| `src/control/`, `benches/control.rs` (stub until it lands) | WP-2.1-03 |
| `src/voice/`, `benches/voice_pool.rs` (stub until it lands) | WP-2.1-05 |
| `src/convert/`, `src/channel_set.rs`, `tests/convert*.rs`, `tests/channel_set.rs`, `benches/convert.rs` | WP-2.1-02 |
| `src/interpolators.rs`, `src/iir.rs`, `src/reverb.rs` and their `tests/` files | WP-2.1-16 |
| `src/sources/`, `tests/sources.rs`, `tests/mixer_source.rs`, `tests/resampling_source.rs` | WP-2.1-04 |

WP-2.1-03 and WP-2.1-05 add their own `tests/control.rs` and `tests/voice_pool.rs`.

## Ledger rows
juce_audio_basics/GenericInterpolator, juce_audio_basics/Interpolators (WP-2.1-16 B1–B2).
juce_audio_basics/IIRCoefficients, juce_audio_basics/IIRFilter, juce_audio_basics/IIRFilterBase,
juce_audio_basics/SingleThreadedIIRFilter, juce_audio_basics/Reverb (WP-2.1-16 B3–B4).
juce_audio_basics/AudioBuffer, juce_audio_basics/FloatVectorOperations (WP-2.1-01).
juce_audio_basics/AudioData (WP-2.1-02).
juce_audio_basics/AudioSource, juce_audio_basics/AudioSourceChannelInfo,
juce_audio_basics/PositionableAudioSource (WP-2.1-04 B1); juce_audio_basics/MemoryAudioSource,
juce_audio_basics/ToneGeneratorAudioSource, juce_audio_basics/ChannelRemappingAudioSource,
juce_audio_basics/IIRFilterAudioSource, juce_audio_basics/ReverbAudioSource (WP-2.1-04 B2);
juce_audio_basics/MixerAudioSource (WP-2.1-04 B3);
juce_audio_basics/ResamplingAudioSource (WP-2.1-04 B4).

## Invariants
- `Interpolator<K, S>` keeps history inline and shares one fractional position across lanes.
  Continue with the unread input suffix. Both wrapping methods resume in the full ring at the saved
  cursor, count all reads and rewind on reset. Missing input supplies silence. All methods are RT-safe.
- `IirFilter<S>` is a transposed direct form II in powers of `z - 1` (delta operator). Its state
  is a coefficient-independent linear map of the plain form's, so live coefficient changes match
  the plain form too. Keep the differences in `f64` until `Taps::new` narrows them: that is what
  keeps `f32` filters of a few hertz stable. An inactive filter holds pass-through taps.
- `Reverb` keeps all 24 delay lines in one `Vec`, sized only by `new`/`set_sample_rate`. It
  processes line by line in chunks of 64 frames; the output does not depend on block sizes. A
  frozen comb recirculates its samples bit for bit.
- ADR 0003 D2: one `syrp_simd::AlignedBuf` allocation per buffer; every channel starts on a
  64-byte boundary; the stride is `frames` rounded up to 64 bytes (at least 64 bytes), so
  `as_block()`/`as_block_mut()` are always SIMD-aligned. Samples past `frames()` are padding.
- No public fields (ADR 0003 D3). `BufferSample` is sealed (`f32`, `f64`).
- Sizes come from user input: `new`, `set_size` and `make_copy_of` return
  `BufferError::TooLarge` (`SYRP-AUDIO-0005`) instead of overflowing, and leave the buffer
  unchanged on error.
- `set_size(.., avoid_reallocating = true)` never allocates when the shape fits the capacity.
  Content outside the kept region is unspecified unless `clear_extra`; it is never
  uninitialised memory. A new allocation is always zeroed.
- `vector_ops` follows ADR 0003 D5: `syrp_simd::kernels` where they exist, otherwise `Sample`
  packs (`F32x8`, `F64x4`) with `#[inline(always)]` from the `dispatch!` body down.
- `convert`: one scalar codec (`src/convert/codec.rs`) is the reference for every format.
  Integers decode exactly to `f64` and round once to the block type; floats encode by
  `x * 2^(bits-1)`, round half away from zero, clip, NaN to 0. A size mismatch returns a
  `ConvertError` (`SYRP-AUDIO-0007`..`0010`) before anything is written.
- `convert` pack paths (`src/convert/fast.rs`, ADR 0003 D5): little-endian `Int16`, `Int24`,
  `Int32`, `Float32` to and from `f32` on `F32x8`. They must give the codec's bits for every
  input at every level (`tests/convert_simd.rs`); `Level::Scalar` runs the codec. Kernels are
  `#[inline(always)]` down from `dispatch!` and avoid `array::from_fn` (not always inlined).
- `sources`: an `AudioSource` reads and writes only the active region; `AudioSourceChannelInfo`
  exposes nothing else. Output never depends on block sizes. A block longer than the prepared
  size is processed in pieces of the scratch buffer, never by growing it. Channel counts a user
  can set are capped at `MAX_CHANNELS` (`SYRP-AUDIO-0016`), which bounds every allocation.
- `MixerAudioSource`: each change publishes a whole new input list through `RtHandoff`; the audio
  thread retires the old list to a `Collector` that the control side empties. Lists share inputs by
  `Arc`. Only `for_each_source` may reach a source through a shared `Input`: that, and the mixer
  having one reader, is what makes its two `unsafe` items sound. The mutex orders changes against
  prepare and release, and `get_next_audio_block` must never take it.
- `ResamplingAudioSource`: a 511-tap linear-phase low-pass at the input rate, then
  `WindowedSinc`. At ratios up to 1 the low-pass is a pure delay of the same length, so the timing
  is the same at every ratio, and reading `RESAMPLING_LOOK_AHEAD` frames ahead cancels it. It
  always pulls enough input for the interpolator: missing input would be played as silence.
- `WindowedSinc` gets its window from a cosine recurrence restarted for every output sample.
- Cleared flag (B3): set by `new`/`clear`, reset by any mutable access. Kernels see `frames`.

## Parity notes
- Deliberate divergence: gain ramps (`apply_gain_ramp`, `add_from_with_ramp`,
  `copy_from_with_ramp`) are half-open. Sample `i` of `n` gets `start + (end - start) * i / n`,
  so `end` falls on the first sample of the next block and consecutive blocks join without a
  repeated or skipped step. JUCE's `applyGainRamp` docs describe reaching `endGain` on the last
  sample; the gains differ by at most `(end - start) / n` per sample. A ledger note is pending.

- Deliberate divergence: JUCE's `IIRFilter` locks so that another thread may set its
  coefficients; `IirFilter::set_coefficients` takes `&mut self`. Publish coefficients through
  `syrp_rt::RtHandoff` (example in the `iir` module docs). `SingleThreadedIIRFilter` and
  `IIRFilterBase` map to the same type.
- Deliberate divergence: JUCE's sources may be changed from another thread while they play, and
  hold their input by pointer. Syrp's own their input and their setters take `&mut self`; to steer
  a playing source, apply `syrp_rt::RtHandoff` values at the start of a block in a wrapping source.
- Observed on JUCE 9.0.4 (issue #283) and matched: the tone generator's defaults, how a memory
  source's position moves and which channels it leaves silent, and that a remapping source
  produces 2 channels by default and adds outputs that share a destination. From issue #285: the
  resampler prepares its input for block size and rate times the ratio and does not delay it, a
  mixer prepares inputs added while it plays, and a reverb source passes channels past the second
  through.
- Deliberate divergence: every input of a Syrp mixer is handed silence. JUCE 9.0.4 hands the first
  one the caller's buffer and the others a buffer with stale content (issue #285).
- Deliberate divergence: JUCE's `MixerAudioSource` is one object that locks. Syrp splits it into
  the mixer (audio thread, lock-free) and `MixerInputs` (any other thread). JUCE asks callers to
  prepare a source before adding it to a running mixer; `add_input_source` does that itself.
  Removed sources are released and dropped later, off the audio thread, not inside the call.
- Deliberate divergence: filter designs and reverb sample rates return coded errors
  (`SYRP-AUDIO-0003`, `0011`..`0015`) for invalid arguments.
- Design sources for the harness: the Audio EQ Cookbook for `iir` (`filter` profile), and public
  descriptions of Freeverb for `reverb` (`algorithmic` profile).

## Open questions
JUCE's documentation does not state these, so they are Syrp's choice, to confirm by black-box runs:
- `iir`: the default `Q` is `1/sqrt(2)`; the band-pass has 0 dB peak gain; shelves use `Q` as the
  cookbook does.
- `sources`: leaving a loop wraps a memory source's position into the buffer; an unprepared tone
  generator is silent (JUCE 9.0.4 then plays as if at 44.1 kHz); bypassing a reverb source drops
  the tail; the resampler's filters, and so its response near the Nyquist frequency.
- `reverb`: wet and dry levels use Freeverb's scales (3 and 2); delays scale with the sample
  rate but the damping coefficient does not; changes ramp over 10 ms; mono equals the left side
  of a centred stereo signal at full width.

For the differential harness: the `AudioData` documentation describes scaling by
`2^(bits-1)` and clipping, but not these parts, which are Syrp's choice (tests named
`b2_..._syrp_choice` in `tests/convert.rs`):
- float to integer rounds to nearest with ties away from zero;
- NaN becomes 0; values outside `-1..=1` saturate (`1.0` gives the largest integer);
- `Int24In32` reads the low 24 bits and ignores the top byte; writing sign-extends into it;
- `convert_bytes` narrowing (for example `Int24` to `Int16`) rounds the same way instead of
  shifting;
- `read_into` with fewer block channels than data channels skips the extra data channels.
- `channel_set`: speaker names ("Left Surround Rear", "LFE"...) and abbreviations beyond the
  documented 5.1 example ("L R C Lfe Ls Rs") are Syrp's wording, to confirm against JUCE;
  discrete channels are "Discrete 1"/"D1", counting from one.
  WAV masks map surround to the side bits and rear surround to the back bits; reading also
  accepts the back pair in place of a missing side pair (`0x3F` is 5.1, `0x33` quad).

## Thread affinity
Any thread. RT-safe: `channels`, `frames`, `channel`, `channel_mut`, `as_block`,
`as_block_mut`, B3/B4 operations and `vector_ops` (after one `Level::detect()`), and
`set_size`/`make_copy_of` with `avoid_reallocating` when the new shape
fits, designing and running IIR filters, `Reverb` parameters, reset and processing, and
everything in `convert` (no allocation, locks or I/O). `channel_set`: any thread;
`wave_channel_mask`, `from_wave_channel_mask` and `canonical_for_count` are RT-safe, the
string and `Vec` helpers allocate. `sources`: `get_next_audio_block`, read positions, looping and
the tone, IIR, reverb and resampling setters are RT-safe; `prepare_to_play`, `release_resources`,
constructors, remapping setters, `MixerInputs` and drops are for other threads. `AudioBuffer` implements `syrp_rt::RtSafe` for those methods. Not RT-safe: `Reverb::new`,
`Reverb::set_sample_rate` and dropping a `Reverb`; `AudioBuffer`'s `new`, `clone`, dropping a buffer, and resizes that reallocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-basics
cargo test -p syrp-audio-basics --test interpolators --test iir --test reverb --test sources --test mixer_source --test resampling_source
PROPTEST_CASES=5000 cargo test -p syrp-audio-basics --test buffer
cargo syrp wp check WP-2.1-01
cargo test -p syrp-audio-basics --test convert   # includes exhaustive Int16/Int24 sweeps (~10 s debug)
cargo bench -p syrp-audio-basics --bench convert # Callgrind: Scalar vs Level::best(), 2 x 512 frames
cargo bench -p syrp-audio-basics --bench buffer   # Callgrind counts (needs valgrind)
```
The bench fails if a `vector_ops` pack case at `Avx2` costs more than 70% of `Sse2`, and
`benches/convert.rs` fails if a pack path costs more than the scalar codec.
Tests install `syrp_rt::GuardedAllocator` so `no_alloc` proves allocation-free paths.

## Known gaps
`IirFilter` applies one response to every lane. `f32` filters within a few hertz of half the
sample rate lose precision; use `f64`. `Reverb` is scalar `f32` and has no benchmark. Windowed sinc uses a fixed bandwidth
and requires separate anti-alias filtering for downsampling.
`ResamplingAudioSource` costs about 1% (ratio 2) to 5% (ratio 1.09) of a desktop core in stereo at
48 kHz, growing in proportion to large ratios; it has no benchmark yet.
`sources`: remapping cannot save its mappings
to XML yet. `BufferingAudioSource` is `syrp-formats`' job.
`channel_set` covers only the contract's layouts (mono to 7.1.4 and discrete): ambisonic and
larger layouts (7.1.6, 9.1.6, Atmos beds) need new `Speaker`/`ChannelSet` variants, which is a
contract-change WP. Reordering WAV channels from mask-bit order to Syrp's canonical order is
the WAV format's job (WP-2.1-14).
`add_from`/`copy_from` cannot take a channel of the same buffer (borrow rules).
`AlignedBuf::zeroed` aborts on allocation failure (no fallible allocation in `syrp-simd` yet).
