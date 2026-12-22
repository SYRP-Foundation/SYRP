# syrp-audio-pipewire

## Purpose
The PipeWire audio backend (master plan §6): `PipeWireDeviceType` and `PipeWireDevice` implement
`syrp_device_api::AudioDeviceType` and `AudioDevice` over a PipeWire daemon. JUCE has no
PipeWire device type, so this is Syrp's own.

## Ledger rows
none

## Invariants
- Device logic (`device_type`, `device`, `engine`, `graph`) talks only to the private `PwCore`,
  `PwConnection` and `PwNode` traits. `sys` implements them with libpipewire on Linux, `mock` in
  memory for tests on every OS.
- `DeviceId` is the raw `node.name`. Only nodes with an `Audio/Sink`, `Audio/Source` or
  `Audio/Duplex` media class are devices, so our own nodes are never listed.
- An open device is one filter node with one mono port per active channel, linked port by port
  to the device. The mask's bits therefore name exact device ports, input and output share one
  callback, and no session manager is needed.
- `Engine` hands the callback over with one atomic state (EMPTY, READY, BUSY). The data thread
  never waits, allocates or locks: when it cannot claim the slot it plays silence.
- Registry, metadata and state events run on the connection's `syrp-pipewire` loop thread. They
  only update `Graph` and raise `Signal`. All follow-up work, including `stopped` after a loss,
  runs on the `syrp-pw-monitor` thread.
- Lock order: `Shared::watcher`, `Shared::connected`, `Shared::engines`, the loop lock, then
  `Feed`'s graph. No seam method is called with the graph locked, and the loop thread takes
  only the graph.
- `pw_filter_get_dsp_buffer` also queues the buffer, so `sys` calls it exactly once per port and
  cycle.
- Dropping the last `PipeWireDeviceType` or `PipeWireDevice` ends the monitor thread, the loop
  thread and the connection before it returns.

## Thread affinity
Any thread except the audio thread; change listeners run on the message thread.
`Engine::process` and `PortIo` run on PipeWire's data thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-pipewire
```
The unit tests use the mock daemon and need no PipeWire. `tests/loopback.rs` starts private
daemons with a null sink and skips when `pipewire` is not installed. Its `device-lab` tests are
ignored; they need the default sink's output 1 cabled to the first source's input 1:
`cargo test -p syrp-audio-pipewire --test loopback -- --ignored`.

## Third-party crates
`libloading` 0.9 (ISC, maintained, no build script), Linux only. It opens
`libpipewire-0.3.so.0` (MIT) on first use and never unloads it. The spec's candidate
`pipewire` crate needs the PipeWire headers, pkg-config and libclang on every build machine,
and links the library, so programs would not start without it.

## Open questions
- Latency is reported as one buffer plus the driver's delay, because the clock gives no more.
  The device-lab test decides.

## Known gaps
- `DeviceError` has no room for backend codes, so trait methods return the nearest variant; use
  `probe`, `create_pipewire`, `create_duplex` and `open_pipewire` for `SYRP-DEVICE-055x` errors.
- PipeWire MIDI is not covered.
