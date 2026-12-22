# syrp-audio-wasapi

## Purpose
The Windows audio backend (master plan §6): the `syrp-device-api` audio traits over WASAPI in
three modes, shared, exclusive and shared low-latency (`IAudioClient3`). Covers JUCE's
AudioIODeviceType and AudioIODevice for its WASAPI device type. Behaviour comes from the WP
spec, JUCE's class documentation (AudioIODeviceType, AudioIODevice, the WASAPIDeviceMode enum)
and Microsoft's Core Audio documentation.

## Ledger rows
juce_audio_devices/AudioIODeviceType, juce_audio_devices/AudioIODevice

## Invariants
- Device logic is written against the private seam in `src/endpoint.rs` (`Backend`,
  `Endpoint`), never against Windows. `src/mock.rs` implements it for tests on every OS.
- `Backend::run` is the only place seam methods may be called from; the mock asserts it.
- Every buffer size a device lists is valid at every rate it lists: the contract's
  `available_buffer_sizes` cannot name a rate.
- `WasapiError` keeps the `HRESULT` (codes `SYRP-DEVICE-0200` to `0206`, block 0200 to 0299).
  Contract failures keep the contract's own codes through `WasapiErrorKind::Contract`.
- The processing loop (`src/engine.rs`, `src/convert.rs`) allocates only in `Engine::new`; its
  tests run every pass under `syrp_rt::no_alloc`.
- A shared render stream queues whole blocks until one engine period is covered, so a block
  need not divide the period. An exclusive one fills its whole buffer at every event.
- Xruns: a render event more than 1.75 periods after the last one (Syrp's threshold), or a
  capture packet flagged as discontinuous, except the first of a stream. Lost frames still
  advance the sample position.
- Rates and sizes are read once, when a device is created (`src/caps.rs`).

- COM objects never leave the thread that made them (`src/com.rs`). Every `unsafe` block has a
  `// SAFETY:` comment.

## Thread affinity
Any thread but the audio thread. Queries block the caller while they run.
COM is initialised (multithreaded apartment) on one kind of thread only: `syrp-wasapi-query`,
a short-lived thread `ComBackend::run` starts for each group of queries. A caller's thread and
its apartment are never touched.

## Dependencies
`windows` 0.62.2 (MIT OR Apache-2.0, Windows only; `syrp-io` uses the same version). The
`wasapi` crate was not used: it wraps the same interfaces, and calling them directly keeps the
`HRESULT`s and the thread rules in our hands.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-wasapi
cargo clippy -p syrp-audio-wasapi --all-targets --target x86_64-pc-windows-msvc
```

## Open questions
Syrp's choices, each pinned by a `..._syrp_choice` test:
- Type names: JUCE's documentation names the three modes but no type name, so the names are
  "WASAPI shared", "WASAPI exclusive" and "WASAPI shared low-latency".
- Shared-mode rates: the mix rate plus 44.1, 48, 88.2, 96, 176.4 and 192 kHz. Microsoft does
  not document the limits of the engine's converter.
- Exclusive buffer sizes: the minimum and default device period at every accepted rate, and
  every multiple of 32 frames between the shortest and the longest.

## Known gaps
- Streams follow (WP-2.2-08): until then `open` refuses every setup with `SYRP-DEVICE-0002`, and
  the change notifier is stored but never told anything.
- Contract gap: `DeviceError` has no variant for a device in use, a refused format or a stopped
  audio service. Trait methods return the nearest variant; inherent methods the `WasapiError`.
