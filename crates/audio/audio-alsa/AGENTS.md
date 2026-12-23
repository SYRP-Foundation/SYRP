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
  `src/tests/mock.rs` can run it on every OS. Only a later `src/linux/` calls alsa-lib.
- `Engine::begin` and everything it and `Engine::run` call neither allocate nor lock. The tests
  run both under `syrp_rt::no_alloc`.
- A restart prepares capture, then playback, then prefills: preparing one linked PCM empties
  both.
- Setup calls keep the errno in `AlsaError`; trait methods map it to `DeviceError`.
- Error codes are SYRP-DEVICE-0400 to 0499 in `errors/device.toml`; a test counts them.

## Thread affinity
`Engine::run` is for the audio thread; everything else is for any other thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-alsa
```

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

## Known gaps
- Increment 2 of 5: B1's seam and errors, B2's list, B3's negotiation and stream loop. The
  devices with the alsa-lib binding come next, then the public types, hot-plug (B4) and the
  real alsa-lib tests (B5).
- Contract: `DeviceError` has no OS error, and one `DeviceId` cannot name separate input and
  output devices.
