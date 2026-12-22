# syrp-midi-alsa

## Purpose
The Linux MIDI backend (master plan §6, `juce_audio_devices`): `AlsaMidiDeviceType` implements
`MidiDeviceType` over one ALSA sequencer client, with virtual ports (JUCE's `createNewDevice` of
MidiInput and MidiOutput), and MIDI 2.0: `ump_endpoints`, `open_ump_input`, `open_ump_output` and
`create_virtual_ump_endpoint`, with the type names of `syrp-midi-coremidi`. The parts without alsa-lib build and are tested on every OS.

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- `linux.rs` and `linux/` hold all the `unsafe` code. `backend.rs` works over the private `Seq` trait;
  `tests.rs` runs it on a mock.
- The handle is used only under `Backend::state`, never held while a callback runs.
- The numbers in `event.rs` and `ports.rs` are alsa-lib's; `b1_event_numbers_match_alsa_lib`
  compares them on Linux.
- A SysEx has the time of its last event, so timestamps never run backwards.
- A port keeps its `DeviceId` while it exists, even if a port of the same names goes away.
- An open output has a port of its own, subscribed to the device: the kernel opens a hardware
  port only for subscribers.

- UMP functions are looked up at run time (`linux/api.rs`), never linked, so that programs start
  with any alsa-lib.
- UMP packets are never translated. A virtual endpoint turns the sequencer's own conversion off;
  events from programs without UMP become MIDI 1.0 packets.

## Thread affinity
Any thread but the audio thread. Callbacks run on a `syrp-midi-alsa` thread: one for the device type, one
for each UMP input and virtual endpoint. `send`
locks, sleeps 1 ms per KiB of a long SysEx, and waits up to 2 s for a full receiver.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-alsa
SYRP_REQUIRE_ALSA_SEQ=1 cargo test -p syrp-midi-alsa --test loopback   # needs /dev/snd/seq
SYRP_LAB_MIDI=<device id> cargo test -p syrp-midi-alsa --test loopback -- --ignored <name>
```
`SYRP_REQUIRE_ALSA_UMP=1` makes the test of virtual UMP endpoints (a unit test) fail rather than
skip. `SYRP_LAB_UMP` and `SYRP_LAB_UMP_FROM` name endpoints for `b5_lab_midi2_device`; a USB gadget
(`usb_f_midi2` on `dummy_hcd`) serves as both. Without `/dev/snd/seq` the loopback tests skip with a message. `modprobe snd-seq` creates it. For
the lab cable test without a cable, use `snd-seq-dummy`'s port
`alsa-seq:Midi Through/Midi Through Port-0`. Building on Linux needs alsa-lib's headers
(`libasound2-dev`).

## Dependencies
- `alsa-sys` 0.6.1 (MIT): declarations only. It links the system's `libasound.so.2` (LGPL-2.1)
  dynamically; approved by the owner on 2026-12-22. It brings `pkg-config` and `cc` at build time.
- `libc` (MIT OR Apache-2.0): `poll` and the monotonic clock.

## Minimum versions for MIDI 2.0
Kernel devices: alsa-lib 1.2.10 (1.2.13 for more than one per sound card). Virtual endpoints:
alsa-lib 1.2.13 and a kernel with `CONFIG_SND_SEQ_UMP`. The alsa-lib numbers are its symbol
versions. Tested on Linux 6.8 with alsa-lib 1.2.11 and 1.2.14; the plan's kernel 6.5 is not tested.

## Open questions
Syrp's choices, where JUCE's documentation is silent:
- `DeviceId` is `alsa-seq:<client>/<port>`, with `#2` and so on for twins, because sequencer
  client numbers change between boots. Twins may swap ids when plugged in in another order.
- A UMP endpoint's id is `alsa-ump:<name>/<product instance id>`, with `#2` for twins.
- Timestamps are `CLOCK_MONOTONIC` at receipt, in seconds.
- Names are `<client>: <port>`, or the port's name if it starts with the client's.
- An incoming SysEx is at most 16 MiB.

## Known gaps
- UMP endpoints coming and going are not announced: list them again. Other programs' virtual
  endpoints are not listed; they can connect to ours.
- The kernel (seen on 6.8) may send zeros for a packet written while its buffer drains: it counts
  the bytes before it has copied them. Bursts to a kernel UMP device lost up to 6 in 5,000 so.
- The UMP description types are copies of those in the other MIDI backends (a contract gap).
- `DeviceError` has no "the OS refused" variant: such failures become `NotOpen`, and the
  negative errno is only in the `AlsaMidiError`s of inherent methods.
- The contract has no way to report bad incoming events or lost ones; they are dropped.
- With several receivers on a virtual output, a full one makes `send` fail: waiting and sending
  again would repeat data for the others.
