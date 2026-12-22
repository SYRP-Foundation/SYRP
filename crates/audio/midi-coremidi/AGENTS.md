# syrp-midi-coremidi

## Purpose
The CoreMIDI backend (master plan §6, `juce_audio_devices`): `CoreMidiDeviceType` implements
`syrp-device-api`'s `MidiDeviceType`, `MidiInput` and `MidiOutput` on macOS and iOS. Behaviour
follows JUCE's documentation for MidiInput, MidiOutput and MidiDeviceInfo, and Apple's CoreMIDI
documentation. Linux and Windows build only the OS-neutral core: `UmpDecoder`,
`encode_message`, `HostClock` and `CoreMidiError`.

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- `src/apple.rs` holds every CoreMIDI call. `event_list.rs` (the `MIDIEventList` layout) and
  `registry.rs` (what changed between two endpoint lists) are plain Rust with unit tests.
- One CoreMIDI client per process, never disposed of (Apple's advice), made on its own thread,
  which then runs a run loop so notifications do not depend on the application's threads.
- Every setup notification leads to a new listing and a comparison; its content is ignored.
  `Client::scan` orders the listings. The notification thread only ever tries that lock.
- `DeviceId` is the endpoint's unique id in decimal. Once an endpoint disappears its `gone`
  flag stays set, so ports open on it stay `Disconnected` even if the id comes back.
- A message's timestamp is seconds on the host clock; a SysEx has the time of its last packet.
- A virtual input is a destination and a virtual output is a source: other applications see them
  the other way round, and so do `outputs()` and `inputs()` here. Creating or dropping one
  refreshes the listing, so the change is notified without waiting for CoreMIDI.
- Bad input never stops an input: the packet is dropped and `take_error` reports it.
- Sending puts packets of at most 64 words into lists of at most 4 KiB, at time 0 ("now").

## Thread affinity
Any thread, but not the audio thread. `MidiInputCallback::message` runs on CoreMIDI's
high-priority receive thread, which allocates one `MidiMessage` per message (the contract's
type owns its bytes). `stop` and drop do not wait for a delivery already running.

## Stability
experimental

## Dependencies
- `objc2-core-midi` 0.3.2, `objc2-core-foundation` 0.3.2 (Zlib OR Apache-2.0 OR MIT) and
  `block2` 0.6.2 (MIT), Apple targets only; no build script. `block2` is direct because
  CoreMIDI's callbacks are blocks. Chosen over `coremidi` 0.9.2 (MIT) because they also expose
  the UMP endpoint classes that B4 needs.

## How to test
```sh
cargo syrp test --crate syrp-midi-coremidi
cargo clippy -p syrp-midi-coremidi --all-targets --target aarch64-apple-darwin
```
The second type-checks the Apple code from any OS. `tests/macos.rs` runs only on macOS, against
the real MIDI server, and skips with a message if there is none.

## Known gaps
- UMP endpoints with the loopback and device-lab tests (B4, B5) are
  later increments of WP-2.2-12.
- `DeviceError` has no "the OS refused" variant, so such failures become `NotOpen`;
  `take_error` has the `OSStatus`. The contract also has no group number: inputs merge all 16
  groups and outputs send on group 0.
- CoreMIDI gives a virtual port a new id each time it is created; saving and restoring one is
  not offered.
- iOS is compile-checked only.
