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
- Setup calls keep the errno in `AlsaError`; trait methods map it to `DeviceError`.
- Error codes are SYRP-DEVICE-0400 to 0499 in `errors/device.toml`; a test counts them.

## Thread affinity
Any thread; nothing here runs on the audio thread yet.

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

## Known gaps
- Increment 1 of 4: B1's seam and errors, B2's list and B3's negotiation. The stream loop comes
  next, then the devices with the alsa-lib binding, then the public types, hot-plug (B4) and
  the real alsa-lib tests (B5).
- Contract: `DeviceError` has no OS error, and one `DeviceId` cannot name separate input and
  output devices.
