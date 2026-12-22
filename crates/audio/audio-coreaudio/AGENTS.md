# syrp-audio-coreaudio

## Purpose
The macOS audio backend (master plan §6): `CoreAudioDeviceType` and `CoreAudioDevice` implement
`syrp-device-api` on the HAL's audio-object property API. Covers JUCE's CoreAudio
`AudioIODeviceType`. AudioWorkgroup joining is Wave 2.3 item 11.

| Module | What |
|---|---|
| `hal.rs` | `Hal`, the private seam between device logic and the OS |
| `mac.rs` | `MacHal`: the only module that calls Core Audio |
| `mock.rs` | `MockHal`: scripted devices for tests on every OS (test builds only) |
| `caps.rs` | Channel counts from raw properties |
| `device_type.rs`, `device.rs` | The two public types |
| `error.rs` | `CoreAudioError` with the `OSStatus` |

## Ledger rows
juce_audio_devices/AudioIODeviceType, juce_audio_devices/AudioIODevice (the CoreAudio type).

## Invariants
- No Core Audio call outside `mac.rs`; everything else is tested through `MockHal`.
- `DeviceId` is the device UID. Object ids change on every connection, so they are looked up
  from the UID on use and never stored in public types.
- Inherent `try_...` methods return `CoreAudioError`; trait methods convert it to `DeviceError`.
- `CoreAudioDeviceType::new` is `Err(Unavailable)` on every OS but macOS.

## Thread affinity
All methods: any thread except the audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-coreaudio
cargo clippy -p syrp-audio-coreaudio --all-targets --target aarch64-apple-darwin -- -D warnings
```
`tests/real_hal.rs` runs on macOS only and passes on machines without audio hardware.

## Dependencies
macOS only; each 0.3.2, Zlib OR Apache-2.0 OR MIT, generated from Apple's headers, no build
script or C compiler needed. `objc2-core-audio` has every binding used here, so `coreaudio-rs`
and `coreaudio-sys` are not needed.
- `objc2-core-audio`, `objc2-core-audio-types`: HAL functions, constants and structures.
- `objc2-core-foundation`: `CFString` for UIDs and names.

## Open questions (Syrp's choices, for the parity harness)
- A device whose name is empty is shown by its UID.
- The device type is named `CoreAudio`, as the public `AudioIODeviceType` documentation says.

## Known gaps
- Contract gap: `DeviceError` cannot carry an `OSStatus`; use the `try_...` methods to see it.
- Channel names, rates, buffer sizes and latency (rest of B2), `open` and `start` (B3), change notifications (B4) and duplex pairs (B5) are later increments
  of WP-2.2-07: until then those lists are empty and `open` fails with `UnsupportedSetup`.
- Exclusive (hog) mode and system volume are not covered.
