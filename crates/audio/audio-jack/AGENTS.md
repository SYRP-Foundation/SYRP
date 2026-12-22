# syrp-audio-jack

## Purpose
The JACK audio backend (master plan §6), covering the JACK device type behind JUCE's
`AudioIODeviceType::createAudioIODeviceType_JACK`. So far: `JackError`,
`JackDeviceType` with a server's ports and connections, the private server seam, the libjack
binding and a mock server.

## Ledger rows
juce_audio_devices/AudioIODeviceType (JACK part)

## Invariants
- Device logic talks only to the private `JackServer`, `JackClient` and `ClientEvents` traits
  (`server`). `sys` implements them with libjack on Linux,
  `mock` in memory for tests on every OS.
- libjack 2 keeps process-wide state about one server and frees all clients of a dead one on
  the next open. `sys` therefore keeps every handle in one locked table, closes them before it
  opens anything once the server is gone, and refuses a second server (`SYRP-DEVICE-0506`).
- Closing a client waits for a running process callback and ends every callback before their
  argument is freed, because closing may cancel JACK's audio thread.
- `ClientEvents` implementations only touch atomics, except in `process`, which is real-time safe.

## Thread affinity
Any thread except the audio thread. `ClientEvents::process` and `PortIo` run on JACK's audio
thread and never allocate, lock or wait.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-jack
```

## Third-party crates
`libloading` 0.9 (ISC, maintained, no build script), Linux only. It opens `libjack.so.0` on first
use and the library is never unloaded, so nothing LGPL is linked. The spec's candidate `jack`
(0.14, over `jack-sys` 0.7) was not used: `jack-sys`'s build script fails on Linux when
pkg-config cannot find libjack, even with its `dynamic_loading` feature, so every build of the
workspace would need the JACK headers.

## Known gaps
- `DeviceError` has no room for backend codes, so contract trait methods will return the nearest
  variant; inherent methods return `JackError`.
- The device listing, devices and playback (B2), change notifications (B3), and tests against a real server (B6) come in the next increments of WP-2.2-11.
  JACK MIDI is not covered.
