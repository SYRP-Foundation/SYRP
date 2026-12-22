# syrp-midi-windows

## Purpose
Layer L3 Windows MIDI backends (master plan §6), implementing `syrp-device-api`'s MIDI traits
for what JUCE documents as MidiInput, MidiOutput and MidiDeviceInfo. WinMM is here; Windows
MIDI Services follows. Written from Microsoft's public documentation.

| Path | What |
|---|---|
| `src/codec.rs` | Short-message packing, SysEx reassembly, timestamp unwrapping (B1) |
| `src/driver.rs`, `src/mock.rs` | The private `WinMmDriver` seam and its test double |
| `src/input.rs` | Input sink, buffer cycle, `MidiInput` |
| `src/backend.rs` | `MidiDeviceType`, outputs and hot-plug over the private `PortSource` seam (B2, B3) |
| `src/ports.rs` | WinMM as a `PortSource`: ids, names, opening |
| `src/winmm.rs` | Windows only: the FFI and `WinMmDeviceType` |
| `src/ump.rs`, `src/endpoints.rs` | For Windows MIDI Services: UMP conversion, endpoint groups as ports (B1, B3) |
| `src/services.rs` | Windows MIDI Services as a `PortSource`, over the private `MidiService` seam (B3) |
| `src/error.rs` | `WindowsMidiError`, `SYRP-DEVICE-0800` to `0899` in `errors/device.toml` |

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- All logic sits above `WinMmDriver` and is tested with the mock on every OS; `winmm.rs` only
  translates calls. Every `unsafe` is in `winmm.rs`.
- Nothing reached from `InputSink::handle` calls WinMM, which can deadlock inside its callback.
  Returned buffers go to a refill thread, which is joined before the port closes. Microsoft
  advises plenty of buffers for this design, hence `BUFFER_COUNT` of 32.
- Memory a driver may still use is freed only when WinMM confirms it is done, else leaked.
- Ports of one endpoint share one service connection, closed with the last of them. A message is
  sent whole under the connection's lock, split only between packets.
- Ids never contain WinMM's device number. Timestamps are performance-counter seconds.

## Thread affinity
Input callbacks run on WinMM's callback thread and must not use WinMM (no sending to an output
of this type). Everything else is any-thread except the audio thread: `send` blocks for the
length of a SysEx. Device changes reach the message thread through the notifier.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-windows
cargo clippy -p syrp-midi-windows --all-targets --target x86_64-pc-windows-msvc
cargo test -p syrp-midi-windows -- --ignored   # device lab: a loopback cable, an unplug
```

## Dependencies
`windows-sys` 0.61 (MIT OR Apache-2.0; Microsoft, active; already used by syrp-io and others;
import libraries only, no build script). Raw bindings are enough for WinMM's C API.

## Open questions
Syrp's choices, where the documentation is silent:
- Repeated names are numbered `Keys`, `Keys (2)` in id order.
- Ports sharing an interface path get `|2` in WinMM's order; ports without one use their name.
- A Windows MIDI Services port is one group of an endpoint in one direction, as Microsoft's
  porting guide advises, named `Synth (Group 1, Keys)`. MIDI 2.0 channel voice packets are not
  delivered to MIDI 1.0 inputs (translation is WP-2.1-09).
- Hot-plug: any device-interface change triggers rescans after 100 ms, then 500 ms, 2 s and 5 s more.
- A SysEx has the timestamp of its first buffer. It is dropped if the driver ran out of
  buffers during it (data may be missing) or it passes 16 MiB.
- A SysEx send waits for the driver, up to about three times the DIN cable time plus 1 s.

## Known gaps
- The Windows MIDI Services driver (B3), UMP and virtual endpoints (B4) and their tests (B5): the next
  increments of WP-2.2-13.
- `DeviceError` has no variant for a driver error or a port in use elsewhere, so trait methods
  return the nearest one; `WinMmDeviceType::last_error` has the Windows code.
- `DeviceChange` cannot say whether a change is of an input or an output; the id's prefix does.
