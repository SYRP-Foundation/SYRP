# syrp-processors

## Purpose
Layer L3 processor runtime (master plan §5.4 and §5.8, ADR 0003): the host side of the frozen
`syrp-plugin-api` contract, in the role of JUCE's `AudioProcessor` and its parameter classes.
Plugin wrappers, `ParamTree`, `ProcessorGraph` and hosted plugins drive processors through it.

| Path | What |
|---|---|
| `src/runtime.rs`; `tests/runtime.rs` | `ProcessorRuntime`: ownership, lifecycle, parameter access (B1) |
| `src/layout.rs`; `tests/layout.rs` | Bus layout negotiation, `BusRef` queries (B2) |
| `src/error.rs`, `errors/processor.toml` | `ProcessorError`, `SYRP-PROCESSOR-0001` onwards |

## Ledger rows
juce_audio_processors_headless/AudioProcessor (partly: lifecycle and buses)

## Invariants
- `register_params` runs once, in the constructor. `ParamLayout` and `Params` never change
  afterwards, so `ParamHandles` stay valid for the life of the runtime.
- States: released, prepared. A failed `prepare` always ends released. `release` calls the
  processor's `reset` once, and does nothing when already released.
- `layout()` is the last accepted layout (proptest) and cannot change while prepared.
- Negotiation asks the processor at most twice per request, so a processor that keeps
  proposing cannot hang the host.
- Contract errors are wrapped in `ProcessorError::Plugin` and keep their own code.
- Nothing here names `syrp-ui`; `NodeHandle` and `EditorHost` stay in `syrp-plugin-api`.

## Thread affinity
Message thread: construction, `prepare`, `release`, layout changes. `ParamHandles` and
`Params` values: any thread. The runtime is `Send`; `&mut self` keeps `prepare` and
processing apart.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-processors
cargo syrp wp check WP-2.3-02
```

## Open questions (Syrp's choice where JUCE's documentation is silent)
- `enable_all_buses` brings a bus back with the set it last had, else the main bus's, else
  stereo (`b2_enable_all_buses_restores_the_last_set_syrp_choice`).
- The runtime does not compare bus counts itself: `supports_layout` decides.

## Known gaps
- To come in WP-2.3-02: processing and bypass (B3, B4), typed parameters and smoothing (B5,
  B6), state and change notification (B7, B8). The process half of B1 comes with B3.
- Contract: `Processor` is not told the agreed layout, only the channel counts in `ProcessIo`.
- Contract: `BusLayout` cannot say which channels a bus that is off by default would have.
