# syrp-audio-alsa

## Purpose
The Linux ALSA audio backend (master plan §6): an implementation of the `syrp-device-api`
audio traits over the system's alsa-lib. Covers the ALSA type that JUCE's
`AudioIODeviceType` documentation describes. Behaviour comes from that documentation, the
`AudioIODevice` page, and the public alsa-lib documentation.

## Ledger rows
None of its own; it implements juce_audio_devices/AudioIODeviceType and AudioIODevice.

## Invariants
- Device logic is written against the private `Backend` and `Pcm` traits (`src/pcm.rs`), so
  `src/tests/mock.rs` can run it on every OS. Only `src/linux/`
  calls alsa-lib or has `unsafe`.
- `Engine::begin` and everything it and `Engine::run` call neither allocate nor lock. The tests
  run both under `syrp_rt::no_alloc`.
- A restart prepares capture, then playback, then prefills: preparing one linked PCM empties
  both.
- `AudioCallback::stopped` is called by the keeper thread, never the audio thread, exactly once,
  whether `stop` was called or the device vanished.
- Setup calls keep the errno in `AlsaError`; trait methods map it to `DeviceError`.
- Error codes are SYRP-DEVICE-0400 to 0499 in `errors/device.toml`; a test counts them.

## Thread affinity
`Device` methods: any thread but the audio thread. A running device has two threads:
`syrp-alsa-audio` (real-time if allowed) and `syrp-alsa-keeper` (waits for it).

## Stability
experimental

## How to test
```sh
sudo apt-get install libasound2-dev   # Linux only; without it alsa-sys does not build
cargo syrp test --crate syrp-audio-alsa
```

## Third-party crates
- `alsa-sys` 0.6.1 (MIT), Linux only. It links the system's libasound (LGPL-2.1) dynamically
  through pkg-config; nothing of alsa-lib is copied or linked statically. The project owner
  approved this on PR #213. The `alsa` wrapper crate is not used: it cannot open a PCM from a
  configuration text, which the `file` plugin tests need.

## Open questions
Where the documentation is silent, these are Syrp's choices, each pinned by a test:
- The list has every card PCM as `hw:CARD=<id>,DEV=<n>`, then name hints without a `CARD=`
  argument, except `null`. The default is `default`, else the first card PCM that plays.
- PCMs that accept more than 256 channels show 2, or their minimum if higher.
- Offered buffer sizes are the powers of two from 16 to 8192 within the period range; offered
  rates are a fixed list tested against the hardware. `open` accepts any exact match.
- Two periods, or three below 256 frames; the driver may choose more.
- Output latency is the whole ALSA buffer, input latency one period (two across two clocks),
  plus the delay the driver reports beyond the frames known to be queued.
- Across two clocks the input FIFO aims to hold one period and drops or repeats
  `1 + period / 1024` frames in a block when it is more than half a period off.
  This is sample hold and drop, not resampling; a resampler would be the improvement.

## Known gaps
- Increment 3 of 5: the public types, card listing, hot-plug (B4) and the real alsa-lib tests
  (B5) come last. Until then nothing in this crate opens a real PCM.
- Contract: `DeviceError` has no OS error, and one `DeviceId` cannot name separate input and
  output devices.
