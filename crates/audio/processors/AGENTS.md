# syrp-processors

## Purpose
Layer L3 processor runtime (master plan §5.4 and §5.8, ADR 0003): the host side of the frozen
`syrp-plugin-api` contract, in the role of JUCE's `AudioProcessor` and its parameter classes.
Plugin wrappers, `ParamTree`, `ProcessorGraph` and hosted plugins drive processors through it.

| Path | What |
|---|---|
| `src/runtime.rs`; `tests/runtime.rs` | `ProcessorRuntime`: ownership, lifecycle, parameter access (B1) |
| `src/layout.rs`; `tests/layout.rs` | Bus layout negotiation, `BusRef` queries (B2) |
| `src/process.rs`; `tests/process.rs` | `process_f32`, `process_f64`, `EventIo` (B3) |
| `src/error.rs`, `errors/processor.toml` | `ProcessorError`, `SYRP-PROCESSOR-0001` onwards |

## Ledger rows
juce_audio_processors_headless/AudioProcessor (partly: lifecycle, buses and processing)

## Invariants
- `register_params` runs once, in the constructor. `ParamLayout` and `Params` never change
  afterwards, so `ParamHandles` stay valid for the life of the runtime.
- States: released, prepared. A failed `prepare` always ends released. `release` calls the
  processor's `reset` once, and does nothing when already released.
- `layout()` is the last accepted layout (proptest) and cannot change while prepared.
- Negotiation asks the processor at most twice per request, so a processor that keeps
  proposing cannot hang the host.
- `process_*` check everything that can fail first, so a refused block is untouched. After
  that, each sub-block stores its changes in `Params`, limited to the range, and then runs the
  processor inside `syrp_rt::no_alloc` with denormals flushed.
- Processors never see a block above the prepared size, nor channels beyond the layout.
- Contract errors are wrapped in `ProcessorError::Plugin` and keep their own code.
- Nothing here names `syrp-ui`; `NodeHandle` and `EditorHost` stay in `syrp-plugin-api`.

## Thread affinity
Message thread: construction, `prepare`, `release`, layout changes. `ParamHandles` and
`Params` values: any thread. The runtime is `Send`; `&mut self` keeps `prepare` and
processing apart. Audio thread, RT-safe: `process_f32`, `process_f64`.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-processors
cargo syrp wp check WP-2.3-02
```
`tests/process.rs` installs `syrp_rt::GuardedAllocator`: an allocation in a `process` call
aborts the test binary.

## Open questions (Syrp's choice where JUCE's documentation is silent)
- `enable_all_buses` brings a bus back with the set it last had, else the main bus's, else
  stereo (`b2_enable_all_buses_restores_the_last_set_syrp_choice`).
- `f64` blocks for a single-precision processor are converted, not refused
  (`b3_f64_blocks_are_converted_for_single_precision_processors_syrp_choice`).
- Splitting a long block needs at most `param_change_capacity()` changes, 1024 events and
  16 KiB of MIDI; more is `SYRP-PROCESSOR-0006`. Loop points and bar lines inside a split block
  are not followed in the play head.
- The runtime does not compare bus counts itself: `supports_layout` decides.

## Known gaps
- To come in WP-2.3-02: bypass (B4; until then only `process` runs), typed parameters and
  smoothing (B5, B6), state and change notification (B7, B8).
- Contract: `PrepareCtx` cannot reserve MIDI capacity, hence the fixed split limits.
- Contract: `Processor` is not told the agreed layout, only the channel counts in `ProcessIo`.
- Contract: `BusLayout` cannot say which channels a bus that is off by default would have.
