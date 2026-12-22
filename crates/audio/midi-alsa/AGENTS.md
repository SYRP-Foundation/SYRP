# syrp-midi-alsa

## Purpose
The Linux MIDI backend (master plan §6, `juce_audio_devices`): `AlsaMidiDeviceType` implements
`MidiDeviceType` over one ALSA sequencer client, with virtual ports (JUCE's `createNewDevice` of
MidiInput and MidiOutput). The parts without alsa-lib build and are tested on every OS.

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- `linux.rs` holds all the `unsafe` code. `backend.rs` works over the private `Seq` trait;
  `tests.rs` runs it on a mock.
- The handle is used only under `Backend::state`, never held while a callback runs.
- The numbers in `event.rs` and `ports.rs` are alsa-lib's; `b1_event_numbers_match_alsa_lib`
  compares them on Linux.
- A SysEx has the time of its last event, so timestamps never run backwards.
- A port keeps its `DeviceId` while it exists, even if a port of the same names goes away.
- An open output has a port of its own, subscribed to the device: the kernel opens a hardware
  port only for subscribers.

## Thread affinity
Any thread but the audio thread. Callbacks run on the backend's `syrp-midi-alsa` thread. `send`
locks, sleeps 1 ms per KiB of a long SysEx, and waits up to 2 s for a full receiver.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-alsa
SYRP_REQUIRE_ALSA_SEQ=1 cargo test -p syrp-midi-alsa --test loopback   # needs /dev/snd/seq
SYRP_LAB_MIDI=<device id> cargo test -p syrp-midi-alsa --test loopback -- --ignored <name>
```
Without `/dev/snd/seq` the loopback tests skip with a message. `modprobe snd-seq` creates it. For
the lab cable test without a cable, use `snd-seq-dummy`'s port
`alsa-seq:Midi Through/Midi Through Port-0`. Building on Linux needs alsa-lib's headers
(`libasound2-dev`).

## Dependencies
- `alsa-sys` 0.6.1 (MIT): declarations only. It links the system's `libasound.so.2` (LGPL-2.1)
  dynamically; approved by the owner on 2026-12-22. It brings `pkg-config` and `cc` at build time.
- `libc` (MIT OR Apache-2.0): `poll` and the monotonic clock.

## Open questions
Syrp's choices, where JUCE's documentation is silent:
- `DeviceId` is `alsa-seq:<client>/<port>`, with `#2` and so on for twins, because sequencer
  client numbers change between boots. Twins may swap ids when plugged in in another order.
- Timestamps are `CLOCK_MONOTONIC` at receipt, in seconds.
- Names are `<client>: <port>`, or the port's name if it starts with the client's.
- An incoming SysEx is at most 16 MiB.

## Known gaps
- UMP endpoints (B4): so far only their description types, the packet reader and the errors.
  Opening and creating them are the next increments of WP-2.2-14.
- The UMP description types are copies of those in the other MIDI backends (a contract gap).
- `DeviceError` has no "the OS refused" variant: such failures become `NotOpen`, and the
  negative errno is only in the `AlsaMidiError`s of inherent methods.
- The contract has no way to report bad incoming events or lost ones; they are dropped.
- With several receivers on a virtual output, a full one makes `send` fail: waiting and sending
  again would repeat data for the others.
