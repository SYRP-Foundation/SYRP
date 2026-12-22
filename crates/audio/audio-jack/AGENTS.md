# syrp-audio-jack

## Purpose
The JACK audio backend (master plan §6): `JackDeviceType` and `JackDevice` implement
`syrp_device_api::AudioDeviceType` and `AudioDevice` over a JACK server. Covers the JACK device
type behind JUCE's `AudioIODeviceType::createAudioIODeviceType_JACK`.

## Ledger rows
juce_audio_devices/AudioIODeviceType (JACK part)

## Invariants
- Device logic (`device_type`, `device`, `engine`) talks only to the private `JackServer`,
  `JackClient` and `ClientEvents` traits. `sys` implements them with libjack on Linux, `mock`
  in memory for tests on every OS.
- `DeviceId` is `jack:<client name>`. Our own clients are never listed.
- `Engine` hands the callback over with one atomic state (EMPTY, READY, BUSY). The audio thread
  never waits, allocates or locks: when it cannot claim the slot it plays silence.
- libjack 2 keeps process-wide state about one server and frees all clients of a dead one on
  the next open. `sys` therefore keeps every handle in one locked table, closes them before it
  opens anything once the server is gone, and refuses a second server (`SYRP-DEVICE-0506`).
- Dropping the last `JackDeviceType` or `JackDevice` ends the monitor thread and closes every
  client before it returns; a client that lingers makes `jackd` wait 5 s when it quits.
- JACK's notification callbacks only touch atomics. All follow-up work, including `stopped`
  after a server shutdown, runs on the `syrp-jack` monitor thread.
- Lock order: `Shared::watcher`, `Shared::own`, then `Shared::control`. `Engine::retired` is never held with them.
- Closing a client (`LibClient::drop`) ends every callback before their arguments are freed.

## Thread affinity
Any thread except the audio thread; change listeners run on the message thread. `Engine::process` and `PortIo` run on JACK's audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-jack
```
The unit tests use the mock server and need no JACK. `tests/loopback.rs` starts private `jackd`
servers with the dummy driver and skips when `jackd` is not installed. Its `device-lab` tests are
ignored; they need the default server on a sound card with output 1 cabled to input 1:
`cargo test -p syrp-audio-jack --test loopback -- --ignored`.

## Third-party crates
`libloading` 0.9 (ISC, maintained, no build script), Linux only. It opens `libjack.so.0` on first
use and the library is never unloaded, so nothing LGPL is linked. The spec's candidate `jack`
(0.14, over `jack-sys` 0.7) was not used: `jack-sys`'s build script fails on Linux when
pkg-config cannot find libjack, even with its `dynamic_loading` feature, so every build of the
workspace would need the JACK headers.

## Open questions
JUCE's documentation does not describe its JACK devices beyond the factory function. These are
Syrp's choices, pinned by `_syrp_choice` tests:
- the type name is "JACK", and each client with audio ports is one device, hardware clients first;
  the first one is the default;
- opening a device connects its active channels to the device's ports, unless
  `JackOptions::with_auto_connect(false)`.

The spec asks for latency as the port latency range plus the buffer. A server that already counts
its own period in the range is then reported one buffer too long; the device-lab test decides.

## Known gaps
- `DeviceError` has no room for backend codes, so trait methods return the nearest variant; use
  `probe`, `create_jack` and `open_jack` for the `SYRP-DEVICE-05xx` errors.
- JACK MIDI is not covered.
