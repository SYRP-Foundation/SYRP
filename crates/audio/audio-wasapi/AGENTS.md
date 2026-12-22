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
- Seam methods are called on attached threads only (`Backend::attach`); the mock asserts it.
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
- Rates and sizes are read once, when a device is created (`src/caps.rs`). A device whose
  stream was lost while running therefore stays `Disconnected`; create a new one.
- A duplex device is paced by its render stream. Capture packets go through `src/fifo.rs`,
  which learns its usual level and corrects clock drift by dropping or repeating one frame, at
  most one in 512. An empty FIFO is an xrun, played as silence.
- COM objects never leave the thread that made them (`src/com.rs`). Every `unsafe` block has a
  `// SAFETY:` comment.

## Thread affinity
Any thread but the audio thread. Queries, `open`, `start` and `stop` block the caller.
COM is initialised (multithreaded apartment) only on two kinds of thread the crate starts:
`syrp-wasapi-query`, a short-lived one per group of queries (`Backend::run`), and
`syrp-wasapi-audio`, one per open device (`src/session.rs`). A caller's thread and its apartment
are never touched. The audio thread is registered with MMCSS ("Pro Audio") through
`syrp-thread` when the device opens. It owns the stream from open to close and waits on a
channel while no callback runs. `about_to_start` and `stopped` run on the caller's thread.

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
- Duplex drift policy (`src/fifo.rs`): how much input is held back, how far the level may
  wander before a correction, and single-frame corrections instead of resampling.

## Known gaps
- Contract gap: `AudioDeviceType::create_device` takes one id, and WASAPI endpoints are either
  inputs or outputs. Duplex devices therefore come from the inherent
  `WasapiDeviceType::create_duplex`, and `create` does not accept their combined id.
- Follow in WP-2.2-08: change notifications (the notifier is stored but never
  told anything), calling `stopped` as soon as a running device is lost (now at `stop`), and
  the device-lab tests.
- Low-latency mode at a rate other than the mix rate runs at the engine's default period:
  Microsoft documents only the event flag for `IAudioClient3` streams, not rate conversion.
- `available_buffer_sizes` cannot say which sizes fit which rate, so an exclusive stream may
  run a larger buffer than asked for. `current_setup` has the size in use.
- Contract gap: `DeviceError` has no variant for a device in use, a refused format or a stopped
  audio service. Trait methods return the nearest variant; inherent methods the `WasapiError`.
