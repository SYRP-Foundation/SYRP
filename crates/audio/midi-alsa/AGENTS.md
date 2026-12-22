# syrp-midi-alsa

## Purpose
The Linux MIDI backend (master plan §6, `juce_audio_devices`), over the ALSA sequencer. So far it
has only the parts without alsa-lib, which build and are tested on every OS: `AlsaMidiError` and
the conversion between sequencer events and MIDI 1.0 messages.

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- The numbers in `event.rs` are alsa-lib's event types.
- A SysEx has the time of its last event, so timestamps never run backwards.
- Bad events are dropped with a coded error; the decoder carries on with the next one.

## Thread affinity
Any thread but the audio thread: decoding allocates.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-alsa
```

## Open questions
- An incoming SysEx is at most 16 MiB (Syrp's choice).

## Known gaps
- The device type, virtual ports (B2, B3) and UMP endpoints (B4) are later increments of
  WP-2.2-14.
- `DeviceError` has no "the OS refused" variant: such failures become `NotOpen`.
