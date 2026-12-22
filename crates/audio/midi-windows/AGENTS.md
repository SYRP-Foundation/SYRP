# syrp-midi-windows

## Purpose
Layer L3 Windows MIDI backends (master plan §6), implementing `syrp-device-api`'s MIDI traits
for what JUCE documents as MidiInput, MidiOutput and MidiDeviceInfo. So far: the OS-neutral
port logic for WinMM. Written from Microsoft's public documentation.

| Path | What |
|---|---|
| `src/codec.rs` | Short-message packing, SysEx reassembly, timestamp unwrapping (B1) |
| `src/driver.rs`, `src/mock.rs` | The private `WinMmDriver` seam and its test double |
| `src/input.rs` | Input sink, buffer cycle, `MidiInput` (B1) |
| `src/error.rs` | `WindowsMidiError`, `SYRP-DEVICE-0800` to `0899` in `errors/device.toml` |

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- All logic sits above `WinMmDriver` and is tested with the mock on every OS. The
  driver implementation only translates calls, and will hold all the `unsafe`.
- Nothing reached from `InputSink::handle` calls WinMM, which can deadlock inside its callback.
  Returned buffers go to a refill thread. That thread is joined before the port closes.
- Memory a driver may still use is freed only when WinMM confirms it is done, else leaked.
- Timestamps are performance-counter seconds.

## Thread affinity
Input callbacks run on WinMM's callback thread and must not use WinMM (no sending to an output
of this type). Everything else is any-thread except the audio thread: `send` blocks for the
length of a SysEx.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-windows
```

## Open questions
Syrp's choices, where the documentation is silent:
- A SysEx has the timestamp of its first buffer. It is dropped if the driver ran out of
  buffers during it (data may be missing) or it passes 16 MiB.
- A SysEx send waits for the driver, up to about three times the DIN cable time plus 1 s.

## Known gaps
- The WinMM driver and device type (B2), Windows MIDI Services (B3), UMP and virtual endpoints
  (B4) and their tests (B5): the next increments of WP-2.2-13.
- `DeviceError` has no variant for a driver error or a port in use elsewhere, so trait methods
  return the nearest one.
