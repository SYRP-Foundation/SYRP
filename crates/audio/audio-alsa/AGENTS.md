# syrp-audio-alsa

## Purpose
The Linux ALSA audio backend (master plan §6): `AlsaDeviceType` and `AlsaDevice` implement the
`syrp-device-api` audio traits over the system's alsa-lib. Covers the ALSA type that JUCE's
`AudioIODeviceType` documentation describes. Behaviour comes from that documentation, the
`AudioIODevice` page, and the public alsa-lib documentation.

## Ledger rows
None of its own; it implements juce_audio_devices/AudioIODeviceType and AudioIODevice.

## Invariants
- Device logic is written against the private `Backend` and `Pcm` traits (`src/pcm.rs`); only
  `src/linux/` calls alsa-lib or has `unsafe`. `src/tests/mock.rs` implements the traits on
  every OS with a simulated clock.
- `Engine::begin` and everything it and `Engine::run` call neither allocate nor lock. The tests
  run both under `syrp_rt::no_alloc`.
- A restart prepares capture, then playback, then prefills: preparing one linked PCM empties
  both.
- `AudioCallback::stopped` is called by the keeper thread, never the audio thread, exactly once,
  whether `stop` was called or the device vanished.
- Setup calls keep the errno in `AlsaError`; trait methods map it to `DeviceError`.
- Error codes are SYRP-DEVICE-0400 to 0499 in `errors/device.toml`; a test counts them.

## Thread affinity
`AlsaDevice` methods: any thread but the audio thread. Three threads: `syrp-alsa-audio`
(real-time if allowed), `syrp-alsa-keeper` (waits for it), `syrp-alsa-watch` (hot-plug, while a
notifier is installed).

## Stability
experimental

## How to test
```sh
sudo apt-get install libasound2-dev   # Linux only; without it alsa-sys does not build
cargo syrp test --crate syrp-audio-alsa
# Device lab: input 1 wired to output 1 for the latency test.
SYRP_LAB_ALSA_DEVICE=hw:CARD=X,DEV=0 cargo test -p syrp-audio-alsa lab -- --ignored --nocapture --test-threads=1
```

## Third-party crates
- `alsa-sys` 0.6.1 (MIT), Linux only. It links the system's libasound (LGPL-2.1) dynamically
  through pkg-config; nothing of alsa-lib is copied or linked statically. The project owner
  approved this on PR #213. The `alsa` wrapper crate is not used: it cannot open a PCM from a
  configuration text, which the `file` plugin tests need.
- `libc` (MIT OR Apache-2.0), Linux only, for inotify and `free`.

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
- Hot-plug uses inotify on `/dev/snd`, then compares lists 100 ms after the last event.

## Known gaps
- Contract: `DeviceError` has no OS error (use `last_error` and the `try_` methods), and one
  `DeviceId` cannot name separate input and output devices (use `create_duplex`).
- Not run on hardware yet: the device-lab tests have never been executed.
- alsa-lib prints its own messages to stderr when a PCM cannot be opened.
- Memory-mapped access, the mixer and `SystemAudioVolume` are out of scope. MIDI is WP-2.2-14.
