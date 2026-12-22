# syrp-midi-coremidi

## Purpose
The CoreMIDI backend (master plan §6, `juce_audio_devices`) for macOS and iOS. This increment is
its OS-neutral core, built and tested on every OS: `UmpDecoder` and `encode_message` (MIDI 1.0
messages to and from the UMP words of CoreMIDI event lists), `HostClock` and `CoreMidiError`.

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- `src/event_list.rs` is the memory layout of `MIDIEventList`: packets of at most 64 words in
  lists of at most 4 KiB. It holds the crate's `unsafe` code.
- A message's timestamp is seconds on the host clock; a SysEx has the time of its last packet,
  so timestamps never run backwards.
- Bad input never stops the decoder: it drops the packet, goes on, and returns the first error.
- An incoming SysEx is at most 16 MiB (Syrp's choice).

## Thread affinity
Any thread, but not the audio thread: `UmpDecoder` allocates one `MidiMessage` per message,
since the contract's type owns its bytes. `encode_message` and `HostClock` do not allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-coremidi
```

## Known gaps
- The device type and ports (B2), virtual ports (B3), and UMP endpoints with the loopback and
  device-lab tests (B4, B5) are later increments of WP-2.2-12.
- `DeviceError` has no "the OS refused" variant, so such failures become `NotOpen`. The contract
  also has no group number: decoding merges all 16 groups and encoding uses group 0.
