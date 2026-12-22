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
| `caps.rs` | Rates, buffer sizes, channel names and latency from raw properties |
| `negotiate.rs` | Setting the rate and buffer size, and waiting for the HAL to confirm |
| `io.rs` | `IoGate`: the IO cycle, channel mapping, sample positions, hand-over of the callback |
| `device_type.rs`, `device.rs` | The two public types |
| `error.rs` | `CoreAudioError` with the `OSStatus` |

## Ledger rows
juce_audio_devices/AudioIODeviceType, juce_audio_devices/AudioIODevice (the CoreAudio type).

## Invariants
- No Core Audio call outside `mac.rs`; everything else is tested through `MockHal`.
- `DeviceId` is the device UID. Object ids change on every connection, so they are looked up
  from the UID on use and never stored in public types.
- Inherent `try_...` methods return `CoreAudioError`; trait methods convert it to `DeviceError`.
- A set property counts as changed only when a read says so; listeners only wake the reader.
- The HAL holds listener tokens, never pointers, so late listener calls are harmless.
- The IO thread never waits. It enters `IoGate` with one compare-exchange; `close` waits for it.
- An IO procedure's gate is freed only after the HAL has destroyed the procedure.
- `CoreAudioDeviceType::new` is `Err(Unavailable)` on every OS but macOS.

## Thread affinity
All methods: any thread except the audio thread. `AudioCallback::process` runs on the HAL's IO
thread; every mock IO cycle in the tests runs under `syrp_rt::no_alloc`.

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
- A channel without a driver name is `Input 1`, `Output 1` and so on.
- Channels past `ChannelMask::MAX_CHANNELS` (256) are not reported.
- A continuous rate range offers its two ends and the common rates inside it.
- Buffer sizes are the ends of the frame-size range and every power of two inside it.
- Stream latency is that of the slowest stream on the side; a side without channels has latency 0.
- A device has 3 seconds to confirm each setting; `open` skips settings that already match.
- The sample position never goes back: if the HAL's sample time does, counting goes on.
- A cycle longer than the buffer size is split into blocks of at most that size.
- A callback that panics gets no more blocks; the device plays silence until `stop`.
- The device type is named `CoreAudio`, as the public `AudioIODeviceType` documentation says.

## Known gaps
- Contract gap: `DeviceError` cannot carry an `OSStatus`; use the `try_...` methods to see it.
- Xrun counting (B3), change notifications (B4) and duplex pairs (B5) are later increments of WP-2.2-07.
- Input streams stay switched on for output-only setups, so macOS may ask for microphone access.
- Exclusive (hog) mode and system volume are not covered.
