# syrp-midi-windows

## Purpose
Layer L3 Windows MIDI backends (master plan §6), implementing `syrp-device-api`'s MIDI traits
for what JUCE documents as MidiInput, MidiOutput and MidiDeviceInfo, over WinMM and over Windows
MIDI Services. Written from Microsoft's public documentation.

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
| `src/midi_services.rs` | Windows only: the driver and `MidiServicesDeviceType` (B3) |
| `src/midi_services/` | Its endpoint details, and the driver of virtual devices (B4) |
| `src/midi2.rs` | Windows only: the interfaces of `Windows.Devices.Midi2` in use, declared by hand |
| `src/ump_info.rs` | What a UMP endpoint says about itself, named as in `syrp-midi-coremidi` and `syrp-midi-alsa` (B4) |
| `src/ump_ports.rs` | `UmpInput`, `UmpOutput`, `VirtualUmpEndpoint` (B4) |
| `src/error.rs` | `WindowsMidiError`, `SYRP-DEVICE-0800` to `0899` in `errors/device.toml` |

## Ledger rows
juce_audio_devices/MidiInput, juce_audio_devices/MidiOutput

## Invariants
- All logic sits above `WinMmDriver` and is tested with the mock on every OS; `winmm.rs` only
  translates calls. Likewise `services.rs` over `MidiService`, and `midi_services.rs`. Every
  `unsafe` is in the Windows-only files.
- `midi2.rs`: a slot's place is its meaning. Add members in IDL order without skipping any, and
  extend the slot test from the IDL, not from the declaration. Never call a slot marked unused.
- Nothing of Windows MIDI Services is touched before `Service::api` has checked the Windows build,
  the class and `EnsureServiceAvailable`; failing gives `SYRP-DEVICE-0807`, and WinMM still works.
- Nothing reached from `InputSink::handle` calls WinMM, which can deadlock inside its callback.
  Returned buffers go to a refill thread, which is joined before the port closes. Microsoft
  advises plenty of buffers for this design, hence `BUFFER_COUNT` of 32.
- The device's side of a virtual endpoint has the `MidiVirtualDevice` attached, so it cannot use the
  COM callback; it receives by event. It sends like any other connection.
- Memory a driver may still use is freed only when WinMM confirms it is done, else leaked.
- Ports of one endpoint share one service connection, closed with the last of them. A message is
  sent whole under the connection's lock, split only between packets.
- Ids never contain WinMM's device number. Timestamps are performance-counter seconds.

## Thread affinity
Windows MIDI Services: callbacks run on a service thread, one at a time per endpoint, and may send
but not drop their own port. First use may take seconds, so not on the message thread. WinMM:
Input callbacks run on WinMM's callback thread and must not use WinMM (no sending to an output
of this type). Everything else is any-thread except the audio thread: `send` blocks for the
length of a SysEx. Device changes reach the message thread through the notifier.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-midi-windows
cargo clippy -p syrp-midi-windows --all-targets --target x86_64-pc-windows-msvc
cargo test -p syrp-midi-windows -- --ignored   # device lab: a loopback cable, a MIDI 2.0 device, unplugs
```

## Dependencies
`windows-sys` 0.61 (MIT OR Apache-2.0; Microsoft, active; already used by syrp-io and others;
import libraries only, no build script). Raw bindings are enough for WinMM's C API.
`windows-core` 0.62 and `windows-link` 0.2 (MIT OR Apache-2.0; Microsoft; already in the lock file)
for COM objects and `RoGetActivationFactory`. `windows-core`'s own loader is not used, as it falls
back to loading a DLL by name from the search path.

`midi2.rs` is declared from Microsoft's interface definitions, MIT licence, Copyright (c) Microsoft
Corporation: `github.com/microsoft/MIDI`, commit `5c602cf0952063749d8c4d2816f302271b4e647f`,
`src/in-box/Client/WinRT/core/*.idl`, `src/in-box/Client/WinRT/com-extensions-idl/` and
`src/in-box/Inc/midi_sdk_idl_defs.h`.

## Open questions
Syrp's choices, where the documentation is silent:
- Repeated names are numbered `Keys`, `Keys (2)` in id order.
- Ports sharing an interface path get `|2` in WinMM's order; ports without one use their name.
- A Windows MIDI Services port is one group of an endpoint in one direction, as Microsoft's
  porting guide advises, named `Synth (Group 1, Keys)`. MIDI 2.0 channel voice packets are not
  delivered to MIDI 1.0 inputs (translation is WP-2.1-09).
- Hot-plug: any device-interface change triggers rescans after 100 ms, then 500 ms, 2 s and 5 s more.
- A function block of undefined direction counts as two-way.
- UMP names and signatures are those of `syrp-midi-coremidi` and `syrp-midi-alsa`, except that
  `UmpEndpointInfo` has no MIDI 1.0 port ids, as an endpoint has a port for every group.
- A virtual endpoint without a product instance id gets a hash of the program's and its own name.
  Windows keeps each id it sees for good, so it must not vary between runs.
- Virtual MIDI 1.0 ports are endpoints of one group. Their id is that of the port others see.
- A virtual endpoint answers a request to change protocol with the one it has.
- `UmpEndpointInfo::details` is `None` unless the device gave a specification version or blocks.
- A SysEx has the timestamp of its first buffer. It is dropped if the driver ran out of
  buffers during it (data may be missing) or it passes 16 MiB.
- A SysEx send waits for the driver, up to about three times the DIN cable time plus 1 s.

## Known gaps
- Nothing here has run against real Windows MIDI Services yet, only against the mock and, for the
  COM objects, in Windows binaries. `tests/midi_services.rs` runs in full on a machine that has it.
- The `Windows.Devices.Midi2` declarations are not generated by a tool, as Microsoft publishes no
  metadata file outside a preview package. CI cannot run them until a runner has the in-box API
  (Windows 11 25H2); until then only slot order, ids and the callback objects are tested.
- `DeviceError` has no variant for a driver error or a port in use elsewhere, so trait methods
  return the nearest one; `WinMmDeviceType::last_error` has the Windows code.
- `DeviceChange` cannot say whether a change is of an input or an output; the id's prefix does.
