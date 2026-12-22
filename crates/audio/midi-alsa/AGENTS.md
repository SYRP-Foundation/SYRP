# syrp-midi-alsa

## Purpose
The Linux MIDI backend (master plan §6, `juce_audio_devices`), over the ALSA sequencer. So far it
has only the parts without alsa-lib, which build and are tested on every OS: `AlsaMidiError`,
the event conversion, device ids, and the backend over the private `Seq` trait with a mock.

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- The numbers in `event.rs` are alsa-lib's event types.
- A SysEx has the time of its last event, so timestamps never run backwards.
- Bad events are dropped with a coded error; the decoder carries on with the next one.
- The sequencer client is used only under `Backend::state`, never held while a callback runs.
- A port keeps its `DeviceId` while it exists, even if a port of the same names goes away.

## Thread affinity
Any thread but the audio thread: decoding allocates.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-alsa
```

## Open questions
Syrp's choices, where JUCE's documentation is silent:
- `DeviceId` is `alsa-seq:<client>/<port>`, with `#2` and so on for twins, because sequencer
  client numbers change between boots. Twins may swap ids when plugged in in another order.
- Timestamps are `CLOCK_MONOTONIC` at receipt, in seconds.
- Names are `<client>: <port>`, or the port's name if it starts with the client's.
- An incoming SysEx is at most 16 MiB.

## Known gaps
- The alsa-lib side of the device type and virtual ports (B2, B3) and UMP endpoints (B4) are later increments of
  WP-2.2-14.
- `DeviceError` has no "the OS refused" variant: such failures become `NotOpen`.
