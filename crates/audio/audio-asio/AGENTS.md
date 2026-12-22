# syrp-audio-asio

## Purpose
The ASIO backend for Windows (master plan §6): the `syrp-device-api` audio traits over
Steinberg's ASIO drivers. Covers JUCE's AudioIODeviceType and AudioIODevice for its ASIO device
type. Behaviour comes from the WP spec, JUCE's class documentation (AudioIODeviceType,
AudioIODevice) and what Steinberg publishes about ASIO.

## Licence of the ASIO SDK
- ASIO support needs the user's own copy of Steinberg's ASIO SDK, used under Steinberg's licence:
  GPLv3 or a proprietary agreement with Steinberg.
- A build without the `asio-sdk` feature (the default) contains no SDK-derived code. It lists
  installed drivers and nothing more.
- Distributing a binary built with the feature is the distributor's licensing decision.
- Never commit, vendor or download any part of the SDK, and never copy its constants or
  structure layouts into Rust: `src/sdk/shim.cpp` reads them from the user's headers.

## Building with the SDK
On Windows, with the MSVC C++ tools: set `SYRP_ASIO_SDK_DIR` to the SDK folder (the one that
holds `common/iasiodrv.h`) and build with `--features asio-sdk`. The feature does nothing on
other systems.

## Ledger rows
juce_audio_devices/AudioIODeviceType, juce_audio_devices/AudioIODevice

## Invariants
- Device logic calls drivers only through `AsioDriver` (`src/driver.rs`). `src/sdk/` implements
  it for real drivers and `src/tests/mock.rs` for tests on every OS.
- One open device per process: ASIO callbacks carry no user pointer. `Claim` (`src/host.rs`)
  is that right, held for as long as a driver is loaded for a device.
- The engine is uninstalled, which waits for running buffer switches, before the driver's
  buffers are freed, and the driver is unloaded last.
- A buffer switch never allocates, locks or waits. If the stream is claimed it skips the block.
- Driver messages can come from the audio thread, so they only set a flag and wake the watcher
  thread, which posts to the message thread.
- A driver lives on its own COM thread (`src/sdk/thread.rs`), which dispatches messages.

## Thread affinity
`AsioDevice` and `AsioDeviceType`: any thread but the audio thread. Creating and opening load
the driver, which can take seconds. `show_control_panel` may block until the user closes it.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-asio
cargo clippy -p syrp-audio-asio --all-targets --target x86_64-pc-windows-msvc
# Device lab: Windows, the SDK, a driver (SYRP_LAB_ASIO_DRIVER) and a loopback cable.
cargo test -p syrp-audio-asio --features asio-sdk -- --ignored
```

## Third-party crates
- `windows-registry` 0.6 (MIT OR Apache-2.0, Microsoft), Windows only: reads the driver list.
  0.6.1 shares its dependencies with the `windows` 0.62 already in the lock file.
- `cc` 1 (MIT OR Apache-2.0), only with `asio-sdk`: compiles the shim. Chosen over `bindgen`,
  which needs libclang and does not generate the vtable of a derived C++ class such as the
  driver interface, and over `asio-sys`, whose build script fetches the SDK when no path is set.

## Open questions
Syrp's choices, each pinned by a `..._syrp_choice` test:
- Candidate rates: 8 to 768 kHz, 15 values (`CANDIDATE_RATES`). ASIO has no list of rates.
- Buffer sizes above 65,536 frames are not listed.
- A reset request, a new buffer size, a new latency or a new sample rate all stop and close the
  device, then notify `DeviceChange::Removed` and `DeviceChange::Added` with the same id, so
  that `AudioDeviceManager` reopens it. After a new buffer size, reopen with
  `preferred_buffer_size()`.

## Known gaps
- Never run on real hardware or against the real SDK headers: the device lab does both.
- Contract gap: `DeviceError` has no variant for a missing SDK, a driver failure or a device in
  use. Trait methods return the nearest variant; the `try_` methods and `create_device` return
  the `AsioError`.
- Contract gap: `AudioDevice` has no preferred buffer size and no control panel. Both are
  inherent methods.
- Clock sources, time code and one-bit DSD are not supported.
